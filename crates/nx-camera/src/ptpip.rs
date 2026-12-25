//! PTP/IP framing. The socket factory controls routing for both channels.
use crate::ptp::{Event, Transport};
use anyhow::{bail, ensure, Context, Result};
use std::{
    io::{Read, Write},
    net::{Shutdown, SocketAddr, TcpStream},
    sync::{mpsc, Arc, Mutex},
    time::{Duration, Instant},
};

const SOCKET_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_PACKET: usize = 16 * 1024 * 1024;
const COMMAND_REQUEST: u32 = 1;
const COMMAND_ACK: u32 = 2;
const EVENT_REQUEST: u32 = 3;
const EVENT_ACK: u32 = 4;
const OPERATION: u32 = 6;
const RESPONSE: u32 = 7;
const EVENT: u32 = 8;
const START: u32 = 9;
const DATA: u32 = 10;
const END: u32 = 12;
const PING: u32 = 13;
const PONG: u32 = 14;

pub trait SocketFactory {
    fn connect(&self, address: SocketAddr) -> Result<TcpStream>;
}

pub struct Direct;
impl SocketFactory for Direct {
    fn connect(&self, address: SocketAddr) -> Result<TcpStream> {
        Ok(TcpStream::connect_timeout(
            &address,
            Duration::from_secs(3),
        )?)
    }
}

fn setup(stream: &TcpStream) -> Result<()> {
    stream.set_read_timeout(Some(SOCKET_TIMEOUT))?;
    stream.set_write_timeout(Some(SOCKET_TIMEOUT))?;
    stream.set_nodelay(true)?;
    Ok(())
}
fn send(mut stream: impl Write, kind: u32, body: &[u8]) -> Result<()> {
    ensure!(body.len() <= MAX_PACKET, "PTP message too large");
    stream.write_all(&(body.len() as u32 + 8).to_le_bytes())?;
    stream.write_all(&kind.to_le_bytes())?;
    stream.write_all(body)?;
    Ok(())
}
// Scope the shorter deadline to one preview transaction, including fragmented
// packets. Card downloads and camera settings keep their normal socket timeouts.
struct ResponseReader<'a> {
    stream: &'a TcpStream,
    deadline: Option<Instant>,
}
impl Read for ResponseReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if let Some(deadline) = self.deadline {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(std::io::ErrorKind::TimedOut.into());
            }
            self.stream.set_read_timeout(Some(remaining))?;
        }
        self.stream.read(buf)
    }
}
impl Drop for ResponseReader<'_> {
    fn drop(&mut self) {
        if self.deadline.is_some() {
            let _ = self.stream.set_read_timeout(Some(SOCKET_TIMEOUT));
        }
    }
}

fn packet(mut stream: impl Read, max: usize) -> Result<(u32, Vec<u8>)> {
    let mut head = [0; 8];
    stream.read_exact(&mut head)?;
    let len = u32::from_le_bytes(head[..4].try_into()?) as usize;
    ensure!(
        (8..=max.min(MAX_PACKET) + 8).contains(&len),
        "Invalid PTP packet length"
    );
    let mut body = vec![0; len - 8];
    stream.read_exact(&mut body)?;
    Ok((u32::from_le_bytes(head[4..].try_into()?), body))
}
#[derive(Default)]
struct Heartbeat {
    pending: Option<Instant>,
    sent: u64,
    missed: u64,
}
impl Heartbeat {
    fn mark(&mut self, now: Instant) {
        if self.pending.replace(now).is_some() {
            self.missed += 1
        }
        self.sent += 1;
    }
    fn pong(&mut self, now: Instant) -> Event {
        if let Some(start) = self.pending.take() {
            Event::Heartbeat {
                rtt_ms: now.saturating_duration_since(start).as_millis() as u64,
                sent: self.sent,
                missed: self.missed,
            }
        } else {
            Event::Alive
        }
    }
}
fn event_loop(
    stream: TcpStream,
    tx: mpsc::SyncSender<Event>,
    heartbeat: Arc<Mutex<Heartbeat>>,
) -> Result<()> {
    loop {
        let (kind, body) = packet(&stream, 64)?;
        match kind {
            PING => send(&stream, PONG, &[])?,
            PONG => {
                let _ = tx.try_send(heartbeat.lock().unwrap().pong(Instant::now()));
            }
            EVENT => {
                ensure!(
                    (6..=18).contains(&body.len()) && (body.len() - 6) % 4 == 0,
                    "Invalid camera event"
                );
                let code = u16::from_le_bytes(body[..2].try_into()?);
                let transaction = u32::from_le_bytes(body[2..6].try_into()?);
                let parameter = body
                    .get(6..10)
                    .map(|v| u32::from_le_bytes(v.try_into().unwrap()));
                let _ = tx.try_send(Event::Change {
                    code,
                    parameter,
                    transaction,
                });
            }
            _ => bail!("Unexpected camera event"),
        }
    }
}

