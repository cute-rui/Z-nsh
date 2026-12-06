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
        let queued = self.objects.values().fold(0u64, |total, stored| {
            total.saturating_add(stored.body.len() as u64)
        });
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
