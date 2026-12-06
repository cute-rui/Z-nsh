use std::fmt::Write;

use nx_contract::{PutMeta, Retry, UploadErrorCode};
use nx_core::{PutResult, UploadQueue};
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

fn sha256_hex(body: &[u8]) -> String {
    let mut text = String::with_capacity(64);
    for byte in Sha256::digest(body) {
        let _ = write!(text, "{byte:02x}");
    }
    text
}
