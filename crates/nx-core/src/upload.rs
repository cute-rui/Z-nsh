use std::collections::BTreeMap;

use nx_contract::{PutMeta, Retry, UploadErrorCode};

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
}

impl UploadQueue {
    pub fn put(&mut self, meta: &PutMeta, body: &[u8]) -> PutResult {
        let key = (meta.name.clone(), meta.sha256.clone());
        if let Some(stored) = self.objects.get(&key) {
            return PutResult {
                handle: stored.handle,
                wrote: false,
            };
        }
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

    pub fn body(&self, handle: Handle) -> Option<&[u8]> {
        self.objects
            .values()
            .find(|stored| stored.handle == handle)
            .map(|stored| stored.body.as_slice())
    }

    pub fn record(&mut self, code: UploadErrorCode) -> AttemptAction {
        let action = action_for(code);
        self.attempts.push(action);
        action
    }

    pub fn attempts(&self) -> &[AttemptAction] {
        &self.attempts
    }
}

fn action_for(code: UploadErrorCode) -> AttemptAction {
    match code.retry() {
        Retry::RefreshCredentials => AttemptAction::RefreshCredentials,
        Retry::Backoff => AttemptAction::Backoff,
        Retry::NoRetry => AttemptAction::Stop,
    }
}
