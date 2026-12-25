//! USB Video Class streaming. Parse only the active configuration and
//! negotiate only an advertised VideoStreaming input, never a control,
//! audio, still-image or vendor-specific endpoint.
use crate::live::Frame;
use anyhow::{bail, ensure, Context, Result};

const LIMIT: usize = 8 << 20;
const YUY2: &[u8; 16] = b"YUY2\x00\x00\x10\x00\x80\x00\x00\xaa\x00\x38\x9b\x71";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Encoding {
    Mjpeg,
    Yuy2,
}

#[derive(Clone, Copy, Debug)]
struct Mode {
    format: u8,
    frame: u8,
    encoding: Encoding,
    width: u16,
    height: u16,
    interval: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct Endpoint {
    pub address: u8,
    pub alternate: u8,
    pub isochronous: bool,
    pub packet: usize,
}

#[derive(Debug)]
pub struct Stream {
    pub interface: u8,
    mode: Mode,
    control_size: usize,
    endpoints: Vec<Endpoint>,
}

fn short(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}
fn long(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

fn descriptor<'a>(rest: &mut &'a [u8]) -> Result<&'a [u8]> {
    let length = usize::from(*rest.first().context("Missing USB descriptor")?);
    ensure!(
        length >= 2 && length <= rest.len(),
        "Truncated USB descriptor"
    );
    let (d, tail) = rest.split_at(length);
    *rest = tail;
    Ok(d)
}

fn mode(d: &[u8], format: u8, encoding: Encoding, edge: u32) -> Option<Mode> {
    if d.len() < 26 || d[3] == 0 || format == 0 {
        return None;
    }
    let (width, height) = (short(d, 5), short(d, 7));
    if width == 0
        || height == 0
        || u32::from(width) > edge
        || u32::from(height) > edge * 9 / 16
        || (encoding == Encoding::Yuy2 && width % 2 != 0)
    {
        return None;
    }
    let count = usize::from(d[25]);
    let interval = if count == 0 {
        if d.len() < 38 {
            return None;
        }
        let (min, max, step) = (long(d, 26), long(d, 30), long(d, 34));
        if min == 0 || min > max {
            return None;
        }
        let wanted = 333_333u32.clamp(min, max);
        if step == 0 {
            wanted
        } else {
            min + ((wanted - min) / step) * step
        }
    } else {
        d.get(26..26 + count * 4)?
            .chunks_exact(4)
            .map(|v| long(v, 0))
            .filter(|&v| v > 0)
            .min_by_key(|v| v.abs_diff(333_333))?
    };
    Some(Mode {
        format,
        frame: d[3],
        encoding,
        width,
        height,
        interval,
    })
}

impl Stream {
    pub fn choose(mut raw: &[u8], configuration: u8, edge: u32) -> Result<Self> {
        ensure!(
            matches!(edge, 1280 | 1920) && configuration != 0,
            "Choose HD or Full HD"
        );
        while !raw.is_empty() {
            let before = raw;
            let d = descriptor(&mut raw)?;
            if d[1] != 2 {
                continue;
            }
            ensure!(d.len() >= 9, "Invalid USB configuration");
            let end = usize::from(short(d, 2));
            ensure!(
                (d.len()..=before.len()).contains(&end),
                "Truncated USB configuration"
            );
            if d[5] == configuration {
                return Self::input(&before[d.len()..end], edge);
            }
            raw = &before[end..];
        }
        bail!("Active USB video configuration unavailable")
    }

