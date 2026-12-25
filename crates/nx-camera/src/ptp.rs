//! Standard, capability-gated camera operations. No vendor commands are inferred.
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{fmt, io::Read};

#[derive(Debug)]
pub struct CameraError(pub u16);
impl std::error::Error for CameraError {}
impl fmt::Display for CameraError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let hint = match self.0 {
            0x2005 => "Unsupported operation",
            0x2007 => "Incomplete transfer",
            0x2009 => "Object no longer available",
            0x200c => "Camera storage full",
            0x200f => "Camera denied access",
            0x2019 => "Camera busy. Retry when ready",
            0x201c => "Unsupported property value",
            _ => "Camera rejected the command",
        };
        write!(f, "{hint} ({:#06x})", self.0)
    }
}
#[derive(Debug)]
pub enum Event {
    Alive,
    Heartbeat {
        rtt_ms: u64,
        sent: u64,
        missed: u64,
    },
    Change {
        code: u16,
        parameter: Option<u32>,
        transaction: u32,
    },
}
pub trait Transport {
    fn operation(
        &mut self,
        op: u16,
        params: &[u32],
        outgoing: Option<&[u8]>,
        max: usize,
    ) -> Result<Vec<u8>>;
    fn poll(&mut self) -> Result<Vec<Event>>;
    fn last_transaction(&self) -> Option<u32> {
        None
    }
}

