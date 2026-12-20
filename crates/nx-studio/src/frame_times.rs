//! Optional display-order timestamps. Store the index in the native worker and
//! return just one position per seek so a long recording never crosses the UI bridge.
use crate::{catalog::Catalog, relative};
use anyhow::{ensure, Context, Result};
use std::{
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant, SystemTime},
};

#[derive(PartialEq)]
struct Source(PathBuf, u64, SystemTime);
impl Source {
    fn read(library: &Catalog, name: &str) -> Result<Self> {
        let path = relative(&library.root, name)?;
        ensure!(
            crate::catalog::format(&path) == Some("Video"),
            "Choose a video"
        );
        let info = path.metadata()?;
        Ok(Self(path, info.len(), info.modified()?))
    }
}

pub struct FrameTimes {
    source: Source,
    times: Vec<f64>,
}
fn parse(input: impl Read) -> Result<Vec<f64>> {
    let mut reader = BufReader::new(input);
    let mut times = vec![];
    let mut origin = None;
    let mut line = String::new();
    loop {
        line.clear();
        if reader.by_ref().take(16384).read_line(&mut line)? == 0 {
            break;
        }
        ensure!(line.len() < 16384, "Unexpected video metadata");
        let mut fields = line.trim().split('|');
        let section = fields.next();
        let mut number = |key: &str| {
            fields
                .find_map(|v| v.strip_prefix(key))
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|v| v.is_finite())
        };
        match section {
            Some("frame") => {
                ensure!(times.len() < 2_000_000, "Video frame index too large");
                times.push(
                    number("best_effort_timestamp_time=").context("Missing frame timestamp")?,
                );
            }
            Some("format") => origin = number("start_time="),
            _ => {}
        }
    }
    ensure!(
        !times.is_empty() && times.windows(2).all(|w| w[1] > w[0]),
        "Missing or ambiguous frame timestamps"
    );
    let origin = origin.unwrap_or(times[0]);
    times.retain(|v| *v >= origin - 0.000001);
    ensure!(!times.is_empty(), "No visible video frames");
    for time in &mut times {
        *time = (*time - origin).max(0.);
    }
    Ok(times)
}
impl FrameTimes {
    pub fn build(
        library: &Catalog,
        name: &str,
        program: &Path,
        mut active: impl FnMut() -> bool,
    ) -> Result<Self> {
        library.asset(name)?;
        let source = Source::read(library, name)?;
        ensure!(
            program
                .file_stem()
                .is_some_and(|s| s.eq_ignore_ascii_case("ffprobe")),
            "Choose an installed FFprobe executable"
        );
        let trusted = crate::external::executable(&library.root, program)?;
        let mut child = Command::new(&trusted)
            .current_dir(trusted.parent().context("Invalid executable path")?)
            .args([
                "-v",
                "error",
                "-protocol_whitelist",
                "file",
                "-format_whitelist",
                "mov,avi,matroska,webm",
                "-threads",
                "2",
                "-select_streams",
                "v:0",
                "-show_frames",
                "-show_entries",
                "frame=best_effort_timestamp_time:format=start_time",
                "-of",
                "compact=p=1:nk=0",
                "-i",
            ])
            .arg(&source.0)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let output = child.stdout.take().context("Frame index unavailable")?;
        let reader = std::thread::spawn(move || parse(output));
        let deadline = Instant::now() + Duration::from_secs(1800);
        loop {
            if let Some(status) = child.try_wait()? {
                let times = reader
                    .join()
                    .map_err(|_| anyhow::anyhow!("Frame index unavailable"))??;
                ensure!(
                    status.success() && Source::read(library, name)? == source,
                    "Check the source and rebuild the frame index"
                );
                return Ok(Self { source, times });
            }
            if !active() || Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                anyhow::bail!("Frame indexing stopped")
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    pub fn count(&self) -> usize {
        self.times.len()
    }
    pub fn position(
        &self,
        library: &Catalog,
        name: &str,
        at: f64,
        step: i64,
    ) -> Result<(usize, f64)> {
        ensure!(
            Source::read(library, name)? == self.source,
            "Check the source and rebuild the frame index"
        );
        ensure!(
            at.is_finite() && at >= 0. && (-1..=1).contains(&step),
            "Invalid seek"
        );
        let current = self
            .times
            .partition_point(|time| *time <= at + 0.000001)
            .saturating_sub(1);
        let next = current
            .saturating_add_signed(step as isize)
            .min(self.times.len() - 1);
        Ok((next, self.times[next]))
    }
}

#[test]
fn timestamps_must_be_ordered_and_relative_to_container_start() -> Result<()> {
    let data="frame|best_effort_timestamp_time=2.500000\nframe|best_effort_timestamp_time=2.750000|side_data_type=test\nformat|start_time=2.000000\n";
    assert_eq!(parse(data.as_bytes())?, vec![0.5, 0.75]);
    for bad in ["N/A", "2.5", "2.25"] {
        assert!(
            parse(format!("{data}frame|best_effort_timestamp_time={bad}\n").as_bytes()).is_err()
        );
    }
    Ok(())
}