    fn input(mut data: &[u8], edge: u32) -> Result<Self> {
        #[derive(Default)]
        struct Input {
            address: u8,
            modes: Vec<Mode>,
            endpoints: Vec<Endpoint>,
        }
        let mut inputs = std::collections::BTreeMap::<u8, Input>::new();
        let mut size = 26;
        let mut face = None;
        let mut format = None;
        let mut companion = false;
        while !data.is_empty() {
            let d = descriptor(&mut data)?;
            if d[1] == 4 {
                ensure!(d.len() >= 9, "Truncated USB interface");
                face = (d[5] == 14).then_some((d[2], d[3], d[6]));
                format = None;
                companion = false;
                continue;
            }
            let Some((number, alternate, kind)) = face else {
                continue;
            };
            if kind == 1 && d.len() >= 5 && d[1..3] == [0x24, 1] {
                size = match short(d, 3) {
                    0x0150.. => 48,
                    0x0110.. => 34,
                    _ => 26,
                };
            }
            if kind != 2 {
                continue;
            }
            let input = inputs.entry(number).or_default();
            let follows_endpoint = std::mem::take(&mut companion);
            match d[1] {
                0x24 if alternate == 0 && d.len() >= 3 => match d[2] {
                    1 if d.len() >= 13 && d[6] & 0x80 != 0 => input.address = d[6],
                    6 if d.len() >= 11 => format = Some((d[3], Encoding::Mjpeg)),
                    4 if d.len() >= 27 && &d[5..21] == YUY2 && d[21] == 16 => {
                        format = Some((d[3], Encoding::Yuy2))
                    }
                    5 | 7 => {
                        if let Some((index, encoding)) = format {
                            if (d[2] == 7) == (encoding == Encoding::Mjpeg) {
                                if let Some(m) = mode(d, index, encoding, edge) {
                                    input.modes.push(m)
                                }
                            }
                        }
                    }
                    4 | 6 | 0x0a | 0x0c | 0x10 | 0x12 => format = None,
                    _ => {}
                },
                5 if d.len() >= 7
                    && d[2] == input.address
                    && d[2] & 0x80 != 0
                    && d[2] & 15 != 0 =>
                {
                    let transport = d[3] & 3;
                    let max = short(d, 4);
                    let packet = usize::from(max & 0x7ff);
                    let transactions = usize::from((max >> 11) & 3) + 1;
                    if !(1..=1024).contains(&packet)
                        || transactions > 3
                        || !matches!(transport, 1 | 2)
                    {
                        continue;
                    }
                    input.endpoints.push(Endpoint {
                        address: d[2],
                        alternate,
                        isochronous: transport == 1,
                        packet: packet * transactions,
                    });
                    companion = true;
                }
                // SuperSpeed isochronous endpoints declare bytes per service interval.
                0x30 if follows_endpoint && d.len() >= 6 => {
                    if let Some(ep) = input.endpoints.last_mut().filter(|ep| ep.isochronous) {
                        let capacity = usize::from(short(d, 4));
                        ensure!((1..=49152).contains(&capacity), "Unsupported USB interval");
                        ep.packet = capacity;
                    }
                }
                _ => {}
            }
        }
        let mut best = None;
        let mut rank = None;
        for (interface, input) in inputs {
            if input.endpoints.is_empty() {
                continue;
            }
            for m in input.modes {
                let score = (
                    u32::from(m.width) * u32::from(m.height),
                    m.encoding == Encoding::Mjpeg,
                    std::cmp::Reverse(m.interval.abs_diff(333_333)),
                );
                if Some(score) > rank {
                    best = Some(Self {
                        interface,
                        mode: m,
                        control_size: size,
                        endpoints: input.endpoints.clone(),
                    });
                    rank = Some(score);
                }
            }
        }
        best.context("No compatible MJPEG or YUY2 video mode. Try another resolution.")
    }

    /// Exchange SET_CUR(PROBE), GET_CUR(PROBE), SET_CUR(COMMIT) on the
    /// chosen interface. An incompatible reply never reaches COMMIT.
    pub fn negotiate(
        &self,
        mut transfer: impl FnMut(u8, u8, u16, &mut [u8]) -> Result<usize>,
    ) -> Result<Session> {
        let mut length = [0; 2];
        let size = match transfer(0xa1, 0x85, 0x0100, &mut length) {
            Ok(2) => usize::from(u16::from_le_bytes(length)),
            _ => self.control_size,
        };
        ensure!(
            matches!(size, 26 | 34 | 48),
            "Unsupported video probe length"
        );
        let m = self.mode;
        let mut probe = vec![0; size];
        probe[0] = 1;
        probe[2] = m.format;
        probe[3] = m.frame;
        probe[4..8].copy_from_slice(&m.interval.to_le_bytes());
        ensure!(
            transfer(0x21, 1, 0x0100, &mut probe)? == size,
            "Incomplete video probe"
        );
        probe.fill(0);
        ensure!(
            transfer(0xa1, 0x81, 0x0100, &mut probe)? == size
                && probe[2] == m.format
                && probe[3] == m.frame
                && long(&probe, 4) > 0,
            "Camera changed the selected video mode"
        );
        let frame = long(&probe, 18) as usize;
        let payload = long(&probe, 22) as usize;
        ensure!(
            (1..=LIMIT).contains(&frame) && (3..=LIMIT).contains(&payload),
            "Invalid video transfer size"
        );
        ensure!(
            m.encoding != Encoding::Yuy2
                || frame >= usize::from(m.width) * usize::from(m.height) * 2,
            "Truncated YUY2 buffer"
        );
        let mut ep = *self
            .endpoints
            .iter()
            .filter(|e| !e.isochronous || e.packet >= payload)
            .min_by_key(|e| e.packet)
            .context("Insufficient USB bandwidth. Choose a smaller video mode.")?;
        if !ep.isochronous {
            ep.packet = payload
        }
        ensure!(
            transfer(0x21, 1, 0x0200, &mut probe)? == size,
            "Incomplete video commit"
        );
        Ok(Session {
            endpoint: ep,
            mode: m,
            limit: frame,
            fid: None,
            discard: false,
            bytes: Vec::new(),
        })
    }
}

