//! Capability-gated Nikon PTP preview. Header layouts vary by model. An
//! unknown header may show its JPEG but cannot supply touch AF coordinates.
use crate::ptp::{Camera, DeviceInfo, Transport};
use anyhow::{ensure, Context, Result};
use serde::Serialize;
use std::io::Cursor;

#[derive(Default, Debug, Serialize)]
pub struct LiveControls {
    pub view: bool,
    pub autofocus: bool,
    pub position: bool,
    pub record: bool,
}
impl DeviceInfo {
    pub fn live_controls(&self) -> LiveControls {
        if self.vendor != 10 || !self.make.trim().to_ascii_lowercase().starts_with("nikon") {
            return LiveControls::default();
        }
        let supports = |code| self.operations.contains(&code);
        let view = supports(0x9201) && supports(0x9202) && supports(0x9203);
        LiveControls {
            view,
            autofocus: view && supports(0x90c1),
            position: view && supports(0x9205) && supports(0x90c1),
            record: view && supports(0x920a) && supports(0x920b),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Area {
    origin: [u32; 2],
    extent: [u32; 2],
}
impl Area {
    fn parse(data: &[u8], width: u32, height: u32) -> Option<Self> {
        let mut fields = data
            .get(..16)?
            .chunks_exact(2)
            .map(|p| u16::from_be_bytes([p[0], p[1]]) as u32);
        let mut pair = || [fields.next().unwrap(), fields.next().unwrap()];
        if pair() != [width, height] {
            return None;
        }
        let full = pair();
        let extent = pair();
        let center = pair();
        let mut origin = [0; 2];
        for i in 0..2 {
            origin[i] = center[i].checked_sub(extent[i] / 2)?;
            if extent[i] == 0 || origin[i] + extent[i] > full[i] {
                return None;
            }
        }
        Some(Self { origin, extent })
    }
    pub fn coordinates(&self, x: f64, y: f64) -> Result<[u32; 2]> {
        ensure!(
            (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y),
            "Tap inside the preview"
        );
        Ok(std::array::from_fn(|i| {
            self.origin[i] + ([x, y][i] * f64::from(self.extent[i] - 1)).round() as u32
        }))
    }
}

pub struct Frame {
    pub jpeg: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub area: Option<Area>,
}
/// Poll the latest frame. An asynchronous source may have no new image yet.
pub trait FrameSource {
    fn next_frame(&mut self) -> Result<Option<Frame>>;
}
impl<T: Transport> FrameSource for Camera<T> {
    fn next_frame(&mut self) -> Result<Option<Frame>> {
        self.live_frame().map(Some)
    }
}
impl Frame {
    pub fn external(data: Vec<u8>) -> Result<Self> {
        ensure!(
            data.starts_with(&[255, 216, 255]) && data.len() <= 8 << 20,
            "External video unavailable or disconnected"
        );
        let mut frame = Self::parse(data)?;
        frame.area = None;
        Ok(frame)
    }
    pub(crate) fn parse(data: Vec<u8>) -> Result<Self> {
        let header = data
            .windows(3)
            .take(65536)
            .position(|b| b == [255, 216, 255])
            .context("Unsupported preview format")?;
        let end = data
            .windows(2)
            .rposition(|b| b == [255, 217])
            .context("Truncated preview")?
            + 2;
        ensure!(end > header + 3, "Truncated preview");
        let image = &data[header..end];
        let (width, height) =
            image::ImageReader::with_format(Cursor::new(image), image::ImageFormat::Jpeg)
                .into_dimensions()?;
        ensure!(
            width > 0
                && height > 0
                && width <= 4096
                && height <= 4096
                && u64::from(width) * u64::from(height) <= 8_847_360,
            "Unexpected preview dimensions"
        );
        Ok(Self {
            area: Area::parse(&data[..header], width, height),
            width,
            height,
            jpeg: image.to_owned(),
        })
    }
}

impl<T: Transport> Camera<T> {
    pub fn live_view(&mut self, on: bool) -> Result<()> {
        ensure!(self.info.live_controls().view, "Live view unavailable");
        self.transport
            .operation(if on { 0x9201 } else { 0x9202 }, &[], None, 0)?;
        Ok(())
    }
    pub fn live_frame(&mut self) -> Result<Frame> {
        ensure!(self.info.live_controls().view, "Live view unavailable");
        Frame::parse(self.transport.operation(0x9203, &[], None, 8 << 20)?)
    }
    pub fn autofocus(&mut self, point: Option<[u32; 2]>) -> Result<()> {
        let controls = self.info.live_controls();
        ensure!(controls.autofocus, "Autofocus unavailable");
        if let Some(params) = point {
            ensure!(controls.position, "Position control unavailable");
            self.transport.operation(0x9205, &params, None, 0)?;
        }
        self.transport.operation(0x90c1, &[], None, 0)?;
        Ok(())
    }
    pub fn movie(&mut self, start: bool) -> Result<()> {
        ensure!(
            self.info.live_controls().record,
            "Movie controls unavailable"
        );
        self.transport
            .operation(if start { 0x920a } else { 0x920b }, &[], None, 0)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ptp::Event;
    struct Replay(Vec<(u16, Vec<u32>)>);
    impl Transport for Replay {
        fn operation(
            &mut self,
            op: u16,
            args: &[u32],
            _: Option<&[u8]>,
            _: usize,
        ) -> Result<Vec<u8>> {
            self.0.push((op, args.to_owned()));
            if op != 0x9203 {
                return Ok(vec![]);
            }
            let mut data = [80u16, 40, 4000, 2000, 1000, 500, 2000, 1000]
                .into_iter()
                .flat_map(u16::to_be_bytes)
                .collect::<Vec<_>>();
            image::codecs::jpeg::JpegEncoder::new(&mut data)
                .encode_image(&image::RgbImage::new(80, 40))?;
            Ok(data)
        }
        fn poll(&mut self) -> Result<Vec<Event>> {
            Ok(vec![])
        }
    }
    #[test]
    fn preview_identity_coordinates_and_explicit_recording() -> Result<()> {
        let mut c = Camera {
            transport: Replay(vec![]),
            info: DeviceInfo {
                vendor: 0,
                make: "Nikon".into(),
                model: "test".into(),
                firmware: String::new(),
                serial: String::new(),
                operations: vec![0x9201, 0x9202, 0x9203, 0x9205, 0x90c1, 0x920a, 0x920b],
                properties: vec![],
                events: vec![],
                formats: vec![],
            },
        };
        assert!(c.live_view(true).is_err());
        assert!(c.transport.0.is_empty());
        c.info.vendor = 10;
        c.live_view(true)?;
        let frame = c.live_frame()?;
        let area = frame.area.unwrap();
        assert_eq!(area.coordinates(0., 1.)?, [1500, 1249]);
        assert!(area.coordinates(f64::NAN, 1.).is_err());
        c.autofocus(Some(area.coordinates(0.5, 0.5)?))?;
        assert_eq!(c.transport.0[2], (0x9205, vec![2000, 1000]));
        c.movie(true)?;
        c.movie(false)?;
        c.live_view(false)?;
        assert_eq!(
            c.transport.0.iter().map(|e| e.0).collect::<Vec<_>>(),
            [0x9201, 0x9203, 0x9205, 0x90c1, 0x920a, 0x920b, 0x9202]
        );
        assert!(Frame::parse(frame.jpeg)?.area.is_none());
        assert!(Frame::parse(vec![255, 216, 255]).is_err());
        Ok(())
    }
}
