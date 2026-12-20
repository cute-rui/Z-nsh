//! Camera download policy, bounded transfer records and preview delivery budget.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::VecDeque,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum Power {
    #[default]
    Normal,
    Warm,
    Low,
    Critical,
}
impl Power {
    pub fn read(v: &Value) -> Self {
        match (v["battery"].as_i64(), v["thermal"].as_u64()) {
            (Some(0..=14), _) => Self::Low,
            (_, Some(4..)) => Self::Critical,
            (_, Some(2..)) => Self::Warm,
            _ => Self::Normal,
        }
    }
    pub fn blocked(self) -> bool {
        matches!(self, Self::Low | Self::Critical)
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Normal => "",
            Self::Warm => "Phone warm · slower transfers",
            Self::Low => "Battery below 15% · downloads on hold",
            Self::Critical => "Phone too hot · downloads on hold",
        }
    }
}

#[derive(Default)]
pub struct Bandwidth {
    rate: f64,
    slow: bool,
}
impl Bandwidth {
    pub fn observe(&mut self, bytes: usize, elapsed: Duration) {
        if bytes == 0 {
            return;
        }
        let measured = bytes as f64 / elapsed.as_secs_f64().max(0.001);
        self.rate = if self.rate == 0. {
            measured
        } else {
            0.75 * self.rate + 0.25 * measured
        };
        if self.rate < 750_000. || elapsed >= Duration::from_millis(180) {
            self.slow = true
        } else if self.rate > 1_500_000. && elapsed < Duration::from_millis(100) {
            self.slow = false
        }
    }
    pub fn reduced(&self) -> bool {
        self.slow
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Outcome {
    Complete,
    Interrupted,
    Storage,
    Network,
    Busy,
    Battery,
    Thermal,
    Failed,
}
#[derive(Serialize, Deserialize)]
struct Entry {
    time: u64,
    task: String,
    handle: u32,
    size: u32,
    offset: u32,
    elapsed: u64,
    retry: u32,
    outcome: Outcome,
    code: Option<u16>,
}
#[derive(Serialize, Deserialize, Default)]
pub struct History(VecDeque<Entry>);
impl History {
    pub fn count(&self) -> usize {
        self.0.len()
    }
    pub fn record(
        &mut self,
        photo: &crate::ptp::Photo,
        offset: u32,
        elapsed: Duration,
        outcome: Outcome,
        code: Option<u16>,
    ) {
        let task = crate::rules::receipt(photo);
        let retry = self
            .0
            .iter()
            .rev()
            .find(|e| e.task == task)
            .filter(|e| e.outcome != Outcome::Complete)
            .map_or(0, |e| e.retry.saturating_add(1));
        while self.0.len() >= 256 {
            self.0.pop_front();
        }
        self.0.push_back(Entry {
            time: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
            task,
            handle: photo.handle,
            size: photo.bytes,
            offset,
            elapsed: elapsed.as_millis() as u64,
            retry,
            outcome,
            code,
        });
    }
    // Only numbers and a closed set of statuses leave the queue. Never include
    // arbitrary file names, paths, device identifiers or error strings in CSV.
    pub fn csv(&self) -> String {
        use std::fmt::Write;
        let mut out="unix_seconds,object_handle,size_bytes,completed_bytes,elapsed_ms,retry,result,ptp_code\r\n".to_owned();
        for e in &self.0 {
            let code = e.code.map(|c| format!("0x{c:04X}")).unwrap_or_default();
            let _ = write!(
                out,
                "{},{},{},{},{},{},{:?},{}\r\n",
                e.time, e.handle, e.size, e.offset, e.elapsed, e.retry, e.outcome, code
            );
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn low_battery_and_heat_have_distinct_recovery_paths() {
        for (battery, thermal, expected) in [
            (14, 0, Power::Low),
            (15, 1, Power::Normal),
            (68, 2, Power::Warm),
            (68, 4, Power::Critical),
            (-1, 0, Power::Normal),
        ] {
            let policy = Power::read(&json!({"battery":battery,"thermal":thermal}));
            assert_eq!(policy, expected);
            assert_eq!(policy.blocked(), battery == 14 || thermal == 4);
        }
    }
    #[test]
    fn adapt_and_recover_without_forcing_a_single_quality() {
        let mut delivery = Bandwidth::default();
        delivery.observe(80_000, Duration::from_millis(200));
        assert!(delivery.reduced());
        delivery.observe(100_000, Duration::from_millis(92));
        assert!(delivery.reduced());
        for _ in 0..8 {
            delivery.observe(150_000, Duration::from_millis(40));
        }
        assert!(!delivery.reduced());
    }
    #[test]
    fn retry_logs_are_bounded_redacted_and_persistent() {
        let photo = crate::ptp::Photo {
            handle: 1,
            storage: 2,
            format: 0,
            protected: false,
            bytes: 1400,
            name: "=PRIVATE.jpg".into(),
            captured: String::new(),
            width: 10,
            height: 10,
            thumb: 0,
        };
        let mut history = History::default();
        for _ in 0..260 {
            history.record(
                &photo,
                200,
                Duration::from_millis(72),
                Outcome::Busy,
                Some(0x2019),
            );
        }
        let mut history: History =
            serde_json::from_slice(&serde_json::to_vec(&history).unwrap()).unwrap();
        history.record(
            &photo,
            1400,
            Duration::from_millis(35),
            Outcome::Complete,
            None,
        );
        history.record(
            &photo,
            1400,
            Duration::from_millis(2),
            Outcome::Complete,
            None,
        );
        let csv = history.csv();
        assert_eq!(csv.lines().count(), 257);
        assert!(!csv.contains("PRIVATE"));
        assert!(csv.contains(",72,259,Busy,0x2019"));
        assert!(csv.contains(",35,260,Complete,"));
        assert!(csv.ends_with(",2,0,Complete,\r\n"));
    }
}
