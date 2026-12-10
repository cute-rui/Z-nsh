use std::cmp::Reverse;
use std::collections::BTreeMap;

use nx_contract::{PutMeta, Retry, UploadErrorCode};

use crate::reserve::write_leaves_reserve;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Handle(u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttemptAction {
    RefreshCredentials,
    Backoff,
    Stop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PutResult {
    pub handle: Handle,
    pub wrote: bool,
}

pub trait UploadTarget {
    fn probe(&mut self);
    fn put(&mut self, meta: &PutMeta, body: &[u8]);
    fn resume(&mut self, handle: &str, offset: u64);
    fn stat(&mut self, handle: &str);
    fn remove(&mut self, handle: &str);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UploadJob {
    Probe,
    Put { meta: PutMeta, body: Vec<u8> },
    Resume { handle: String, offset: u64 },
    Stat { handle: String },
    Remove { handle: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Stored {
    handle: Handle,
    body: Vec<u8>,
}

#[derive(Debug, Default)]
pub struct UploadQueue {
    next_handle: u64,
    objects: BTreeMap<(String, String), Stored>,
    attempts: Vec<AttemptAction>,
    paused: bool,
    next_task: u64,
    tasks: BTreeMap<(Reverse<u8>, u64), UploadJob>,
}

impl UploadQueue {
    pub fn len(&self) -> usize {
        self.objects.len()
    }

    pub fn queued_bytes(&self) -> u64 {
        self.objects.values().fold(0u64, |total, stored| {
            total.saturating_add(stored.body.len() as u64)
        })
    }

    pub fn put(&mut self, meta: &PutMeta, body: &[u8]) -> PutResult {
        let key = (meta.name.clone(), meta.sha256.clone());
        if let Some(result) = self.already_stored(&key) {
            return result;
        }
        self.insert(key, body)
    }

    pub fn pause(&mut self) {
        self.paused = true;
    }

    pub fn resume(&mut self) {
        self.paused = false;
    }

    pub fn put_leaving_reserve(
        &mut self,
        meta: &PutMeta,
        body: &[u8],
        free: u64,
        reserve: u64,
    ) -> Option<PutResult> {
        if self.paused {
            return None;
        }
        let key = (meta.name.clone(), meta.sha256.clone());
        if let Some(result) = self.already_stored(&key) {
            return Some(result);
        }
        let queued = self.queued_bytes();
        if !write_leaves_reserve(free.saturating_sub(queued), body.len() as u64, reserve) {
            return None;
        }
        Some(self.insert(key, body))
    }

    pub fn body(&self, handle: Handle) -> Option<&[u8]> {
        self.objects
            .values()
            .find(|stored| stored.handle == handle)
            .map(|stored| stored.body.as_slice())
    }

    pub fn cancel(&mut self, handle: Handle) {
        self.objects.retain(|_, stored| stored.handle != handle);
    }

    pub fn record(&mut self, code: UploadErrorCode) -> AttemptAction {
        let action = action_for(code);
        self.attempts.push(action);
        action
    }

    pub fn attempts(&self) -> &[AttemptAction] {
        &self.attempts
    }

    pub fn enqueue(&mut self, priority: u8, job: UploadJob) {
        self.next_task += 1;
        self.tasks.insert((Reverse(priority), self.next_task), job);
    }

    pub fn dispatch(&mut self, target: &mut dyn UploadTarget) {
        if self.paused {
            return;
        }
        while let Some((_, job)) = self.tasks.pop_first() {
            match job {
                UploadJob::Probe => target.probe(),
                UploadJob::Put { meta, body } => target.put(&meta, &body),
                UploadJob::Resume { handle, offset } => target.resume(&handle, offset),
                UploadJob::Stat { handle } => target.stat(&handle),
                UploadJob::Remove { handle } => target.remove(&handle),
            }
        }
    }

    pub fn dispatch_limited(
        &mut self,
        target: &mut dyn UploadTarget,
        limits: &mut TransferLimits,
    ) {
        if self.paused {
            return;
        }
        while let Some((key, job)) = self.tasks.pop_first() {
            if !limits.try_acquire(Lane::Upload) {
                self.tasks.insert(key, job);
                return;
            }
            match job {
                UploadJob::Probe => target.probe(),
                UploadJob::Put { meta, body } => target.put(&meta, &body),
                UploadJob::Resume { handle, offset } => target.resume(&handle, offset),
                UploadJob::Stat { handle } => target.stat(&handle),
                UploadJob::Remove { handle } => target.remove(&handle),
            }
        }
    }

    fn already_stored(&self, key: &(String, String)) -> Option<PutResult> {
        self.objects.get(key).map(|stored| PutResult {
            handle: stored.handle,
            wrote: false,
        })
    }

    fn insert(&mut self, key: (String, String), body: &[u8]) -> PutResult {
        self.next_handle += 1;
        let handle = Handle(self.next_handle);
        self.objects.insert(
            key,
            Stored {
                handle,
                body: body.to_vec(),
            },
        );
        PutResult {
            handle,
            wrote: true,
        }
    }
}

fn action_for(code: UploadErrorCode) -> AttemptAction {
    match code.retry() {
        Retry::RefreshCredentials => AttemptAction::RefreshCredentials,
        Retry::Backoff => AttemptAction::Backoff,
        Retry::NoRetry => AttemptAction::Stop,
    }
}

pub fn classify_http(status: u16) -> AttemptAction {
    match status {
        408 | 429 | 500..=599 => AttemptAction::Backoff,
        _ => AttemptAction::Stop,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lane {
    Download,
    Upload,
}

impl Lane {
    fn index(self) -> usize {
        match self {
            Lane::Download => 0,
            Lane::Upload => 1,
        }
    }
}

#[derive(Debug)]
pub struct TransferLimits {
    limit: [u32; 2],
    inflight: [u32; 2],
}

impl Default for TransferLimits {
    fn default() -> Self {
        Self {
            limit: [2, 2],
            inflight: [0, 0],
        }
    }
}

impl TransferLimits {
    pub fn set_limit(&mut self, lane: Lane, n: u32) -> bool {
        if n == 0 {
            return false;
        }
        self.limit[lane.index()] = n;
        true
    }

    pub fn try_acquire(&mut self, lane: Lane) -> bool {
        let index = lane.index();
        if self.inflight[index] >= self.limit[index] {
            return false;
        }
        self.inflight[index] += 1;
        true
    }

    pub fn release(&mut self, lane: Lane) {
        let index = lane.index();
        self.inflight[index] = self.inflight[index].saturating_sub(1);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Part {
    pub offset: u64,
    pub len: u64,
}

pub fn plan_parts(total: u64, part_size: u64) -> Result<Vec<Part>, ()> {
    if part_size == 0 || total == 0 {
        return Err(());
    }
    let mut offset = 0;
    let mut parts = Vec::new();
    while offset < total {
        let len = part_size.min(total - offset);
        parts.push(Part { offset, len });
        offset += len;
    }
    Ok(parts)
}

#[cfg(test)]
mod tests {
    use super::{
        classify_http, plan_parts, AttemptAction, Lane, Part, TransferLimits, UploadJob,
        UploadQueue, UploadTarget,
    };
    use nx_contract::PutMeta;

    #[derive(Debug, Clone, PartialEq, Eq)]
    enum Call {
        Probe,
        Put { name: String, body: Vec<u8> },
        Resume { handle: String, offset: u64 },
        Stat { handle: String },
        Remove { handle: String },
    }

    #[derive(Debug, Default)]
    struct MemoryTarget {
        calls: Vec<Call>,
    }

    impl UploadTarget for MemoryTarget {
        fn probe(&mut self) {
            self.calls.push(Call::Probe);
        }

        fn put(&mut self, meta: &PutMeta, body: &[u8]) {
            self.calls.push(Call::Put {
                name: meta.name.clone(),
                body: body.to_vec(),
            });
        }

        fn resume(&mut self, handle: &str, offset: u64) {
            self.calls.push(Call::Resume {
                handle: handle.to_string(),
                offset,
            });
        }

        fn stat(&mut self, handle: &str) {
            self.calls.push(Call::Stat {
                handle: handle.to_string(),
            });
        }

        fn remove(&mut self, handle: &str) {
            self.calls.push(Call::Remove {
                handle: handle.to_string(),
            });
        }
    }

    fn meta(name: &str) -> PutMeta {
        PutMeta {
            name: name.to_string(),
            size: 1,
            sha256: name.to_string(),
            content_type: "image/jpeg".to_string(),
            tags: Vec::new(),
        }
    }

    #[test]
    fn dispatch_orders_by_priority_and_stays_quiet_while_paused() {
        let mut queue = UploadQueue::default();
        queue.enqueue(
            1,
            UploadJob::Remove {
                handle: "remove".to_string(),
            },
        );
        queue.enqueue(
            4,
            UploadJob::Put {
                meta: meta("put"),
                body: b"x".to_vec(),
            },
        );
        queue.enqueue(4, UploadJob::Probe);
        queue.enqueue(
            3,
            UploadJob::Resume {
                handle: "resume".to_string(),
                offset: 8,
            },
        );
        queue.enqueue(
            9,
            UploadJob::Stat {
                handle: "stat".to_string(),
            },
        );

        let mut target = MemoryTarget::default();
        queue.pause();
        queue.dispatch(&mut target);
        assert!(target.calls.is_empty());

        queue.resume();
        queue.dispatch(&mut target);
        assert_eq!(
            target.calls,
            vec![
                Call::Stat {
                    handle: "stat".to_string(),
                },
                Call::Put {
                    name: "put".to_string(),
                    body: b"x".to_vec(),
                },
                Call::Probe,
                Call::Resume {
                    handle: "resume".to_string(),
                    offset: 8,
                },
                Call::Remove {
                    handle: "remove".to_string(),
                },
            ]
        );

        let recorded = target.calls.clone();
        queue.dispatch(&mut target);
        assert_eq!(target.calls, recorded);
    }

    #[test]
    fn limited_dispatch_stops_when_the_upload_lane_is_full() {
        let mut queue = UploadQueue::default();
        queue.enqueue(
            1,
            UploadJob::Put {
                meta: meta("one"),
                body: b"a".to_vec(),
            },
        );
        queue.enqueue(
            1,
            UploadJob::Put {
                meta: meta("two"),
                body: b"b".to_vec(),
            },
        );

        let mut limits = TransferLimits::default();
        assert!(limits.set_limit(Lane::Upload, 1));
        let mut target = MemoryTarget::default();
        queue.pause();
        queue.dispatch_limited(&mut target, &mut limits);
        assert!(target.calls.is_empty());

        queue.resume();
        queue.dispatch_limited(&mut target, &mut limits);
        assert_eq!(
            target.calls,
            vec![Call::Put {
                name: "one".to_string(),
                body: b"a".to_vec(),
            }]
        );

        let held = target.calls.clone();
        queue.dispatch_limited(&mut target, &mut limits);
        assert_eq!(target.calls, held);

        limits.release(Lane::Upload);
        queue.dispatch_limited(&mut target, &mut limits);
        assert_eq!(
            target.calls,
            vec![
                Call::Put {
                    name: "one".to_string(),
                    body: b"a".to_vec(),
                },
                Call::Put {
                    name: "two".to_string(),
                    body: b"b".to_vec(),
                },
            ]
        );
    }

    #[test]
    fn classify_http_follows_the_retry_boundary() {
        let cases = [
            (399, AttemptAction::Stop),
            (400, AttemptAction::Stop),
            (408, AttemptAction::Backoff),
            (429, AttemptAction::Backoff),
            (499, AttemptAction::Stop),
            (500, AttemptAction::Backoff),
        ];
        for (status, want) in cases {
            assert_eq!(classify_http(status), want, "status={status}");
        }
    }

    #[test]
    fn upload_cap_leaves_the_download_lane_open() {
        let mut limits = TransferLimits::default();
        assert!(limits.try_acquire(Lane::Upload));
        assert!(limits.try_acquire(Lane::Upload));
        assert!(!limits.try_acquire(Lane::Upload));
        assert!(limits.try_acquire(Lane::Download));
        limits.release(Lane::Upload);
        assert!(limits.try_acquire(Lane::Upload));

        assert!(!limits.set_limit(Lane::Download, 0));
        assert!(limits.try_acquire(Lane::Download));
        limits.release(Lane::Download);
        assert!(limits.set_limit(Lane::Download, 1));
        assert!(!limits.try_acquire(Lane::Download));
    }

    #[test]
    fn plan_parts_follows_the_part_boundary() {
        let cases: [(u64, u64, Result<Vec<Part>, ()>); 4] = [
            (0, 4, Err(())),
            (4, 0, Err(())),
            (4, 4, Ok(vec![Part { offset: 0, len: 4 }])),
            (
                5,
                4,
                Ok(vec![
                    Part { offset: 0, len: 4 },
                    Part { offset: 4, len: 1 },
                ]),
            ),
        ];
        for (total, part_size, want) in cases {
            assert_eq!(
                plan_parts(total, part_size),
                want,
                "total={total} part_size={part_size}"
            );
        }
    }
}
