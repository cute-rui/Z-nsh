//! PTP USB containers. A read can split a header or contain multiple containers.
use crate::ptp::{CameraError, Event, Transport};
use anyhow::{ensure, Context, Result};
use std::collections::VecDeque;
const COMMAND: u16 = 1;
const DATA: u16 = 2;
const RESPONSE: u16 = 3;
const EVENT: u16 = 4;
const HEADER: usize = 12;
pub const BLOCK: usize = 16_384;

pub trait UsbPipe: Send {
    fn write(&mut self, packet: &[u8]) -> Result<()>;
    fn read(&mut self) -> Result<Vec<u8>>;
    fn interrupt(&mut self) -> Result<Option<Vec<u8>>>;
}

pub struct Usb<P> {
    pipe: P,
    transaction: u32,
    pending: VecDeque<u8>,
}

fn header(data: &[u8]) -> Result<(usize, u16, u16, u32)> {
    ensure!(data.len() >= HEADER, "Incomplete USB header");
    let length = u32::from_le_bytes(data[0..4].try_into()?) as usize;
    let kind = u16::from_le_bytes(data[4..6].try_into()?);
    let code = u16::from_le_bytes(data[6..8].try_into()?);
    let id = u32::from_le_bytes(data[8..12].try_into()?);
    Ok((length, kind, code, id))
}
fn packet(kind: u16, op: u16, id: u32, body: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(HEADER + body.len());
    bytes.extend(((HEADER + body.len()) as u32).to_le_bytes());
    bytes.extend(kind.to_le_bytes());
    bytes.extend(op.to_le_bytes());
    bytes.extend(id.to_le_bytes());
    bytes.extend(body);
    bytes
}

impl<P: UsbPipe> Usb<P> {
    pub fn new(pipe: P) -> Self {
        Self {
            pipe,
            transaction: 0,
            pending: VecDeque::new(),
        }
    }
    fn fill(&mut self, count: usize) -> Result<()> {
        let mut empty = 0;
        while self.pending.len() < count {
            let bytes = self.pipe.read()?;
            ensure!(bytes.len() <= BLOCK, "USB block exceeds limit");
            if bytes.is_empty() {
                empty += 1;
                ensure!(empty <= 3, "USB device stopped responding");
            }
            self.pending.extend(bytes);
        }
        Ok(())
    }
    fn next(&mut self, id: u32, max: usize) -> Result<(u16, u16, Vec<u8>)> {
        self.fill(HEADER)?;
        let bytes = self.pending.drain(..HEADER).collect::<Vec<_>>();
        let (size, kind, code, received) = header(&bytes)?;
        ensure!(id == received, "Unexpected USB transaction");
        let len = size.checked_sub(HEADER).context("Invalid USB length")?;
        ensure!(
            match kind {
                DATA => max > 0 && len <= max,
                RESPONSE => len <= 20 && len % 4 == 0,
                _ => false,
            },
            "Unexpected USB container"
        );
        self.fill(len)?;
        Ok((kind, code, self.pending.drain(..len).collect()))
    }
}

impl<P: UsbPipe> Transport for Usb<P> {
    fn operation(
        &mut self,
        op: u16,
        params: &[u32],
        outgoing: Option<&[u8]>,
        max: usize,
    ) -> Result<Vec<u8>> {
        ensure!(
            params.len() <= 5
                && max <= 64 << 20
                && !outgoing.is_some_and(|bytes| max != 0 || bytes.len() > BLOCK - HEADER),
            "Invalid USB operation"
        );
        let id = self.transaction;
        self.transaction = id.checked_add(1).context("Reopen USB session")?;
        let args = params
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect::<Vec<_>>();
        self.pipe.write(&packet(COMMAND, op, id, &args))?;
        if let Some(data) = outgoing {
            self.pipe.write(&packet(DATA, op, id, data))?;
        }
        let (kind, code, bytes) = self.next(id, max)?;
        let (response, data) = if kind == DATA {
            ensure!(code == op, "USB operation mismatch");
            let (_, response, _) = self.next(id, 0)?;
            (response, Some(bytes))
        } else {
            (code, None)
        };
        if response != 0x2001 {
            return Err(CameraError(response).into());
        }
        ensure!(max == 0 || data.is_some(), "Camera omitted the USB data");
        Ok(data.unwrap_or_default())
    }
    fn last_transaction(&self) -> Option<u32> {
        self.transaction.checked_sub(1)
    }
    fn poll(&mut self) -> Result<Vec<Event>> {
        let Some(data) = self.pipe.interrupt()? else {
            return Ok(vec![]);
        };
        let (len, kind, code, transaction) = header(&data)?;
        ensure!(
            len == data.len() && kind == EVENT && len <= 24 && len % 4 == 0,
            "Invalid USB event"
        );
        let parameter = data
            .get(12..16)
            .map(|b| u32::from_le_bytes(b.try_into().unwrap()));
        Ok(vec![Event::Change {
            code,
            parameter,
            transaction,
        }])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Default)]
    struct Pipe {
        reads: VecDeque<Vec<u8>>,
        writes: Vec<Vec<u8>>,
    }
    impl UsbPipe for Pipe {
        fn write(&mut self, packet: &[u8]) -> Result<()> {
            self.writes.push(packet.to_owned());
            Ok(())
        }
        fn read(&mut self) -> Result<Vec<u8>> {
            self.reads.pop_front().context("Unexpected read")
        }
        fn interrupt(&mut self) -> Result<Option<Vec<u8>>> {
            Ok(Some(packet(EVENT, 0x4002, u32::MAX, &123u32.to_le_bytes())))
        }
    }
    #[test]
    fn fragmented_usb_data_response_events_and_transaction_validation() -> Result<()> {
        let mut usb = Usb::new(Pipe::default());
        let mut data = packet(DATA, 0x1001, 0, b"capabilities");
        data.extend(packet(RESPONSE, 0x2001, 0, &[]));
        usb.pipe.reads.extend(data.chunks(7).map(|b| b.to_vec()));
        assert_eq!(usb.operation(0x1001, &[], None, 12)?, b"capabilities");
        usb.pipe.reads.push_back(packet(RESPONSE, 0x2001, 1, &[]));
        usb.operation(0x1016, &[0x500f], Some(&400u16.to_le_bytes()), 0)?;
        assert_eq!(
            usb.pipe.writes[1],
            packet(COMMAND, 0x1016, 1, &0x500fu32.to_le_bytes())
        );
        assert_eq!(
            usb.pipe.writes[2],
            packet(DATA, 0x1016, 1, &400u16.to_le_bytes())
        );
        assert!(matches!(
            usb.poll()?.as_slice(),
            [Event::Change {
                code: 0x4002,
                parameter: Some(123),
                transaction: u32::MAX
            }]
        ));
        for (kind, code, id, body) in [
            (DATA, 0x1008, 0, &[1, 2][..]),
            (RESPONSE, 0x2001, 1, &[][..]),
            (RESPONSE, 0x2019, 0, &[][..]),
        ] {
            let mut fresh = Usb::new(Pipe::default());
            fresh.pipe.reads.push_back(packet(kind, code, id, body));
            assert!(fresh.operation(0x1008, &[], None, 1).is_err());
        }
        Ok(())
    }
}
