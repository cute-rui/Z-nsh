use std::fmt::Write;

use nx_contract::{PutMeta, Retry, UploadErrorCode};
use nx_core::{write_leaves_reserve, PutResult, UploadQueue};
use sha2::{Digest, Sha256};

use crate::capture::Shot;

pub fn put_meta(shot: &Shot) -> PutMeta {
    let body = shot.body();
    PutMeta {
        name: shot.name(),
        size: body.len() as u64,
        sha256: sha256_hex(body),
        content_type: "application/octet-stream".to_owned(),
        tags: vec![shot.camera().as_str().to_owned()],
    }
}

pub fn handoff<F>(queue: &mut UploadQueue, shot: &Shot, send: F) -> Result<PutResult, Retry>
where
    F: FnOnce(&PutMeta, &[u8]) -> Result<(), UploadErrorCode>,
{
    let meta = put_meta(shot);
    let body = shot.body();
    match send(&meta, body) {
        Ok(()) => Ok(queue.put(&meta, body)),
        Err(code) => {
            queue.record(code);
            Err(code.retry())
        }
    }
}

pub fn handoff_leaving_reserve<F>(
    queue: &mut UploadQueue,
    shot: &Shot,
    free: u64,
    reserve: u64,
    send: F,
) -> Result<PutResult, Retry>
where
    F: FnOnce(&PutMeta, &[u8]) -> Result<(), UploadErrorCode>,
{
    let meta = put_meta(shot);
    let body = shot.body();
    if !write_leaves_reserve(free, body.len() as u64, reserve) {
        return Err(Retry::NoRetry);
    }
    match send(&meta, body) {
        Ok(()) => queue
            .put_leaving_reserve(&meta, body, free, reserve)
            .ok_or(Retry::NoRetry),
        Err(code) => {
            queue.record(code);
            Err(code.retry())
        }
    }
}

pub fn autostart(enabled: bool, connected_ms: u64) -> bool {
    enabled && connected_ms >= 5_000
}

pub fn transfer_allowed(wifi_only: bool, on_wifi: bool, matched: bool) -> bool {
    matched && (!wifi_only || on_wifi)
}

pub fn retry_delay_ms(code: UploadErrorCode, attempt: u32) -> Option<u64> {
    match code.retry() {
        Retry::Backoff if attempt <= 4 => Some(1_000 * (1u64 << attempt)),
        Retry::Backoff | Retry::RefreshCredentials | Retry::NoRetry => None,
    }
}

fn sha256_hex(body: &[u8]) -> String {
    let mut text = String::with_capacity(64);
    for byte in Sha256::digest(body) {
        let _ = write!(text, "{byte:02x}");
    }
    text
}
