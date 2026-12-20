//! A three-shot sequence for cameras advertising standard still capture,
//! writable compensation, single-shot mode and correlated completion events.
use crate::ptp::{Camera, Event, Property, Transport};
use anyhow::{ensure, Context, Result};
use std::time::{Duration, Instant};

const COMPENSATION: u16 = 0x5010;
const MODE: u16 = 0x5013;

pub(crate) fn steps(settings: &[Property]) -> Vec<[i64; 3]> {
    let Some(p) = settings
        .iter()
        .find(|p| p.code == COMPENSATION && p.writable)
    else {
        return vec![];
    };
    if !settings.iter().any(|p| p.code == MODE && p.current == 1) || p.encode(p.current).is_err() {
        return vec![];
    }
    let base = p.current;
    let mut choices = p.choices.clone();
    choices.sort_unstable();
    choices.dedup();
    let index = choices.binary_search(&base).ok();
    (1usize..=3)
        .filter_map(|n| {
            let values = if let Some(i) = index {
                [*choices.get(i.checked_sub(n)?)?, base, *choices.get(i + n)?]
            } else {
                let [_, _, step] = p.range?;
                let delta = step.checked_mul(n as i64)?;
                [base.checked_sub(delta)?, base, base.checked_add(delta)?]
            };
            (values[0] < base && values[2] > base && values.iter().all(|v| p.encode(*v).is_ok()))
                .then_some(values)
        })
        .collect()
}

impl<T: Transport> Camera<T> {
    pub(crate) fn bracket_supported(&self) -> bool {
        let info = &self.info;
        [0x100e, 0x1014, 0x1016]
            .iter()
            .all(|op| info.operations.contains(op))
            && [0x4002, 0x400d]
                .iter()
                .all(|code| info.events.contains(code))
            && self.transport.last_transaction().is_some()
    }
    pub(crate) fn bracket(
        &mut self,
        plan: [i64; 3],
        stop: impl Fn() -> bool,
        mut observe: impl FnMut(Event),
        mut progress: impl FnMut(usize),
    ) -> Result<()> {
        ensure!(self.bracket_supported(), "Camera cannot confirm a bracket");
        let settings = [self.property(MODE)?, self.property(COMPENSATION)?];
        ensure!(
            steps(&settings).contains(&plan),
            "Camera settings changed. Refresh the controls."
        );
        ensure!(!stop(), "Bracket stopped");
        let mut handles = std::collections::BTreeSet::new();
        let result = (|| -> Result<()> {
            for (i, value) in plan.into_iter().enumerate() {
                ensure!(!stop(), "Bracket stopped");
                self.set(COMPENSATION, value)?;
                ensure!(!stop(), "Bracket stopped");
                self.capture()?;
                let id = self
                    .transport
                    .last_transaction()
                    .context("Capture transaction unavailable")?;
                let until = Instant::now() + Duration::from_secs(60);
                let mut complete = false;
                let mut stored = false;
                while !complete || !stored {
                    ensure!(
                        Instant::now() < until,
                        "Camera did not confirm storage. Check the card."
                    );
                    ensure!(!stop(), "Bracket stopped. Check the last shot on the card.");
                    for event in self.events()? {
                        if let Event::Change {
                            transaction,
                            code,
                            parameter,
                        } = event
                        {
                            if id == transaction {
                                if code == 0x400d {
                                    complete = true;
                                }
                                if code == 0x4002 {
                                    if let Some(handle) =
                                        parameter.filter(|h| !matches!(*h, 0 | u32::MAX))
                                    {
                                        stored |= handles.insert(handle);
                                    }
                                }
                            }
                        }
                        observe(event);
                    }
                    if !stored || !complete {
                        std::thread::sleep(Duration::from_millis(35));
                    }
                }
                progress(i + 1);
            }
            Ok(())
        })();
        self.set(COMPENSATION, plan[1]).with_context(|| {
            format!(
                "Check the camera. Could not restore compensation to {}",
                plan[1]
            )
        })?;
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ptp::DeviceInfo;
    use std::cell::Cell;

    #[derive(Default)]
    struct Body {
        tx: u32,
        bias: i16,
        shots: Vec<i16>,
        reject: bool,
        stale: bool,
    }
    impl Transport for Body {
        fn operation(
            &mut self,
            op: u16,
            params: &[u32],
            data: Option<&[u8]>,
            _: usize,
        ) -> Result<Vec<u8>> {
            self.tx += 1;
            match op {
                0x1014 => {
                    let code = params[0] as u16;
                    let current = if code == MODE { 1i16 } else { self.bias };
                    let mut bytes = code.to_le_bytes().to_vec();
                    bytes.extend([3, 0, 1, 0, 0]);
                    bytes.extend(current.to_le_bytes());
                    bytes.push(1);
                    for v in [-1000i16, 1000, 500] {
                        bytes.extend(v.to_le_bytes());
                    }
                    Ok(bytes)
                }
                0x1016 => {
                    self.bias = i16::from_le_bytes(data.unwrap().try_into()?);
                    Ok(vec![])
                }
                0x100e => {
                    self.shots.push(self.bias);
                    ensure!(!(self.reject && self.shots.len() == 2), "Card full");
                    Ok(vec![])
                }
                _ => unreachable!(),
            }
        }
        fn last_transaction(&self) -> Option<u32> {
            Some(self.tx)
        }
        fn poll(&mut self) -> Result<Vec<Event>> {
            let transaction = self.tx - u32::from(self.stale);
            Ok(vec![
                Event::Change {
                    code: 0x4002,
                    transaction,
                    parameter: Some(self.tx),
                },
                Event::Change {
                    code: 0x400d,
                    transaction,
                    parameter: None,
                },
            ])
        }
    }
    fn camera() -> Camera<Body> {
        Camera {
            transport: Body::default(),
            info: DeviceInfo {
                vendor: 0,
                make: String::new(),
                model: String::new(),
                firmware: String::new(),
                serial: String::new(),
                events: vec![0x4002, 0x400d],
                operations: vec![0x1014, 0x1016, 0x100e],
                properties: vec![MODE, COMPENSATION],
                formats: vec![],
            },
        }
    }
    #[test]
    fn respects_capabilities_and_restores_on_completion_failure_and_cancel() -> Result<()> {
        let mut c = camera();
        let plan = [-500, 0, 500];
        assert!(c
            .bracket([-500, 0, 1000], || false, |_| {}, |_| {})
            .is_err());
        assert!(c.transport.shots.is_empty());
        let mut count = 0;
        c.bracket(plan, || false, |_| {}, |n| count = n)?;
        assert_eq!(count, 3);
        assert_eq!(c.transport.shots, [-500, 0, 500]);
        assert_eq!(c.transport.bias, 0);
        let mut c = camera();
        c.transport.reject = true;
        assert!(c.bracket(plan, || false, |_| {}, |_| {}).is_err());
        assert_eq!(c.transport.shots, [-500, 0]);
        assert_eq!(c.transport.bias, 0);
        let mut c = camera();
        c.transport.stale = true;
        let stop = Cell::new(false);
        assert!(c
            .bracket(
                plan,
                || stop.get(),
                |_| stop.set(true),
                |_| panic!("accepted a stale transaction")
            )
            .is_err());
        assert_eq!(c.transport.shots, [-500]);
        assert_eq!(c.transport.bias, 0);
        c.info.events.clear();
        assert!(!c.bracket_supported());
        Ok(())
    }
}