struct Dataset<'a>(&'a [u8]);
impl Dataset<'_> {
    fn take<const N: usize>(&mut self) -> Result<[u8; N]> {
        let mut out = [0; N];
        self.0
            .read_exact(&mut out)
            .context("Incomplete PTP dataset")?;
        Ok(out)
    }
    fn byte(&mut self) -> Result<u8> {
        Ok(self.take::<1>()?[0])
    }
    fn word(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.take()?))
    }
    fn dword(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take()?))
    }
    fn words(&mut self) -> Result<Vec<u16>> {
        let n = self.dword()? as usize;
        ensure!(
            n <= self.0.len() / 2 && n <= 65536,
            "Invalid capability count"
        );
        (0..n).map(|_| self.word()).collect()
    }
    fn string(&mut self) -> Result<String> {
        let len = self.byte()?;
        if len == 0 {
            return Ok(String::new());
        }
        let chars = (0..len - 1)
            .map(|_| self.word())
            .collect::<Result<Vec<_>>>()?;
        ensure!(self.word()? == 0, "Unterminated PTP string");
        Ok(String::from_utf16(&chars)?)
    }
    fn number(&mut self, kind: u16) -> Result<i64> {
        Ok(match kind {
            1 => self.byte()? as i8 as i64,
            2 => self.byte()? as i64,
            3 => self.word()? as i16 as i64,
            4 => self.word()? as i64,
            5 => self.dword()? as i32 as i64,
            6 => self.dword()? as i64,
            _ => anyhow::bail!("Unsupported property type"),
        })
    }
}
#[derive(Debug, Serialize)]
pub struct DeviceInfo {
    pub vendor: u32,
    pub make: String,
    pub model: String,
    pub firmware: String,
    pub serial: String,
    pub operations: Vec<u16>,
    pub properties: Vec<u16>,
    pub events: Vec<u16>,
    pub formats: Vec<u16>,
}
impl DeviceInfo {
    fn parse(bytes: &[u8]) -> Result<Self> {
        let mut d = Dataset(bytes);
        d.word()?;
        let vendor = d.dword()?;
        d.word()?;
        d.string()?;
        d.word()?;
        let operations = d.words()?;
        let events = d.words()?;
        let properties = d.words()?;
        d.words()?;
        let formats = d.words()?;
        Ok(Self {
            vendor,
            operations,
            events,
            properties,
            formats,
            make: d.string()?,
            model: d.string()?,
            firmware: d.string()?,
            serial: d.string()?,
        })
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Photo {
    pub handle: u32,
    pub storage: u32,
    pub format: u16,
    pub protected: bool,
    pub bytes: u32,
    pub name: String,
    pub captured: String,
    pub width: u32,
    pub height: u32,
    pub thumb: u32,
}
impl Photo {
    fn parse(handle: u32, bytes: &[u8]) -> Result<(Self, u32)> {
        let mut d = Dataset(bytes);
        let storage = d.dword()?;
        let format = d.word()?;
        let protected = d.word()? != 0;
        let bytes = d.dword()?;
        d.word()?;
        let thumb = d.dword()?;
        d.take::<8>()?;
        let width = d.dword()?;
        let height = d.dword()?;
        d.dword()?; // ImageBitDepth
        let parent = d.dword()?;
        d.take::<10>()?;
        let name = d.string()?;
        let captured = d.string()?;
        Ok((
            Self {
                handle,
                storage,
                format,
                protected,
                bytes,
                name,
                captured,
                width,
                height,
                thumb,
            },
            parent,
        ))
    }
}
pub const PROPERTIES: &[(u16, &str)] = &[
    (0x5001, "Battery"),
    (0x5005, "White balance"),
    (0x5007, "Aperture"),
    (0x500a, "Focus mode"),
    (0x500c, "Flash mode"),
    (0x500d, "Shutter"),
    (0x500e, "Exposure program"),
    (0x500f, "ISO"),
    (0x5010, "Compensation"),
    (0x5013, "Capture mode"),
    (0x5018, "Burst count"),
];
#[derive(Serialize, Debug)]
pub struct Property {
    pub code: u16,
    pub name: String,
    pub writable: bool,
    pub current: i64,
    pub choices: Vec<i64>,
    pub range: Option<[i64; 3]>,
    kind: u16,
}
impl Property {
    fn parse(bytes: &[u8], code: u16, name: &str) -> Result<Self> {
        let mut d = Dataset(bytes);
        ensure!(d.word()? == code, "Property mismatch");
        let kind = d.word()?;
        let writable = d.byte()? == 1;
        d.number(kind)?;
        let current = d.number(kind)?;
        let mut choices = vec![];
        let mut range = None;
        match d.byte()? {
            0 => (),
            1 => range = Some([d.number(kind)?, d.number(kind)?, d.number(kind)?]),
            2 => {
                let n = d.word()?;
                ensure!(n <= 4096, "Too many camera settings");
                for _ in 0..n {
                    choices.push(d.number(kind)?);
                }
            }
            _ => anyhow::bail!("Unknown property form"),
        }
        Ok(Self {
            code,
            name: name.to_string(),
            writable,
            current,
            choices,
            range,
            kind,
        })
    }
    pub(crate) fn encode(&self, value: i64) -> Result<Vec<u8>> {
        ensure!(self.writable && self.code != 0x5001, "Read-only property");
        if !self.choices.is_empty() {
            ensure!(self.choices.contains(&value), "Unsupported setting");
        }
        if let Some([lo, hi, step]) = self.range {
            ensure!(
                (lo..=hi).contains(&value)
                    && (step == 0 || (i128::from(value) - i128::from(lo)) % i128::from(step) == 0),
                "Setting outside camera range"
            );
        }
        let size = 1usize << ((self.kind - 1) / 2);
        let data = value.to_le_bytes()[..size].to_vec();
        ensure!(
            Dataset(&data).number(self.kind)? == value,
            "Setting overflows camera type"
        );
        Ok(data)
    }
}
pub struct Camera<T> {
    pub(crate) transport: T,
    pub info: DeviceInfo,
}
impl<T: Transport> Camera<T> {
    pub fn open(mut transport: T) -> Result<Self> {
        transport.operation(0x1002, &[1], None, 0)?;
        let info = DeviceInfo::parse(&transport.operation(0x1001, &[], None, 1024 * 1024)?)?;
        Ok(Self { transport, info })
    }
    pub fn close(&mut self) -> Result<()> {
        self.transport.operation(0x1003, &[], None, 0)?;
        Ok(())
    }
    pub fn events(&mut self) -> Result<Vec<Event>> {
        self.transport.poll()
    }
    pub(crate) fn require(&self, code: u16) -> Result<()> {
        ensure!(
            self.info.operations.contains(&code),
            "Operation not advertised by camera"
        );
        Ok(())
    }
    pub fn capture(&mut self) -> Result<()> {
        self.require(0x100e)?;
        self.transport.operation(0x100e, &[0, 0], None, 0)?;
        Ok(())
    }
    pub fn handles(&mut self) -> Result<Vec<u32>> {
        self.require(0x1007)?;
        let bytes = self
            .transport
            .operation(0x1007, &[u32::MAX, 0, 0], None, 4_000_004)?;
        let mut d = Dataset(&bytes);
        let n = d.dword()? as usize;
        ensure!(n <= 1_000_000 && n * 4 == d.0.len(), "Invalid handle list");
        (0..n).map(|_| d.dword()).collect()
    }
    pub fn photo(&mut self, id: u32) -> Result<Photo> {
        self.card_photo(id).map(|(file, _)| file)
    }
    pub(crate) fn card_photo(&mut self, id: u32) -> Result<(Photo, u32)> {
        self.require(0x1008)?;
        Photo::parse(id, &self.transport.operation(0x1008, &[id], None, 8192)?)
    }
    /// Never accept a wildcard handle or a folder for a card write. Handles
    /// can be reused when the user changes cards or reconnects the camera.
    fn verify_card_file(&mut self, expected: &Photo) -> Result<()> {
        ensure!(
            !matches!(expected.handle, 0 | u32::MAX)
                && expected.format != 0x3001
                && expected.bytes > 0
                && !expected.name.is_empty(),
            "Select a single camera file"
        );
        ensure!(
            self.photo(expected.handle)? == *expected,
            "Camera file changed. Refresh the card."
        );
        Ok(())
    }
    pub fn protect_file(&mut self, expected: &Photo, on: bool) -> Result<()> {
        self.require(0x1012)?;
        self.verify_card_file(expected)?;
        if expected.protected == on {
            return Ok(());
        }
        self.transport
            .operation(0x1012, &[expected.handle, u32::from(on)], None, 0)?;
        let mut changed = expected.clone();
        changed.protected = on;
        ensure!(
            self.photo(expected.handle)? == changed,
            "Could not verify file protection. Refresh the card."
        );
        Ok(())
    }
    /// A lost reply has an unknown outcome. Never retry a deletion.
    pub fn delete_file(&mut self, expected: &Photo) -> Result<()> {
        self.require(0x100b)?;
        self.require(0x1007)?;
        ensure!(!expected.protected, "Unprotect this file first");
        self.verify_card_file(expected)?;
        self.transport
            .operation(0x100b, &[expected.handle, 0], None, 0)?;
        ensure!(
            !self.handles()?.contains(&expected.handle),
            "Deletion not verified. Refresh the card."
        );
        Ok(())
    }
    pub fn thumbnail(&mut self, id: u32) -> Result<Vec<u8>> {
        self.require(0x100a)?;
        let bytes = self.transport.operation(0x100a, &[id], None, 2 << 20)?;
        ensure!(
            bytes.starts_with(&[255, 216]),
            "Thumbnail format unavailable"
        );
        Ok(bytes)
    }
    pub fn read(&mut self, object: &Photo, offset: u32) -> Result<Vec<u8>> {
        ensure!(offset < object.bytes, "Invalid download offset");
        if self.info.operations.contains(&0x101b) {
            let n = (object.bytes - offset).min(1024 * 1024);
            let bytes =
                self.transport
                    .operation(0x101b, &[object.handle, offset, n], None, n as usize)?;
            ensure!(!bytes.is_empty(), "Empty camera response");
            Ok(bytes)
        } else {
            self.require(0x1009)?;
            ensure!(
                object.bytes <= 16 << 20 && offset == 0,
                "Camera needs partial read support for this file"
            );
            let bytes =
                self.transport
                    .operation(0x1009, &[object.handle], None, object.bytes as usize)?;
            ensure!(
                bytes.len() == object.bytes as usize,
                "Incomplete camera file"
            );
            Ok(bytes)
        }
    }
    pub fn property(&mut self, code: u16) -> Result<Property> {
        self.require(0x1014)?;
        let (_, name) = PROPERTIES
            .iter()
            .find(|(id, _)| *id == code)
            .context("Unknown camera property")?;
        ensure!(self.info.properties.contains(&code), "Property unavailable");
        let bytes = self
            .transport
            .operation(0x1014, &[code.into()], None, 64 << 10)?;
        let mut p = Property::parse(&bytes, code, name)?;
        p.writable &= self.info.operations.contains(&0x1016) && code != 0x5001;
        Ok(p)
    }
    pub fn sync_clock(
        &mut self,
        phone: impl FnOnce(bool) -> Result<(String, String)>,
    ) -> Result<String> {
        self.require(0x1014)?;
        self.require(0x1016)?;
        ensure!(
            self.info.properties.contains(&0x5011),
            "Camera clock unavailable"
        );
        let descriptor = self.transport.operation(0x1014, &[0x5011], None, 2048)?;
        let mut d = Dataset(&descriptor);
        ensure!(
            d.word()? == 0x5011 && d.word()? == 0xffff && d.byte()? == 1,
            "Read-only camera clock"
        );
        d.string()?;
        let current = d.string()?;
        let zoned = current.len() == 20 && matches!(current.as_bytes()[15], b'+' | b'-');
        ensure!(
            clock_valid(&current, zoned),
            "Unsupported camera clock format"
        );
        let (now, next) = phone(zoned)?;
        ensure!(
            clock_valid(&now, zoned) && clock_valid(&next, zoned),
            "Invalid phone clock"
        );
        let mut data = vec![(now.len() + 1) as u8];
        data.extend(
            now.encode_utf16()
                .chain(std::iter::once(0))
                .flat_map(u16::to_le_bytes),
        );
        self.transport
            .operation(0x1016, &[0x5011], Some(&data), 0)?;
        let after = self.transport.operation(0x1014, &[0x5011], None, 2048)?;
        let mut d = Dataset(&after);
        ensure!(
            d.word()? == 0x5011 && d.word()? == 0xffff,
            "Camera clock readback failed"
        );
        d.byte()?;
        d.string()?;
        let value = d.string()?;
        ensure!(
            value == now || value == next,
            "Check the clock on the camera"
        );
        Ok(value)
    }
    pub fn set(&mut self, code: u16, value: i64) -> Result<Property> {
        let data = self.property(code)?.encode(value)?;
        self.transport
            .operation(0x1016, &[code.into()], Some(&data), 0)?;
        let after = self.property(code)?;
        ensure!(
            after.current == value,
            "Camera readback differs from requested value"
        );
        Ok(after)
    }
}

impl Transport for Box<dyn Transport + Send> {
    fn operation(
        &mut self,
        op: u16,
        params: &[u32],
        outgoing: Option<&[u8]>,
        max: usize,
    ) -> Result<Vec<u8>> {
        (**self).operation(op, params, outgoing, max)
    }
    fn poll(&mut self) -> Result<Vec<Event>> {
        (**self).poll()
    }
    fn last_transaction(&self) -> Option<u32> {
        (**self).last_transaction()
    }
}

fn clock_valid(value: &str, zoned: bool) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == (if zoned { 20 } else { 15 })
        && bytes.iter().enumerate().all(|(i, b)| match i {
            8 => *b == b'T',
            15 => matches!(*b, b'+' | b'-'),
            _ => b.is_ascii_digit(),
        })
}

#[cfg(test)]
mod clock_tests {
    use super::*;
    struct Clock {
        current: String,
        writes: usize,
        writable: bool,
    }
    impl Transport for Clock {
        fn operation(
            &mut self,
            op: u16,
            params: &[u32],
            out: Option<&[u8]>,
            _: usize,
        ) -> Result<Vec<u8>> {
            assert_eq!(params, &[0x5011]);
            if op == 0x1016 {
                self.writes += 1;
                self.current = Dataset(out.unwrap()).string()?;
                return Ok(vec![]);
            }
            assert_eq!(op, 0x1014);
            let mut desc = vec![
                0x11,
                0x50,
                0xff,
                0xff,
                self.writable as u8,
                0,
                (self.current.len() + 1) as u8,
            ];
            desc.extend(
                self.current
                    .encode_utf16()
                    .chain([0])
                    .flat_map(u16::to_le_bytes),
            );
            desc.push(0);
            Ok(desc)
        }
        fn poll(&mut self) -> Result<Vec<Event>> {
            Ok(vec![])
        }
    }
    #[test]
    fn clock_preserves_camera_zone_format_and_checks_readback() -> Result<()> {
        for suffix in ["", "+0800", "-0500"] {
            let mut camera = Camera {
                info: DeviceInfo {
                    vendor: 0,
                    make: "test".into(),
                    model: "test".into(),
                    firmware: "1".into(),
                    serial: "".into(),
                    events: vec![],
                    formats: vec![],
                    properties: vec![0x5011],
                    operations: vec![0x1014, 0x1016],
                },
                transport: Clock {
                    current: format!("20260201T123045{suffix}"),
                    writable: true,
                    writes: 0,
                },
            };
            let value = camera.sync_clock(|zoned| {
                assert_eq!(zoned, !suffix.is_empty());
                Ok((
                    format!("20261231T235959{suffix}"),
                    format!("20270101T000000{suffix}"),
                ))
            })?;
            assert_eq!(value, format!("20261231T235959{suffix}"));
            camera.transport.writable = false;
            assert!(camera.sync_clock(|_| unreachable!()).is_err());
            assert_eq!(camera.transport.writes, 1);
        }
        Ok(())
    }
}
