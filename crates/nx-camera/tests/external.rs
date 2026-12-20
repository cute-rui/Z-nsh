use anyhow::{bail, Result};
use nx_camera::{
    controller::{Controller, Platform},
    live::{Frame, FrameSource},
    ptpip::SocketFactory,
};
use serde_json::{json, Value};
use std::{
    net::{SocketAddr, TcpStream},
    time::{Duration, Instant},
};

struct Adapter;
struct Stream(Vec<u8>);
impl FrameSource for Stream {
    fn next_frame(&mut self) -> Result<Option<Frame>> {
        Frame::external(self.0.clone()).map(Some)
    }
}
impl SocketFactory for Adapter {
    fn connect(&self, _: SocketAddr) -> Result<TcpStream> {
        bail!("No network camera")
    }
}
impl Platform for Adapter {
    fn external(&self, id: &str, edge: u32) -> Result<Box<dyn FrameSource + Send>> {
        assert_eq!((id, edge), ("fixture", 1280));
        let mut data = vec![];
        image::codecs::jpeg::JpegEncoder::new(&mut data)
            .encode_image(&image::RgbImage::new(64, 48))?;
        Ok(Box::new(Stream(data)))
    }
}
fn wait(c: &Controller, channel: &str, ready: impl Fn(&Value) -> bool) {
    let start = Instant::now();
    loop {
        let raw = c.command(channel);
        if !raw.is_empty() {
            let event: Value = serde_json::from_str(&raw).unwrap();
            assert!(event["error"].is_null(), "{event}");
            if ready(&event) {
                return;
            }
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "timeout on {channel}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}
#[test]
fn external_video_uses_monitor_without_camera_commands() -> Result<()> {
    assert!(Frame::external(vec![0; 64]).is_err());
    let dir = tempfile::tempdir()?;
    let c = Controller::start(Adapter);
    let request = |r: Value| assert_eq!(c.command(&r.to_string()), "");
    request(json!({"action":"init","root":dir.path()}));
    wait(&c, "poll", |e| e["root"].is_string());
    request(json!({"action":"external","id":"fixture","edge":1280}));
    wait(&c, "poll", |e| e["external"] == true);
    wait(&c, "frame", |e| e["position"] == false && e["width"] == 64);
    request(json!({"action":"monitor","mode":"Histogram"}));
    wait(&c, "frame", |e| !e["histogram"].is_null());
    request(json!({"action":"live","on":false}));
    wait(&c, "poll", |e| e["external"] == false);
    assert_eq!(c.command("frame"), "");
    Ok(())
}
