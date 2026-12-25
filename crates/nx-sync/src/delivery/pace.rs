//! The upload budget is library-local. A stream reserves a short interval for
//! a single read, then releases the scheduling mutex before sleeping or doing I/O.
use super::{atomic, guard_link, read_limited, Error, Result};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        Mutex,
    },
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Limits {
    pub workers: u8,
    pub limit: u32,
    pub shared: bool,
}
impl Limits {
    fn validate(self) -> Result<Self> {
        if !(1..=4).contains(&self.workers) || self.limit > 1_048_576 {
            return Err(Error::InvalidConfig);
        }
        Ok(self)
    }
    pub fn load(dir: &Path) -> Result<Self> {
        let file = dir.join("upload-limits-v1.json");
        guard_link(&file)?;
        if !file.try_exists()? {
            return Ok(Self {
                workers: 1,
                limit: 0,
                shared: false,
            });
        }
        let value: Self = serde_json::from_slice(&read_limited(File::open(file)?, 4096)?)?;
        value.validate()
    }
    pub fn save(self, dir: &Path) -> Result<()> {
        self.validate()?;
        guard_link(dir)?;
        let file = dir.join("upload-limits-v1.json");
        guard_link(&file)?;
        atomic(&file, &serde_json::to_vec(&self)?)
    }
}

struct Schedule {
    limits: Limits,
    revision: u64,
    next: Option<Instant>,
}
pub(super) struct Budget(Mutex<Schedule>);
#[derive(Default)]
pub(super) struct Stream {
    revision: u64,
    next: Option<Instant>,
}

impl Budget {
    pub fn new(limits: Limits) -> Self {
        Self(Mutex::new(Schedule {
            limits,
            revision: 0,
            next: None,
        }))
    }
    pub fn update(&self, limits: Limits) {
        let mut current = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if current.limits.shared != limits.shared || current.limits.limit != limits.limit {
            current.revision += 1;
            current.next = None;
        }
        current.limits = limits;
    }
    pub fn chunk(&self) -> (u64, usize) {
        let current = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let rate = current.limits.limit as usize * 1024;
        let divisor = if current.limits.shared { 40 } else { 10 };
        (
            current.revision,
            if rate == 0 {
                65536
            } else {
                (rate / divisor).clamp(1, 65536)
            },
        )
    }
    pub fn wait(
        &self,
        stream: &mut Stream,
        revision: u64,
        n: usize,
        stop: &AtomicBool,
    ) -> io::Result<()> {
        if n == 0 {
            return Ok(());
        }
        let deadline = {
            let mut current = self.0.lock().unwrap_or_else(|e| e.into_inner());
            let rate = current.limits.limit as u64 * 1024;
            // A new limit applies to the next read. In particular, never charge
            // a large in-flight read at a newly selected very low rate.
            if revision != current.revision || rate == 0 {
                return Ok(());
            }
            if stream.revision != revision {
                stream.revision = revision;
                stream.next = None;
            }
            let next = if current.limits.shared {
                &mut current.next
            } else {
                &mut stream.next
            };
            let now = Instant::now();
            // Correct scheduler jitter without granting a burst after a stall.
            let start = next
                .filter(|t| now.saturating_duration_since(*t) < Duration::from_millis(100))
                .unwrap_or(now);
            let deadline = start + Duration::from_secs_f64(n as f64 / rate as f64);
            *next = Some(deadline);
            deadline
        };
        while let Some(pause) = deadline.checked_duration_since(Instant::now()) {
            if stop.load(Relaxed) {
                return Err(io::ErrorKind::ConnectionAborted.into());
            }
            std::thread::sleep(pause.min(Duration::from_millis(35)));
        }
        Ok(())
    }
}