pub struct PtpIp {
    control: TcpStream,
    events: TcpStream,
    rx: mpsc::Receiver<Event>,
    transaction: u32,
    heartbeat: Arc<Mutex<Heartbeat>>,
    last_ping: Instant,
    last_event: Instant,
}
impl PtpIp {
    pub fn connect(
        factory: &impl SocketFactory,
        address: SocketAddr,
        guid: [u8; 16],
    ) -> Result<Self> {
        ensure!(
            address.port() != 0 && !address.ip().is_unspecified() && !address.ip().is_multicast(),
            "Choose a valid camera address"
        );
        let control = factory.connect(address)?;
        setup(&control)?;
        let mut identity = guid.to_vec();
        identity.extend("Z-nsh\0".encode_utf16().flat_map(u16::to_le_bytes));
        identity.extend(0x00010000u32.to_le_bytes());
        send(&control, COMMAND_REQUEST, &identity)?;
        let (kind, body) = packet(&control, 4096)?;
        ensure!(
            kind == COMMAND_ACK && body.len() >= 22,
            "Camera refused pairing. Confirm this device on the camera."
        );
        let events = factory.connect(address)?;
        setup(&events)?;
        send(&events, EVENT_REQUEST, &body[..4])?;
        ensure!(
            packet(&events, 256)?.0 == EVENT_ACK,
            "Camera refused event connection"
        );
        let (tx, rx) = mpsc::sync_channel(64);
        let listener = events.try_clone()?;
        let heartbeat = Arc::new(Mutex::new(Heartbeat::default()));
        let responses = heartbeat.clone();
        std::thread::Builder::new()
            .name("ptp-events".into())
            .spawn(move || {
                let _ = event_loop(listener, tx, responses);
            })?;
        Ok(Self {
            control,
            events,
            rx,
            transaction: 0,
            heartbeat,
            last_ping: Instant::now(),
            last_event: Instant::now(),
        })
    }
}

impl Transport for PtpIp {
    fn operation(
        &mut self,
        op: u16,
        params: &[u32],
        outgoing: Option<&[u8]>,
        max: usize,
    ) -> Result<Vec<u8>> {
        ensure!(
            params.len() <= 5 && max <= 64 << 20,
            "Invalid operation bounds"
        );
        let id = self.transaction;
        self.transaction = self
            .transaction
            .checked_add(1)
            .context("Reopen the camera session")?;
        let phase: u32 = if outgoing.is_some() {
            2
        } else if max == 0 {
            1
        } else {
            3
        };
        let mut body = phase.to_le_bytes().to_vec();
        body.extend(op.to_le_bytes());
        body.extend(id.to_le_bytes());
        for p in params {
            body.extend(p.to_le_bytes());
        }
        send(&self.control, OPERATION, &body)?;
        if let Some(bytes) = outgoing {
            let mut start = id.to_le_bytes().to_vec();
            start.extend((bytes.len() as u64).to_le_bytes());
            send(&self.control, START, &start)?;
            let mut data = id.to_le_bytes().to_vec();
            data.extend_from_slice(bytes);
            send(&self.control, END, &data)?;
        }
        let mut data = Vec::new();
        let mut expected = None;
        let mut finished = false;
        let begin = Instant::now();
        let mut replies = ResponseReader {
            stream: &self.control,
            deadline: (op == 0x9203).then(|| begin + Duration::from_millis(750)),
        };
        loop {
            ensure!(
                begin.elapsed() < Duration::from_secs(60),
                "PTP transaction timeout"
            );
            let (kind, body) = packet(&mut replies, (max - data.len() + 4).max(26))?;
            if kind == RESPONSE {
                ensure!(
                    (6..=26).contains(&body.len()) && body[2..6] == id.to_le_bytes(),
                    "Unexpected transaction response"
                );
                let code = u16::from_le_bytes(body[..2].try_into()?);
                if code != 0x2001 {
                    return Err(crate::ptp::CameraError(code).into());
                }
                ensure!(
                    finished || (max == 0 && expected.is_none()),
                    "Incomplete camera data"
                );
                return Ok(data);
            }
            ensure!(
                max > 0 && !finished && body.starts_with(&id.to_le_bytes()),
                "Unexpected camera data"
            );
            match kind {
                START if expected.is_none() && body.len() == 12 => {
                    let total = u64::from_le_bytes(body[4..].try_into()?);
                    ensure!(total <= max as u64, "Camera object exceeds request size");
                    expected = Some(total as usize);
                }
                DATA | END => {
                    let total = expected.context("Missing PTP start")?;
                    ensure!(
                        body.len() - 4 <= total - data.len(),
                        "Camera returned too many bytes"
                    );
                    data.extend_from_slice(&body[4..]);
                    if kind == END {
                        ensure!(data.len() == total, "Incomplete camera object");
                        finished = true;
                    }
                }
                _ => bail!("Unexpected transaction phase"),
            }
        }
    }
    fn last_transaction(&self) -> Option<u32> {
        self.transaction.checked_sub(1)
    }
    fn poll(&mut self) -> Result<Vec<Event>> {
        let mut events = vec![];
        loop {
            match self.rx.try_recv() {
                Ok(e) => {
                    self.last_event = Instant::now();
                    events.push(e);
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(_) => bail!("Camera event channel disconnected"),
            }
        }
        ensure!(
            self.last_event.elapsed() < SOCKET_TIMEOUT,
            "Camera stopped responding"
        );
        if self.last_ping.elapsed() >= Duration::from_secs(4) {
            self.heartbeat.lock().unwrap().mark(Instant::now());
            send(&self.events, PING, &[])?;
            self.last_ping = Instant::now();
        }
        Ok(events)
    }
}

impl Drop for PtpIp {
    fn drop(&mut self) {
        let _ = self.events.shutdown(Shutdown::Both);
        let _ = self.control.shutdown(Shutdown::Both);
    }
}

#[test]
fn reports_only_measured_response_times_and_unanswered_pings() {
    let mut beat = Heartbeat::default();
    let first = Instant::now();
    assert!(matches!(beat.pong(first), Event::Alive));
    beat.mark(first);
    beat.mark(first + Duration::from_secs(4));
    assert!(matches!(
        beat.pong(first + Duration::from_millis(4017)),
        Event::Heartbeat {
            rtt_ms: 17,
            sent: 2,
            missed: 1
        }
    ));
}