pub struct Session {
    pub endpoint: Endpoint,
    mode: Mode,
    limit: usize,
    fid: Option<u8>,
    discard: bool,
    bytes: Vec<u8>,
}

impl Session {
    pub fn lost_packet(&mut self) {
        self.bytes.clear();
        self.discard = true;
    }

    /// One isochronous packet or complete bulk payload. Keep the latest
    /// complete frame only. A lost packet poisons the current frame.
    pub fn accept(&mut self, packet: &[u8]) -> Option<VideoFrame> {
        if packet.is_empty() {
            return None;
        }
        let n = usize::from(packet[0]);
        if n < 2 || n > packet.len() {
            self.lost_packet();
            return None;
        }
        let flags = packet[1];
        let fid = flags & 1;
        let mut finished = None;
        if self.fid != Some(fid) {
            finished = self.finish();
            self.fid = Some(fid);
            self.discard = false;
        }
        let minimum = 2 + if flags & 4 != 0 { 4 } else { 0 } + if flags & 8 != 0 { 6 } else { 0 };
        if flags & 0x40 != 0 || n < minimum || self.bytes.len() + packet.len() - n > self.limit {
            self.lost_packet();
        } else if !self.discard {
            self.bytes.extend_from_slice(&packet[n..]);
        }
        if flags & 2 != 0 {
            let current = self.finish();
            self.discard = false;
            return current.or(finished);
        }
        finished
    }

    fn finish(&mut self) -> Option<VideoFrame> {
        let valid = !self.discard
            && match self.mode.encoding {
                Encoding::Mjpeg => {
                    self.bytes.starts_with(&[255, 216]) && self.bytes.ends_with(&[255, 217])
                }
                Encoding::Yuy2 => {
                    self.bytes.len()
                        == usize::from(self.mode.width) * usize::from(self.mode.height) * 2
                }
            };
        if !valid {
            self.bytes.clear();
            return None;
        }
        Some(VideoFrame {
            mode: self.mode,
            data: std::mem::take(&mut self.bytes),
        })
    }
}

pub struct VideoFrame {
    mode: Mode,
    data: Vec<u8>,
}
impl VideoFrame {
    pub fn into_frame(self) -> Result<Frame> {
        let m = self.mode;
        let (width, height) = (u32::from(m.width), u32::from(m.height));
        let jpeg = match m.encoding {
            Encoding::Mjpeg => self.data,
            Encoding::Yuy2 => {
                let mut rgb = Vec::with_capacity((width * height * 3) as usize);
                for pair in self.data.chunks_exact(4) {
                    let u = i32::from(pair[1]) - 128;
                    let v = i32::from(pair[3]) - 128;
                    for y in [pair[0], pair[2]] {
                        let y = 298 * (i32::from(y) - 16);
                        let sample = |n: i32| ((n + 128) >> 8).clamp(0, 255) as u8;
                        rgb.extend([
                            sample(y + 409 * v),
                            sample(y - 100 * u - 208 * v),
                            sample(y + 516 * u),
                        ]);
                    }
                }
                let mut encoded = Vec::new();
                image::codecs::jpeg::JpegEncoder::new_with_quality(&mut encoded, 86).encode(
                    &rgb,
                    width,
                    height,
                    image::ExtendedColorType::Rgb8,
                )?;
                encoded
            }
        };
        let frame = Frame::external(jpeg)?;
        ensure!(
            (frame.width, frame.height) == (width, height),
            "Unexpected USB video frame size"
        );
        Ok(frame)
    }
}
