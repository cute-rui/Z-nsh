use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use nx_contract::{Exposure, PutMeta, UploadErrorCode};
use nx_core::{
    read_sidecar, write_leaves_reserve, write_sidecar, AttemptAction, SidecarError, UploadQueue,
};

const MAX_SIDECAR_BYTES: usize = 256 * 1024;

static SCRATCH: AtomicU64 = AtomicU64::new(0);

fn scratch() -> PathBuf {
    let tick = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let n = SCRATCH.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("nx-core-{tick}-{n}"));
    fs::create_dir(&dir).expect("scratch");
    dir
}

fn names(dir: &Path) -> Vec<String> {
    let mut found = fs::read_dir(dir)
        .expect("read dir")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .into_string()
                .expect("utf8")
        })
        .collect::<Vec<_>>();
    found.sort();
    found
}

fn sample_document() -> &'static str {
    r#"{
      "schema": 1,
      "editor": "Native Shell/1.0",
      "styleId": "color-profiles/standard",
      "adjust": { "exposure": 0.3 },
      "crop": "1,2,3,4,0",
      "rating": 4,
      "label": "green",
      "protect": true,
      "subject": ["bride", "hall"],
      "rights": "studio",
      "headline": "vows",
      "note": "keep"
    }"#
}

#[test]
fn sidecar_round_trips_into_the_contract_type() {
    let dir = scratch();
    let path = dir.join("photo.nxs");
    let document = sample_document().as_bytes();
    write_sidecar(&path, document).expect("write");
    let sidecar = read_sidecar(&path).expect("read");
    assert_eq!(sidecar.schema.value(), 1);
    assert!(!sidecar.schema.is_newer());
    assert_eq!(sidecar.editor, "Native Shell/1.0");
    assert_eq!(sidecar.style_id.as_deref(), Some("color-profiles/standard"));
    assert_eq!(
        sidecar
            .adjust
            .as_ref()
            .and_then(|adjust| adjust.exposure)
            .map(Exposure::value),
        Some(0.3)
    );
    let crop = sidecar.crop.expect("crop");
    assert_eq!(
        (crop.x, crop.y, crop.w, crop.h, crop.angle),
        (1.0, 2.0, 3.0, 4.0, 0.0)
    );
    assert_eq!(sidecar.rating.map(|rating| rating.value()), Some(4));
    assert_eq!(sidecar.label.map(|label| label.as_str()), Some("green"));
    assert_eq!(sidecar.protect, Some(true));
    assert_eq!(sidecar.subject, ["bride", "hall"]);
    assert_eq!(sidecar.rights.as_deref(), Some("studio"));
    assert_eq!(sidecar.headline.as_deref(), Some("vows"));
    assert_eq!(sidecar.extra.get("note").map(String::as_str), Some("keep"));
    assert_eq!(fs::read(&path).expect("bytes"), document);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn second_write_of_the_same_bytes_leaves_one_file() {
    let dir = scratch();
    let path = dir.join("photo.nxs");
    let document = sample_document().as_bytes();
    fs::write(dir.join("photo.nxs.tmp"), b"partial").expect("orphan temp");
    write_sidecar(&path, document).expect("first");
    let first = fs::read(&path).expect("first bytes");
    write_sidecar(&path, document).expect("second");
    assert_eq!(names(&dir), vec!["photo.nxs".to_string()]);
    assert_eq!(fs::read(&path).expect("second bytes"), first);
    assert_eq!(first, document);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_different_document_replaces_the_one_sidecar() {
    let dir = scratch();
    let path = dir.join("photo.nxs");
    write_sidecar(&path, br#"{"schema":1,"editor":"Native Shell/1.0"}"#).expect("first");
    let next = br#"{"schema":1,"editor":"Native Shell/1.1","note":"later"}"#;
    write_sidecar(&path, next).expect("replace");
    assert_eq!(names(&dir), vec!["photo.nxs".to_string()]);
    let sidecar = read_sidecar(&path).expect("read");
    assert_eq!(sidecar.editor, "Native Shell/1.1");
    assert_eq!(sidecar.extra.get("note").map(String::as_str), Some("later"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn documents_larger_than_256_kib_are_refused() {
    let dir = scratch();
    let path = dir.join("photo.nxs");
    let prefix = br#"{"editor":"n","headline":""#;
    let suffix = br#"","schema":1}"#;
    let pad = MAX_SIDECAR_BYTES - prefix.len() - suffix.len();
    let mut exact = Vec::with_capacity(MAX_SIDECAR_BYTES + 1);
    exact.extend_from_slice(prefix);
    exact.extend(std::iter::repeat(b'a').take(pad));
    exact.extend_from_slice(suffix);
    assert_eq!(exact.len(), MAX_SIDECAR_BYTES);
    write_sidecar(&path, &exact).expect("exact limit");
    let stored = fs::read(&path).expect("stored");

    let mut over = exact;
    over.insert(prefix.len(), b'b');
    assert_eq!(over.len(), MAX_SIDECAR_BYTES + 1);
    assert!(matches!(
        write_sidecar(&path, &over),
        Err(SidecarError::TooLarge)
    ));
    assert_eq!(names(&dir), vec!["photo.nxs".to_string()]);
    assert_eq!(fs::read(&path).expect("unchanged"), stored);

    let planted = dir.join("huge.nxs");
    fs::write(&planted, vec![b'x'; MAX_SIDECAR_BYTES + 1]).expect("plant");
    assert!(matches!(
        read_sidecar(&planted),
        Err(SidecarError::TooLarge)
    ));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn absolute_paths_and_credentials_are_refused() {
    let dir = scratch();
    let path = dir.join("photo.nxs");
    let good = br#"{"schema":1,"editor":"Native Shell/1.0","styleId":"color-profiles/standard"}"#;
    write_sidecar(&path, good).expect("relative path");
    let stored = fs::read(&path).expect("stored");

    let absolute = br#"{"schema":1,"editor":"Native Shell/1.0","styleId":"/var/nx/profile"}"#;
    assert!(matches!(
        write_sidecar(&path, absolute),
        Err(SidecarError::AbsolutePath)
    ));
    let windows = br#"{"schema":1,"editor":"n","headline":"C:\\luts\\a.cube"}"#;
    assert!(matches!(
        write_sidecar(&path, windows),
        Err(SidecarError::AbsolutePath)
    ));
    let lut = br#"{"schema":1,"editor":"n","adjust":{"luts":[{"path":"/luts/a.cube","mode":"rgb","bypass":false}]}}"#;
    assert!(matches!(
        write_sidecar(&path, lut),
        Err(SidecarError::AbsolutePath)
    ));
    let password = br#"{"schema":1,"editor":"n","password":"hunter2"}"#;
    assert!(matches!(
        write_sidecar(&path, password),
        Err(SidecarError::Credential)
    ));
    let bearer = br#"{"schema":1,"editor":"n","headline":"Bearer session-token"}"#;
    assert!(matches!(
        write_sidecar(&path, bearer),
        Err(SidecarError::Credential)
    ));
    assert_eq!(names(&dir), vec!["photo.nxs".to_string()]);
    assert_eq!(fs::read(&path).expect("unchanged"), stored);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn upload_attempt_records_the_contract_retry_action() {
    let mut queue = UploadQueue::default();
    assert_eq!(
        queue.record(UploadErrorCode::Auth),
        AttemptAction::RefreshCredentials
    );
    assert_eq!(
        queue.record(UploadErrorCode::Network),
        AttemptAction::Backoff
    );
    assert_eq!(
        queue.record(UploadErrorCode::RateLimit),
        AttemptAction::Backoff
    );
    assert_eq!(queue.record(UploadErrorCode::Quota), AttemptAction::Stop);
    assert_eq!(queue.record(UploadErrorCode::Conflict), AttemptAction::Stop);
    assert_eq!(
        queue.record(UploadErrorCode::Integrity),
        AttemptAction::Stop
    );
    assert_eq!(
        queue.record(UploadErrorCode::Unsupported),
        AttemptAction::Stop
    );
    assert_eq!(
        queue.attempts(),
        &[
            AttemptAction::RefreshCredentials,
            AttemptAction::Backoff,
            AttemptAction::Backoff,
            AttemptAction::Stop,
            AttemptAction::Stop,
            AttemptAction::Stop,
            AttemptAction::Stop,
        ]
    );
}

#[test]
fn second_put_with_the_same_name_and_sha256_does_not_write() {
    let mut queue = UploadQueue::default();
    let meta = PutMeta {
        name: "a.jpg".to_string(),
        size: 3,
        sha256: "abc".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let first = queue.put(&meta, b"one");
    let second = queue.put(&meta, b"two");
    assert!(first.wrote);
    assert!(!second.wrote);
    assert_eq!(first.handle, second.handle);
    assert_eq!(queue.body(first.handle), Some(b"one".as_slice()));

    let renamed = PutMeta {
        name: "b.jpg".to_string(),
        ..meta.clone()
    };
    let other_name = queue.put(&renamed, b"three");
    assert!(other_name.wrote);
    assert_ne!(other_name.handle, first.handle);

    let rehashed = PutMeta {
        sha256: "def".to_string(),
        ..meta
    };
    let other_hash = queue.put(&rehashed, b"four");
    assert!(other_hash.wrote);
    assert_ne!(other_hash.handle, first.handle);
    assert_eq!(queue.body(first.handle), Some(b"one".as_slice()));
}

#[test]
fn a_write_must_leave_the_free_byte_reserve() {
    assert!(write_leaves_reserve(1000, 100, 200));
    assert!(write_leaves_reserve(1000, 800, 200));
    assert!(!write_leaves_reserve(1000, 900, 200));
    assert!(!write_leaves_reserve(100, 200, 0));
    assert!(write_leaves_reserve(200, 200, 0));
    assert!(write_leaves_reserve(1000, 100, 0));
}

#[test]
fn a_put_that_breaks_the_reserve_is_refused() {
    let mut queue = UploadQueue::default();
    let queued = PutMeta {
        name: "queued.jpg".to_string(),
        size: 4,
        sha256: "queued".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let first = queue.put(&queued, b"keep");
    assert!(first.wrote);
    assert_eq!(queue.len(), 1);
    assert!(queue.attempts().is_empty());

    let wide = PutMeta {
        name: "wide.jpg".to_string(),
        size: 900,
        sha256: "wide".to_string(),
        ..queued.clone()
    };
    let wide_body = vec![b'a'; 900];
    assert!(queue
        .put_leaving_reserve(&wide, &wide_body, 1000, 200)
        .is_none());
    assert_eq!(queue.len(), 1);
    assert_eq!(queue.body(first.handle), Some(b"keep".as_slice()));
    assert!(queue.attempts().is_empty());

    let small = PutMeta {
        name: "small.jpg".to_string(),
        size: 100,
        sha256: "small".to_string(),
        ..queued
    };
    let small_body = vec![b'b'; 100];
    let accepted = queue
        .put_leaving_reserve(&small, &small_body, 1000, 200)
        .expect("accepted");
    assert!(accepted.wrote);
    assert_eq!(queue.len(), 2);
    assert_eq!(queue.body(accepted.handle), Some(small_body.as_slice()));
    assert_eq!(queue.body(first.handle), Some(b"keep".as_slice()));
    assert!(queue.attempts().is_empty());
}

#[test]
fn bytes_already_queued_count_against_the_reserve() {
    let mut queue = UploadQueue::default();
    let first = PutMeta {
        name: "a.jpg".to_string(),
        size: 600,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let first_body = vec![b'a'; 600];
    let stored = queue
        .put_leaving_reserve(&first, &first_body, 1000, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.len(), 1);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));

    let second = PutMeta {
        name: "b.jpg".to_string(),
        size: 600,
        sha256: "b".to_string(),
        ..first.clone()
    };
    let second_body = vec![b'b'; 600];
    assert!(queue
        .put_leaving_reserve(&second, &second_body, 1000, 200)
        .is_none());
    assert_eq!(queue.len(), 1);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));

    let third = PutMeta {
        name: "c.jpg".to_string(),
        size: 100,
        sha256: "c".to_string(),
        ..first.clone()
    };
    let third_body = vec![b'c'; 100];
    let accepted = queue
        .put_leaving_reserve(&third, &third_body, 1000, 200)
        .expect("accepted");
    assert!(accepted.wrote);
    assert_eq!(queue.len(), 2);
    assert_eq!(queue.body(accepted.handle), Some(third_body.as_slice()));
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));

    let again = queue
        .put_leaving_reserve(&first, &first_body, 1000, 200)
        .expect("stored");
    assert!(!again.wrote);
    assert_eq!(again.handle, stored.handle);
    assert_eq!(queue.len(), 2);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));
    assert!(queue.attempts().is_empty());
}

#[test]
fn a_paused_queue_refuses_a_put_that_fits_the_reserve() {
    let mut queue = UploadQueue::default();
    let queued = PutMeta {
        name: "queued.jpg".to_string(),
        size: 4,
        sha256: "queued".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let first = queue.put(&queued, b"keep");
    assert!(first.wrote);
    assert_eq!(queue.len(), 1);

    queue.pause();
    let next = PutMeta {
        name: "next.jpg".to_string(),
        size: 100,
        sha256: "next".to_string(),
        ..queued
    };
    let body = vec![b'b'; 100];
    assert!(queue.put_leaving_reserve(&next, &body, 1000, 200).is_none());
    assert_eq!(queue.len(), 1);
    assert_eq!(queue.body(first.handle), Some(b"keep".as_slice()));

    queue.resume();
    let accepted = queue
        .put_leaving_reserve(&next, &body, 1000, 200)
        .expect("accepted");
    assert!(accepted.wrote);
    assert_eq!(queue.len(), 2);
    assert_eq!(queue.body(first.handle), Some(b"keep".as_slice()));
    assert_eq!(queue.body(accepted.handle), Some(body.as_slice()));
}

#[test]
fn dropping_one_queued_object_frees_its_bytes() {
    let mut queue = UploadQueue::default();
    let first = PutMeta {
        name: "a.jpg".to_string(),
        size: 600,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let first_body = vec![b'a'; 600];
    let stored = queue
        .put_leaving_reserve(&first, &first_body, 1000, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.len(), 1);

    let second = PutMeta {
        name: "b.jpg".to_string(),
        size: 600,
        sha256: "b".to_string(),
        ..first
    };
    let second_body = vec![b'b'; 600];
    assert!(queue
        .put_leaving_reserve(&second, &second_body, 1000, 200)
        .is_none());
    assert_eq!(queue.len(), 1);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));

    queue.cancel(stored.handle);
    assert_eq!(queue.len(), 0);
    assert_eq!(queue.body(stored.handle), None);

    let accepted = queue
        .put_leaving_reserve(&second, &second_body, 1000, 200)
        .expect("accepted");
    assert!(accepted.wrote);
    assert_eq!(queue.len(), 1);
    assert_eq!(queue.body(accepted.handle), Some(second_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(stored.handle);
    assert_eq!(queue.len(), 1);
    assert_eq!(queue.body(accepted.handle), Some(second_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);
    assert!(queue.attempts().is_empty());
}

#[test]
fn a_paused_queue_cancels_one_queued_object() {
    let mut queue = UploadQueue::default();
    let first = PutMeta {
        name: "a.jpg".to_string(),
        size: 600,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let first_body = vec![b'a'; 600];
    let stored = queue
        .put_leaving_reserve(&first, &first_body, 1000, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.len(), 1);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));

    queue.pause();
    queue.cancel(stored.handle);
    assert_eq!(queue.len(), 0);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(stored.handle);
    assert_eq!(queue.len(), 0);
    assert_eq!(queue.body(stored.handle), None);

    let next = PutMeta {
        name: "b.jpg".to_string(),
        size: 600,
        sha256: "b".to_string(),
        ..first
    };
    let next_body = vec![b'b'; 600];
    assert!(queue
        .put_leaving_reserve(&next, &next_body, 1000, 200)
        .is_none());
    assert_eq!(queue.len(), 0);
    assert_eq!(queue.body(stored.handle), None);

    queue.resume();
    let accepted = queue
        .put_leaving_reserve(&next, &next_body, 1000, 200)
        .expect("accepted");
    assert!(accepted.wrote);
    assert_eq!(queue.len(), 1);
    assert_eq!(queue.body(accepted.handle), Some(next_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);
    assert!(queue.attempts().is_empty());
}

#[test]
fn queued_bytes_counts_bodies_through_cancel_and_pause() {
    let mut queue = UploadQueue::default();
    let large = PutMeta {
        name: "a.jpg".to_string(),
        size: 600,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let large_body = vec![b'a'; 600];
    let large_put = queue.put(&large, &large_body);
    assert!(large_put.wrote);

    let small = PutMeta {
        name: "b.jpg".to_string(),
        size: 100,
        sha256: "b".to_string(),
        ..large.clone()
    };
    let small_body = vec![b'b'; 100];
    let small_put = queue.put(&small, &small_body);
    assert!(small_put.wrote);
    assert_eq!(queue.queued_bytes(), 700);

    queue.cancel(large_put.handle);
    assert_eq!(queue.queued_bytes(), 100);
    assert_eq!(queue.body(large_put.handle), None);
    assert_eq!(queue.body(small_put.handle), Some(small_body.as_slice()));

    queue.pause();
    assert_eq!(queue.queued_bytes(), 100);

    let next = PutMeta {
        name: "c.jpg".to_string(),
        size: 200,
        sha256: "c".to_string(),
        ..large
    };
    let next_body = vec![b'c'; 200];
    assert!(queue
        .put_leaving_reserve(&next, &next_body, 1000, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 100);

    queue.resume();
    let accepted = queue
        .put_leaving_reserve(&next, &next_body, 1000, 200)
        .expect("accepted");
    assert!(accepted.wrote);
    assert_eq!(queue.queued_bytes(), 300);
    assert_eq!(queue.body(small_put.handle), Some(small_body.as_slice()));
    assert_eq!(queue.body(accepted.handle), Some(next_body.as_slice()));
    assert!(queue.attempts().is_empty());
}

#[test]
fn a_queued_body_counts_against_the_reserve() {
    let mut queue = UploadQueue::default();
    let queued = PutMeta {
        name: "queued.jpg".to_string(),
        size: 600,
        sha256: "queued".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let queued_body = vec![b'a'; 600];
    let stored = queue.put(&queued, &queued_body);
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 600);

    let next = PutMeta {
        name: "next.jpg".to_string(),
        size: 300,
        sha256: "next".to_string(),
        ..queued
    };
    let next_body = vec![b'b'; 300];
    assert!(queue
        .put_leaving_reserve(&next, &next_body, 1000, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 600);
    assert_eq!(queue.body(stored.handle), Some(queued_body.as_slice()));

    queue.cancel(stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(stored.handle), None);

    let accepted = queue
        .put_leaving_reserve(&next, &next_body, 1000, 200)
        .expect("accepted");
    assert!(accepted.wrote);
    assert_eq!(queue.queued_bytes(), next_body.len() as u64);
    assert_eq!(queue.body(accepted.handle), Some(next_body.as_slice()));
    assert!(queue.attempts().is_empty());
}

#[test]
fn a_duplicate_upload_keeps_the_first_body() {
    let mut queue = UploadQueue::default();
    let meta = PutMeta {
        name: "a.jpg".to_string(),
        size: 600,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let first_body = vec![b'a'; 600];
    let stored = queue.put(&meta, &first_body);
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 600);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));

    let second_body = vec![b'b'; 900];
    let again = queue.put(&meta, &second_body);
    assert!(!again.wrote);
    assert_eq!(again.handle, stored.handle);
    assert_eq!(queue.queued_bytes(), 600);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));

    queue.pause();
    assert!(queue
        .put_leaving_reserve(&meta, &second_body, 1000, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 600);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));

    queue.resume();
    let resumed = queue
        .put_leaving_reserve(&meta, &second_body, 1000, 200)
        .expect("stored");
    assert!(!resumed.wrote);
    assert_eq!(resumed.handle, stored.handle);
    assert_eq!(queue.queued_bytes(), 600);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));
    assert!(queue.attempts().is_empty());
}

#[test]
fn an_upload_is_the_same_object_only_when_the_name_and_the_sha_match() {
    let mut queue = UploadQueue::default();
    let first = PutMeta {
        name: "a.jpg".to_string(),
        size: 600,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let first_body = vec![b'a'; 600];
    let stored = queue.put(&first, &first_body);
    assert!(stored.wrote);

    let same_name = PutMeta {
        size: 100,
        sha256: "b".to_string(),
        ..first.clone()
    };
    let same_name_body = vec![b'b'; 100];
    let other_sha = queue.put(&same_name, &same_name_body);
    assert!(other_sha.wrote);
    assert_ne!(other_sha.handle, stored.handle);
    assert_eq!(queue.queued_bytes(), 700);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));
    assert_eq!(
        queue.body(other_sha.handle),
        Some(same_name_body.as_slice())
    );

    let same_sha = PutMeta {
        name: "b.jpg".to_string(),
        size: 50,
        ..first.clone()
    };
    let same_sha_body = vec![b'c'; 50];
    let other_name = queue.put(&same_sha, &same_sha_body);
    assert!(other_name.wrote);
    assert_ne!(other_name.handle, stored.handle);
    assert_ne!(other_name.handle, other_sha.handle);
    assert_eq!(queue.queued_bytes(), 750);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));
    assert_eq!(
        queue.body(other_sha.handle),
        Some(same_name_body.as_slice())
    );
    assert_eq!(
        queue.body(other_name.handle),
        Some(same_sha_body.as_slice())
    );

    let repeat_body = vec![b'z'; 600];
    let again = queue.put(&first, &repeat_body);
    assert!(!again.wrote);
    assert_eq!(again.handle, stored.handle);
    assert_eq!(queue.queued_bytes(), 750);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));
    assert_eq!(
        queue.body(other_sha.handle),
        Some(same_name_body.as_slice())
    );
    assert_eq!(
        queue.body(other_name.handle),
        Some(same_sha_body.as_slice())
    );
}

#[test]
fn canceling_one_upload_leaves_the_others() {
    let mut queue = UploadQueue::default();
    let first = PutMeta {
        name: "a.jpg".to_string(),
        size: 600,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let first_body = vec![b'a'; 600];
    let stored = queue.put(&first, &first_body);
    assert!(stored.wrote);

    let same_name = PutMeta {
        size: 100,
        sha256: "b".to_string(),
        ..first.clone()
    };
    let same_name_body = vec![b'b'; 100];
    let other_sha = queue.put(&same_name, &same_name_body);
    assert!(other_sha.wrote);
    assert_ne!(other_sha.handle, stored.handle);

    let same_sha = PutMeta {
        name: "b.jpg".to_string(),
        size: 50,
        ..first
    };
    let same_sha_body = vec![b'c'; 50];
    let other_name = queue.put(&same_sha, &same_sha_body);
    assert!(other_name.wrote);
    assert_ne!(other_name.handle, stored.handle);
    assert_ne!(other_name.handle, other_sha.handle);
    assert_eq!(queue.queued_bytes(), 750);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));
    assert_eq!(
        queue.body(other_sha.handle),
        Some(same_name_body.as_slice())
    );
    assert_eq!(
        queue.body(other_name.handle),
        Some(same_sha_body.as_slice())
    );

    queue.cancel(stored.handle);
    assert_eq!(queue.queued_bytes(), 150);
    assert_eq!(queue.body(stored.handle), None);
    assert_eq!(
        queue.body(other_sha.handle),
        Some(same_name_body.as_slice())
    );
    assert_eq!(
        queue.body(other_name.handle),
        Some(same_sha_body.as_slice())
    );

    queue.cancel(stored.handle);
    assert_eq!(queue.queued_bytes(), 150);
    assert_eq!(queue.body(stored.handle), None);
    assert_eq!(
        queue.body(other_sha.handle),
        Some(same_name_body.as_slice())
    );
    assert_eq!(
        queue.body(other_name.handle),
        Some(same_sha_body.as_slice())
    );
}

#[test]
fn queued_bytes_follows_the_stored_body() {
    let mut queue = UploadQueue::default();
    let first = PutMeta {
        name: "a.jpg".to_string(),
        size: 1,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let first_body = vec![b'a'; 600];
    let stored = queue.put(&first, &first_body);
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 600);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));

    let second = PutMeta {
        name: "a.jpg".to_string(),
        size: 900,
        sha256: "a".to_string(),
        content_type: "image/png".to_string(),
        tags: vec!["other".to_string()],
    };
    let second_body = vec![b'b'; 900];
    let again = queue.put(&second, &second_body);
    assert!(!again.wrote);
    assert_eq!(again.handle, stored.handle);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.queued_bytes(), 600);
}

#[test]
fn the_reserve_follows_the_body_length() {
    let mut queue = UploadQueue::default();
    let wide = PutMeta {
        name: "wide.jpg".to_string(),
        size: 1,
        sha256: "wide".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let wide_body = vec![b'a'; 900];
    assert!(queue
        .put_leaving_reserve(&wide, &wide_body, 1000, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 0);

    let small = PutMeta {
        name: "small.jpg".to_string(),
        size: 900,
        sha256: "small".to_string(),
        ..wide
    };
    let small_body = vec![b'b'; 100];
    let accepted = queue
        .put_leaving_reserve(&small, &small_body, 1000, 200)
        .expect("accepted");
    assert!(accepted.wrote);
    assert_eq!(queue.queued_bytes(), 100);
    assert_eq!(queue.body(accepted.handle), Some(small_body.as_slice()));
}

#[test]
fn a_duplicate_upload_skips_the_reserve() {
    let mut queue = UploadQueue::default();
    let meta = PutMeta {
        name: "a.jpg".to_string(),
        size: 100,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let stored_body = vec![b'a'; 100];
    let stored = queue.put(&meta, &stored_body);
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 100);
    assert_eq!(queue.body(stored.handle), Some(stored_body.as_slice()));

    let wide_body = vec![b'b'; 900];
    let again = queue
        .put_leaving_reserve(&meta, &wide_body, 1000, 200)
        .expect("stored");
    assert!(!again.wrote);
    assert_eq!(again.handle, stored.handle);
    assert_eq!(queue.queued_bytes(), 100);
    assert_eq!(queue.body(stored.handle), Some(stored_body.as_slice()));

    let other = PutMeta {
        name: "b.jpg".to_string(),
        ..meta
    };
    assert!(queue
        .put_leaving_reserve(&other, &wide_body, 1000, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 100);
    assert_eq!(queue.body(stored.handle), Some(stored_body.as_slice()));
}

#[test]
fn a_canceled_upload_can_be_stored_again() {
    let mut queue = UploadQueue::default();
    let meta = PutMeta {
        name: "a.jpg".to_string(),
        size: 100,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let first_body = vec![b'a'; 100];
    let stored = queue.put(&meta, &first_body);
    assert!(stored.wrote);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));

    queue.cancel(stored.handle);
    assert_eq!(queue.body(stored.handle), None);
    assert_eq!(queue.queued_bytes(), 0);

    let second_body = vec![b'b'; 200];
    let again = queue.put(&meta, &second_body);
    assert!(again.wrote);
    assert_ne!(again.handle, stored.handle);
    assert_eq!(queue.queued_bytes(), 200);
    assert_eq!(queue.body(again.handle), Some(second_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);
}

#[test]
fn a_paused_queue_still_refuses_a_put_after_cancel_frees_the_name() {
    let mut queue = UploadQueue::default();
    let meta = PutMeta {
        name: "a.jpg".to_string(),
        size: 100,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let first_body = vec![b'a'; 100];
    let stored = queue.put(&meta, &first_body);
    assert!(stored.wrote);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));

    queue.cancel(stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(stored.handle), None);

    queue.pause();
    let second_body = vec![b'b'; 200];
    assert!(queue
        .put_leaving_reserve(&meta, &second_body, 1000, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(stored.handle), None);

    queue.resume();
    let accepted = queue
        .put_leaving_reserve(&meta, &second_body, 1000, 200)
        .expect("accepted");
    assert!(accepted.wrote);
    assert_ne!(accepted.handle, stored.handle);
    assert_eq!(queue.queued_bytes(), 200);
    assert_eq!(queue.body(accepted.handle), Some(second_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);
}

#[test]
fn an_empty_upload_body_is_stored_once() {
    let mut queue = UploadQueue::default();
    let meta = PutMeta {
        name: "a.jpg".to_string(),
        size: 0,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let first = queue.put(&meta, b"");
    assert!(first.wrote);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(first.handle), Some(b"".as_slice()));

    let second = queue.put(&meta, b"");
    assert!(!second.wrote);
    assert_eq!(second.handle, first.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(first.handle), Some(b"".as_slice()));
}

#[test]
fn an_empty_body_fits_when_free_equals_the_reserve() {
    let mut queue = UploadQueue::default();
    let empty = PutMeta {
        name: "a.jpg".to_string(),
        size: 0,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let accepted = queue
        .put_leaving_reserve(&empty, b"", 200, 200)
        .expect("accepted");
    assert!(accepted.wrote);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(accepted.handle), Some(b"".as_slice()));

    let byte = PutMeta {
        name: "b.jpg".to_string(),
        size: 1,
        sha256: "b".to_string(),
        ..empty
    };
    assert!(queue.put_leaving_reserve(&byte, b"x", 200, 200).is_none());
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(accepted.handle), Some(b"".as_slice()));
}

#[test]
fn one_byte_fits_when_free_is_one_above_the_reserve() {
    let mut queue = UploadQueue::default();
    let at_reserve = PutMeta {
        name: "a.jpg".to_string(),
        size: 1,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let body = b"x";
    assert!(queue
        .put_leaving_reserve(&at_reserve, body, 200, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 0);

    let one_above = PutMeta {
        name: "b.jpg".to_string(),
        size: 1,
        sha256: "b".to_string(),
        ..at_reserve
    };
    let accepted = queue
        .put_leaving_reserve(&one_above, body, 201, 200)
        .expect("accepted");
    assert!(accepted.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(accepted.handle), Some(body.as_slice()));
}

#[test]
fn a_queued_byte_uses_the_extra_room() {
    let mut queue = UploadQueue::default();
    let first = PutMeta {
        name: "a.jpg".to_string(),
        size: 1,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let first_body = b"x";
    let stored = queue
        .put_leaving_reserve(&first, first_body, 201, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));

    let second = PutMeta {
        name: "b.jpg".to_string(),
        size: 1,
        sha256: "b".to_string(),
        ..first
    };
    let second_body = b"y";
    assert!(queue
        .put_leaving_reserve(&second, second_body, 201, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));

    queue.cancel(stored.handle);
    let accepted = queue
        .put_leaving_reserve(&second, second_body, 201, 200)
        .expect("accepted");
    assert!(accepted.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(accepted.handle), Some(second_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);
}

#[test]
fn two_bytes_of_slack_hold_two_one_byte_bodies() {
    let mut queue = UploadQueue::default();
    let first = PutMeta {
        name: "a.jpg".to_string(),
        size: 1,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let first_body = b"x";
    let stored = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));

    let second = PutMeta {
        name: "b.jpg".to_string(),
        size: 1,
        sha256: "b".to_string(),
        ..first.clone()
    };
    let second_body = b"y";
    let accepted = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(accepted.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(accepted.handle), Some(second_body.as_slice()));
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));

    let third = PutMeta {
        name: "c.jpg".to_string(),
        size: 1,
        sha256: "c".to_string(),
        ..first
    };
    assert!(queue.put_leaving_reserve(&third, b"z", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(accepted.handle), Some(second_body.as_slice()));
}

#[test]
fn canceling_one_queued_byte_frees_room_for_another() {
    let mut queue = UploadQueue::default();
    let first = PutMeta {
        name: "a.jpg".to_string(),
        size: 1,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let first_body = b"x";
    let stored = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));

    let second = PutMeta {
        name: "b.jpg".to_string(),
        size: 1,
        sha256: "b".to_string(),
        ..first.clone()
    };
    let second_body = b"y";
    let kept = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(kept.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(kept.handle), Some(second_body.as_slice()));
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));

    let third = PutMeta {
        name: "c.jpg".to_string(),
        size: 1,
        sha256: "c".to_string(),
        ..first
    };
    let third_body = b"z";
    assert!(queue
        .put_leaving_reserve(&third, third_body, 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(kept.handle), Some(second_body.as_slice()));

    queue.cancel(stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(stored.handle), None);
    assert_eq!(queue.body(kept.handle), Some(second_body.as_slice()));

    let accepted = queue
        .put_leaving_reserve(&third, third_body, 202, 200)
        .expect("accepted");
    assert!(accepted.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(kept.handle), Some(second_body.as_slice()));
    assert_eq!(queue.body(accepted.handle), Some(third_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);
}

#[test]
fn pausing_one_queued_byte_does_not_free_room_for_another() {
    let mut queue = UploadQueue::default();
    let first = PutMeta {
        name: "a.jpg".to_string(),
        size: 1,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let first_body = b"x";
    let stored = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);

    let second = PutMeta {
        name: "b.jpg".to_string(),
        size: 1,
        sha256: "b".to_string(),
        ..first.clone()
    };
    let second_body = b"y";
    let kept = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(kept.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(kept.handle), Some(second_body.as_slice()));

    let third = PutMeta {
        name: "c.jpg".to_string(),
        size: 1,
        sha256: "c".to_string(),
        ..first
    };
    let third_body = b"z";
    assert!(queue
        .put_leaving_reserve(&third, third_body, 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);

    queue.pause();
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(kept.handle), Some(second_body.as_slice()));

    assert!(queue
        .put_leaving_reserve(&third, third_body, 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(kept.handle), Some(second_body.as_slice()));
}

#[test]
fn canceling_one_queued_byte_while_paused_frees_room_for_another() {
    let mut queue = UploadQueue::default();
    let first = PutMeta {
        name: "a.jpg".to_string(),
        size: 1,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let first_body = b"x";
    let stored = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);

    let second = PutMeta {
        name: "b.jpg".to_string(),
        size: 1,
        sha256: "b".to_string(),
        ..first.clone()
    };
    let second_body = b"y";
    let kept = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(kept.wrote);
    assert_eq!(queue.queued_bytes(), 2);

    let third = PutMeta {
        name: "c.jpg".to_string(),
        size: 1,
        sha256: "c".to_string(),
        ..first
    };
    let third_body = b"z";
    assert!(queue
        .put_leaving_reserve(&third, third_body, 202, 200)
        .is_none());

    queue.pause();
    assert_eq!(queue.queued_bytes(), 2);
    assert!(queue
        .put_leaving_reserve(&third, third_body, 202, 200)
        .is_none());

    queue.cancel(stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(stored.handle), None);
    assert_eq!(queue.body(kept.handle), Some(second_body.as_slice()));

    queue.resume();
    let accepted = queue
        .put_leaving_reserve(&third, third_body, 202, 200)
        .expect("accepted");
    assert!(accepted.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(kept.handle), Some(second_body.as_slice()));
    assert_eq!(queue.body(accepted.handle), Some(third_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);
}

#[test]
fn a_paused_queue_still_refuses_a_put_that_would_fit() {
    let mut queue = UploadQueue::default();
    let first = PutMeta {
        name: "a.jpg".to_string(),
        size: 1,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let first_body = b"x";
    let stored = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);

    let second = PutMeta {
        name: "b.jpg".to_string(),
        size: 1,
        sha256: "b".to_string(),
        ..first.clone()
    };
    let second_body = b"y";
    let kept = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(kept.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(kept.handle), Some(second_body.as_slice()));

    let third = PutMeta {
        name: "c.jpg".to_string(),
        size: 1,
        sha256: "c".to_string(),
        ..first
    };
    let third_body = b"z";
    assert!(queue
        .put_leaving_reserve(&third, third_body, 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);

    queue.pause();
    queue.cancel(stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(stored.handle), None);
    assert_eq!(queue.body(kept.handle), Some(second_body.as_slice()));

    assert!(queue
        .put_leaving_reserve(&third, third_body, 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(stored.handle), None);
    assert_eq!(queue.body(kept.handle), Some(second_body.as_slice()));

    queue.resume();
    let accepted = queue
        .put_leaving_reserve(&third, third_body, 202, 200)
        .expect("accepted");
    assert!(accepted.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(kept.handle), Some(second_body.as_slice()));
    assert_eq!(queue.body(accepted.handle), Some(third_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);
}

#[test]
fn canceling_the_second_queued_byte_frees_room_for_another() {
    let mut queue = UploadQueue::default();
    let first = PutMeta {
        name: "a.jpg".to_string(),
        size: 1,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let first_body = b"x";
    let stored = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));

    let second = PutMeta {
        name: "b.jpg".to_string(),
        size: 1,
        sha256: "b".to_string(),
        ..first.clone()
    };
    let second_body = b"y";
    let queued = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(queued.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(queued.handle), Some(second_body.as_slice()));
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));

    let third = PutMeta {
        name: "c.jpg".to_string(),
        size: 1,
        sha256: "c".to_string(),
        ..first
    };
    let third_body = b"z";
    assert!(queue
        .put_leaving_reserve(&third, third_body, 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(queued.handle), Some(second_body.as_slice()));

    queue.cancel(queued.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(queued.handle), None);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));

    let accepted = queue
        .put_leaving_reserve(&third, third_body, 202, 200)
        .expect("accepted");
    assert!(accepted.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(accepted.handle), Some(third_body.as_slice()));
    assert_eq!(queue.body(queued.handle), None);
}

#[test]
fn canceling_the_same_queued_byte_twice_keeps_the_other() {
    let mut queue = UploadQueue::default();
    let first = PutMeta {
        name: "a.jpg".to_string(),
        size: 1,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let first_body = b"x";
    let stored = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));

    let second = PutMeta {
        name: "b.jpg".to_string(),
        size: 1,
        sha256: "b".to_string(),
        ..first.clone()
    };
    let second_body = b"y";
    let queued = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(queued.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(queued.handle), Some(second_body.as_slice()));
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));

    let third = PutMeta {
        name: "c.jpg".to_string(),
        size: 1,
        sha256: "c".to_string(),
        ..first
    };
    let third_body = b"z";
    assert!(queue
        .put_leaving_reserve(&third, third_body, 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(queued.handle), Some(second_body.as_slice()));

    queue.cancel(queued.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(queued.handle), None);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));

    queue.cancel(queued.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(queued.handle), None);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));

    let accepted = queue
        .put_leaving_reserve(&third, third_body, 202, 200)
        .expect("accepted");
    assert!(accepted.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(accepted.handle), Some(third_body.as_slice()));
    assert_eq!(queue.body(queued.handle), None);
}

#[test]
fn canceling_both_queued_bytes_frees_the_whole_slack() {
    let mut queue = UploadQueue::default();
    let first = PutMeta {
        name: "a.jpg".to_string(),
        size: 1,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let first_body = b"x";
    let stored = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);

    let second = PutMeta {
        name: "b.jpg".to_string(),
        size: 1,
        sha256: "b".to_string(),
        ..first.clone()
    };
    let second_body = b"y";
    let queued = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(queued.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(queued.handle), Some(second_body.as_slice()));

    let third = PutMeta {
        name: "c.jpg".to_string(),
        size: 1,
        sha256: "c".to_string(),
        ..first.clone()
    };
    let third_body = b"z";
    assert!(queue
        .put_leaving_reserve(&third, third_body, 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);

    queue.cancel(stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(stored.handle), None);
    assert_eq!(queue.body(queued.handle), Some(second_body.as_slice()));

    queue.cancel(queued.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(stored.handle), None);
    assert_eq!(queue.body(queued.handle), None);

    let accepted = queue
        .put_leaving_reserve(&third, third_body, 202, 200)
        .expect("accepted");
    assert!(accepted.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(accepted.handle), Some(third_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);
    assert_eq!(queue.body(queued.handle), None);

    let fourth = PutMeta {
        name: "d.jpg".to_string(),
        size: 1,
        sha256: "d".to_string(),
        ..first.clone()
    };
    let fourth_body = b"w";
    let next = queue
        .put_leaving_reserve(&fourth, fourth_body, 202, 200)
        .expect("accepted");
    assert!(next.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(accepted.handle), Some(third_body.as_slice()));
    assert_eq!(queue.body(next.handle), Some(fourth_body.as_slice()));

    let fifth = PutMeta {
        name: "e.jpg".to_string(),
        size: 1,
        sha256: "e".to_string(),
        ..first
    };
    assert!(queue
        .put_leaving_reserve(&fifth, b"v", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(accepted.handle), Some(third_body.as_slice()));
    assert_eq!(queue.body(next.handle), Some(fourth_body.as_slice()));
}

#[test]
fn a_paused_empty_queue_still_refuses_a_one_byte_put() {
    let mut queue = UploadQueue::default();
    let first = PutMeta {
        name: "a.jpg".to_string(),
        size: 1,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let first_body = b"x";
    let stored = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));

    let second = PutMeta {
        name: "b.jpg".to_string(),
        size: 1,
        sha256: "b".to_string(),
        ..first.clone()
    };
    let second_body = b"y";
    let queued = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(queued.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(queued.handle), Some(second_body.as_slice()));

    queue.cancel(stored.handle);
    queue.cancel(queued.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(stored.handle), None);
    assert_eq!(queue.body(queued.handle), None);

    queue.pause();
    let third = PutMeta {
        name: "c.jpg".to_string(),
        size: 1,
        sha256: "c".to_string(),
        ..first
    };
    let third_body = b"z";
    assert!(queue
        .put_leaving_reserve(&third, third_body, 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(stored.handle), None);
    assert_eq!(queue.body(queued.handle), None);

    queue.resume();
    let accepted = queue
        .put_leaving_reserve(&third, third_body, 202, 200)
        .expect("accepted");
    assert!(accepted.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(accepted.handle), Some(third_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);
    assert_eq!(queue.body(queued.handle), None);
}

#[test]
fn resume_restores_both_bytes_of_slack_after_a_paused_empty_queue_refuses_a_put() {
    let mut queue = UploadQueue::default();
    let first = PutMeta {
        name: "a.jpg".to_string(),
        size: 1,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let first_body = b"x";
    let stored = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));

    let second = PutMeta {
        name: "b.jpg".to_string(),
        size: 1,
        sha256: "b".to_string(),
        ..first.clone()
    };
    let second_body = b"y";
    let queued = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(queued.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(queued.handle), Some(second_body.as_slice()));

    queue.cancel(stored.handle);
    queue.cancel(queued.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(stored.handle), None);
    assert_eq!(queue.body(queued.handle), None);

    queue.pause();
    let third = PutMeta {
        name: "c.jpg".to_string(),
        size: 1,
        sha256: "c".to_string(),
        ..first.clone()
    };
    let third_body = b"z";
    assert!(queue
        .put_leaving_reserve(&third, third_body, 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(stored.handle), None);
    assert_eq!(queue.body(queued.handle), None);

    queue.resume();
    let accepted = queue
        .put_leaving_reserve(&third, third_body, 202, 200)
        .expect("accepted");
    assert!(accepted.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(accepted.handle), Some(third_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);
    assert_eq!(queue.body(queued.handle), None);

    let fourth = PutMeta {
        name: "d.jpg".to_string(),
        size: 1,
        sha256: "d".to_string(),
        ..first.clone()
    };
    let fourth_body = b"w";
    let next = queue
        .put_leaving_reserve(&fourth, fourth_body, 202, 200)
        .expect("accepted");
    assert!(next.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(accepted.handle), Some(third_body.as_slice()));
    assert_eq!(queue.body(next.handle), Some(fourth_body.as_slice()));

    let fifth = PutMeta {
        name: "e.jpg".to_string(),
        size: 1,
        sha256: "e".to_string(),
        ..first
    };
    assert!(queue
        .put_leaving_reserve(&fifth, b"v", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(accepted.handle), Some(third_body.as_slice()));
    assert_eq!(queue.body(next.handle), Some(fourth_body.as_slice()));
}

#[test]
fn one_two_byte_body_fills_the_two_byte_slack() {
    let mut queue = UploadQueue::default();
    let two = PutMeta {
        name: "a.jpg".to_string(),
        size: 2,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let two_body = b"xy";
    let stored = queue
        .put_leaving_reserve(&two, two_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(two_body.as_slice()));

    let one = PutMeta {
        name: "b.jpg".to_string(),
        size: 1,
        sha256: "b".to_string(),
        ..two
    };
    assert!(queue.put_leaving_reserve(&one, b"z", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(two_body.as_slice()));
}

#[test]
fn a_three_byte_body_does_not_fit_in_two_bytes_of_slack() {
    let mut queue = UploadQueue::default();
    let three = PutMeta {
        name: "a.jpg".to_string(),
        size: 3,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let three_body = b"xyz";
    assert!(queue
        .put_leaving_reserve(&three, three_body, 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 0);

    let one = PutMeta {
        name: "b.jpg".to_string(),
        size: 1,
        sha256: "b".to_string(),
        ..three
    };
    let one_body = b"w";
    let accepted = queue
        .put_leaving_reserve(&one, one_body, 202, 200)
        .expect("accepted");
    assert!(accepted.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(accepted.handle), Some(one_body.as_slice()));
}

#[test]
fn a_declared_size_of_three_does_not_block_a_one_byte_body() {
    let mut queue = UploadQueue::default();
    let declared = PutMeta {
        name: "a.jpg".to_string(),
        size: 3,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let one_byte = b"x";
    let stored = queue
        .put_leaving_reserve(&declared, one_byte, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(stored.handle), Some(one_byte.as_slice()));

    let next = PutMeta {
        name: "b.jpg".to_string(),
        size: 1,
        sha256: "b".to_string(),
        ..declared
    };
    let next_byte = b"y";
    let accepted = queue
        .put_leaving_reserve(&next, next_byte, 202, 200)
        .expect("accepted");
    assert!(accepted.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(one_byte.as_slice()));
    assert_eq!(queue.body(accepted.handle), Some(next_byte.as_slice()));
}

#[test]
fn a_one_byte_declared_size_does_not_let_a_three_byte_body_in() {
    let mut queue = UploadQueue::default();
    let declared = PutMeta {
        name: "a.jpg".to_string(),
        size: 1,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let three_byte = b"xyz";
    assert!(queue
        .put_leaving_reserve(&declared, three_byte, 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 0);

    let next = PutMeta {
        name: "b.jpg".to_string(),
        size: 1,
        sha256: "b".to_string(),
        ..declared
    };
    let one_byte = b"w";
    let accepted = queue
        .put_leaving_reserve(&next, one_byte, 202, 200)
        .expect("accepted");
    assert!(accepted.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(accepted.handle), Some(one_byte.as_slice()));
}

#[test]
fn an_empty_body_does_not_use_the_two_byte_slack() {
    let mut queue = UploadQueue::default();
    let empty = PutMeta {
        name: "a.jpg".to_string(),
        size: 1,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let stored = queue
        .put_leaving_reserve(&empty, b"", 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(stored.handle), Some(b"".as_slice()));

    let first = PutMeta {
        name: "b.jpg".to_string(),
        size: 1,
        sha256: "b".to_string(),
        ..empty.clone()
    };
    let first_body = b"x";
    let first_stored = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), Some(b"".as_slice()));

    let second = PutMeta {
        name: "c.jpg".to_string(),
        size: 1,
        sha256: "c".to_string(),
        ..empty.clone()
    };
    let second_body = b"y";
    let second_stored = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), Some(b"".as_slice()));

    let third = PutMeta {
        name: "d.jpg".to_string(),
        size: 1,
        sha256: "d".to_string(),
        ..empty
    };
    assert!(queue.put_leaving_reserve(&third, b"z", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
}

#[test]
fn canceling_an_empty_body_does_not_free_a_byte() {
    let mut queue = UploadQueue::default();
    let empty = PutMeta {
        name: "a.jpg".to_string(),
        size: 1,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let stored = queue
        .put_leaving_reserve(&empty, b"", 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(stored.handle), Some(b"".as_slice()));

    let first = PutMeta {
        name: "b.jpg".to_string(),
        size: 1,
        sha256: "b".to_string(),
        ..empty.clone()
    };
    let first_body = b"x";
    let first_stored = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), Some(b"".as_slice()));

    let second = PutMeta {
        name: "c.jpg".to_string(),
        size: 1,
        sha256: "c".to_string(),
        ..empty.clone()
    };
    let second_body = b"y";
    let second_stored = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), Some(b"".as_slice()));

    let third = PutMeta {
        name: "d.jpg".to_string(),
        size: 1,
        sha256: "d".to_string(),
        ..empty
    };
    let third_body = b"z";
    assert!(queue
        .put_leaving_reserve(&third, third_body, 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );

    queue.cancel(stored.handle);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );

    assert!(queue
        .put_leaving_reserve(&third, third_body, 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
}

#[test]
fn two_empty_bodies_still_do_not_use_the_two_byte_slack() {
    let mut queue = UploadQueue::default();
    let first_empty = PutMeta {
        name: "a.jpg".to_string(),
        size: 1,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let first_stored = queue
        .put_leaving_reserve(&first_empty, b"", 202, 200)
        .expect("accepted");
    assert!(first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));

    let second_empty = PutMeta {
        name: "b.jpg".to_string(),
        size: 1,
        sha256: "b".to_string(),
        ..first_empty.clone()
    };
    let second_stored = queue
        .put_leaving_reserve(&second_empty, b"", 202, 200)
        .expect("accepted");
    assert!(second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));

    let first = PutMeta {
        name: "c.jpg".to_string(),
        size: 1,
        sha256: "c".to_string(),
        ..first_empty.clone()
    };
    let first_body = b"x";
    let first_byte = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(first_byte.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_byte.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));

    let second = PutMeta {
        name: "d.jpg".to_string(),
        size: 1,
        sha256: "d".to_string(),
        ..first_empty.clone()
    };
    let second_body = b"y";
    let second_byte = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(second_byte.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(second_byte.handle), Some(second_body.as_slice()));
    assert_eq!(queue.body(first_byte.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));

    let third = PutMeta {
        name: "e.jpg".to_string(),
        size: 1,
        sha256: "e".to_string(),
        ..first_empty
    };
    assert!(queue.put_leaving_reserve(&third, b"z", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(first_byte.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(second_byte.handle), Some(second_body.as_slice()));
}

#[test]
fn canceling_one_byte_frees_one_byte_beside_two_empty_bodies() {
    let mut queue = UploadQueue::default();
    let first_empty = PutMeta {
        name: "a.jpg".to_string(),
        size: 1,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let first_stored = queue
        .put_leaving_reserve(&first_empty, b"", 202, 200)
        .expect("accepted");
    assert!(first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));

    let second_empty = PutMeta {
        name: "b.jpg".to_string(),
        size: 1,
        sha256: "b".to_string(),
        ..first_empty.clone()
    };
    let second_stored = queue
        .put_leaving_reserve(&second_empty, b"", 202, 200)
        .expect("accepted");
    assert!(second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));

    let first = PutMeta {
        name: "c.jpg".to_string(),
        size: 1,
        sha256: "c".to_string(),
        ..first_empty.clone()
    };
    let first_body = b"x";
    let first_byte = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(first_byte.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_byte.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));

    let second = PutMeta {
        name: "d.jpg".to_string(),
        size: 1,
        sha256: "d".to_string(),
        ..first_empty.clone()
    };
    let second_body = b"y";
    let second_byte = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(second_byte.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(second_byte.handle), Some(second_body.as_slice()));
    assert_eq!(queue.body(first_byte.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));

    let third = PutMeta {
        name: "e.jpg".to_string(),
        size: 1,
        sha256: "e".to_string(),
        ..first_empty
    };
    let third_body = b"z";
    assert!(queue
        .put_leaving_reserve(&third, third_body, 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(first_byte.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(second_byte.handle), Some(second_body.as_slice()));

    queue.cancel(first_byte.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_byte.handle), None);
    assert_eq!(queue.body(second_byte.handle), Some(second_body.as_slice()));
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));

    let accepted = queue
        .put_leaving_reserve(&third, third_body, 202, 200)
        .expect("accepted");
    assert!(accepted.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(first_byte.handle), None);
    assert_eq!(queue.body(second_byte.handle), Some(second_body.as_slice()));
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(accepted.handle), Some(third_body.as_slice()));
}

#[test]
fn canceling_both_bytes_leaves_the_two_empty_bodies() {
    let mut queue = UploadQueue::default();
    let first_empty = PutMeta {
        name: "a.jpg".to_string(),
        size: 1,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let first_stored = queue
        .put_leaving_reserve(&first_empty, b"", 202, 200)
        .expect("accepted");
    assert!(first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));

    let second_empty = PutMeta {
        name: "b.jpg".to_string(),
        size: 1,
        sha256: "b".to_string(),
        ..first_empty.clone()
    };
    let second_stored = queue
        .put_leaving_reserve(&second_empty, b"", 202, 200)
        .expect("accepted");
    assert!(second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));

    let first = PutMeta {
        name: "c.jpg".to_string(),
        size: 1,
        sha256: "c".to_string(),
        ..first_empty.clone()
    };
    let first_body = b"x";
    let first_byte = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(first_byte.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_byte.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));

    let second = PutMeta {
        name: "d.jpg".to_string(),
        size: 1,
        sha256: "d".to_string(),
        ..first_empty.clone()
    };
    let second_body = b"y";
    let second_byte = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(second_byte.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(second_byte.handle), Some(second_body.as_slice()));
    assert_eq!(queue.body(first_byte.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));

    queue.cancel(first_byte.handle);
    queue.cancel(second_byte.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(first_byte.handle), None);
    assert_eq!(queue.body(second_byte.handle), None);
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));

    let third = PutMeta {
        name: "e.jpg".to_string(),
        size: 1,
        sha256: "e".to_string(),
        ..first_empty.clone()
    };
    let third_body = b"z";
    let accepted = queue
        .put_leaving_reserve(&third, third_body, 202, 200)
        .expect("accepted");
    assert!(accepted.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(accepted.handle), Some(third_body.as_slice()));
    assert_eq!(queue.body(first_byte.handle), None);
    assert_eq!(queue.body(second_byte.handle), None);
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));

    let fourth = PutMeta {
        name: "f.jpg".to_string(),
        size: 1,
        sha256: "f".to_string(),
        ..first_empty.clone()
    };
    let fourth_body = b"w";
    let next = queue
        .put_leaving_reserve(&fourth, fourth_body, 202, 200)
        .expect("accepted");
    assert!(next.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(next.handle), Some(fourth_body.as_slice()));
    assert_eq!(queue.body(accepted.handle), Some(third_body.as_slice()));
    assert_eq!(queue.body(first_byte.handle), None);
    assert_eq!(queue.body(second_byte.handle), None);
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));

    let fifth = PutMeta {
        name: "g.jpg".to_string(),
        size: 1,
        sha256: "g".to_string(),
        ..first_empty
    };
    assert!(queue.put_leaving_reserve(&fifth, b"v", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(accepted.handle), Some(third_body.as_slice()));
    assert_eq!(queue.body(next.handle), Some(fourth_body.as_slice()));
    assert_eq!(queue.body(first_byte.handle), None);
    assert_eq!(queue.body(second_byte.handle), None);
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));
}

#[test]
fn a_three_byte_body_is_refused_beside_two_empties_then_a_two_byte_body_fills_the_slack() {
    let mut queue = UploadQueue::default();
    let first_empty = PutMeta {
        name: "a.jpg".to_string(),
        size: 1,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let first_stored = queue
        .put_leaving_reserve(&first_empty, b"", 202, 200)
        .expect("accepted");
    assert!(first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));

    let second_empty = PutMeta {
        name: "b.jpg".to_string(),
        size: 1,
        sha256: "b".to_string(),
        ..first_empty.clone()
    };
    let second_stored = queue
        .put_leaving_reserve(&second_empty, b"", 202, 200)
        .expect("accepted");
    assert!(second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));

    let three = PutMeta {
        name: "c.jpg".to_string(),
        size: 1,
        sha256: "c".to_string(),
        ..first_empty.clone()
    };
    assert!(queue
        .put_leaving_reserve(&three, b"xyz", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));

    let two = PutMeta {
        name: "d.jpg".to_string(),
        size: 1,
        sha256: "d".to_string(),
        ..first_empty
    };
    let two_body = b"xy";
    let accepted = queue
        .put_leaving_reserve(&two, two_body, 202, 200)
        .expect("accepted");
    assert!(accepted.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(accepted.handle), Some(two_body.as_slice()));
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));
}

#[test]
fn canceling_a_two_byte_body_frees_both_bytes_while_two_empty_bodies_stay() {
    let mut queue = UploadQueue::default();
    let first_empty = PutMeta {
        name: "a.jpg".to_string(),
        size: 1,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let first_stored = queue
        .put_leaving_reserve(&first_empty, b"", 202, 200)
        .expect("accepted");
    assert!(first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));

    let second_empty = PutMeta {
        name: "b.jpg".to_string(),
        size: 1,
        sha256: "b".to_string(),
        ..first_empty.clone()
    };
    let second_stored = queue
        .put_leaving_reserve(&second_empty, b"", 202, 200)
        .expect("accepted");
    assert!(second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));

    let two = PutMeta {
        name: "c.jpg".to_string(),
        size: 1,
        sha256: "c".to_string(),
        ..first_empty.clone()
    };
    let two_body = b"xy";
    let stored = queue
        .put_leaving_reserve(&two, two_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(two_body.as_slice()));
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));

    queue.cancel(stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));

    let next = PutMeta {
        name: "d.jpg".to_string(),
        size: 1,
        sha256: "d".to_string(),
        ..first_empty
    };
    let next_body = b"zw";
    let accepted = queue
        .put_leaving_reserve(&next, next_body, 202, 200)
        .expect("accepted");
    assert!(accepted.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(accepted.handle), Some(next_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));
}

#[test]
fn a_one_byte_body_is_refused_after_a_two_byte_body_fills_the_slack_beside_two_empty_bodies() {
    let mut queue = UploadQueue::default();
    let first_empty = PutMeta {
        name: "a.jpg".to_string(),
        size: 1,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let first_stored = queue
        .put_leaving_reserve(&first_empty, b"", 202, 200)
        .expect("accepted");
    assert!(first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));

    let second_empty = PutMeta {
        name: "b.jpg".to_string(),
        size: 1,
        sha256: "b".to_string(),
        ..first_empty.clone()
    };
    let second_stored = queue
        .put_leaving_reserve(&second_empty, b"", 202, 200)
        .expect("accepted");
    assert!(second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));

    let two = PutMeta {
        name: "c.jpg".to_string(),
        size: 1,
        sha256: "c".to_string(),
        ..first_empty.clone()
    };
    let two_body = b"xy";
    let stored = queue
        .put_leaving_reserve(&two, two_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(two_body.as_slice()));
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));

    let one = PutMeta {
        name: "d.jpg".to_string(),
        size: 1,
        sha256: "d".to_string(),
        ..first_empty
    };
    assert!(queue.put_leaving_reserve(&one, b"z", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(two_body.as_slice()));
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));
}

#[test]
fn an_empty_body_is_still_accepted_after_a_two_byte_body_fills_the_slack() {
    let mut queue = UploadQueue::default();
    let first_empty = PutMeta {
        name: "a.jpg".to_string(),
        size: 1,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let first_stored = queue
        .put_leaving_reserve(&first_empty, b"", 202, 200)
        .expect("accepted");
    assert!(first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));

    let second_empty = PutMeta {
        name: "b.jpg".to_string(),
        size: 1,
        sha256: "b".to_string(),
        ..first_empty.clone()
    };
    let second_stored = queue
        .put_leaving_reserve(&second_empty, b"", 202, 200)
        .expect("accepted");
    assert!(second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));

    let two = PutMeta {
        name: "c.jpg".to_string(),
        size: 1,
        sha256: "c".to_string(),
        ..first_empty.clone()
    };
    let two_body = b"xy";
    let stored = queue
        .put_leaving_reserve(&two, two_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(two_body.as_slice()));
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));

    let third_empty = PutMeta {
        name: "d.jpg".to_string(),
        size: 1,
        sha256: "d".to_string(),
        ..first_empty.clone()
    };
    let third_stored = queue
        .put_leaving_reserve(&third_empty, b"", 202, 200)
        .expect("accepted");
    assert!(third_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(third_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(stored.handle), Some(two_body.as_slice()));
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));

    let one = PutMeta {
        name: "e.jpg".to_string(),
        size: 1,
        sha256: "e".to_string(),
        ..first_empty
    };
    assert!(queue.put_leaving_reserve(&one, b"z", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(third_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(stored.handle), Some(two_body.as_slice()));
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));
}

#[test]
fn canceling_the_two_byte_body_leaves_three_empty_bodies() {
    let mut queue = UploadQueue::default();
    let first_empty = PutMeta {
        name: "a.jpg".to_string(),
        size: 1,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let first_stored = queue
        .put_leaving_reserve(&first_empty, b"", 202, 200)
        .expect("accepted");
    assert!(first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));

    let second_empty = PutMeta {
        name: "b.jpg".to_string(),
        size: 1,
        sha256: "b".to_string(),
        ..first_empty.clone()
    };
    let second_stored = queue
        .put_leaving_reserve(&second_empty, b"", 202, 200)
        .expect("accepted");
    assert!(second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));

    let two = PutMeta {
        name: "c.jpg".to_string(),
        size: 1,
        sha256: "c".to_string(),
        ..first_empty.clone()
    };
    let two_body = b"xy";
    let stored = queue
        .put_leaving_reserve(&two, two_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(two_body.as_slice()));
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));

    let third_empty = PutMeta {
        name: "d.jpg".to_string(),
        size: 1,
        sha256: "d".to_string(),
        ..first_empty.clone()
    };
    let third_stored = queue
        .put_leaving_reserve(&third_empty, b"", 202, 200)
        .expect("accepted");
    assert!(third_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(third_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(stored.handle), Some(two_body.as_slice()));
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));

    queue.cancel(stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(third_stored.handle), Some(b"".as_slice()));

    let one = PutMeta {
        name: "e.jpg".to_string(),
        size: 1,
        sha256: "e".to_string(),
        ..first_empty
    };
    let one_body = b"z";
    let accepted = queue
        .put_leaving_reserve(&one, one_body, 202, 200)
        .expect("accepted");
    assert!(accepted.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(accepted.handle), Some(one_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(third_stored.handle), Some(b"".as_slice()));
}

#[test]
fn two_one_byte_bodies_still_fill_the_slack_beside_three_empty_bodies() {
    let mut queue = UploadQueue::default();
    let first_empty = PutMeta {
        name: "a.jpg".to_string(),
        size: 1,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let first_stored = queue
        .put_leaving_reserve(&first_empty, b"", 202, 200)
        .expect("accepted");
    assert!(first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));

    let second_empty = PutMeta {
        name: "b.jpg".to_string(),
        size: 1,
        sha256: "b".to_string(),
        ..first_empty.clone()
    };
    let second_stored = queue
        .put_leaving_reserve(&second_empty, b"", 202, 200)
        .expect("accepted");
    assert!(second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));

    let third_empty = PutMeta {
        name: "c.jpg".to_string(),
        size: 1,
        sha256: "c".to_string(),
        ..first_empty.clone()
    };
    let third_stored = queue
        .put_leaving_reserve(&third_empty, b"", 202, 200)
        .expect("accepted");
    assert!(third_stored.wrote);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(third_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));

    let first = PutMeta {
        name: "d.jpg".to_string(),
        size: 1,
        sha256: "d".to_string(),
        ..first_empty.clone()
    };
    let first_body = b"x";
    let first_byte = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(first_byte.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_byte.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(third_stored.handle), Some(b"".as_slice()));

    let second = PutMeta {
        name: "e.jpg".to_string(),
        size: 1,
        sha256: "e".to_string(),
        ..first_empty.clone()
    };
    let second_body = b"y";
    let second_byte = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(second_byte.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(second_byte.handle), Some(second_body.as_slice()));
    assert_eq!(queue.body(first_byte.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(third_stored.handle), Some(b"".as_slice()));

    let third = PutMeta {
        name: "f.jpg".to_string(),
        size: 1,
        sha256: "f".to_string(),
        ..first_empty
    };
    assert!(queue.put_leaving_reserve(&third, b"z", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(third_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(first_byte.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(second_byte.handle), Some(second_body.as_slice()));
}

#[test]
fn canceling_one_byte_frees_one_byte_beside_three_empty_bodies() {
    let mut queue = UploadQueue::default();
    let first_empty = PutMeta {
        name: "a.jpg".to_string(),
        size: 1,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let first_stored = queue
        .put_leaving_reserve(&first_empty, b"", 202, 200)
        .expect("accepted");
    assert!(first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));

    let second_empty = PutMeta {
        name: "b.jpg".to_string(),
        size: 1,
        sha256: "b".to_string(),
        ..first_empty.clone()
    };
    let second_stored = queue
        .put_leaving_reserve(&second_empty, b"", 202, 200)
        .expect("accepted");
    assert!(second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));

    let third_empty = PutMeta {
        name: "c.jpg".to_string(),
        size: 1,
        sha256: "c".to_string(),
        ..first_empty.clone()
    };
    let third_stored = queue
        .put_leaving_reserve(&third_empty, b"", 202, 200)
        .expect("accepted");
    assert!(third_stored.wrote);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(third_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));

    let first = PutMeta {
        name: "d.jpg".to_string(),
        size: 1,
        sha256: "d".to_string(),
        ..first_empty.clone()
    };
    let first_body = b"x";
    let first_byte = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(first_byte.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_byte.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(third_stored.handle), Some(b"".as_slice()));

    let second = PutMeta {
        name: "e.jpg".to_string(),
        size: 1,
        sha256: "e".to_string(),
        ..first_empty.clone()
    };
    let second_body = b"y";
    let second_byte = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(second_byte.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(second_byte.handle), Some(second_body.as_slice()));
    assert_eq!(queue.body(first_byte.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(third_stored.handle), Some(b"".as_slice()));

    let third = PutMeta {
        name: "f.jpg".to_string(),
        size: 1,
        sha256: "f".to_string(),
        ..first_empty
    };
    let third_body = b"z";
    assert!(queue
        .put_leaving_reserve(&third, third_body, 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(third_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(first_byte.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(second_byte.handle), Some(second_body.as_slice()));

    queue.cancel(first_byte.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_byte.handle), None);
    assert_eq!(queue.body(second_byte.handle), Some(second_body.as_slice()));
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(third_stored.handle), Some(b"".as_slice()));

    let accepted = queue
        .put_leaving_reserve(&third, third_body, 202, 200)
        .expect("accepted");
    assert!(accepted.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(first_byte.handle), None);
    assert_eq!(queue.body(second_byte.handle), Some(second_body.as_slice()));
    assert_eq!(queue.body(first_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(second_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(third_stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(accepted.handle), Some(third_body.as_slice()));
}

#[test]
fn a_one_byte_body_with_meta_size_zero_still_uses_one_byte_of_slack() {
    let mut queue = UploadQueue::default();
    let first = PutMeta {
        name: "a.jpg".to_string(),
        size: 0,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let first_body = b"x";
    let stored = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));

    let second = PutMeta {
        name: "b.jpg".to_string(),
        size: 0,
        sha256: "b".to_string(),
        ..first.clone()
    };
    let second_body = b"y";
    let accepted = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(accepted.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(accepted.handle), Some(second_body.as_slice()));
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));

    let third = PutMeta {
        name: "c.jpg".to_string(),
        size: 0,
        sha256: "c".to_string(),
        ..first
    };
    assert!(queue.put_leaving_reserve(&third, b"z", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(accepted.handle), Some(second_body.as_slice()));
}

#[test]
fn canceling_a_zero_size_one_byte_body_frees_one_byte() {
    let mut queue = UploadQueue::default();
    let first = PutMeta {
        name: "a.jpg".to_string(),
        size: 0,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let first_body = b"x";
    let stored = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));

    let second = PutMeta {
        name: "b.jpg".to_string(),
        size: 0,
        sha256: "b".to_string(),
        ..first.clone()
    };
    let second_body = b"y";
    let kept = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(kept.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(kept.handle), Some(second_body.as_slice()));
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));

    let third = PutMeta {
        name: "c.jpg".to_string(),
        size: 0,
        sha256: "c".to_string(),
        ..first
    };
    let third_body = b"z";
    assert!(queue
        .put_leaving_reserve(&third, third_body, 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(kept.handle), Some(second_body.as_slice()));

    queue.cancel(stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(stored.handle), None);
    assert_eq!(queue.body(kept.handle), Some(second_body.as_slice()));

    let accepted = queue
        .put_leaving_reserve(&third, third_body, 202, 200)
        .expect("accepted");
    assert!(accepted.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(kept.handle), Some(second_body.as_slice()));
    assert_eq!(queue.body(accepted.handle), Some(third_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);
}

#[test]
fn an_empty_body_with_meta_size_zero_still_does_not_use_slack() {
    let mut queue = UploadQueue::default();
    let empty = PutMeta {
        name: "a.jpg".to_string(),
        size: 0,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let stored = queue
        .put_leaving_reserve(&empty, b"", 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(stored.handle), Some(b"".as_slice()));

    let first = PutMeta {
        name: "b.jpg".to_string(),
        size: 0,
        sha256: "b".to_string(),
        ..empty.clone()
    };
    let first_body = b"x";
    let first_stored = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), Some(b"".as_slice()));

    let second = PutMeta {
        name: "c.jpg".to_string(),
        size: 0,
        sha256: "c".to_string(),
        ..empty.clone()
    };
    let second_body = b"y";
    let second_stored = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), Some(b"".as_slice()));

    let third = PutMeta {
        name: "d.jpg".to_string(),
        size: 0,
        sha256: "d".to_string(),
        ..empty
    };
    assert!(queue.put_leaving_reserve(&third, b"z", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
}

#[test]
fn canceling_an_empty_zero_size_body_does_not_free_a_byte() {
    let mut queue = UploadQueue::default();
    let empty = PutMeta {
        name: "a.jpg".to_string(),
        size: 0,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let stored = queue
        .put_leaving_reserve(&empty, b"", 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(stored.handle), Some(b"".as_slice()));

    let first = PutMeta {
        name: "b.jpg".to_string(),
        size: 0,
        sha256: "b".to_string(),
        ..empty.clone()
    };
    let first_body = b"x";
    let first_stored = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), Some(b"".as_slice()));

    let second = PutMeta {
        name: "c.jpg".to_string(),
        size: 0,
        sha256: "c".to_string(),
        ..empty.clone()
    };
    let second_body = b"y";
    let second_stored = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), Some(b"".as_slice()));

    let third = PutMeta {
        name: "d.jpg".to_string(),
        size: 0,
        sha256: "d".to_string(),
        ..empty
    };
    let third_body = b"z";
    assert!(queue
        .put_leaving_reserve(&third, third_body, 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(b"".as_slice()));
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );

    queue.cancel(stored.handle);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );

    assert!(queue
        .put_leaving_reserve(&third, third_body, 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
}

#[test]
fn a_two_byte_body_with_meta_size_zero_uses_two_bytes_of_slack() {
    let mut queue = UploadQueue::default();
    let two = PutMeta {
        name: "a.jpg".to_string(),
        size: 0,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let two_body = b"xy";
    let stored = queue
        .put_leaving_reserve(&two, two_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(two_body.as_slice()));

    let one = PutMeta {
        name: "b.jpg".to_string(),
        size: 0,
        sha256: "b".to_string(),
        ..two
    };
    assert!(queue.put_leaving_reserve(&one, b"z", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(two_body.as_slice()));
}

#[test]
fn canceling_a_zero_size_two_byte_body_frees_both_bytes() {
    let mut queue = UploadQueue::default();
    let two = PutMeta {
        name: "a.jpg".to_string(),
        size: 0,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let two_body = b"xy";
    let stored = queue
        .put_leaving_reserve(&two, two_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(two_body.as_slice()));

    let one = PutMeta {
        name: "b.jpg".to_string(),
        size: 0,
        sha256: "b".to_string(),
        ..two
    };
    let one_body = b"z";
    assert!(queue
        .put_leaving_reserve(&one, one_body, 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(two_body.as_slice()));

    queue.cancel(stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(stored.handle), None);

    let accepted = queue
        .put_leaving_reserve(&one, one_body, 202, 200)
        .expect("accepted");
    assert!(accepted.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(accepted.handle), Some(one_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);
}

#[test]
fn two_one_byte_bodies_refill_the_slack_after_a_zero_size_two_byte_cancel() {
    let mut queue = UploadQueue::default();
    let two = PutMeta {
        name: "a.jpg".to_string(),
        size: 0,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let two_body = b"xy";
    let stored = queue
        .put_leaving_reserve(&two, two_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(two_body.as_slice()));

    queue.cancel(stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(stored.handle), None);

    let first = PutMeta {
        name: "b.jpg".to_string(),
        size: 0,
        sha256: "b".to_string(),
        ..two.clone()
    };
    let first_body = b"z";
    let first_stored = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let second = PutMeta {
        name: "c.jpg".to_string(),
        size: 0,
        sha256: "c".to_string(),
        ..two.clone()
    };
    let second_body = b"w";
    let second_stored = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let third = PutMeta {
        name: "d.jpg".to_string(),
        size: 0,
        sha256: "d".to_string(),
        ..two
    };
    assert!(queue.put_leaving_reserve(&third, b"v", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);
}

#[test]
fn one_byte_fits_again_after_canceling_one_refilled_zero_size_body() {
    let mut queue = UploadQueue::default();
    let two = PutMeta {
        name: "a.jpg".to_string(),
        size: 0,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let two_body = b"xy";
    let stored = queue
        .put_leaving_reserve(&two, two_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(two_body.as_slice()));

    queue.cancel(stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(stored.handle), None);

    let first = PutMeta {
        name: "b.jpg".to_string(),
        size: 0,
        sha256: "b".to_string(),
        ..two.clone()
    };
    let first_body = b"z";
    let first_stored = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let second = PutMeta {
        name: "c.jpg".to_string(),
        size: 0,
        sha256: "c".to_string(),
        ..two.clone()
    };
    let second_body = b"w";
    let second_stored = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let third = PutMeta {
        name: "d.jpg".to_string(),
        size: 0,
        sha256: "d".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&third, b"v", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(first_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    let fourth = PutMeta {
        name: "e.jpg".to_string(),
        size: 0,
        sha256: "e".to_string(),
        ..two.clone()
    };
    let fourth_body = b"u";
    let fourth_stored = queue
        .put_leaving_reserve(&fourth, fourth_body, 202, 200)
        .expect("accepted");
    assert!(fourth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifth = PutMeta {
        name: "f.jpg".to_string(),
        size: 0,
        sha256: "f".to_string(),
        ..two
    };
    assert!(queue.put_leaving_reserve(&fifth, b"t", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);
}

#[test]
fn a_two_byte_body_fits_again_after_canceling_both_refilled_zero_size_bodies() {
    let mut queue = UploadQueue::default();
    let two = PutMeta {
        name: "a.jpg".to_string(),
        size: 0,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let two_body = b"xy";
    let stored = queue
        .put_leaving_reserve(&two, two_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(two_body.as_slice()));

    queue.cancel(stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(stored.handle), None);

    let first = PutMeta {
        name: "b.jpg".to_string(),
        size: 0,
        sha256: "b".to_string(),
        ..two.clone()
    };
    let first_body = b"z";
    let first_stored = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let second = PutMeta {
        name: "c.jpg".to_string(),
        size: 0,
        sha256: "c".to_string(),
        ..two.clone()
    };
    let second_body = b"w";
    let second_stored = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let third = PutMeta {
        name: "d.jpg".to_string(),
        size: 0,
        sha256: "d".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&third, b"v", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(first_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    let fourth = PutMeta {
        name: "e.jpg".to_string(),
        size: 0,
        sha256: "e".to_string(),
        ..two.clone()
    };
    let fourth_body = b"u";
    let fourth_stored = queue
        .put_leaving_reserve(&fourth, fourth_body, 202, 200)
        .expect("accepted");
    assert!(fourth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifth = PutMeta {
        name: "f.jpg".to_string(),
        size: 0,
        sha256: "f".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&fifth, b"t", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(second_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(fourth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let sixth = PutMeta {
        name: "g.jpg".to_string(),
        size: 0,
        sha256: "g".to_string(),
        ..two.clone()
    };
    let sixth_body = b"sr";
    let sixth_stored = queue
        .put_leaving_reserve(&sixth, sixth_body, 202, 200)
        .expect("accepted");
    assert!(sixth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let seventh = PutMeta {
        name: "h.jpg".to_string(),
        size: 0,
        sha256: "h".to_string(),
        ..two
    };
    assert!(queue
        .put_leaving_reserve(&seventh, b"q", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);
}

#[test]
fn canceling_the_restored_zero_size_two_byte_body_frees_both_bytes() {
    let mut queue = UploadQueue::default();
    let two = PutMeta {
        name: "a.jpg".to_string(),
        size: 0,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let two_body = b"xy";
    let stored = queue
        .put_leaving_reserve(&two, two_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(two_body.as_slice()));

    queue.cancel(stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(stored.handle), None);

    let first = PutMeta {
        name: "b.jpg".to_string(),
        size: 0,
        sha256: "b".to_string(),
        ..two.clone()
    };
    let first_body = b"z";
    let first_stored = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let second = PutMeta {
        name: "c.jpg".to_string(),
        size: 0,
        sha256: "c".to_string(),
        ..two.clone()
    };
    let second_body = b"w";
    let second_stored = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let third = PutMeta {
        name: "d.jpg".to_string(),
        size: 0,
        sha256: "d".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&third, b"v", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(first_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    let fourth = PutMeta {
        name: "e.jpg".to_string(),
        size: 0,
        sha256: "e".to_string(),
        ..two.clone()
    };
    let fourth_body = b"u";
    let fourth_stored = queue
        .put_leaving_reserve(&fourth, fourth_body, 202, 200)
        .expect("accepted");
    assert!(fourth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifth = PutMeta {
        name: "f.jpg".to_string(),
        size: 0,
        sha256: "f".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&fifth, b"t", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(second_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(fourth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let sixth = PutMeta {
        name: "g.jpg".to_string(),
        size: 0,
        sha256: "g".to_string(),
        ..two.clone()
    };
    let sixth_body = b"sr";
    let sixth_stored = queue
        .put_leaving_reserve(&sixth, sixth_body, 202, 200)
        .expect("accepted");
    assert!(sixth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let seventh = PutMeta {
        name: "h.jpg".to_string(),
        size: 0,
        sha256: "h".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&seventh, b"q", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(sixth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eighth = PutMeta {
        name: "i.jpg".to_string(),
        size: 0,
        sha256: "i".to_string(),
        ..two
    };
    let eighth_body = b"p";
    let eighth_stored = queue
        .put_leaving_reserve(&eighth, eighth_body, 202, 200)
        .expect("accepted");
    assert!(eighth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);
}

#[test]
fn a_zero_size_two_byte_body_does_not_fit_in_the_last_byte_of_slack() {
    let mut queue = UploadQueue::default();
    let two = PutMeta {
        name: "a.jpg".to_string(),
        size: 0,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let two_body = b"xy";
    let stored = queue
        .put_leaving_reserve(&two, two_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(two_body.as_slice()));

    queue.cancel(stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(stored.handle), None);

    let first = PutMeta {
        name: "b.jpg".to_string(),
        size: 0,
        sha256: "b".to_string(),
        ..two.clone()
    };
    let first_body = b"z";
    let first_stored = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let second = PutMeta {
        name: "c.jpg".to_string(),
        size: 0,
        sha256: "c".to_string(),
        ..two.clone()
    };
    let second_body = b"w";
    let second_stored = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let third = PutMeta {
        name: "d.jpg".to_string(),
        size: 0,
        sha256: "d".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&third, b"v", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(first_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    let fourth = PutMeta {
        name: "e.jpg".to_string(),
        size: 0,
        sha256: "e".to_string(),
        ..two.clone()
    };
    let fourth_body = b"u";
    let fourth_stored = queue
        .put_leaving_reserve(&fourth, fourth_body, 202, 200)
        .expect("accepted");
    assert!(fourth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifth = PutMeta {
        name: "f.jpg".to_string(),
        size: 0,
        sha256: "f".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&fifth, b"t", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(second_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(fourth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let sixth = PutMeta {
        name: "g.jpg".to_string(),
        size: 0,
        sha256: "g".to_string(),
        ..two.clone()
    };
    let sixth_body = b"sr";
    let sixth_stored = queue
        .put_leaving_reserve(&sixth, sixth_body, 202, 200)
        .expect("accepted");
    assert!(sixth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let seventh = PutMeta {
        name: "h.jpg".to_string(),
        size: 0,
        sha256: "h".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&seventh, b"q", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(sixth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eighth = PutMeta {
        name: "i.jpg".to_string(),
        size: 0,
        sha256: "i".to_string(),
        ..two.clone()
    };
    let eighth_body = b"p";
    let eighth_stored = queue
        .put_leaving_reserve(&eighth, eighth_body, 202, 200)
        .expect("accepted");
    assert!(eighth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let ninth = PutMeta {
        name: "j.jpg".to_string(),
        size: 0,
        sha256: "j".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&ninth, b"nm", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let tenth = PutMeta {
        name: "k.jpg".to_string(),
        size: 0,
        sha256: "k".to_string(),
        ..two
    };
    let tenth_body = b"o";
    let tenth_stored = queue
        .put_leaving_reserve(&tenth, tenth_body, 202, 200)
        .expect("accepted");
    assert!(tenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);
}

#[test]
fn a_zero_size_one_byte_body_is_refused_once_the_last_byte_is_filled() {
    let mut queue = UploadQueue::default();
    let two = PutMeta {
        name: "a.jpg".to_string(),
        size: 0,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let two_body = b"xy";
    let stored = queue
        .put_leaving_reserve(&two, two_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(two_body.as_slice()));

    queue.cancel(stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(stored.handle), None);

    let first = PutMeta {
        name: "b.jpg".to_string(),
        size: 0,
        sha256: "b".to_string(),
        ..two.clone()
    };
    let first_body = b"z";
    let first_stored = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let second = PutMeta {
        name: "c.jpg".to_string(),
        size: 0,
        sha256: "c".to_string(),
        ..two.clone()
    };
    let second_body = b"w";
    let second_stored = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let third = PutMeta {
        name: "d.jpg".to_string(),
        size: 0,
        sha256: "d".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&third, b"v", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(first_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    let fourth = PutMeta {
        name: "e.jpg".to_string(),
        size: 0,
        sha256: "e".to_string(),
        ..two.clone()
    };
    let fourth_body = b"u";
    let fourth_stored = queue
        .put_leaving_reserve(&fourth, fourth_body, 202, 200)
        .expect("accepted");
    assert!(fourth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifth = PutMeta {
        name: "f.jpg".to_string(),
        size: 0,
        sha256: "f".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&fifth, b"t", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(second_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(fourth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let sixth = PutMeta {
        name: "g.jpg".to_string(),
        size: 0,
        sha256: "g".to_string(),
        ..two.clone()
    };
    let sixth_body = b"sr";
    let sixth_stored = queue
        .put_leaving_reserve(&sixth, sixth_body, 202, 200)
        .expect("accepted");
    assert!(sixth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let seventh = PutMeta {
        name: "h.jpg".to_string(),
        size: 0,
        sha256: "h".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&seventh, b"q", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(sixth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eighth = PutMeta {
        name: "i.jpg".to_string(),
        size: 0,
        sha256: "i".to_string(),
        ..two.clone()
    };
    let eighth_body = b"p";
    let eighth_stored = queue
        .put_leaving_reserve(&eighth, eighth_body, 202, 200)
        .expect("accepted");
    assert!(eighth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let ninth = PutMeta {
        name: "j.jpg".to_string(),
        size: 0,
        sha256: "j".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&ninth, b"nm", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let tenth = PutMeta {
        name: "k.jpg".to_string(),
        size: 0,
        sha256: "k".to_string(),
        ..two.clone()
    };
    let tenth_body = b"o";
    let tenth_stored = queue
        .put_leaving_reserve(&tenth, tenth_body, 202, 200)
        .expect("accepted");
    assert!(tenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eleventh = PutMeta {
        name: "l.jpg".to_string(),
        size: 0,
        sha256: "l".to_string(),
        ..two
    };
    assert!(queue
        .put_leaving_reserve(&eleventh, b"l", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);
}

#[test]
fn a_zero_size_two_byte_body_still_misses_after_the_filler_byte_is_canceled() {
    let mut queue = UploadQueue::default();
    let two = PutMeta {
        name: "a.jpg".to_string(),
        size: 0,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let two_body = b"xy";
    let stored = queue
        .put_leaving_reserve(&two, two_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(two_body.as_slice()));

    queue.cancel(stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(stored.handle), None);

    let first = PutMeta {
        name: "b.jpg".to_string(),
        size: 0,
        sha256: "b".to_string(),
        ..two.clone()
    };
    let first_body = b"z";
    let first_stored = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let second = PutMeta {
        name: "c.jpg".to_string(),
        size: 0,
        sha256: "c".to_string(),
        ..two.clone()
    };
    let second_body = b"w";
    let second_stored = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let third = PutMeta {
        name: "d.jpg".to_string(),
        size: 0,
        sha256: "d".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&third, b"v", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(first_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    let fourth = PutMeta {
        name: "e.jpg".to_string(),
        size: 0,
        sha256: "e".to_string(),
        ..two.clone()
    };
    let fourth_body = b"u";
    let fourth_stored = queue
        .put_leaving_reserve(&fourth, fourth_body, 202, 200)
        .expect("accepted");
    assert!(fourth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifth = PutMeta {
        name: "f.jpg".to_string(),
        size: 0,
        sha256: "f".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&fifth, b"t", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(second_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(fourth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let sixth = PutMeta {
        name: "g.jpg".to_string(),
        size: 0,
        sha256: "g".to_string(),
        ..two.clone()
    };
    let sixth_body = b"sr";
    let sixth_stored = queue
        .put_leaving_reserve(&sixth, sixth_body, 202, 200)
        .expect("accepted");
    assert!(sixth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let seventh = PutMeta {
        name: "h.jpg".to_string(),
        size: 0,
        sha256: "h".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&seventh, b"q", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(sixth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eighth = PutMeta {
        name: "i.jpg".to_string(),
        size: 0,
        sha256: "i".to_string(),
        ..two.clone()
    };
    let eighth_body = b"p";
    let eighth_stored = queue
        .put_leaving_reserve(&eighth, eighth_body, 202, 200)
        .expect("accepted");
    assert!(eighth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let ninth = PutMeta {
        name: "j.jpg".to_string(),
        size: 0,
        sha256: "j".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&ninth, b"nm", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let tenth = PutMeta {
        name: "k.jpg".to_string(),
        size: 0,
        sha256: "k".to_string(),
        ..two.clone()
    };
    let tenth_body = b"o";
    let tenth_stored = queue
        .put_leaving_reserve(&tenth, tenth_body, 202, 200)
        .expect("accepted");
    assert!(tenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eleventh = PutMeta {
        name: "l.jpg".to_string(),
        size: 0,
        sha256: "l".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&eleventh, b"l", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(tenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twelfth = PutMeta {
        name: "m.jpg".to_string(),
        size: 0,
        sha256: "m".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twelfth, b"kj", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirteenth = PutMeta {
        name: "n.jpg".to_string(),
        size: 0,
        sha256: "n".to_string(),
        ..two
    };
    let thirteenth_body = b"i";
    let thirteenth_stored = queue
        .put_leaving_reserve(&thirteenth, thirteenth_body, 202, 200)
        .expect("accepted");
    assert!(thirteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);
}

#[test]
fn a_zero_size_two_byte_body_still_misses_after_the_remaining_byte_is_canceled() {
    let mut queue = UploadQueue::default();
    let two = PutMeta {
        name: "a.jpg".to_string(),
        size: 0,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let two_body = b"xy";
    let stored = queue
        .put_leaving_reserve(&two, two_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(two_body.as_slice()));

    queue.cancel(stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(stored.handle), None);

    let first = PutMeta {
        name: "b.jpg".to_string(),
        size: 0,
        sha256: "b".to_string(),
        ..two.clone()
    };
    let first_body = b"z";
    let first_stored = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let second = PutMeta {
        name: "c.jpg".to_string(),
        size: 0,
        sha256: "c".to_string(),
        ..two.clone()
    };
    let second_body = b"w";
    let second_stored = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let third = PutMeta {
        name: "d.jpg".to_string(),
        size: 0,
        sha256: "d".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&third, b"v", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(first_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    let fourth = PutMeta {
        name: "e.jpg".to_string(),
        size: 0,
        sha256: "e".to_string(),
        ..two.clone()
    };
    let fourth_body = b"u";
    let fourth_stored = queue
        .put_leaving_reserve(&fourth, fourth_body, 202, 200)
        .expect("accepted");
    assert!(fourth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifth = PutMeta {
        name: "f.jpg".to_string(),
        size: 0,
        sha256: "f".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&fifth, b"t", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(second_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(fourth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let sixth = PutMeta {
        name: "g.jpg".to_string(),
        size: 0,
        sha256: "g".to_string(),
        ..two.clone()
    };
    let sixth_body = b"sr";
    let sixth_stored = queue
        .put_leaving_reserve(&sixth, sixth_body, 202, 200)
        .expect("accepted");
    assert!(sixth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let seventh = PutMeta {
        name: "h.jpg".to_string(),
        size: 0,
        sha256: "h".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&seventh, b"q", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(sixth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eighth = PutMeta {
        name: "i.jpg".to_string(),
        size: 0,
        sha256: "i".to_string(),
        ..two.clone()
    };
    let eighth_body = b"p";
    let eighth_stored = queue
        .put_leaving_reserve(&eighth, eighth_body, 202, 200)
        .expect("accepted");
    assert!(eighth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let ninth = PutMeta {
        name: "j.jpg".to_string(),
        size: 0,
        sha256: "j".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&ninth, b"nm", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let tenth = PutMeta {
        name: "k.jpg".to_string(),
        size: 0,
        sha256: "k".to_string(),
        ..two.clone()
    };
    let tenth_body = b"o";
    let tenth_stored = queue
        .put_leaving_reserve(&tenth, tenth_body, 202, 200)
        .expect("accepted");
    assert!(tenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eleventh = PutMeta {
        name: "l.jpg".to_string(),
        size: 0,
        sha256: "l".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&eleventh, b"l", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(tenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twelfth = PutMeta {
        name: "m.jpg".to_string(),
        size: 0,
        sha256: "m".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twelfth, b"kj", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirteenth = PutMeta {
        name: "n.jpg".to_string(),
        size: 0,
        sha256: "n".to_string(),
        ..two.clone()
    };
    let thirteenth_body = b"i";
    let thirteenth_stored = queue
        .put_leaving_reserve(&thirteenth, thirteenth_body, 202, 200)
        .expect("accepted");
    assert!(thirteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(eighth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fourteenth = PutMeta {
        name: "o.jpg".to_string(),
        size: 0,
        sha256: "o".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&fourteenth, b"hg", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifteenth = PutMeta {
        name: "p.jpg".to_string(),
        size: 0,
        sha256: "p".to_string(),
        ..two
    };
    let fifteenth_body = b"f";
    let fifteenth_stored = queue
        .put_leaving_reserve(&fifteenth, fifteenth_body, 202, 200)
        .expect("accepted");
    assert!(fifteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fifteenth_stored.handle),
        Some(fifteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);
}

#[test]
fn a_zero_size_two_byte_body_fits_again_after_both_remaining_bodies_are_canceled() {
    let mut queue = UploadQueue::default();
    let two = PutMeta {
        name: "a.jpg".to_string(),
        size: 0,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let two_body = b"xy";
    let stored = queue
        .put_leaving_reserve(&two, two_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(two_body.as_slice()));

    queue.cancel(stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(stored.handle), None);

    let first = PutMeta {
        name: "b.jpg".to_string(),
        size: 0,
        sha256: "b".to_string(),
        ..two.clone()
    };
    let first_body = b"z";
    let first_stored = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let second = PutMeta {
        name: "c.jpg".to_string(),
        size: 0,
        sha256: "c".to_string(),
        ..two.clone()
    };
    let second_body = b"w";
    let second_stored = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let third = PutMeta {
        name: "d.jpg".to_string(),
        size: 0,
        sha256: "d".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&third, b"v", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(first_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    let fourth = PutMeta {
        name: "e.jpg".to_string(),
        size: 0,
        sha256: "e".to_string(),
        ..two.clone()
    };
    let fourth_body = b"u";
    let fourth_stored = queue
        .put_leaving_reserve(&fourth, fourth_body, 202, 200)
        .expect("accepted");
    assert!(fourth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifth = PutMeta {
        name: "f.jpg".to_string(),
        size: 0,
        sha256: "f".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&fifth, b"t", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(second_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(fourth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let sixth = PutMeta {
        name: "g.jpg".to_string(),
        size: 0,
        sha256: "g".to_string(),
        ..two.clone()
    };
    let sixth_body = b"sr";
    let sixth_stored = queue
        .put_leaving_reserve(&sixth, sixth_body, 202, 200)
        .expect("accepted");
    assert!(sixth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let seventh = PutMeta {
        name: "h.jpg".to_string(),
        size: 0,
        sha256: "h".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&seventh, b"q", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(sixth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eighth = PutMeta {
        name: "i.jpg".to_string(),
        size: 0,
        sha256: "i".to_string(),
        ..two.clone()
    };
    let eighth_body = b"p";
    let eighth_stored = queue
        .put_leaving_reserve(&eighth, eighth_body, 202, 200)
        .expect("accepted");
    assert!(eighth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let ninth = PutMeta {
        name: "j.jpg".to_string(),
        size: 0,
        sha256: "j".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&ninth, b"nm", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let tenth = PutMeta {
        name: "k.jpg".to_string(),
        size: 0,
        sha256: "k".to_string(),
        ..two.clone()
    };
    let tenth_body = b"o";
    let tenth_stored = queue
        .put_leaving_reserve(&tenth, tenth_body, 202, 200)
        .expect("accepted");
    assert!(tenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eleventh = PutMeta {
        name: "l.jpg".to_string(),
        size: 0,
        sha256: "l".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&eleventh, b"l", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(tenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twelfth = PutMeta {
        name: "m.jpg".to_string(),
        size: 0,
        sha256: "m".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twelfth, b"kj", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirteenth = PutMeta {
        name: "n.jpg".to_string(),
        size: 0,
        sha256: "n".to_string(),
        ..two.clone()
    };
    let thirteenth_body = b"i";
    let thirteenth_stored = queue
        .put_leaving_reserve(&thirteenth, thirteenth_body, 202, 200)
        .expect("accepted");
    assert!(thirteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(eighth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fourteenth = PutMeta {
        name: "o.jpg".to_string(),
        size: 0,
        sha256: "o".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&fourteenth, b"hg", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifteenth = PutMeta {
        name: "p.jpg".to_string(),
        size: 0,
        sha256: "p".to_string(),
        ..two.clone()
    };
    let fifteenth_body = b"f";
    let fifteenth_stored = queue
        .put_leaving_reserve(&fifteenth, fifteenth_body, 202, 200)
        .expect("accepted");
    assert!(fifteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fifteenth_stored.handle),
        Some(fifteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(thirteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(
        queue.body(fifteenth_stored.handle),
        Some(fifteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(fifteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let sixteenth = PutMeta {
        name: "q.jpg".to_string(),
        size: 0,
        sha256: "q".to_string(),
        ..two.clone()
    };
    let sixteenth_body = b"ed";
    let sixteenth_stored = queue
        .put_leaving_reserve(&sixteenth, sixteenth_body, 202, 200)
        .expect("accepted");
    assert!(sixteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(sixteenth_stored.handle),
        Some(sixteenth_body.as_slice())
    );
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let seventeenth = PutMeta {
        name: "r.jpg".to_string(),
        size: 0,
        sha256: "r".to_string(),
        ..two
    };
    assert!(queue
        .put_leaving_reserve(&seventeenth, b"c", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(sixteenth_stored.handle),
        Some(sixteenth_body.as_slice())
    );
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);
}

#[test]
fn canceling_the_zero_size_two_byte_body_that_fit_again_frees_both_bytes() {
    let mut queue = UploadQueue::default();
    let two = PutMeta {
        name: "a.jpg".to_string(),
        size: 0,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let two_body = b"xy";
    let stored = queue
        .put_leaving_reserve(&two, two_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(two_body.as_slice()));

    queue.cancel(stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(stored.handle), None);

    let first = PutMeta {
        name: "b.jpg".to_string(),
        size: 0,
        sha256: "b".to_string(),
        ..two.clone()
    };
    let first_body = b"z";
    let first_stored = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let second = PutMeta {
        name: "c.jpg".to_string(),
        size: 0,
        sha256: "c".to_string(),
        ..two.clone()
    };
    let second_body = b"w";
    let second_stored = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let third = PutMeta {
        name: "d.jpg".to_string(),
        size: 0,
        sha256: "d".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&third, b"v", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(first_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    let fourth = PutMeta {
        name: "e.jpg".to_string(),
        size: 0,
        sha256: "e".to_string(),
        ..two.clone()
    };
    let fourth_body = b"u";
    let fourth_stored = queue
        .put_leaving_reserve(&fourth, fourth_body, 202, 200)
        .expect("accepted");
    assert!(fourth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifth = PutMeta {
        name: "f.jpg".to_string(),
        size: 0,
        sha256: "f".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&fifth, b"t", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(second_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(fourth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let sixth = PutMeta {
        name: "g.jpg".to_string(),
        size: 0,
        sha256: "g".to_string(),
        ..two.clone()
    };
    let sixth_body = b"sr";
    let sixth_stored = queue
        .put_leaving_reserve(&sixth, sixth_body, 202, 200)
        .expect("accepted");
    assert!(sixth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let seventh = PutMeta {
        name: "h.jpg".to_string(),
        size: 0,
        sha256: "h".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&seventh, b"q", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(sixth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eighth = PutMeta {
        name: "i.jpg".to_string(),
        size: 0,
        sha256: "i".to_string(),
        ..two.clone()
    };
    let eighth_body = b"p";
    let eighth_stored = queue
        .put_leaving_reserve(&eighth, eighth_body, 202, 200)
        .expect("accepted");
    assert!(eighth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let ninth = PutMeta {
        name: "j.jpg".to_string(),
        size: 0,
        sha256: "j".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&ninth, b"nm", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let tenth = PutMeta {
        name: "k.jpg".to_string(),
        size: 0,
        sha256: "k".to_string(),
        ..two.clone()
    };
    let tenth_body = b"o";
    let tenth_stored = queue
        .put_leaving_reserve(&tenth, tenth_body, 202, 200)
        .expect("accepted");
    assert!(tenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eleventh = PutMeta {
        name: "l.jpg".to_string(),
        size: 0,
        sha256: "l".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&eleventh, b"l", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(tenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twelfth = PutMeta {
        name: "m.jpg".to_string(),
        size: 0,
        sha256: "m".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twelfth, b"kj", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirteenth = PutMeta {
        name: "n.jpg".to_string(),
        size: 0,
        sha256: "n".to_string(),
        ..two.clone()
    };
    let thirteenth_body = b"i";
    let thirteenth_stored = queue
        .put_leaving_reserve(&thirteenth, thirteenth_body, 202, 200)
        .expect("accepted");
    assert!(thirteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(eighth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fourteenth = PutMeta {
        name: "o.jpg".to_string(),
        size: 0,
        sha256: "o".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&fourteenth, b"hg", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifteenth = PutMeta {
        name: "p.jpg".to_string(),
        size: 0,
        sha256: "p".to_string(),
        ..two.clone()
    };
    let fifteenth_body = b"f";
    let fifteenth_stored = queue
        .put_leaving_reserve(&fifteenth, fifteenth_body, 202, 200)
        .expect("accepted");
    assert!(fifteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fifteenth_stored.handle),
        Some(fifteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(thirteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(
        queue.body(fifteenth_stored.handle),
        Some(fifteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(fifteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let sixteenth = PutMeta {
        name: "q.jpg".to_string(),
        size: 0,
        sha256: "q".to_string(),
        ..two.clone()
    };
    let sixteenth_body = b"ed";
    let sixteenth_stored = queue
        .put_leaving_reserve(&sixteenth, sixteenth_body, 202, 200)
        .expect("accepted");
    assert!(sixteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(sixteenth_stored.handle),
        Some(sixteenth_body.as_slice())
    );
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let seventeenth = PutMeta {
        name: "r.jpg".to_string(),
        size: 0,
        sha256: "r".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&seventeenth, b"c", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(sixteenth_stored.handle),
        Some(sixteenth_body.as_slice())
    );
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(sixteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eighteenth = PutMeta {
        name: "s.jpg".to_string(),
        size: 0,
        sha256: "s".to_string(),
        ..two
    };
    let eighteenth_body = b"b";
    let eighteenth_stored = queue
        .put_leaving_reserve(&eighteenth, eighteenth_body, 202, 200)
        .expect("accepted");
    assert!(eighteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);
}

#[test]
fn an_empty_body_does_not_consume_the_last_byte_of_slack() {
    let mut queue = UploadQueue::default();
    let two = PutMeta {
        name: "a.jpg".to_string(),
        size: 0,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let two_body = b"xy";
    let stored = queue
        .put_leaving_reserve(&two, two_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(two_body.as_slice()));

    queue.cancel(stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(stored.handle), None);

    let first = PutMeta {
        name: "b.jpg".to_string(),
        size: 0,
        sha256: "b".to_string(),
        ..two.clone()
    };
    let first_body = b"z";
    let first_stored = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let second = PutMeta {
        name: "c.jpg".to_string(),
        size: 0,
        sha256: "c".to_string(),
        ..two.clone()
    };
    let second_body = b"w";
    let second_stored = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let third = PutMeta {
        name: "d.jpg".to_string(),
        size: 0,
        sha256: "d".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&third, b"v", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(first_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    let fourth = PutMeta {
        name: "e.jpg".to_string(),
        size: 0,
        sha256: "e".to_string(),
        ..two.clone()
    };
    let fourth_body = b"u";
    let fourth_stored = queue
        .put_leaving_reserve(&fourth, fourth_body, 202, 200)
        .expect("accepted");
    assert!(fourth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifth = PutMeta {
        name: "f.jpg".to_string(),
        size: 0,
        sha256: "f".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&fifth, b"t", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(second_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(fourth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let sixth = PutMeta {
        name: "g.jpg".to_string(),
        size: 0,
        sha256: "g".to_string(),
        ..two.clone()
    };
    let sixth_body = b"sr";
    let sixth_stored = queue
        .put_leaving_reserve(&sixth, sixth_body, 202, 200)
        .expect("accepted");
    assert!(sixth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let seventh = PutMeta {
        name: "h.jpg".to_string(),
        size: 0,
        sha256: "h".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&seventh, b"q", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(sixth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eighth = PutMeta {
        name: "i.jpg".to_string(),
        size: 0,
        sha256: "i".to_string(),
        ..two.clone()
    };
    let eighth_body = b"p";
    let eighth_stored = queue
        .put_leaving_reserve(&eighth, eighth_body, 202, 200)
        .expect("accepted");
    assert!(eighth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let ninth = PutMeta {
        name: "j.jpg".to_string(),
        size: 0,
        sha256: "j".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&ninth, b"nm", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let tenth = PutMeta {
        name: "k.jpg".to_string(),
        size: 0,
        sha256: "k".to_string(),
        ..two.clone()
    };
    let tenth_body = b"o";
    let tenth_stored = queue
        .put_leaving_reserve(&tenth, tenth_body, 202, 200)
        .expect("accepted");
    assert!(tenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eleventh = PutMeta {
        name: "l.jpg".to_string(),
        size: 0,
        sha256: "l".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&eleventh, b"l", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(tenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twelfth = PutMeta {
        name: "m.jpg".to_string(),
        size: 0,
        sha256: "m".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twelfth, b"kj", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirteenth = PutMeta {
        name: "n.jpg".to_string(),
        size: 0,
        sha256: "n".to_string(),
        ..two.clone()
    };
    let thirteenth_body = b"i";
    let thirteenth_stored = queue
        .put_leaving_reserve(&thirteenth, thirteenth_body, 202, 200)
        .expect("accepted");
    assert!(thirteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(eighth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fourteenth = PutMeta {
        name: "o.jpg".to_string(),
        size: 0,
        sha256: "o".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&fourteenth, b"hg", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifteenth = PutMeta {
        name: "p.jpg".to_string(),
        size: 0,
        sha256: "p".to_string(),
        ..two.clone()
    };
    let fifteenth_body = b"f";
    let fifteenth_stored = queue
        .put_leaving_reserve(&fifteenth, fifteenth_body, 202, 200)
        .expect("accepted");
    assert!(fifteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fifteenth_stored.handle),
        Some(fifteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(thirteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(
        queue.body(fifteenth_stored.handle),
        Some(fifteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(fifteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let sixteenth = PutMeta {
        name: "q.jpg".to_string(),
        size: 0,
        sha256: "q".to_string(),
        ..two.clone()
    };
    let sixteenth_body = b"ed";
    let sixteenth_stored = queue
        .put_leaving_reserve(&sixteenth, sixteenth_body, 202, 200)
        .expect("accepted");
    assert!(sixteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(sixteenth_stored.handle),
        Some(sixteenth_body.as_slice())
    );
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let seventeenth = PutMeta {
        name: "r.jpg".to_string(),
        size: 0,
        sha256: "r".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&seventeenth, b"c", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(sixteenth_stored.handle),
        Some(sixteenth_body.as_slice())
    );
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(sixteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eighteenth = PutMeta {
        name: "s.jpg".to_string(),
        size: 0,
        sha256: "s".to_string(),
        ..two
    };
    let eighteenth_body = b"b";
    let eighteenth_stored = queue
        .put_leaving_reserve(&eighteenth, eighteenth_body, 202, 200)
        .expect("accepted");
    assert!(eighteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let nineteenth = PutMeta {
        name: "t.jpg".to_string(),
        size: 0,
        sha256: "t".to_string(),
        ..eighteenth.clone()
    };
    let nineteenth_body = b"";
    let nineteenth_stored = queue
        .put_leaving_reserve(&nineteenth, nineteenth_body, 202, 200)
        .expect("accepted");
    assert!(nineteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(nineteenth_stored.handle),
        Some(nineteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twentieth = PutMeta {
        name: "u.jpg".to_string(),
        size: 0,
        sha256: "u".to_string(),
        ..eighteenth
    };
    assert!(queue
        .put_leaving_reserve(&twentieth, b"az", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(nineteenth_stored.handle),
        Some(nineteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);
}

#[test]
fn canceling_the_empty_body_does_not_free_a_byte() {
    let mut queue = UploadQueue::default();
    let two = PutMeta {
        name: "a.jpg".to_string(),
        size: 0,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let two_body = b"xy";
    let stored = queue
        .put_leaving_reserve(&two, two_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(two_body.as_slice()));

    queue.cancel(stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(stored.handle), None);

    let first = PutMeta {
        name: "b.jpg".to_string(),
        size: 0,
        sha256: "b".to_string(),
        ..two.clone()
    };
    let first_body = b"z";
    let first_stored = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let second = PutMeta {
        name: "c.jpg".to_string(),
        size: 0,
        sha256: "c".to_string(),
        ..two.clone()
    };
    let second_body = b"w";
    let second_stored = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let third = PutMeta {
        name: "d.jpg".to_string(),
        size: 0,
        sha256: "d".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&third, b"v", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(first_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    let fourth = PutMeta {
        name: "e.jpg".to_string(),
        size: 0,
        sha256: "e".to_string(),
        ..two.clone()
    };
    let fourth_body = b"u";
    let fourth_stored = queue
        .put_leaving_reserve(&fourth, fourth_body, 202, 200)
        .expect("accepted");
    assert!(fourth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifth = PutMeta {
        name: "f.jpg".to_string(),
        size: 0,
        sha256: "f".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&fifth, b"t", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(second_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(fourth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let sixth = PutMeta {
        name: "g.jpg".to_string(),
        size: 0,
        sha256: "g".to_string(),
        ..two.clone()
    };
    let sixth_body = b"sr";
    let sixth_stored = queue
        .put_leaving_reserve(&sixth, sixth_body, 202, 200)
        .expect("accepted");
    assert!(sixth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let seventh = PutMeta {
        name: "h.jpg".to_string(),
        size: 0,
        sha256: "h".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&seventh, b"q", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(sixth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eighth = PutMeta {
        name: "i.jpg".to_string(),
        size: 0,
        sha256: "i".to_string(),
        ..two.clone()
    };
    let eighth_body = b"p";
    let eighth_stored = queue
        .put_leaving_reserve(&eighth, eighth_body, 202, 200)
        .expect("accepted");
    assert!(eighth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let ninth = PutMeta {
        name: "j.jpg".to_string(),
        size: 0,
        sha256: "j".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&ninth, b"nm", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let tenth = PutMeta {
        name: "k.jpg".to_string(),
        size: 0,
        sha256: "k".to_string(),
        ..two.clone()
    };
    let tenth_body = b"o";
    let tenth_stored = queue
        .put_leaving_reserve(&tenth, tenth_body, 202, 200)
        .expect("accepted");
    assert!(tenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eleventh = PutMeta {
        name: "l.jpg".to_string(),
        size: 0,
        sha256: "l".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&eleventh, b"l", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(tenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twelfth = PutMeta {
        name: "m.jpg".to_string(),
        size: 0,
        sha256: "m".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twelfth, b"kj", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirteenth = PutMeta {
        name: "n.jpg".to_string(),
        size: 0,
        sha256: "n".to_string(),
        ..two.clone()
    };
    let thirteenth_body = b"i";
    let thirteenth_stored = queue
        .put_leaving_reserve(&thirteenth, thirteenth_body, 202, 200)
        .expect("accepted");
    assert!(thirteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(eighth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fourteenth = PutMeta {
        name: "o.jpg".to_string(),
        size: 0,
        sha256: "o".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&fourteenth, b"hg", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifteenth = PutMeta {
        name: "p.jpg".to_string(),
        size: 0,
        sha256: "p".to_string(),
        ..two.clone()
    };
    let fifteenth_body = b"f";
    let fifteenth_stored = queue
        .put_leaving_reserve(&fifteenth, fifteenth_body, 202, 200)
        .expect("accepted");
    assert!(fifteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fifteenth_stored.handle),
        Some(fifteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(thirteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(
        queue.body(fifteenth_stored.handle),
        Some(fifteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(fifteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let sixteenth = PutMeta {
        name: "q.jpg".to_string(),
        size: 0,
        sha256: "q".to_string(),
        ..two.clone()
    };
    let sixteenth_body = b"ed";
    let sixteenth_stored = queue
        .put_leaving_reserve(&sixteenth, sixteenth_body, 202, 200)
        .expect("accepted");
    assert!(sixteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(sixteenth_stored.handle),
        Some(sixteenth_body.as_slice())
    );
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let seventeenth = PutMeta {
        name: "r.jpg".to_string(),
        size: 0,
        sha256: "r".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&seventeenth, b"c", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(sixteenth_stored.handle),
        Some(sixteenth_body.as_slice())
    );
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(sixteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eighteenth = PutMeta {
        name: "s.jpg".to_string(),
        size: 0,
        sha256: "s".to_string(),
        ..two
    };
    let eighteenth_body = b"b";
    let eighteenth_stored = queue
        .put_leaving_reserve(&eighteenth, eighteenth_body, 202, 200)
        .expect("accepted");
    assert!(eighteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let nineteenth = PutMeta {
        name: "t.jpg".to_string(),
        size: 0,
        sha256: "t".to_string(),
        ..eighteenth.clone()
    };
    let nineteenth_body = b"";
    let nineteenth_stored = queue
        .put_leaving_reserve(&nineteenth, nineteenth_body, 202, 200)
        .expect("accepted");
    assert!(nineteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(nineteenth_stored.handle),
        Some(nineteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twentieth = PutMeta {
        name: "u.jpg".to_string(),
        size: 0,
        sha256: "u".to_string(),
        ..eighteenth
    };
    assert!(queue
        .put_leaving_reserve(&twentieth, b"az", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(nineteenth_stored.handle),
        Some(nineteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(nineteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_first = PutMeta {
        name: "v.jpg".to_string(),
        size: 0,
        sha256: "v".to_string(),
        ..twentieth.clone()
    };
    let twenty_first_body = b"a";
    let twenty_first_stored = queue
        .put_leaving_reserve(&twenty_first, twenty_first_body, 202, 200)
        .expect("accepted");
    assert!(twenty_first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);
}

#[test]
fn a_full_slack_still_accepts_an_empty_body() {
    let mut queue = UploadQueue::default();
    let two = PutMeta {
        name: "a.jpg".to_string(),
        size: 0,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let two_body = b"xy";
    let stored = queue
        .put_leaving_reserve(&two, two_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(two_body.as_slice()));

    queue.cancel(stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(stored.handle), None);

    let first = PutMeta {
        name: "b.jpg".to_string(),
        size: 0,
        sha256: "b".to_string(),
        ..two.clone()
    };
    let first_body = b"z";
    let first_stored = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let second = PutMeta {
        name: "c.jpg".to_string(),
        size: 0,
        sha256: "c".to_string(),
        ..two.clone()
    };
    let second_body = b"w";
    let second_stored = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let third = PutMeta {
        name: "d.jpg".to_string(),
        size: 0,
        sha256: "d".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&third, b"v", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(first_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    let fourth = PutMeta {
        name: "e.jpg".to_string(),
        size: 0,
        sha256: "e".to_string(),
        ..two.clone()
    };
    let fourth_body = b"u";
    let fourth_stored = queue
        .put_leaving_reserve(&fourth, fourth_body, 202, 200)
        .expect("accepted");
    assert!(fourth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifth = PutMeta {
        name: "f.jpg".to_string(),
        size: 0,
        sha256: "f".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&fifth, b"t", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(second_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(fourth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let sixth = PutMeta {
        name: "g.jpg".to_string(),
        size: 0,
        sha256: "g".to_string(),
        ..two.clone()
    };
    let sixth_body = b"sr";
    let sixth_stored = queue
        .put_leaving_reserve(&sixth, sixth_body, 202, 200)
        .expect("accepted");
    assert!(sixth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let seventh = PutMeta {
        name: "h.jpg".to_string(),
        size: 0,
        sha256: "h".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&seventh, b"q", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(sixth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eighth = PutMeta {
        name: "i.jpg".to_string(),
        size: 0,
        sha256: "i".to_string(),
        ..two.clone()
    };
    let eighth_body = b"p";
    let eighth_stored = queue
        .put_leaving_reserve(&eighth, eighth_body, 202, 200)
        .expect("accepted");
    assert!(eighth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let ninth = PutMeta {
        name: "j.jpg".to_string(),
        size: 0,
        sha256: "j".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&ninth, b"nm", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let tenth = PutMeta {
        name: "k.jpg".to_string(),
        size: 0,
        sha256: "k".to_string(),
        ..two.clone()
    };
    let tenth_body = b"o";
    let tenth_stored = queue
        .put_leaving_reserve(&tenth, tenth_body, 202, 200)
        .expect("accepted");
    assert!(tenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eleventh = PutMeta {
        name: "l.jpg".to_string(),
        size: 0,
        sha256: "l".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&eleventh, b"l", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(tenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twelfth = PutMeta {
        name: "m.jpg".to_string(),
        size: 0,
        sha256: "m".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twelfth, b"kj", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirteenth = PutMeta {
        name: "n.jpg".to_string(),
        size: 0,
        sha256: "n".to_string(),
        ..two.clone()
    };
    let thirteenth_body = b"i";
    let thirteenth_stored = queue
        .put_leaving_reserve(&thirteenth, thirteenth_body, 202, 200)
        .expect("accepted");
    assert!(thirteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(eighth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fourteenth = PutMeta {
        name: "o.jpg".to_string(),
        size: 0,
        sha256: "o".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&fourteenth, b"hg", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifteenth = PutMeta {
        name: "p.jpg".to_string(),
        size: 0,
        sha256: "p".to_string(),
        ..two.clone()
    };
    let fifteenth_body = b"f";
    let fifteenth_stored = queue
        .put_leaving_reserve(&fifteenth, fifteenth_body, 202, 200)
        .expect("accepted");
    assert!(fifteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fifteenth_stored.handle),
        Some(fifteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(thirteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(
        queue.body(fifteenth_stored.handle),
        Some(fifteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(fifteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let sixteenth = PutMeta {
        name: "q.jpg".to_string(),
        size: 0,
        sha256: "q".to_string(),
        ..two.clone()
    };
    let sixteenth_body = b"ed";
    let sixteenth_stored = queue
        .put_leaving_reserve(&sixteenth, sixteenth_body, 202, 200)
        .expect("accepted");
    assert!(sixteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(sixteenth_stored.handle),
        Some(sixteenth_body.as_slice())
    );
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let seventeenth = PutMeta {
        name: "r.jpg".to_string(),
        size: 0,
        sha256: "r".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&seventeenth, b"c", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(sixteenth_stored.handle),
        Some(sixteenth_body.as_slice())
    );
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(sixteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eighteenth = PutMeta {
        name: "s.jpg".to_string(),
        size: 0,
        sha256: "s".to_string(),
        ..two
    };
    let eighteenth_body = b"b";
    let eighteenth_stored = queue
        .put_leaving_reserve(&eighteenth, eighteenth_body, 202, 200)
        .expect("accepted");
    assert!(eighteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let nineteenth = PutMeta {
        name: "t.jpg".to_string(),
        size: 0,
        sha256: "t".to_string(),
        ..eighteenth.clone()
    };
    let nineteenth_body = b"";
    let nineteenth_stored = queue
        .put_leaving_reserve(&nineteenth, nineteenth_body, 202, 200)
        .expect("accepted");
    assert!(nineteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(nineteenth_stored.handle),
        Some(nineteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twentieth = PutMeta {
        name: "u.jpg".to_string(),
        size: 0,
        sha256: "u".to_string(),
        ..eighteenth
    };
    assert!(queue
        .put_leaving_reserve(&twentieth, b"az", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(nineteenth_stored.handle),
        Some(nineteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(nineteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_first = PutMeta {
        name: "v.jpg".to_string(),
        size: 0,
        sha256: "v".to_string(),
        ..twentieth.clone()
    };
    let twenty_first_body = b"a";
    let twenty_first_stored = queue
        .put_leaving_reserve(&twenty_first, twenty_first_body, 202, 200)
        .expect("accepted");
    assert!(twenty_first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_second = PutMeta {
        name: "w.jpg".to_string(),
        size: 0,
        sha256: "w".to_string(),
        ..twenty_first.clone()
    };
    let twenty_second_body = b"";
    let twenty_second_stored = queue
        .put_leaving_reserve(&twenty_second, twenty_second_body, 202, 200)
        .expect("accepted");
    assert!(twenty_second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_second_stored.handle),
        Some(twenty_second_body.as_slice())
    );
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);
}

#[test]
fn canceling_the_empty_body_on_a_full_slack_does_not_free_a_byte() {
    let mut queue = UploadQueue::default();
    let two = PutMeta {
        name: "a.jpg".to_string(),
        size: 0,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let two_body = b"xy";
    let stored = queue
        .put_leaving_reserve(&two, two_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(two_body.as_slice()));

    queue.cancel(stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(stored.handle), None);

    let first = PutMeta {
        name: "b.jpg".to_string(),
        size: 0,
        sha256: "b".to_string(),
        ..two.clone()
    };
    let first_body = b"z";
    let first_stored = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let second = PutMeta {
        name: "c.jpg".to_string(),
        size: 0,
        sha256: "c".to_string(),
        ..two.clone()
    };
    let second_body = b"w";
    let second_stored = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let third = PutMeta {
        name: "d.jpg".to_string(),
        size: 0,
        sha256: "d".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&third, b"v", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(first_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    let fourth = PutMeta {
        name: "e.jpg".to_string(),
        size: 0,
        sha256: "e".to_string(),
        ..two.clone()
    };
    let fourth_body = b"u";
    let fourth_stored = queue
        .put_leaving_reserve(&fourth, fourth_body, 202, 200)
        .expect("accepted");
    assert!(fourth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifth = PutMeta {
        name: "f.jpg".to_string(),
        size: 0,
        sha256: "f".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&fifth, b"t", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(second_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(fourth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let sixth = PutMeta {
        name: "g.jpg".to_string(),
        size: 0,
        sha256: "g".to_string(),
        ..two.clone()
    };
    let sixth_body = b"sr";
    let sixth_stored = queue
        .put_leaving_reserve(&sixth, sixth_body, 202, 200)
        .expect("accepted");
    assert!(sixth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let seventh = PutMeta {
        name: "h.jpg".to_string(),
        size: 0,
        sha256: "h".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&seventh, b"q", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(sixth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eighth = PutMeta {
        name: "i.jpg".to_string(),
        size: 0,
        sha256: "i".to_string(),
        ..two.clone()
    };
    let eighth_body = b"p";
    let eighth_stored = queue
        .put_leaving_reserve(&eighth, eighth_body, 202, 200)
        .expect("accepted");
    assert!(eighth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let ninth = PutMeta {
        name: "j.jpg".to_string(),
        size: 0,
        sha256: "j".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&ninth, b"nm", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let tenth = PutMeta {
        name: "k.jpg".to_string(),
        size: 0,
        sha256: "k".to_string(),
        ..two.clone()
    };
    let tenth_body = b"o";
    let tenth_stored = queue
        .put_leaving_reserve(&tenth, tenth_body, 202, 200)
        .expect("accepted");
    assert!(tenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eleventh = PutMeta {
        name: "l.jpg".to_string(),
        size: 0,
        sha256: "l".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&eleventh, b"l", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(tenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twelfth = PutMeta {
        name: "m.jpg".to_string(),
        size: 0,
        sha256: "m".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twelfth, b"kj", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirteenth = PutMeta {
        name: "n.jpg".to_string(),
        size: 0,
        sha256: "n".to_string(),
        ..two.clone()
    };
    let thirteenth_body = b"i";
    let thirteenth_stored = queue
        .put_leaving_reserve(&thirteenth, thirteenth_body, 202, 200)
        .expect("accepted");
    assert!(thirteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(eighth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fourteenth = PutMeta {
        name: "o.jpg".to_string(),
        size: 0,
        sha256: "o".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&fourteenth, b"hg", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifteenth = PutMeta {
        name: "p.jpg".to_string(),
        size: 0,
        sha256: "p".to_string(),
        ..two.clone()
    };
    let fifteenth_body = b"f";
    let fifteenth_stored = queue
        .put_leaving_reserve(&fifteenth, fifteenth_body, 202, 200)
        .expect("accepted");
    assert!(fifteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fifteenth_stored.handle),
        Some(fifteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(thirteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(
        queue.body(fifteenth_stored.handle),
        Some(fifteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(fifteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let sixteenth = PutMeta {
        name: "q.jpg".to_string(),
        size: 0,
        sha256: "q".to_string(),
        ..two.clone()
    };
    let sixteenth_body = b"ed";
    let sixteenth_stored = queue
        .put_leaving_reserve(&sixteenth, sixteenth_body, 202, 200)
        .expect("accepted");
    assert!(sixteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(sixteenth_stored.handle),
        Some(sixteenth_body.as_slice())
    );
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let seventeenth = PutMeta {
        name: "r.jpg".to_string(),
        size: 0,
        sha256: "r".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&seventeenth, b"c", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(sixteenth_stored.handle),
        Some(sixteenth_body.as_slice())
    );
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(sixteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eighteenth = PutMeta {
        name: "s.jpg".to_string(),
        size: 0,
        sha256: "s".to_string(),
        ..two
    };
    let eighteenth_body = b"b";
    let eighteenth_stored = queue
        .put_leaving_reserve(&eighteenth, eighteenth_body, 202, 200)
        .expect("accepted");
    assert!(eighteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let nineteenth = PutMeta {
        name: "t.jpg".to_string(),
        size: 0,
        sha256: "t".to_string(),
        ..eighteenth.clone()
    };
    let nineteenth_body = b"";
    let nineteenth_stored = queue
        .put_leaving_reserve(&nineteenth, nineteenth_body, 202, 200)
        .expect("accepted");
    assert!(nineteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(nineteenth_stored.handle),
        Some(nineteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twentieth = PutMeta {
        name: "u.jpg".to_string(),
        size: 0,
        sha256: "u".to_string(),
        ..eighteenth
    };
    assert!(queue
        .put_leaving_reserve(&twentieth, b"az", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(nineteenth_stored.handle),
        Some(nineteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(nineteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_first = PutMeta {
        name: "v.jpg".to_string(),
        size: 0,
        sha256: "v".to_string(),
        ..twentieth.clone()
    };
    let twenty_first_body = b"a";
    let twenty_first_stored = queue
        .put_leaving_reserve(&twenty_first, twenty_first_body, 202, 200)
        .expect("accepted");
    assert!(twenty_first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_second = PutMeta {
        name: "w.jpg".to_string(),
        size: 0,
        sha256: "w".to_string(),
        ..twenty_first.clone()
    };
    let twenty_second_body = b"";
    let twenty_second_stored = queue
        .put_leaving_reserve(&twenty_second, twenty_second_body, 202, 200)
        .expect("accepted");
    assert!(twenty_second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_second_stored.handle),
        Some(twenty_second_body.as_slice())
    );
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_second_stored.handle);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_third = PutMeta {
        name: "x.jpg".to_string(),
        size: 0,
        sha256: "x".to_string(),
        ..twenty_second.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_third, b"y", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);
}

#[test]
fn one_byte_fits_again_after_canceling_one_body_on_a_full_slack() {
    let mut queue = UploadQueue::default();
    let two = PutMeta {
        name: "a.jpg".to_string(),
        size: 0,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let two_body = b"xy";
    let stored = queue
        .put_leaving_reserve(&two, two_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(two_body.as_slice()));

    queue.cancel(stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(stored.handle), None);

    let first = PutMeta {
        name: "b.jpg".to_string(),
        size: 0,
        sha256: "b".to_string(),
        ..two.clone()
    };
    let first_body = b"z";
    let first_stored = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let second = PutMeta {
        name: "c.jpg".to_string(),
        size: 0,
        sha256: "c".to_string(),
        ..two.clone()
    };
    let second_body = b"w";
    let second_stored = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let third = PutMeta {
        name: "d.jpg".to_string(),
        size: 0,
        sha256: "d".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&third, b"v", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(first_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    let fourth = PutMeta {
        name: "e.jpg".to_string(),
        size: 0,
        sha256: "e".to_string(),
        ..two.clone()
    };
    let fourth_body = b"u";
    let fourth_stored = queue
        .put_leaving_reserve(&fourth, fourth_body, 202, 200)
        .expect("accepted");
    assert!(fourth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifth = PutMeta {
        name: "f.jpg".to_string(),
        size: 0,
        sha256: "f".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&fifth, b"t", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(second_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(fourth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let sixth = PutMeta {
        name: "g.jpg".to_string(),
        size: 0,
        sha256: "g".to_string(),
        ..two.clone()
    };
    let sixth_body = b"sr";
    let sixth_stored = queue
        .put_leaving_reserve(&sixth, sixth_body, 202, 200)
        .expect("accepted");
    assert!(sixth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let seventh = PutMeta {
        name: "h.jpg".to_string(),
        size: 0,
        sha256: "h".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&seventh, b"q", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(sixth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eighth = PutMeta {
        name: "i.jpg".to_string(),
        size: 0,
        sha256: "i".to_string(),
        ..two.clone()
    };
    let eighth_body = b"p";
    let eighth_stored = queue
        .put_leaving_reserve(&eighth, eighth_body, 202, 200)
        .expect("accepted");
    assert!(eighth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let ninth = PutMeta {
        name: "j.jpg".to_string(),
        size: 0,
        sha256: "j".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&ninth, b"nm", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let tenth = PutMeta {
        name: "k.jpg".to_string(),
        size: 0,
        sha256: "k".to_string(),
        ..two.clone()
    };
    let tenth_body = b"o";
    let tenth_stored = queue
        .put_leaving_reserve(&tenth, tenth_body, 202, 200)
        .expect("accepted");
    assert!(tenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eleventh = PutMeta {
        name: "l.jpg".to_string(),
        size: 0,
        sha256: "l".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&eleventh, b"l", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(tenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twelfth = PutMeta {
        name: "m.jpg".to_string(),
        size: 0,
        sha256: "m".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twelfth, b"kj", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirteenth = PutMeta {
        name: "n.jpg".to_string(),
        size: 0,
        sha256: "n".to_string(),
        ..two.clone()
    };
    let thirteenth_body = b"i";
    let thirteenth_stored = queue
        .put_leaving_reserve(&thirteenth, thirteenth_body, 202, 200)
        .expect("accepted");
    assert!(thirteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(eighth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fourteenth = PutMeta {
        name: "o.jpg".to_string(),
        size: 0,
        sha256: "o".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&fourteenth, b"hg", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifteenth = PutMeta {
        name: "p.jpg".to_string(),
        size: 0,
        sha256: "p".to_string(),
        ..two.clone()
    };
    let fifteenth_body = b"f";
    let fifteenth_stored = queue
        .put_leaving_reserve(&fifteenth, fifteenth_body, 202, 200)
        .expect("accepted");
    assert!(fifteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fifteenth_stored.handle),
        Some(fifteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(thirteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(
        queue.body(fifteenth_stored.handle),
        Some(fifteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(fifteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let sixteenth = PutMeta {
        name: "q.jpg".to_string(),
        size: 0,
        sha256: "q".to_string(),
        ..two.clone()
    };
    let sixteenth_body = b"ed";
    let sixteenth_stored = queue
        .put_leaving_reserve(&sixteenth, sixteenth_body, 202, 200)
        .expect("accepted");
    assert!(sixteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(sixteenth_stored.handle),
        Some(sixteenth_body.as_slice())
    );
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let seventeenth = PutMeta {
        name: "r.jpg".to_string(),
        size: 0,
        sha256: "r".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&seventeenth, b"c", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(sixteenth_stored.handle),
        Some(sixteenth_body.as_slice())
    );
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(sixteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eighteenth = PutMeta {
        name: "s.jpg".to_string(),
        size: 0,
        sha256: "s".to_string(),
        ..two
    };
    let eighteenth_body = b"b";
    let eighteenth_stored = queue
        .put_leaving_reserve(&eighteenth, eighteenth_body, 202, 200)
        .expect("accepted");
    assert!(eighteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let nineteenth = PutMeta {
        name: "t.jpg".to_string(),
        size: 0,
        sha256: "t".to_string(),
        ..eighteenth.clone()
    };
    let nineteenth_body = b"";
    let nineteenth_stored = queue
        .put_leaving_reserve(&nineteenth, nineteenth_body, 202, 200)
        .expect("accepted");
    assert!(nineteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(nineteenth_stored.handle),
        Some(nineteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twentieth = PutMeta {
        name: "u.jpg".to_string(),
        size: 0,
        sha256: "u".to_string(),
        ..eighteenth
    };
    assert!(queue
        .put_leaving_reserve(&twentieth, b"az", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(nineteenth_stored.handle),
        Some(nineteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(nineteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_first = PutMeta {
        name: "v.jpg".to_string(),
        size: 0,
        sha256: "v".to_string(),
        ..twentieth.clone()
    };
    let twenty_first_body = b"a";
    let twenty_first_stored = queue
        .put_leaving_reserve(&twenty_first, twenty_first_body, 202, 200)
        .expect("accepted");
    assert!(twenty_first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_second = PutMeta {
        name: "w.jpg".to_string(),
        size: 0,
        sha256: "w".to_string(),
        ..twenty_first.clone()
    };
    let twenty_second_body = b"";
    let twenty_second_stored = queue
        .put_leaving_reserve(&twenty_second, twenty_second_body, 202, 200)
        .expect("accepted");
    assert!(twenty_second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_second_stored.handle),
        Some(twenty_second_body.as_slice())
    );
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_second_stored.handle);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_third = PutMeta {
        name: "x.jpg".to_string(),
        size: 0,
        sha256: "x".to_string(),
        ..twenty_second.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_third, b"y", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_first_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_fourth = PutMeta {
        name: "y.jpg".to_string(),
        size: 0,
        sha256: "y".to_string(),
        ..twenty_third.clone()
    };
    let twenty_fourth_body = b"z";
    let twenty_fourth_stored = queue
        .put_leaving_reserve(&twenty_fourth, twenty_fourth_body, 202, 200)
        .expect("accepted");
    assert!(twenty_fourth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_fifth = PutMeta {
        name: "z.jpg".to_string(),
        size: 0,
        sha256: "z".to_string(),
        ..twenty_fourth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_fifth, b"d", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);
}

#[test]
fn a_two_byte_body_still_misses_after_the_stayed_byte_is_canceled() {
    let mut queue = UploadQueue::default();
    let two = PutMeta {
        name: "a.jpg".to_string(),
        size: 0,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let two_body = b"xy";
    let stored = queue
        .put_leaving_reserve(&two, two_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(two_body.as_slice()));

    queue.cancel(stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(stored.handle), None);

    let first = PutMeta {
        name: "b.jpg".to_string(),
        size: 0,
        sha256: "b".to_string(),
        ..two.clone()
    };
    let first_body = b"z";
    let first_stored = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let second = PutMeta {
        name: "c.jpg".to_string(),
        size: 0,
        sha256: "c".to_string(),
        ..two.clone()
    };
    let second_body = b"w";
    let second_stored = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let third = PutMeta {
        name: "d.jpg".to_string(),
        size: 0,
        sha256: "d".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&third, b"v", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(first_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    let fourth = PutMeta {
        name: "e.jpg".to_string(),
        size: 0,
        sha256: "e".to_string(),
        ..two.clone()
    };
    let fourth_body = b"u";
    let fourth_stored = queue
        .put_leaving_reserve(&fourth, fourth_body, 202, 200)
        .expect("accepted");
    assert!(fourth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifth = PutMeta {
        name: "f.jpg".to_string(),
        size: 0,
        sha256: "f".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&fifth, b"t", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(second_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(fourth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let sixth = PutMeta {
        name: "g.jpg".to_string(),
        size: 0,
        sha256: "g".to_string(),
        ..two.clone()
    };
    let sixth_body = b"sr";
    let sixth_stored = queue
        .put_leaving_reserve(&sixth, sixth_body, 202, 200)
        .expect("accepted");
    assert!(sixth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let seventh = PutMeta {
        name: "h.jpg".to_string(),
        size: 0,
        sha256: "h".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&seventh, b"q", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(sixth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eighth = PutMeta {
        name: "i.jpg".to_string(),
        size: 0,
        sha256: "i".to_string(),
        ..two.clone()
    };
    let eighth_body = b"p";
    let eighth_stored = queue
        .put_leaving_reserve(&eighth, eighth_body, 202, 200)
        .expect("accepted");
    assert!(eighth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let ninth = PutMeta {
        name: "j.jpg".to_string(),
        size: 0,
        sha256: "j".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&ninth, b"nm", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let tenth = PutMeta {
        name: "k.jpg".to_string(),
        size: 0,
        sha256: "k".to_string(),
        ..two.clone()
    };
    let tenth_body = b"o";
    let tenth_stored = queue
        .put_leaving_reserve(&tenth, tenth_body, 202, 200)
        .expect("accepted");
    assert!(tenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eleventh = PutMeta {
        name: "l.jpg".to_string(),
        size: 0,
        sha256: "l".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&eleventh, b"l", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(tenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twelfth = PutMeta {
        name: "m.jpg".to_string(),
        size: 0,
        sha256: "m".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twelfth, b"kj", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirteenth = PutMeta {
        name: "n.jpg".to_string(),
        size: 0,
        sha256: "n".to_string(),
        ..two.clone()
    };
    let thirteenth_body = b"i";
    let thirteenth_stored = queue
        .put_leaving_reserve(&thirteenth, thirteenth_body, 202, 200)
        .expect("accepted");
    assert!(thirteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(eighth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fourteenth = PutMeta {
        name: "o.jpg".to_string(),
        size: 0,
        sha256: "o".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&fourteenth, b"hg", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifteenth = PutMeta {
        name: "p.jpg".to_string(),
        size: 0,
        sha256: "p".to_string(),
        ..two.clone()
    };
    let fifteenth_body = b"f";
    let fifteenth_stored = queue
        .put_leaving_reserve(&fifteenth, fifteenth_body, 202, 200)
        .expect("accepted");
    assert!(fifteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fifteenth_stored.handle),
        Some(fifteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(thirteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(
        queue.body(fifteenth_stored.handle),
        Some(fifteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(fifteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let sixteenth = PutMeta {
        name: "q.jpg".to_string(),
        size: 0,
        sha256: "q".to_string(),
        ..two.clone()
    };
    let sixteenth_body = b"ed";
    let sixteenth_stored = queue
        .put_leaving_reserve(&sixteenth, sixteenth_body, 202, 200)
        .expect("accepted");
    assert!(sixteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(sixteenth_stored.handle),
        Some(sixteenth_body.as_slice())
    );
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let seventeenth = PutMeta {
        name: "r.jpg".to_string(),
        size: 0,
        sha256: "r".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&seventeenth, b"c", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(sixteenth_stored.handle),
        Some(sixteenth_body.as_slice())
    );
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(sixteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eighteenth = PutMeta {
        name: "s.jpg".to_string(),
        size: 0,
        sha256: "s".to_string(),
        ..two
    };
    let eighteenth_body = b"b";
    let eighteenth_stored = queue
        .put_leaving_reserve(&eighteenth, eighteenth_body, 202, 200)
        .expect("accepted");
    assert!(eighteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let nineteenth = PutMeta {
        name: "t.jpg".to_string(),
        size: 0,
        sha256: "t".to_string(),
        ..eighteenth.clone()
    };
    let nineteenth_body = b"";
    let nineteenth_stored = queue
        .put_leaving_reserve(&nineteenth, nineteenth_body, 202, 200)
        .expect("accepted");
    assert!(nineteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(nineteenth_stored.handle),
        Some(nineteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twentieth = PutMeta {
        name: "u.jpg".to_string(),
        size: 0,
        sha256: "u".to_string(),
        ..eighteenth
    };
    assert!(queue
        .put_leaving_reserve(&twentieth, b"az", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(nineteenth_stored.handle),
        Some(nineteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(nineteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_first = PutMeta {
        name: "v.jpg".to_string(),
        size: 0,
        sha256: "v".to_string(),
        ..twentieth.clone()
    };
    let twenty_first_body = b"a";
    let twenty_first_stored = queue
        .put_leaving_reserve(&twenty_first, twenty_first_body, 202, 200)
        .expect("accepted");
    assert!(twenty_first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_second = PutMeta {
        name: "w.jpg".to_string(),
        size: 0,
        sha256: "w".to_string(),
        ..twenty_first.clone()
    };
    let twenty_second_body = b"";
    let twenty_second_stored = queue
        .put_leaving_reserve(&twenty_second, twenty_second_body, 202, 200)
        .expect("accepted");
    assert!(twenty_second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_second_stored.handle),
        Some(twenty_second_body.as_slice())
    );
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_second_stored.handle);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_third = PutMeta {
        name: "x.jpg".to_string(),
        size: 0,
        sha256: "x".to_string(),
        ..twenty_second.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_third, b"y", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_first_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_fourth = PutMeta {
        name: "y.jpg".to_string(),
        size: 0,
        sha256: "y".to_string(),
        ..twenty_third.clone()
    };
    let twenty_fourth_body = b"z";
    let twenty_fourth_stored = queue
        .put_leaving_reserve(&twenty_fourth, twenty_fourth_body, 202, 200)
        .expect("accepted");
    assert!(twenty_fourth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_fifth = PutMeta {
        name: "z.jpg".to_string(),
        size: 0,
        sha256: "z".to_string(),
        ..twenty_fourth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_fifth, b"d", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(eighteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_sixth = PutMeta {
        name: "aa.jpg".to_string(),
        size: 0,
        sha256: "aa".to_string(),
        ..twenty_fifth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_sixth, b"qp", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_seventh = PutMeta {
        name: "ab.jpg".to_string(),
        size: 0,
        sha256: "ab".to_string(),
        ..twenty_sixth.clone()
    };
    let twenty_seventh_body = b"e";
    let twenty_seventh_stored = queue
        .put_leaving_reserve(&twenty_seventh, twenty_seventh_body, 202, 200)
        .expect("accepted");
    assert!(twenty_seventh_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_seventh_stored.handle),
        Some(twenty_seventh_body.as_slice())
    );
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);
}

#[test]
fn a_two_byte_body_fits_again_after_both_new_bodies_are_canceled() {
    let mut queue = UploadQueue::default();
    let two = PutMeta {
        name: "a.jpg".to_string(),
        size: 0,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let two_body = b"xy";
    let stored = queue
        .put_leaving_reserve(&two, two_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(two_body.as_slice()));

    queue.cancel(stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(stored.handle), None);

    let first = PutMeta {
        name: "b.jpg".to_string(),
        size: 0,
        sha256: "b".to_string(),
        ..two.clone()
    };
    let first_body = b"z";
    let first_stored = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let second = PutMeta {
        name: "c.jpg".to_string(),
        size: 0,
        sha256: "c".to_string(),
        ..two.clone()
    };
    let second_body = b"w";
    let second_stored = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let third = PutMeta {
        name: "d.jpg".to_string(),
        size: 0,
        sha256: "d".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&third, b"v", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(first_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    let fourth = PutMeta {
        name: "e.jpg".to_string(),
        size: 0,
        sha256: "e".to_string(),
        ..two.clone()
    };
    let fourth_body = b"u";
    let fourth_stored = queue
        .put_leaving_reserve(&fourth, fourth_body, 202, 200)
        .expect("accepted");
    assert!(fourth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifth = PutMeta {
        name: "f.jpg".to_string(),
        size: 0,
        sha256: "f".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&fifth, b"t", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(second_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(fourth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let sixth = PutMeta {
        name: "g.jpg".to_string(),
        size: 0,
        sha256: "g".to_string(),
        ..two.clone()
    };
    let sixth_body = b"sr";
    let sixth_stored = queue
        .put_leaving_reserve(&sixth, sixth_body, 202, 200)
        .expect("accepted");
    assert!(sixth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let seventh = PutMeta {
        name: "h.jpg".to_string(),
        size: 0,
        sha256: "h".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&seventh, b"q", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(sixth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eighth = PutMeta {
        name: "i.jpg".to_string(),
        size: 0,
        sha256: "i".to_string(),
        ..two.clone()
    };
    let eighth_body = b"p";
    let eighth_stored = queue
        .put_leaving_reserve(&eighth, eighth_body, 202, 200)
        .expect("accepted");
    assert!(eighth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let ninth = PutMeta {
        name: "j.jpg".to_string(),
        size: 0,
        sha256: "j".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&ninth, b"nm", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let tenth = PutMeta {
        name: "k.jpg".to_string(),
        size: 0,
        sha256: "k".to_string(),
        ..two.clone()
    };
    let tenth_body = b"o";
    let tenth_stored = queue
        .put_leaving_reserve(&tenth, tenth_body, 202, 200)
        .expect("accepted");
    assert!(tenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eleventh = PutMeta {
        name: "l.jpg".to_string(),
        size: 0,
        sha256: "l".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&eleventh, b"l", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(tenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twelfth = PutMeta {
        name: "m.jpg".to_string(),
        size: 0,
        sha256: "m".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twelfth, b"kj", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirteenth = PutMeta {
        name: "n.jpg".to_string(),
        size: 0,
        sha256: "n".to_string(),
        ..two.clone()
    };
    let thirteenth_body = b"i";
    let thirteenth_stored = queue
        .put_leaving_reserve(&thirteenth, thirteenth_body, 202, 200)
        .expect("accepted");
    assert!(thirteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(eighth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fourteenth = PutMeta {
        name: "o.jpg".to_string(),
        size: 0,
        sha256: "o".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&fourteenth, b"hg", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifteenth = PutMeta {
        name: "p.jpg".to_string(),
        size: 0,
        sha256: "p".to_string(),
        ..two.clone()
    };
    let fifteenth_body = b"f";
    let fifteenth_stored = queue
        .put_leaving_reserve(&fifteenth, fifteenth_body, 202, 200)
        .expect("accepted");
    assert!(fifteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fifteenth_stored.handle),
        Some(fifteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(thirteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(
        queue.body(fifteenth_stored.handle),
        Some(fifteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(fifteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let sixteenth = PutMeta {
        name: "q.jpg".to_string(),
        size: 0,
        sha256: "q".to_string(),
        ..two.clone()
    };
    let sixteenth_body = b"ed";
    let sixteenth_stored = queue
        .put_leaving_reserve(&sixteenth, sixteenth_body, 202, 200)
        .expect("accepted");
    assert!(sixteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(sixteenth_stored.handle),
        Some(sixteenth_body.as_slice())
    );
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let seventeenth = PutMeta {
        name: "r.jpg".to_string(),
        size: 0,
        sha256: "r".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&seventeenth, b"c", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(sixteenth_stored.handle),
        Some(sixteenth_body.as_slice())
    );
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(sixteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eighteenth = PutMeta {
        name: "s.jpg".to_string(),
        size: 0,
        sha256: "s".to_string(),
        ..two
    };
    let eighteenth_body = b"b";
    let eighteenth_stored = queue
        .put_leaving_reserve(&eighteenth, eighteenth_body, 202, 200)
        .expect("accepted");
    assert!(eighteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let nineteenth = PutMeta {
        name: "t.jpg".to_string(),
        size: 0,
        sha256: "t".to_string(),
        ..eighteenth.clone()
    };
    let nineteenth_body = b"";
    let nineteenth_stored = queue
        .put_leaving_reserve(&nineteenth, nineteenth_body, 202, 200)
        .expect("accepted");
    assert!(nineteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(nineteenth_stored.handle),
        Some(nineteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twentieth = PutMeta {
        name: "u.jpg".to_string(),
        size: 0,
        sha256: "u".to_string(),
        ..eighteenth
    };
    assert!(queue
        .put_leaving_reserve(&twentieth, b"az", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(nineteenth_stored.handle),
        Some(nineteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(nineteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_first = PutMeta {
        name: "v.jpg".to_string(),
        size: 0,
        sha256: "v".to_string(),
        ..twentieth.clone()
    };
    let twenty_first_body = b"a";
    let twenty_first_stored = queue
        .put_leaving_reserve(&twenty_first, twenty_first_body, 202, 200)
        .expect("accepted");
    assert!(twenty_first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_second = PutMeta {
        name: "w.jpg".to_string(),
        size: 0,
        sha256: "w".to_string(),
        ..twenty_first.clone()
    };
    let twenty_second_body = b"";
    let twenty_second_stored = queue
        .put_leaving_reserve(&twenty_second, twenty_second_body, 202, 200)
        .expect("accepted");
    assert!(twenty_second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_second_stored.handle),
        Some(twenty_second_body.as_slice())
    );
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_second_stored.handle);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_third = PutMeta {
        name: "x.jpg".to_string(),
        size: 0,
        sha256: "x".to_string(),
        ..twenty_second.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_third, b"y", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_first_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_fourth = PutMeta {
        name: "y.jpg".to_string(),
        size: 0,
        sha256: "y".to_string(),
        ..twenty_third.clone()
    };
    let twenty_fourth_body = b"z";
    let twenty_fourth_stored = queue
        .put_leaving_reserve(&twenty_fourth, twenty_fourth_body, 202, 200)
        .expect("accepted");
    assert!(twenty_fourth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_fifth = PutMeta {
        name: "z.jpg".to_string(),
        size: 0,
        sha256: "z".to_string(),
        ..twenty_fourth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_fifth, b"d", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(eighteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_sixth = PutMeta {
        name: "aa.jpg".to_string(),
        size: 0,
        sha256: "aa".to_string(),
        ..twenty_fifth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_sixth, b"qp", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_seventh = PutMeta {
        name: "ab.jpg".to_string(),
        size: 0,
        sha256: "ab".to_string(),
        ..twenty_sixth.clone()
    };
    let twenty_seventh_body = b"e";
    let twenty_seventh_stored = queue
        .put_leaving_reserve(&twenty_seventh, twenty_seventh_body, 202, 200)
        .expect("accepted");
    assert!(twenty_seventh_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_seventh_stored.handle),
        Some(twenty_seventh_body.as_slice())
    );
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_fourth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(
        queue.body(twenty_seventh_stored.handle),
        Some(twenty_seventh_body.as_slice())
    );
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_seventh_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_eighth = PutMeta {
        name: "ac.jpg".to_string(),
        size: 0,
        sha256: "ac".to_string(),
        ..twenty_seventh.clone()
    };
    let twenty_eighth_body = b"on";
    let twenty_eighth_stored = queue
        .put_leaving_reserve(&twenty_eighth, twenty_eighth_body, 202, 200)
        .expect("accepted");
    assert!(twenty_eighth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_eighth_stored.handle),
        Some(twenty_eighth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_ninth = PutMeta {
        name: "ad.jpg".to_string(),
        size: 0,
        sha256: "ad".to_string(),
        ..twenty_eighth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_ninth, b"m", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_eighth_stored.handle),
        Some(twenty_eighth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);
}

#[test]
fn a_one_byte_body_fits_after_the_two_byte_body_is_canceled() {
    let mut queue = UploadQueue::default();
    let two = PutMeta {
        name: "a.jpg".to_string(),
        size: 0,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let two_body = b"xy";
    let stored = queue
        .put_leaving_reserve(&two, two_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(two_body.as_slice()));

    queue.cancel(stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(stored.handle), None);

    let first = PutMeta {
        name: "b.jpg".to_string(),
        size: 0,
        sha256: "b".to_string(),
        ..two.clone()
    };
    let first_body = b"z";
    let first_stored = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let second = PutMeta {
        name: "c.jpg".to_string(),
        size: 0,
        sha256: "c".to_string(),
        ..two.clone()
    };
    let second_body = b"w";
    let second_stored = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let third = PutMeta {
        name: "d.jpg".to_string(),
        size: 0,
        sha256: "d".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&third, b"v", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(first_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    let fourth = PutMeta {
        name: "e.jpg".to_string(),
        size: 0,
        sha256: "e".to_string(),
        ..two.clone()
    };
    let fourth_body = b"u";
    let fourth_stored = queue
        .put_leaving_reserve(&fourth, fourth_body, 202, 200)
        .expect("accepted");
    assert!(fourth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifth = PutMeta {
        name: "f.jpg".to_string(),
        size: 0,
        sha256: "f".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&fifth, b"t", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(second_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(fourth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let sixth = PutMeta {
        name: "g.jpg".to_string(),
        size: 0,
        sha256: "g".to_string(),
        ..two.clone()
    };
    let sixth_body = b"sr";
    let sixth_stored = queue
        .put_leaving_reserve(&sixth, sixth_body, 202, 200)
        .expect("accepted");
    assert!(sixth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let seventh = PutMeta {
        name: "h.jpg".to_string(),
        size: 0,
        sha256: "h".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&seventh, b"q", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(sixth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eighth = PutMeta {
        name: "i.jpg".to_string(),
        size: 0,
        sha256: "i".to_string(),
        ..two.clone()
    };
    let eighth_body = b"p";
    let eighth_stored = queue
        .put_leaving_reserve(&eighth, eighth_body, 202, 200)
        .expect("accepted");
    assert!(eighth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let ninth = PutMeta {
        name: "j.jpg".to_string(),
        size: 0,
        sha256: "j".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&ninth, b"nm", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let tenth = PutMeta {
        name: "k.jpg".to_string(),
        size: 0,
        sha256: "k".to_string(),
        ..two.clone()
    };
    let tenth_body = b"o";
    let tenth_stored = queue
        .put_leaving_reserve(&tenth, tenth_body, 202, 200)
        .expect("accepted");
    assert!(tenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eleventh = PutMeta {
        name: "l.jpg".to_string(),
        size: 0,
        sha256: "l".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&eleventh, b"l", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(tenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twelfth = PutMeta {
        name: "m.jpg".to_string(),
        size: 0,
        sha256: "m".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twelfth, b"kj", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirteenth = PutMeta {
        name: "n.jpg".to_string(),
        size: 0,
        sha256: "n".to_string(),
        ..two.clone()
    };
    let thirteenth_body = b"i";
    let thirteenth_stored = queue
        .put_leaving_reserve(&thirteenth, thirteenth_body, 202, 200)
        .expect("accepted");
    assert!(thirteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(eighth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fourteenth = PutMeta {
        name: "o.jpg".to_string(),
        size: 0,
        sha256: "o".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&fourteenth, b"hg", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifteenth = PutMeta {
        name: "p.jpg".to_string(),
        size: 0,
        sha256: "p".to_string(),
        ..two.clone()
    };
    let fifteenth_body = b"f";
    let fifteenth_stored = queue
        .put_leaving_reserve(&fifteenth, fifteenth_body, 202, 200)
        .expect("accepted");
    assert!(fifteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fifteenth_stored.handle),
        Some(fifteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(thirteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(
        queue.body(fifteenth_stored.handle),
        Some(fifteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(fifteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let sixteenth = PutMeta {
        name: "q.jpg".to_string(),
        size: 0,
        sha256: "q".to_string(),
        ..two.clone()
    };
    let sixteenth_body = b"ed";
    let sixteenth_stored = queue
        .put_leaving_reserve(&sixteenth, sixteenth_body, 202, 200)
        .expect("accepted");
    assert!(sixteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(sixteenth_stored.handle),
        Some(sixteenth_body.as_slice())
    );
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let seventeenth = PutMeta {
        name: "r.jpg".to_string(),
        size: 0,
        sha256: "r".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&seventeenth, b"c", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(sixteenth_stored.handle),
        Some(sixteenth_body.as_slice())
    );
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(sixteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eighteenth = PutMeta {
        name: "s.jpg".to_string(),
        size: 0,
        sha256: "s".to_string(),
        ..two
    };
    let eighteenth_body = b"b";
    let eighteenth_stored = queue
        .put_leaving_reserve(&eighteenth, eighteenth_body, 202, 200)
        .expect("accepted");
    assert!(eighteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let nineteenth = PutMeta {
        name: "t.jpg".to_string(),
        size: 0,
        sha256: "t".to_string(),
        ..eighteenth.clone()
    };
    let nineteenth_body = b"";
    let nineteenth_stored = queue
        .put_leaving_reserve(&nineteenth, nineteenth_body, 202, 200)
        .expect("accepted");
    assert!(nineteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(nineteenth_stored.handle),
        Some(nineteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twentieth = PutMeta {
        name: "u.jpg".to_string(),
        size: 0,
        sha256: "u".to_string(),
        ..eighteenth
    };
    assert!(queue
        .put_leaving_reserve(&twentieth, b"az", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(nineteenth_stored.handle),
        Some(nineteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(nineteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_first = PutMeta {
        name: "v.jpg".to_string(),
        size: 0,
        sha256: "v".to_string(),
        ..twentieth.clone()
    };
    let twenty_first_body = b"a";
    let twenty_first_stored = queue
        .put_leaving_reserve(&twenty_first, twenty_first_body, 202, 200)
        .expect("accepted");
    assert!(twenty_first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_second = PutMeta {
        name: "w.jpg".to_string(),
        size: 0,
        sha256: "w".to_string(),
        ..twenty_first.clone()
    };
    let twenty_second_body = b"";
    let twenty_second_stored = queue
        .put_leaving_reserve(&twenty_second, twenty_second_body, 202, 200)
        .expect("accepted");
    assert!(twenty_second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_second_stored.handle),
        Some(twenty_second_body.as_slice())
    );
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_second_stored.handle);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_third = PutMeta {
        name: "x.jpg".to_string(),
        size: 0,
        sha256: "x".to_string(),
        ..twenty_second.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_third, b"y", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_first_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_fourth = PutMeta {
        name: "y.jpg".to_string(),
        size: 0,
        sha256: "y".to_string(),
        ..twenty_third.clone()
    };
    let twenty_fourth_body = b"z";
    let twenty_fourth_stored = queue
        .put_leaving_reserve(&twenty_fourth, twenty_fourth_body, 202, 200)
        .expect("accepted");
    assert!(twenty_fourth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_fifth = PutMeta {
        name: "z.jpg".to_string(),
        size: 0,
        sha256: "z".to_string(),
        ..twenty_fourth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_fifth, b"d", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(eighteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_sixth = PutMeta {
        name: "aa.jpg".to_string(),
        size: 0,
        sha256: "aa".to_string(),
        ..twenty_fifth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_sixth, b"qp", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_seventh = PutMeta {
        name: "ab.jpg".to_string(),
        size: 0,
        sha256: "ab".to_string(),
        ..twenty_sixth.clone()
    };
    let twenty_seventh_body = b"e";
    let twenty_seventh_stored = queue
        .put_leaving_reserve(&twenty_seventh, twenty_seventh_body, 202, 200)
        .expect("accepted");
    assert!(twenty_seventh_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_seventh_stored.handle),
        Some(twenty_seventh_body.as_slice())
    );
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_fourth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(
        queue.body(twenty_seventh_stored.handle),
        Some(twenty_seventh_body.as_slice())
    );
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_seventh_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_eighth = PutMeta {
        name: "ac.jpg".to_string(),
        size: 0,
        sha256: "ac".to_string(),
        ..twenty_seventh.clone()
    };
    let twenty_eighth_body = b"on";
    let twenty_eighth_stored = queue
        .put_leaving_reserve(&twenty_eighth, twenty_eighth_body, 202, 200)
        .expect("accepted");
    assert!(twenty_eighth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_eighth_stored.handle),
        Some(twenty_eighth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_ninth = PutMeta {
        name: "ad.jpg".to_string(),
        size: 0,
        sha256: "ad".to_string(),
        ..twenty_eighth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_ninth, b"m", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_eighth_stored.handle),
        Some(twenty_eighth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_eighth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirtieth = PutMeta {
        name: "ae.jpg".to_string(),
        size: 0,
        sha256: "ae".to_string(),
        ..twenty_ninth.clone()
    };
    let thirtieth_body = b"l";
    let thirtieth_stored = queue
        .put_leaving_reserve(&thirtieth, thirtieth_body, 202, 200)
        .expect("accepted");
    assert!(thirtieth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_first = PutMeta {
        name: "af.jpg".to_string(),
        size: 0,
        sha256: "af".to_string(),
        ..thirtieth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_first, b"kj", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);
}

#[test]
fn a_second_one_byte_body_fills_the_slack_to_two() {
    let mut queue = UploadQueue::default();
    let two = PutMeta {
        name: "a.jpg".to_string(),
        size: 0,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let two_body = b"xy";
    let stored = queue
        .put_leaving_reserve(&two, two_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(two_body.as_slice()));

    queue.cancel(stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(stored.handle), None);

    let first = PutMeta {
        name: "b.jpg".to_string(),
        size: 0,
        sha256: "b".to_string(),
        ..two.clone()
    };
    let first_body = b"z";
    let first_stored = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let second = PutMeta {
        name: "c.jpg".to_string(),
        size: 0,
        sha256: "c".to_string(),
        ..two.clone()
    };
    let second_body = b"w";
    let second_stored = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let third = PutMeta {
        name: "d.jpg".to_string(),
        size: 0,
        sha256: "d".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&third, b"v", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(first_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    let fourth = PutMeta {
        name: "e.jpg".to_string(),
        size: 0,
        sha256: "e".to_string(),
        ..two.clone()
    };
    let fourth_body = b"u";
    let fourth_stored = queue
        .put_leaving_reserve(&fourth, fourth_body, 202, 200)
        .expect("accepted");
    assert!(fourth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifth = PutMeta {
        name: "f.jpg".to_string(),
        size: 0,
        sha256: "f".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&fifth, b"t", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(second_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(fourth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let sixth = PutMeta {
        name: "g.jpg".to_string(),
        size: 0,
        sha256: "g".to_string(),
        ..two.clone()
    };
    let sixth_body = b"sr";
    let sixth_stored = queue
        .put_leaving_reserve(&sixth, sixth_body, 202, 200)
        .expect("accepted");
    assert!(sixth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let seventh = PutMeta {
        name: "h.jpg".to_string(),
        size: 0,
        sha256: "h".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&seventh, b"q", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(sixth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eighth = PutMeta {
        name: "i.jpg".to_string(),
        size: 0,
        sha256: "i".to_string(),
        ..two.clone()
    };
    let eighth_body = b"p";
    let eighth_stored = queue
        .put_leaving_reserve(&eighth, eighth_body, 202, 200)
        .expect("accepted");
    assert!(eighth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let ninth = PutMeta {
        name: "j.jpg".to_string(),
        size: 0,
        sha256: "j".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&ninth, b"nm", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let tenth = PutMeta {
        name: "k.jpg".to_string(),
        size: 0,
        sha256: "k".to_string(),
        ..two.clone()
    };
    let tenth_body = b"o";
    let tenth_stored = queue
        .put_leaving_reserve(&tenth, tenth_body, 202, 200)
        .expect("accepted");
    assert!(tenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eleventh = PutMeta {
        name: "l.jpg".to_string(),
        size: 0,
        sha256: "l".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&eleventh, b"l", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(tenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twelfth = PutMeta {
        name: "m.jpg".to_string(),
        size: 0,
        sha256: "m".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twelfth, b"kj", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirteenth = PutMeta {
        name: "n.jpg".to_string(),
        size: 0,
        sha256: "n".to_string(),
        ..two.clone()
    };
    let thirteenth_body = b"i";
    let thirteenth_stored = queue
        .put_leaving_reserve(&thirteenth, thirteenth_body, 202, 200)
        .expect("accepted");
    assert!(thirteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(eighth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fourteenth = PutMeta {
        name: "o.jpg".to_string(),
        size: 0,
        sha256: "o".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&fourteenth, b"hg", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifteenth = PutMeta {
        name: "p.jpg".to_string(),
        size: 0,
        sha256: "p".to_string(),
        ..two.clone()
    };
    let fifteenth_body = b"f";
    let fifteenth_stored = queue
        .put_leaving_reserve(&fifteenth, fifteenth_body, 202, 200)
        .expect("accepted");
    assert!(fifteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fifteenth_stored.handle),
        Some(fifteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(thirteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(
        queue.body(fifteenth_stored.handle),
        Some(fifteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(fifteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let sixteenth = PutMeta {
        name: "q.jpg".to_string(),
        size: 0,
        sha256: "q".to_string(),
        ..two.clone()
    };
    let sixteenth_body = b"ed";
    let sixteenth_stored = queue
        .put_leaving_reserve(&sixteenth, sixteenth_body, 202, 200)
        .expect("accepted");
    assert!(sixteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(sixteenth_stored.handle),
        Some(sixteenth_body.as_slice())
    );
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let seventeenth = PutMeta {
        name: "r.jpg".to_string(),
        size: 0,
        sha256: "r".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&seventeenth, b"c", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(sixteenth_stored.handle),
        Some(sixteenth_body.as_slice())
    );
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(sixteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eighteenth = PutMeta {
        name: "s.jpg".to_string(),
        size: 0,
        sha256: "s".to_string(),
        ..two
    };
    let eighteenth_body = b"b";
    let eighteenth_stored = queue
        .put_leaving_reserve(&eighteenth, eighteenth_body, 202, 200)
        .expect("accepted");
    assert!(eighteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let nineteenth = PutMeta {
        name: "t.jpg".to_string(),
        size: 0,
        sha256: "t".to_string(),
        ..eighteenth.clone()
    };
    let nineteenth_body = b"";
    let nineteenth_stored = queue
        .put_leaving_reserve(&nineteenth, nineteenth_body, 202, 200)
        .expect("accepted");
    assert!(nineteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(nineteenth_stored.handle),
        Some(nineteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twentieth = PutMeta {
        name: "u.jpg".to_string(),
        size: 0,
        sha256: "u".to_string(),
        ..eighteenth
    };
    assert!(queue
        .put_leaving_reserve(&twentieth, b"az", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(nineteenth_stored.handle),
        Some(nineteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(nineteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_first = PutMeta {
        name: "v.jpg".to_string(),
        size: 0,
        sha256: "v".to_string(),
        ..twentieth.clone()
    };
    let twenty_first_body = b"a";
    let twenty_first_stored = queue
        .put_leaving_reserve(&twenty_first, twenty_first_body, 202, 200)
        .expect("accepted");
    assert!(twenty_first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_second = PutMeta {
        name: "w.jpg".to_string(),
        size: 0,
        sha256: "w".to_string(),
        ..twenty_first.clone()
    };
    let twenty_second_body = b"";
    let twenty_second_stored = queue
        .put_leaving_reserve(&twenty_second, twenty_second_body, 202, 200)
        .expect("accepted");
    assert!(twenty_second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_second_stored.handle),
        Some(twenty_second_body.as_slice())
    );
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_second_stored.handle);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_third = PutMeta {
        name: "x.jpg".to_string(),
        size: 0,
        sha256: "x".to_string(),
        ..twenty_second.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_third, b"y", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_first_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_fourth = PutMeta {
        name: "y.jpg".to_string(),
        size: 0,
        sha256: "y".to_string(),
        ..twenty_third.clone()
    };
    let twenty_fourth_body = b"z";
    let twenty_fourth_stored = queue
        .put_leaving_reserve(&twenty_fourth, twenty_fourth_body, 202, 200)
        .expect("accepted");
    assert!(twenty_fourth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_fifth = PutMeta {
        name: "z.jpg".to_string(),
        size: 0,
        sha256: "z".to_string(),
        ..twenty_fourth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_fifth, b"d", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(eighteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_sixth = PutMeta {
        name: "aa.jpg".to_string(),
        size: 0,
        sha256: "aa".to_string(),
        ..twenty_fifth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_sixth, b"qp", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_seventh = PutMeta {
        name: "ab.jpg".to_string(),
        size: 0,
        sha256: "ab".to_string(),
        ..twenty_sixth.clone()
    };
    let twenty_seventh_body = b"e";
    let twenty_seventh_stored = queue
        .put_leaving_reserve(&twenty_seventh, twenty_seventh_body, 202, 200)
        .expect("accepted");
    assert!(twenty_seventh_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_seventh_stored.handle),
        Some(twenty_seventh_body.as_slice())
    );
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_fourth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(
        queue.body(twenty_seventh_stored.handle),
        Some(twenty_seventh_body.as_slice())
    );
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_seventh_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_eighth = PutMeta {
        name: "ac.jpg".to_string(),
        size: 0,
        sha256: "ac".to_string(),
        ..twenty_seventh.clone()
    };
    let twenty_eighth_body = b"on";
    let twenty_eighth_stored = queue
        .put_leaving_reserve(&twenty_eighth, twenty_eighth_body, 202, 200)
        .expect("accepted");
    assert!(twenty_eighth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_eighth_stored.handle),
        Some(twenty_eighth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_ninth = PutMeta {
        name: "ad.jpg".to_string(),
        size: 0,
        sha256: "ad".to_string(),
        ..twenty_eighth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_ninth, b"m", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_eighth_stored.handle),
        Some(twenty_eighth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_eighth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirtieth = PutMeta {
        name: "ae.jpg".to_string(),
        size: 0,
        sha256: "ae".to_string(),
        ..twenty_ninth.clone()
    };
    let thirtieth_body = b"l";
    let thirtieth_stored = queue
        .put_leaving_reserve(&thirtieth, thirtieth_body, 202, 200)
        .expect("accepted");
    assert!(thirtieth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_first = PutMeta {
        name: "af.jpg".to_string(),
        size: 0,
        sha256: "af".to_string(),
        ..thirtieth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_first, b"kj", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_second = PutMeta {
        name: "ag.jpg".to_string(),
        size: 0,
        sha256: "ag".to_string(),
        ..thirty_first.clone()
    };
    let thirty_second_body = b"i";
    let thirty_second_stored = queue
        .put_leaving_reserve(&thirty_second, thirty_second_body, 202, 200)
        .expect("accepted");
    assert!(thirty_second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirty_second_stored.handle),
        Some(thirty_second_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_third = PutMeta {
        name: "ah.jpg".to_string(),
        size: 0,
        sha256: "ah".to_string(),
        ..thirty_second.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_third, b"h", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirty_second_stored.handle),
        Some(thirty_second_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);
}

#[test]
fn a_two_byte_body_still_misses_after_the_newer_byte_is_canceled() {
    let mut queue = UploadQueue::default();
    let two = PutMeta {
        name: "a.jpg".to_string(),
        size: 0,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let two_body = b"xy";
    let stored = queue
        .put_leaving_reserve(&two, two_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(two_body.as_slice()));

    queue.cancel(stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(stored.handle), None);

    let first = PutMeta {
        name: "b.jpg".to_string(),
        size: 0,
        sha256: "b".to_string(),
        ..two.clone()
    };
    let first_body = b"z";
    let first_stored = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let second = PutMeta {
        name: "c.jpg".to_string(),
        size: 0,
        sha256: "c".to_string(),
        ..two.clone()
    };
    let second_body = b"w";
    let second_stored = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let third = PutMeta {
        name: "d.jpg".to_string(),
        size: 0,
        sha256: "d".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&third, b"v", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(first_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    let fourth = PutMeta {
        name: "e.jpg".to_string(),
        size: 0,
        sha256: "e".to_string(),
        ..two.clone()
    };
    let fourth_body = b"u";
    let fourth_stored = queue
        .put_leaving_reserve(&fourth, fourth_body, 202, 200)
        .expect("accepted");
    assert!(fourth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifth = PutMeta {
        name: "f.jpg".to_string(),
        size: 0,
        sha256: "f".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&fifth, b"t", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(second_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(fourth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let sixth = PutMeta {
        name: "g.jpg".to_string(),
        size: 0,
        sha256: "g".to_string(),
        ..two.clone()
    };
    let sixth_body = b"sr";
    let sixth_stored = queue
        .put_leaving_reserve(&sixth, sixth_body, 202, 200)
        .expect("accepted");
    assert!(sixth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let seventh = PutMeta {
        name: "h.jpg".to_string(),
        size: 0,
        sha256: "h".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&seventh, b"q", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(sixth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eighth = PutMeta {
        name: "i.jpg".to_string(),
        size: 0,
        sha256: "i".to_string(),
        ..two.clone()
    };
    let eighth_body = b"p";
    let eighth_stored = queue
        .put_leaving_reserve(&eighth, eighth_body, 202, 200)
        .expect("accepted");
    assert!(eighth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let ninth = PutMeta {
        name: "j.jpg".to_string(),
        size: 0,
        sha256: "j".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&ninth, b"nm", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let tenth = PutMeta {
        name: "k.jpg".to_string(),
        size: 0,
        sha256: "k".to_string(),
        ..two.clone()
    };
    let tenth_body = b"o";
    let tenth_stored = queue
        .put_leaving_reserve(&tenth, tenth_body, 202, 200)
        .expect("accepted");
    assert!(tenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eleventh = PutMeta {
        name: "l.jpg".to_string(),
        size: 0,
        sha256: "l".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&eleventh, b"l", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(tenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twelfth = PutMeta {
        name: "m.jpg".to_string(),
        size: 0,
        sha256: "m".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twelfth, b"kj", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirteenth = PutMeta {
        name: "n.jpg".to_string(),
        size: 0,
        sha256: "n".to_string(),
        ..two.clone()
    };
    let thirteenth_body = b"i";
    let thirteenth_stored = queue
        .put_leaving_reserve(&thirteenth, thirteenth_body, 202, 200)
        .expect("accepted");
    assert!(thirteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(eighth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fourteenth = PutMeta {
        name: "o.jpg".to_string(),
        size: 0,
        sha256: "o".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&fourteenth, b"hg", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifteenth = PutMeta {
        name: "p.jpg".to_string(),
        size: 0,
        sha256: "p".to_string(),
        ..two.clone()
    };
    let fifteenth_body = b"f";
    let fifteenth_stored = queue
        .put_leaving_reserve(&fifteenth, fifteenth_body, 202, 200)
        .expect("accepted");
    assert!(fifteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fifteenth_stored.handle),
        Some(fifteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(thirteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(
        queue.body(fifteenth_stored.handle),
        Some(fifteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(fifteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let sixteenth = PutMeta {
        name: "q.jpg".to_string(),
        size: 0,
        sha256: "q".to_string(),
        ..two.clone()
    };
    let sixteenth_body = b"ed";
    let sixteenth_stored = queue
        .put_leaving_reserve(&sixteenth, sixteenth_body, 202, 200)
        .expect("accepted");
    assert!(sixteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(sixteenth_stored.handle),
        Some(sixteenth_body.as_slice())
    );
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let seventeenth = PutMeta {
        name: "r.jpg".to_string(),
        size: 0,
        sha256: "r".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&seventeenth, b"c", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(sixteenth_stored.handle),
        Some(sixteenth_body.as_slice())
    );
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(sixteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eighteenth = PutMeta {
        name: "s.jpg".to_string(),
        size: 0,
        sha256: "s".to_string(),
        ..two
    };
    let eighteenth_body = b"b";
    let eighteenth_stored = queue
        .put_leaving_reserve(&eighteenth, eighteenth_body, 202, 200)
        .expect("accepted");
    assert!(eighteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let nineteenth = PutMeta {
        name: "t.jpg".to_string(),
        size: 0,
        sha256: "t".to_string(),
        ..eighteenth.clone()
    };
    let nineteenth_body = b"";
    let nineteenth_stored = queue
        .put_leaving_reserve(&nineteenth, nineteenth_body, 202, 200)
        .expect("accepted");
    assert!(nineteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(nineteenth_stored.handle),
        Some(nineteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twentieth = PutMeta {
        name: "u.jpg".to_string(),
        size: 0,
        sha256: "u".to_string(),
        ..eighteenth
    };
    assert!(queue
        .put_leaving_reserve(&twentieth, b"az", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(nineteenth_stored.handle),
        Some(nineteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(nineteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_first = PutMeta {
        name: "v.jpg".to_string(),
        size: 0,
        sha256: "v".to_string(),
        ..twentieth.clone()
    };
    let twenty_first_body = b"a";
    let twenty_first_stored = queue
        .put_leaving_reserve(&twenty_first, twenty_first_body, 202, 200)
        .expect("accepted");
    assert!(twenty_first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_second = PutMeta {
        name: "w.jpg".to_string(),
        size: 0,
        sha256: "w".to_string(),
        ..twenty_first.clone()
    };
    let twenty_second_body = b"";
    let twenty_second_stored = queue
        .put_leaving_reserve(&twenty_second, twenty_second_body, 202, 200)
        .expect("accepted");
    assert!(twenty_second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_second_stored.handle),
        Some(twenty_second_body.as_slice())
    );
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_second_stored.handle);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_third = PutMeta {
        name: "x.jpg".to_string(),
        size: 0,
        sha256: "x".to_string(),
        ..twenty_second.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_third, b"y", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_first_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_fourth = PutMeta {
        name: "y.jpg".to_string(),
        size: 0,
        sha256: "y".to_string(),
        ..twenty_third.clone()
    };
    let twenty_fourth_body = b"z";
    let twenty_fourth_stored = queue
        .put_leaving_reserve(&twenty_fourth, twenty_fourth_body, 202, 200)
        .expect("accepted");
    assert!(twenty_fourth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_fifth = PutMeta {
        name: "z.jpg".to_string(),
        size: 0,
        sha256: "z".to_string(),
        ..twenty_fourth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_fifth, b"d", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(eighteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_sixth = PutMeta {
        name: "aa.jpg".to_string(),
        size: 0,
        sha256: "aa".to_string(),
        ..twenty_fifth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_sixth, b"qp", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_seventh = PutMeta {
        name: "ab.jpg".to_string(),
        size: 0,
        sha256: "ab".to_string(),
        ..twenty_sixth.clone()
    };
    let twenty_seventh_body = b"e";
    let twenty_seventh_stored = queue
        .put_leaving_reserve(&twenty_seventh, twenty_seventh_body, 202, 200)
        .expect("accepted");
    assert!(twenty_seventh_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_seventh_stored.handle),
        Some(twenty_seventh_body.as_slice())
    );
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_fourth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(
        queue.body(twenty_seventh_stored.handle),
        Some(twenty_seventh_body.as_slice())
    );
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_seventh_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_eighth = PutMeta {
        name: "ac.jpg".to_string(),
        size: 0,
        sha256: "ac".to_string(),
        ..twenty_seventh.clone()
    };
    let twenty_eighth_body = b"on";
    let twenty_eighth_stored = queue
        .put_leaving_reserve(&twenty_eighth, twenty_eighth_body, 202, 200)
        .expect("accepted");
    assert!(twenty_eighth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_eighth_stored.handle),
        Some(twenty_eighth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_ninth = PutMeta {
        name: "ad.jpg".to_string(),
        size: 0,
        sha256: "ad".to_string(),
        ..twenty_eighth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_ninth, b"m", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_eighth_stored.handle),
        Some(twenty_eighth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_eighth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirtieth = PutMeta {
        name: "ae.jpg".to_string(),
        size: 0,
        sha256: "ae".to_string(),
        ..twenty_ninth.clone()
    };
    let thirtieth_body = b"l";
    let thirtieth_stored = queue
        .put_leaving_reserve(&thirtieth, thirtieth_body, 202, 200)
        .expect("accepted");
    assert!(thirtieth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_first = PutMeta {
        name: "af.jpg".to_string(),
        size: 0,
        sha256: "af".to_string(),
        ..thirtieth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_first, b"kj", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_second = PutMeta {
        name: "ag.jpg".to_string(),
        size: 0,
        sha256: "ag".to_string(),
        ..thirty_first.clone()
    };
    let thirty_second_body = b"i";
    let thirty_second_stored = queue
        .put_leaving_reserve(&thirty_second, thirty_second_body, 202, 200)
        .expect("accepted");
    assert!(thirty_second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirty_second_stored.handle),
        Some(thirty_second_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_third = PutMeta {
        name: "ah.jpg".to_string(),
        size: 0,
        sha256: "ah".to_string(),
        ..thirty_second.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_third, b"h", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirty_second_stored.handle),
        Some(thirty_second_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(thirty_second_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_fourth = PutMeta {
        name: "ai.jpg".to_string(),
        size: 0,
        sha256: "ai".to_string(),
        ..thirty_third.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_fourth, b"ih", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);
}

#[test]
fn a_one_byte_body_fills_the_slack_after_the_newer_byte_is_canceled() {
    let mut queue = UploadQueue::default();
    let two = PutMeta {
        name: "a.jpg".to_string(),
        size: 0,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let two_body = b"xy";
    let stored = queue
        .put_leaving_reserve(&two, two_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(two_body.as_slice()));

    queue.cancel(stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(stored.handle), None);

    let first = PutMeta {
        name: "b.jpg".to_string(),
        size: 0,
        sha256: "b".to_string(),
        ..two.clone()
    };
    let first_body = b"z";
    let first_stored = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let second = PutMeta {
        name: "c.jpg".to_string(),
        size: 0,
        sha256: "c".to_string(),
        ..two.clone()
    };
    let second_body = b"w";
    let second_stored = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let third = PutMeta {
        name: "d.jpg".to_string(),
        size: 0,
        sha256: "d".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&third, b"v", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(first_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    let fourth = PutMeta {
        name: "e.jpg".to_string(),
        size: 0,
        sha256: "e".to_string(),
        ..two.clone()
    };
    let fourth_body = b"u";
    let fourth_stored = queue
        .put_leaving_reserve(&fourth, fourth_body, 202, 200)
        .expect("accepted");
    assert!(fourth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifth = PutMeta {
        name: "f.jpg".to_string(),
        size: 0,
        sha256: "f".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&fifth, b"t", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(second_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(fourth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let sixth = PutMeta {
        name: "g.jpg".to_string(),
        size: 0,
        sha256: "g".to_string(),
        ..two.clone()
    };
    let sixth_body = b"sr";
    let sixth_stored = queue
        .put_leaving_reserve(&sixth, sixth_body, 202, 200)
        .expect("accepted");
    assert!(sixth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let seventh = PutMeta {
        name: "h.jpg".to_string(),
        size: 0,
        sha256: "h".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&seventh, b"q", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(sixth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eighth = PutMeta {
        name: "i.jpg".to_string(),
        size: 0,
        sha256: "i".to_string(),
        ..two.clone()
    };
    let eighth_body = b"p";
    let eighth_stored = queue
        .put_leaving_reserve(&eighth, eighth_body, 202, 200)
        .expect("accepted");
    assert!(eighth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let ninth = PutMeta {
        name: "j.jpg".to_string(),
        size: 0,
        sha256: "j".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&ninth, b"nm", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let tenth = PutMeta {
        name: "k.jpg".to_string(),
        size: 0,
        sha256: "k".to_string(),
        ..two.clone()
    };
    let tenth_body = b"o";
    let tenth_stored = queue
        .put_leaving_reserve(&tenth, tenth_body, 202, 200)
        .expect("accepted");
    assert!(tenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eleventh = PutMeta {
        name: "l.jpg".to_string(),
        size: 0,
        sha256: "l".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&eleventh, b"l", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(tenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twelfth = PutMeta {
        name: "m.jpg".to_string(),
        size: 0,
        sha256: "m".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twelfth, b"kj", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirteenth = PutMeta {
        name: "n.jpg".to_string(),
        size: 0,
        sha256: "n".to_string(),
        ..two.clone()
    };
    let thirteenth_body = b"i";
    let thirteenth_stored = queue
        .put_leaving_reserve(&thirteenth, thirteenth_body, 202, 200)
        .expect("accepted");
    assert!(thirteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(eighth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fourteenth = PutMeta {
        name: "o.jpg".to_string(),
        size: 0,
        sha256: "o".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&fourteenth, b"hg", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifteenth = PutMeta {
        name: "p.jpg".to_string(),
        size: 0,
        sha256: "p".to_string(),
        ..two.clone()
    };
    let fifteenth_body = b"f";
    let fifteenth_stored = queue
        .put_leaving_reserve(&fifteenth, fifteenth_body, 202, 200)
        .expect("accepted");
    assert!(fifteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fifteenth_stored.handle),
        Some(fifteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(thirteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(
        queue.body(fifteenth_stored.handle),
        Some(fifteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(fifteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let sixteenth = PutMeta {
        name: "q.jpg".to_string(),
        size: 0,
        sha256: "q".to_string(),
        ..two.clone()
    };
    let sixteenth_body = b"ed";
    let sixteenth_stored = queue
        .put_leaving_reserve(&sixteenth, sixteenth_body, 202, 200)
        .expect("accepted");
    assert!(sixteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(sixteenth_stored.handle),
        Some(sixteenth_body.as_slice())
    );
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let seventeenth = PutMeta {
        name: "r.jpg".to_string(),
        size: 0,
        sha256: "r".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&seventeenth, b"c", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(sixteenth_stored.handle),
        Some(sixteenth_body.as_slice())
    );
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(sixteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eighteenth = PutMeta {
        name: "s.jpg".to_string(),
        size: 0,
        sha256: "s".to_string(),
        ..two
    };
    let eighteenth_body = b"b";
    let eighteenth_stored = queue
        .put_leaving_reserve(&eighteenth, eighteenth_body, 202, 200)
        .expect("accepted");
    assert!(eighteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let nineteenth = PutMeta {
        name: "t.jpg".to_string(),
        size: 0,
        sha256: "t".to_string(),
        ..eighteenth.clone()
    };
    let nineteenth_body = b"";
    let nineteenth_stored = queue
        .put_leaving_reserve(&nineteenth, nineteenth_body, 202, 200)
        .expect("accepted");
    assert!(nineteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(nineteenth_stored.handle),
        Some(nineteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twentieth = PutMeta {
        name: "u.jpg".to_string(),
        size: 0,
        sha256: "u".to_string(),
        ..eighteenth
    };
    assert!(queue
        .put_leaving_reserve(&twentieth, b"az", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(nineteenth_stored.handle),
        Some(nineteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(nineteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_first = PutMeta {
        name: "v.jpg".to_string(),
        size: 0,
        sha256: "v".to_string(),
        ..twentieth.clone()
    };
    let twenty_first_body = b"a";
    let twenty_first_stored = queue
        .put_leaving_reserve(&twenty_first, twenty_first_body, 202, 200)
        .expect("accepted");
    assert!(twenty_first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_second = PutMeta {
        name: "w.jpg".to_string(),
        size: 0,
        sha256: "w".to_string(),
        ..twenty_first.clone()
    };
    let twenty_second_body = b"";
    let twenty_second_stored = queue
        .put_leaving_reserve(&twenty_second, twenty_second_body, 202, 200)
        .expect("accepted");
    assert!(twenty_second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_second_stored.handle),
        Some(twenty_second_body.as_slice())
    );
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_second_stored.handle);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_third = PutMeta {
        name: "x.jpg".to_string(),
        size: 0,
        sha256: "x".to_string(),
        ..twenty_second.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_third, b"y", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_first_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_fourth = PutMeta {
        name: "y.jpg".to_string(),
        size: 0,
        sha256: "y".to_string(),
        ..twenty_third.clone()
    };
    let twenty_fourth_body = b"z";
    let twenty_fourth_stored = queue
        .put_leaving_reserve(&twenty_fourth, twenty_fourth_body, 202, 200)
        .expect("accepted");
    assert!(twenty_fourth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_fifth = PutMeta {
        name: "z.jpg".to_string(),
        size: 0,
        sha256: "z".to_string(),
        ..twenty_fourth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_fifth, b"d", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(eighteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_sixth = PutMeta {
        name: "aa.jpg".to_string(),
        size: 0,
        sha256: "aa".to_string(),
        ..twenty_fifth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_sixth, b"qp", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_seventh = PutMeta {
        name: "ab.jpg".to_string(),
        size: 0,
        sha256: "ab".to_string(),
        ..twenty_sixth.clone()
    };
    let twenty_seventh_body = b"e";
    let twenty_seventh_stored = queue
        .put_leaving_reserve(&twenty_seventh, twenty_seventh_body, 202, 200)
        .expect("accepted");
    assert!(twenty_seventh_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_seventh_stored.handle),
        Some(twenty_seventh_body.as_slice())
    );
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_fourth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(
        queue.body(twenty_seventh_stored.handle),
        Some(twenty_seventh_body.as_slice())
    );
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_seventh_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_eighth = PutMeta {
        name: "ac.jpg".to_string(),
        size: 0,
        sha256: "ac".to_string(),
        ..twenty_seventh.clone()
    };
    let twenty_eighth_body = b"on";
    let twenty_eighth_stored = queue
        .put_leaving_reserve(&twenty_eighth, twenty_eighth_body, 202, 200)
        .expect("accepted");
    assert!(twenty_eighth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_eighth_stored.handle),
        Some(twenty_eighth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_ninth = PutMeta {
        name: "ad.jpg".to_string(),
        size: 0,
        sha256: "ad".to_string(),
        ..twenty_eighth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_ninth, b"m", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_eighth_stored.handle),
        Some(twenty_eighth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_eighth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirtieth = PutMeta {
        name: "ae.jpg".to_string(),
        size: 0,
        sha256: "ae".to_string(),
        ..twenty_ninth.clone()
    };
    let thirtieth_body = b"l";
    let thirtieth_stored = queue
        .put_leaving_reserve(&thirtieth, thirtieth_body, 202, 200)
        .expect("accepted");
    assert!(thirtieth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_first = PutMeta {
        name: "af.jpg".to_string(),
        size: 0,
        sha256: "af".to_string(),
        ..thirtieth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_first, b"kj", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_second = PutMeta {
        name: "ag.jpg".to_string(),
        size: 0,
        sha256: "ag".to_string(),
        ..thirty_first.clone()
    };
    let thirty_second_body = b"i";
    let thirty_second_stored = queue
        .put_leaving_reserve(&thirty_second, thirty_second_body, 202, 200)
        .expect("accepted");
    assert!(thirty_second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirty_second_stored.handle),
        Some(thirty_second_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_third = PutMeta {
        name: "ah.jpg".to_string(),
        size: 0,
        sha256: "ah".to_string(),
        ..thirty_second.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_third, b"h", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirty_second_stored.handle),
        Some(thirty_second_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(thirty_second_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_fourth = PutMeta {
        name: "ai.jpg".to_string(),
        size: 0,
        sha256: "ai".to_string(),
        ..thirty_third.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_fourth, b"ih", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_fifth = PutMeta {
        name: "aj.jpg".to_string(),
        size: 0,
        sha256: "aj".to_string(),
        ..thirty_fourth.clone()
    };
    let thirty_fifth_body = b"g";
    let thirty_fifth_stored = queue
        .put_leaving_reserve(&thirty_fifth, thirty_fifth_body, 202, 200)
        .expect("accepted");
    assert!(thirty_fifth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirty_fifth_stored.handle),
        Some(thirty_fifth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_sixth = PutMeta {
        name: "ak.jpg".to_string(),
        size: 0,
        sha256: "ak".to_string(),
        ..thirty_fifth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_sixth, b"f", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirty_fifth_stored.handle),
        Some(thirty_fifth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);
}

#[test]
fn a_two_byte_body_still_misses_after_the_new_byte_is_canceled() {
    let mut queue = UploadQueue::default();
    let two = PutMeta {
        name: "a.jpg".to_string(),
        size: 0,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let two_body = b"xy";
    let stored = queue
        .put_leaving_reserve(&two, two_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(two_body.as_slice()));

    queue.cancel(stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(stored.handle), None);

    let first = PutMeta {
        name: "b.jpg".to_string(),
        size: 0,
        sha256: "b".to_string(),
        ..two.clone()
    };
    let first_body = b"z";
    let first_stored = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let second = PutMeta {
        name: "c.jpg".to_string(),
        size: 0,
        sha256: "c".to_string(),
        ..two.clone()
    };
    let second_body = b"w";
    let second_stored = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let third = PutMeta {
        name: "d.jpg".to_string(),
        size: 0,
        sha256: "d".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&third, b"v", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(first_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    let fourth = PutMeta {
        name: "e.jpg".to_string(),
        size: 0,
        sha256: "e".to_string(),
        ..two.clone()
    };
    let fourth_body = b"u";
    let fourth_stored = queue
        .put_leaving_reserve(&fourth, fourth_body, 202, 200)
        .expect("accepted");
    assert!(fourth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifth = PutMeta {
        name: "f.jpg".to_string(),
        size: 0,
        sha256: "f".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&fifth, b"t", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(second_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(fourth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let sixth = PutMeta {
        name: "g.jpg".to_string(),
        size: 0,
        sha256: "g".to_string(),
        ..two.clone()
    };
    let sixth_body = b"sr";
    let sixth_stored = queue
        .put_leaving_reserve(&sixth, sixth_body, 202, 200)
        .expect("accepted");
    assert!(sixth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let seventh = PutMeta {
        name: "h.jpg".to_string(),
        size: 0,
        sha256: "h".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&seventh, b"q", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(sixth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eighth = PutMeta {
        name: "i.jpg".to_string(),
        size: 0,
        sha256: "i".to_string(),
        ..two.clone()
    };
    let eighth_body = b"p";
    let eighth_stored = queue
        .put_leaving_reserve(&eighth, eighth_body, 202, 200)
        .expect("accepted");
    assert!(eighth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let ninth = PutMeta {
        name: "j.jpg".to_string(),
        size: 0,
        sha256: "j".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&ninth, b"nm", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let tenth = PutMeta {
        name: "k.jpg".to_string(),
        size: 0,
        sha256: "k".to_string(),
        ..two.clone()
    };
    let tenth_body = b"o";
    let tenth_stored = queue
        .put_leaving_reserve(&tenth, tenth_body, 202, 200)
        .expect("accepted");
    assert!(tenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eleventh = PutMeta {
        name: "l.jpg".to_string(),
        size: 0,
        sha256: "l".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&eleventh, b"l", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(tenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twelfth = PutMeta {
        name: "m.jpg".to_string(),
        size: 0,
        sha256: "m".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twelfth, b"kj", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirteenth = PutMeta {
        name: "n.jpg".to_string(),
        size: 0,
        sha256: "n".to_string(),
        ..two.clone()
    };
    let thirteenth_body = b"i";
    let thirteenth_stored = queue
        .put_leaving_reserve(&thirteenth, thirteenth_body, 202, 200)
        .expect("accepted");
    assert!(thirteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(eighth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fourteenth = PutMeta {
        name: "o.jpg".to_string(),
        size: 0,
        sha256: "o".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&fourteenth, b"hg", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifteenth = PutMeta {
        name: "p.jpg".to_string(),
        size: 0,
        sha256: "p".to_string(),
        ..two.clone()
    };
    let fifteenth_body = b"f";
    let fifteenth_stored = queue
        .put_leaving_reserve(&fifteenth, fifteenth_body, 202, 200)
        .expect("accepted");
    assert!(fifteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fifteenth_stored.handle),
        Some(fifteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(thirteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(
        queue.body(fifteenth_stored.handle),
        Some(fifteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(fifteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let sixteenth = PutMeta {
        name: "q.jpg".to_string(),
        size: 0,
        sha256: "q".to_string(),
        ..two.clone()
    };
    let sixteenth_body = b"ed";
    let sixteenth_stored = queue
        .put_leaving_reserve(&sixteenth, sixteenth_body, 202, 200)
        .expect("accepted");
    assert!(sixteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(sixteenth_stored.handle),
        Some(sixteenth_body.as_slice())
    );
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let seventeenth = PutMeta {
        name: "r.jpg".to_string(),
        size: 0,
        sha256: "r".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&seventeenth, b"c", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(sixteenth_stored.handle),
        Some(sixteenth_body.as_slice())
    );
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(sixteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eighteenth = PutMeta {
        name: "s.jpg".to_string(),
        size: 0,
        sha256: "s".to_string(),
        ..two
    };
    let eighteenth_body = b"b";
    let eighteenth_stored = queue
        .put_leaving_reserve(&eighteenth, eighteenth_body, 202, 200)
        .expect("accepted");
    assert!(eighteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let nineteenth = PutMeta {
        name: "t.jpg".to_string(),
        size: 0,
        sha256: "t".to_string(),
        ..eighteenth.clone()
    };
    let nineteenth_body = b"";
    let nineteenth_stored = queue
        .put_leaving_reserve(&nineteenth, nineteenth_body, 202, 200)
        .expect("accepted");
    assert!(nineteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(nineteenth_stored.handle),
        Some(nineteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twentieth = PutMeta {
        name: "u.jpg".to_string(),
        size: 0,
        sha256: "u".to_string(),
        ..eighteenth
    };
    assert!(queue
        .put_leaving_reserve(&twentieth, b"az", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(nineteenth_stored.handle),
        Some(nineteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(nineteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_first = PutMeta {
        name: "v.jpg".to_string(),
        size: 0,
        sha256: "v".to_string(),
        ..twentieth.clone()
    };
    let twenty_first_body = b"a";
    let twenty_first_stored = queue
        .put_leaving_reserve(&twenty_first, twenty_first_body, 202, 200)
        .expect("accepted");
    assert!(twenty_first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_second = PutMeta {
        name: "w.jpg".to_string(),
        size: 0,
        sha256: "w".to_string(),
        ..twenty_first.clone()
    };
    let twenty_second_body = b"";
    let twenty_second_stored = queue
        .put_leaving_reserve(&twenty_second, twenty_second_body, 202, 200)
        .expect("accepted");
    assert!(twenty_second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_second_stored.handle),
        Some(twenty_second_body.as_slice())
    );
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_second_stored.handle);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_third = PutMeta {
        name: "x.jpg".to_string(),
        size: 0,
        sha256: "x".to_string(),
        ..twenty_second.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_third, b"y", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_first_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_fourth = PutMeta {
        name: "y.jpg".to_string(),
        size: 0,
        sha256: "y".to_string(),
        ..twenty_third.clone()
    };
    let twenty_fourth_body = b"z";
    let twenty_fourth_stored = queue
        .put_leaving_reserve(&twenty_fourth, twenty_fourth_body, 202, 200)
        .expect("accepted");
    assert!(twenty_fourth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_fifth = PutMeta {
        name: "z.jpg".to_string(),
        size: 0,
        sha256: "z".to_string(),
        ..twenty_fourth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_fifth, b"d", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(eighteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_sixth = PutMeta {
        name: "aa.jpg".to_string(),
        size: 0,
        sha256: "aa".to_string(),
        ..twenty_fifth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_sixth, b"qp", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_seventh = PutMeta {
        name: "ab.jpg".to_string(),
        size: 0,
        sha256: "ab".to_string(),
        ..twenty_sixth.clone()
    };
    let twenty_seventh_body = b"e";
    let twenty_seventh_stored = queue
        .put_leaving_reserve(&twenty_seventh, twenty_seventh_body, 202, 200)
        .expect("accepted");
    assert!(twenty_seventh_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_seventh_stored.handle),
        Some(twenty_seventh_body.as_slice())
    );
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_fourth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(
        queue.body(twenty_seventh_stored.handle),
        Some(twenty_seventh_body.as_slice())
    );
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_seventh_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_eighth = PutMeta {
        name: "ac.jpg".to_string(),
        size: 0,
        sha256: "ac".to_string(),
        ..twenty_seventh.clone()
    };
    let twenty_eighth_body = b"on";
    let twenty_eighth_stored = queue
        .put_leaving_reserve(&twenty_eighth, twenty_eighth_body, 202, 200)
        .expect("accepted");
    assert!(twenty_eighth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_eighth_stored.handle),
        Some(twenty_eighth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_ninth = PutMeta {
        name: "ad.jpg".to_string(),
        size: 0,
        sha256: "ad".to_string(),
        ..twenty_eighth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_ninth, b"m", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_eighth_stored.handle),
        Some(twenty_eighth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_eighth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirtieth = PutMeta {
        name: "ae.jpg".to_string(),
        size: 0,
        sha256: "ae".to_string(),
        ..twenty_ninth.clone()
    };
    let thirtieth_body = b"l";
    let thirtieth_stored = queue
        .put_leaving_reserve(&thirtieth, thirtieth_body, 202, 200)
        .expect("accepted");
    assert!(thirtieth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_first = PutMeta {
        name: "af.jpg".to_string(),
        size: 0,
        sha256: "af".to_string(),
        ..thirtieth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_first, b"kj", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_second = PutMeta {
        name: "ag.jpg".to_string(),
        size: 0,
        sha256: "ag".to_string(),
        ..thirty_first.clone()
    };
    let thirty_second_body = b"i";
    let thirty_second_stored = queue
        .put_leaving_reserve(&thirty_second, thirty_second_body, 202, 200)
        .expect("accepted");
    assert!(thirty_second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirty_second_stored.handle),
        Some(thirty_second_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_third = PutMeta {
        name: "ah.jpg".to_string(),
        size: 0,
        sha256: "ah".to_string(),
        ..thirty_second.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_third, b"h", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirty_second_stored.handle),
        Some(thirty_second_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(thirty_second_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_fourth = PutMeta {
        name: "ai.jpg".to_string(),
        size: 0,
        sha256: "ai".to_string(),
        ..thirty_third.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_fourth, b"ih", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_fifth = PutMeta {
        name: "aj.jpg".to_string(),
        size: 0,
        sha256: "aj".to_string(),
        ..thirty_fourth.clone()
    };
    let thirty_fifth_body = b"g";
    let thirty_fifth_stored = queue
        .put_leaving_reserve(&thirty_fifth, thirty_fifth_body, 202, 200)
        .expect("accepted");
    assert!(thirty_fifth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirty_fifth_stored.handle),
        Some(thirty_fifth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_sixth = PutMeta {
        name: "ak.jpg".to_string(),
        size: 0,
        sha256: "ak".to_string(),
        ..thirty_fifth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_sixth, b"f", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirty_fifth_stored.handle),
        Some(thirty_fifth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(thirty_fifth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(thirty_fifth_stored.handle), None);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_seventh = PutMeta {
        name: "al.jpg".to_string(),
        size: 0,
        sha256: "al".to_string(),
        ..thirty_sixth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_seventh, b"gf", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_fifth_stored.handle), None);
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);
}

#[test]
fn a_one_byte_body_fills_the_slack_after_the_new_byte_is_canceled() {
    let mut queue = UploadQueue::default();
    let two = PutMeta {
        name: "a.jpg".to_string(),
        size: 0,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let two_body = b"xy";
    let stored = queue
        .put_leaving_reserve(&two, two_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(two_body.as_slice()));

    queue.cancel(stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(stored.handle), None);

    let first = PutMeta {
        name: "b.jpg".to_string(),
        size: 0,
        sha256: "b".to_string(),
        ..two.clone()
    };
    let first_body = b"z";
    let first_stored = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let second = PutMeta {
        name: "c.jpg".to_string(),
        size: 0,
        sha256: "c".to_string(),
        ..two.clone()
    };
    let second_body = b"w";
    let second_stored = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let third = PutMeta {
        name: "d.jpg".to_string(),
        size: 0,
        sha256: "d".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&third, b"v", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(first_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    let fourth = PutMeta {
        name: "e.jpg".to_string(),
        size: 0,
        sha256: "e".to_string(),
        ..two.clone()
    };
    let fourth_body = b"u";
    let fourth_stored = queue
        .put_leaving_reserve(&fourth, fourth_body, 202, 200)
        .expect("accepted");
    assert!(fourth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifth = PutMeta {
        name: "f.jpg".to_string(),
        size: 0,
        sha256: "f".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&fifth, b"t", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(second_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(fourth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let sixth = PutMeta {
        name: "g.jpg".to_string(),
        size: 0,
        sha256: "g".to_string(),
        ..two.clone()
    };
    let sixth_body = b"sr";
    let sixth_stored = queue
        .put_leaving_reserve(&sixth, sixth_body, 202, 200)
        .expect("accepted");
    assert!(sixth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let seventh = PutMeta {
        name: "h.jpg".to_string(),
        size: 0,
        sha256: "h".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&seventh, b"q", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(sixth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eighth = PutMeta {
        name: "i.jpg".to_string(),
        size: 0,
        sha256: "i".to_string(),
        ..two.clone()
    };
    let eighth_body = b"p";
    let eighth_stored = queue
        .put_leaving_reserve(&eighth, eighth_body, 202, 200)
        .expect("accepted");
    assert!(eighth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let ninth = PutMeta {
        name: "j.jpg".to_string(),
        size: 0,
        sha256: "j".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&ninth, b"nm", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let tenth = PutMeta {
        name: "k.jpg".to_string(),
        size: 0,
        sha256: "k".to_string(),
        ..two.clone()
    };
    let tenth_body = b"o";
    let tenth_stored = queue
        .put_leaving_reserve(&tenth, tenth_body, 202, 200)
        .expect("accepted");
    assert!(tenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eleventh = PutMeta {
        name: "l.jpg".to_string(),
        size: 0,
        sha256: "l".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&eleventh, b"l", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(tenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twelfth = PutMeta {
        name: "m.jpg".to_string(),
        size: 0,
        sha256: "m".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twelfth, b"kj", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirteenth = PutMeta {
        name: "n.jpg".to_string(),
        size: 0,
        sha256: "n".to_string(),
        ..two.clone()
    };
    let thirteenth_body = b"i";
    let thirteenth_stored = queue
        .put_leaving_reserve(&thirteenth, thirteenth_body, 202, 200)
        .expect("accepted");
    assert!(thirteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(eighth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fourteenth = PutMeta {
        name: "o.jpg".to_string(),
        size: 0,
        sha256: "o".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&fourteenth, b"hg", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifteenth = PutMeta {
        name: "p.jpg".to_string(),
        size: 0,
        sha256: "p".to_string(),
        ..two.clone()
    };
    let fifteenth_body = b"f";
    let fifteenth_stored = queue
        .put_leaving_reserve(&fifteenth, fifteenth_body, 202, 200)
        .expect("accepted");
    assert!(fifteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fifteenth_stored.handle),
        Some(fifteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(thirteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(
        queue.body(fifteenth_stored.handle),
        Some(fifteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(fifteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let sixteenth = PutMeta {
        name: "q.jpg".to_string(),
        size: 0,
        sha256: "q".to_string(),
        ..two.clone()
    };
    let sixteenth_body = b"ed";
    let sixteenth_stored = queue
        .put_leaving_reserve(&sixteenth, sixteenth_body, 202, 200)
        .expect("accepted");
    assert!(sixteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(sixteenth_stored.handle),
        Some(sixteenth_body.as_slice())
    );
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let seventeenth = PutMeta {
        name: "r.jpg".to_string(),
        size: 0,
        sha256: "r".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&seventeenth, b"c", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(sixteenth_stored.handle),
        Some(sixteenth_body.as_slice())
    );
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(sixteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eighteenth = PutMeta {
        name: "s.jpg".to_string(),
        size: 0,
        sha256: "s".to_string(),
        ..two
    };
    let eighteenth_body = b"b";
    let eighteenth_stored = queue
        .put_leaving_reserve(&eighteenth, eighteenth_body, 202, 200)
        .expect("accepted");
    assert!(eighteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let nineteenth = PutMeta {
        name: "t.jpg".to_string(),
        size: 0,
        sha256: "t".to_string(),
        ..eighteenth.clone()
    };
    let nineteenth_body = b"";
    let nineteenth_stored = queue
        .put_leaving_reserve(&nineteenth, nineteenth_body, 202, 200)
        .expect("accepted");
    assert!(nineteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(nineteenth_stored.handle),
        Some(nineteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twentieth = PutMeta {
        name: "u.jpg".to_string(),
        size: 0,
        sha256: "u".to_string(),
        ..eighteenth
    };
    assert!(queue
        .put_leaving_reserve(&twentieth, b"az", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(nineteenth_stored.handle),
        Some(nineteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(nineteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_first = PutMeta {
        name: "v.jpg".to_string(),
        size: 0,
        sha256: "v".to_string(),
        ..twentieth.clone()
    };
    let twenty_first_body = b"a";
    let twenty_first_stored = queue
        .put_leaving_reserve(&twenty_first, twenty_first_body, 202, 200)
        .expect("accepted");
    assert!(twenty_first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_second = PutMeta {
        name: "w.jpg".to_string(),
        size: 0,
        sha256: "w".to_string(),
        ..twenty_first.clone()
    };
    let twenty_second_body = b"";
    let twenty_second_stored = queue
        .put_leaving_reserve(&twenty_second, twenty_second_body, 202, 200)
        .expect("accepted");
    assert!(twenty_second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_second_stored.handle),
        Some(twenty_second_body.as_slice())
    );
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_second_stored.handle);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_third = PutMeta {
        name: "x.jpg".to_string(),
        size: 0,
        sha256: "x".to_string(),
        ..twenty_second.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_third, b"y", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_first_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_fourth = PutMeta {
        name: "y.jpg".to_string(),
        size: 0,
        sha256: "y".to_string(),
        ..twenty_third.clone()
    };
    let twenty_fourth_body = b"z";
    let twenty_fourth_stored = queue
        .put_leaving_reserve(&twenty_fourth, twenty_fourth_body, 202, 200)
        .expect("accepted");
    assert!(twenty_fourth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_fifth = PutMeta {
        name: "z.jpg".to_string(),
        size: 0,
        sha256: "z".to_string(),
        ..twenty_fourth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_fifth, b"d", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(eighteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_sixth = PutMeta {
        name: "aa.jpg".to_string(),
        size: 0,
        sha256: "aa".to_string(),
        ..twenty_fifth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_sixth, b"qp", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_seventh = PutMeta {
        name: "ab.jpg".to_string(),
        size: 0,
        sha256: "ab".to_string(),
        ..twenty_sixth.clone()
    };
    let twenty_seventh_body = b"e";
    let twenty_seventh_stored = queue
        .put_leaving_reserve(&twenty_seventh, twenty_seventh_body, 202, 200)
        .expect("accepted");
    assert!(twenty_seventh_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_seventh_stored.handle),
        Some(twenty_seventh_body.as_slice())
    );
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_fourth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(
        queue.body(twenty_seventh_stored.handle),
        Some(twenty_seventh_body.as_slice())
    );
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_seventh_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_eighth = PutMeta {
        name: "ac.jpg".to_string(),
        size: 0,
        sha256: "ac".to_string(),
        ..twenty_seventh.clone()
    };
    let twenty_eighth_body = b"on";
    let twenty_eighth_stored = queue
        .put_leaving_reserve(&twenty_eighth, twenty_eighth_body, 202, 200)
        .expect("accepted");
    assert!(twenty_eighth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_eighth_stored.handle),
        Some(twenty_eighth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_ninth = PutMeta {
        name: "ad.jpg".to_string(),
        size: 0,
        sha256: "ad".to_string(),
        ..twenty_eighth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_ninth, b"m", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_eighth_stored.handle),
        Some(twenty_eighth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_eighth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirtieth = PutMeta {
        name: "ae.jpg".to_string(),
        size: 0,
        sha256: "ae".to_string(),
        ..twenty_ninth.clone()
    };
    let thirtieth_body = b"l";
    let thirtieth_stored = queue
        .put_leaving_reserve(&thirtieth, thirtieth_body, 202, 200)
        .expect("accepted");
    assert!(thirtieth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_first = PutMeta {
        name: "af.jpg".to_string(),
        size: 0,
        sha256: "af".to_string(),
        ..thirtieth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_first, b"kj", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_second = PutMeta {
        name: "ag.jpg".to_string(),
        size: 0,
        sha256: "ag".to_string(),
        ..thirty_first.clone()
    };
    let thirty_second_body = b"i";
    let thirty_second_stored = queue
        .put_leaving_reserve(&thirty_second, thirty_second_body, 202, 200)
        .expect("accepted");
    assert!(thirty_second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirty_second_stored.handle),
        Some(thirty_second_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_third = PutMeta {
        name: "ah.jpg".to_string(),
        size: 0,
        sha256: "ah".to_string(),
        ..thirty_second.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_third, b"h", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirty_second_stored.handle),
        Some(thirty_second_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(thirty_second_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_fourth = PutMeta {
        name: "ai.jpg".to_string(),
        size: 0,
        sha256: "ai".to_string(),
        ..thirty_third.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_fourth, b"ih", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_fifth = PutMeta {
        name: "aj.jpg".to_string(),
        size: 0,
        sha256: "aj".to_string(),
        ..thirty_fourth.clone()
    };
    let thirty_fifth_body = b"g";
    let thirty_fifth_stored = queue
        .put_leaving_reserve(&thirty_fifth, thirty_fifth_body, 202, 200)
        .expect("accepted");
    assert!(thirty_fifth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirty_fifth_stored.handle),
        Some(thirty_fifth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_sixth = PutMeta {
        name: "ak.jpg".to_string(),
        size: 0,
        sha256: "ak".to_string(),
        ..thirty_fifth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_sixth, b"f", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirty_fifth_stored.handle),
        Some(thirty_fifth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(thirty_fifth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(thirty_fifth_stored.handle), None);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_seventh = PutMeta {
        name: "al.jpg".to_string(),
        size: 0,
        sha256: "al".to_string(),
        ..thirty_sixth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_seventh, b"gf", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_fifth_stored.handle), None);
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_eighth = PutMeta {
        name: "am.jpg".to_string(),
        size: 0,
        sha256: "am".to_string(),
        ..thirty_seventh.clone()
    };
    let thirty_eighth_body = b"e";
    let thirty_eighth_stored = queue
        .put_leaving_reserve(&thirty_eighth, thirty_eighth_body, 202, 200)
        .expect("accepted");
    assert!(thirty_eighth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirty_eighth_stored.handle),
        Some(thirty_eighth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_fifth_stored.handle), None);
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_ninth = PutMeta {
        name: "an.jpg".to_string(),
        size: 0,
        sha256: "an".to_string(),
        ..thirty_eighth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_ninth, b"d", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirty_eighth_stored.handle),
        Some(thirty_eighth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_fifth_stored.handle), None);
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);
}

#[test]
fn a_two_byte_body_still_misses_after_this_new_byte_is_canceled() {
    let mut queue = UploadQueue::default();
    let two = PutMeta {
        name: "a.jpg".to_string(),
        size: 0,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let two_body = b"xy";
    let stored = queue
        .put_leaving_reserve(&two, two_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(two_body.as_slice()));

    queue.cancel(stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(stored.handle), None);

    let first = PutMeta {
        name: "b.jpg".to_string(),
        size: 0,
        sha256: "b".to_string(),
        ..two.clone()
    };
    let first_body = b"z";
    let first_stored = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let second = PutMeta {
        name: "c.jpg".to_string(),
        size: 0,
        sha256: "c".to_string(),
        ..two.clone()
    };
    let second_body = b"w";
    let second_stored = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let third = PutMeta {
        name: "d.jpg".to_string(),
        size: 0,
        sha256: "d".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&third, b"v", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(first_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    let fourth = PutMeta {
        name: "e.jpg".to_string(),
        size: 0,
        sha256: "e".to_string(),
        ..two.clone()
    };
    let fourth_body = b"u";
    let fourth_stored = queue
        .put_leaving_reserve(&fourth, fourth_body, 202, 200)
        .expect("accepted");
    assert!(fourth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifth = PutMeta {
        name: "f.jpg".to_string(),
        size: 0,
        sha256: "f".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&fifth, b"t", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(second_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(fourth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let sixth = PutMeta {
        name: "g.jpg".to_string(),
        size: 0,
        sha256: "g".to_string(),
        ..two.clone()
    };
    let sixth_body = b"sr";
    let sixth_stored = queue
        .put_leaving_reserve(&sixth, sixth_body, 202, 200)
        .expect("accepted");
    assert!(sixth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let seventh = PutMeta {
        name: "h.jpg".to_string(),
        size: 0,
        sha256: "h".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&seventh, b"q", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(sixth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eighth = PutMeta {
        name: "i.jpg".to_string(),
        size: 0,
        sha256: "i".to_string(),
        ..two.clone()
    };
    let eighth_body = b"p";
    let eighth_stored = queue
        .put_leaving_reserve(&eighth, eighth_body, 202, 200)
        .expect("accepted");
    assert!(eighth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let ninth = PutMeta {
        name: "j.jpg".to_string(),
        size: 0,
        sha256: "j".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&ninth, b"nm", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let tenth = PutMeta {
        name: "k.jpg".to_string(),
        size: 0,
        sha256: "k".to_string(),
        ..two.clone()
    };
    let tenth_body = b"o";
    let tenth_stored = queue
        .put_leaving_reserve(&tenth, tenth_body, 202, 200)
        .expect("accepted");
    assert!(tenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eleventh = PutMeta {
        name: "l.jpg".to_string(),
        size: 0,
        sha256: "l".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&eleventh, b"l", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(tenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twelfth = PutMeta {
        name: "m.jpg".to_string(),
        size: 0,
        sha256: "m".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twelfth, b"kj", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirteenth = PutMeta {
        name: "n.jpg".to_string(),
        size: 0,
        sha256: "n".to_string(),
        ..two.clone()
    };
    let thirteenth_body = b"i";
    let thirteenth_stored = queue
        .put_leaving_reserve(&thirteenth, thirteenth_body, 202, 200)
        .expect("accepted");
    assert!(thirteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(eighth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fourteenth = PutMeta {
        name: "o.jpg".to_string(),
        size: 0,
        sha256: "o".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&fourteenth, b"hg", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifteenth = PutMeta {
        name: "p.jpg".to_string(),
        size: 0,
        sha256: "p".to_string(),
        ..two.clone()
    };
    let fifteenth_body = b"f";
    let fifteenth_stored = queue
        .put_leaving_reserve(&fifteenth, fifteenth_body, 202, 200)
        .expect("accepted");
    assert!(fifteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fifteenth_stored.handle),
        Some(fifteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(thirteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(
        queue.body(fifteenth_stored.handle),
        Some(fifteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(fifteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let sixteenth = PutMeta {
        name: "q.jpg".to_string(),
        size: 0,
        sha256: "q".to_string(),
        ..two.clone()
    };
    let sixteenth_body = b"ed";
    let sixteenth_stored = queue
        .put_leaving_reserve(&sixteenth, sixteenth_body, 202, 200)
        .expect("accepted");
    assert!(sixteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(sixteenth_stored.handle),
        Some(sixteenth_body.as_slice())
    );
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let seventeenth = PutMeta {
        name: "r.jpg".to_string(),
        size: 0,
        sha256: "r".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&seventeenth, b"c", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(sixteenth_stored.handle),
        Some(sixteenth_body.as_slice())
    );
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(sixteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eighteenth = PutMeta {
        name: "s.jpg".to_string(),
        size: 0,
        sha256: "s".to_string(),
        ..two
    };
    let eighteenth_body = b"b";
    let eighteenth_stored = queue
        .put_leaving_reserve(&eighteenth, eighteenth_body, 202, 200)
        .expect("accepted");
    assert!(eighteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let nineteenth = PutMeta {
        name: "t.jpg".to_string(),
        size: 0,
        sha256: "t".to_string(),
        ..eighteenth.clone()
    };
    let nineteenth_body = b"";
    let nineteenth_stored = queue
        .put_leaving_reserve(&nineteenth, nineteenth_body, 202, 200)
        .expect("accepted");
    assert!(nineteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(nineteenth_stored.handle),
        Some(nineteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twentieth = PutMeta {
        name: "u.jpg".to_string(),
        size: 0,
        sha256: "u".to_string(),
        ..eighteenth
    };
    assert!(queue
        .put_leaving_reserve(&twentieth, b"az", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(nineteenth_stored.handle),
        Some(nineteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(nineteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_first = PutMeta {
        name: "v.jpg".to_string(),
        size: 0,
        sha256: "v".to_string(),
        ..twentieth.clone()
    };
    let twenty_first_body = b"a";
    let twenty_first_stored = queue
        .put_leaving_reserve(&twenty_first, twenty_first_body, 202, 200)
        .expect("accepted");
    assert!(twenty_first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_second = PutMeta {
        name: "w.jpg".to_string(),
        size: 0,
        sha256: "w".to_string(),
        ..twenty_first.clone()
    };
    let twenty_second_body = b"";
    let twenty_second_stored = queue
        .put_leaving_reserve(&twenty_second, twenty_second_body, 202, 200)
        .expect("accepted");
    assert!(twenty_second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_second_stored.handle),
        Some(twenty_second_body.as_slice())
    );
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_second_stored.handle);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_third = PutMeta {
        name: "x.jpg".to_string(),
        size: 0,
        sha256: "x".to_string(),
        ..twenty_second.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_third, b"y", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_first_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_fourth = PutMeta {
        name: "y.jpg".to_string(),
        size: 0,
        sha256: "y".to_string(),
        ..twenty_third.clone()
    };
    let twenty_fourth_body = b"z";
    let twenty_fourth_stored = queue
        .put_leaving_reserve(&twenty_fourth, twenty_fourth_body, 202, 200)
        .expect("accepted");
    assert!(twenty_fourth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_fifth = PutMeta {
        name: "z.jpg".to_string(),
        size: 0,
        sha256: "z".to_string(),
        ..twenty_fourth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_fifth, b"d", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(eighteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_sixth = PutMeta {
        name: "aa.jpg".to_string(),
        size: 0,
        sha256: "aa".to_string(),
        ..twenty_fifth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_sixth, b"qp", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_seventh = PutMeta {
        name: "ab.jpg".to_string(),
        size: 0,
        sha256: "ab".to_string(),
        ..twenty_sixth.clone()
    };
    let twenty_seventh_body = b"e";
    let twenty_seventh_stored = queue
        .put_leaving_reserve(&twenty_seventh, twenty_seventh_body, 202, 200)
        .expect("accepted");
    assert!(twenty_seventh_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_seventh_stored.handle),
        Some(twenty_seventh_body.as_slice())
    );
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_fourth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(
        queue.body(twenty_seventh_stored.handle),
        Some(twenty_seventh_body.as_slice())
    );
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_seventh_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_eighth = PutMeta {
        name: "ac.jpg".to_string(),
        size: 0,
        sha256: "ac".to_string(),
        ..twenty_seventh.clone()
    };
    let twenty_eighth_body = b"on";
    let twenty_eighth_stored = queue
        .put_leaving_reserve(&twenty_eighth, twenty_eighth_body, 202, 200)
        .expect("accepted");
    assert!(twenty_eighth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_eighth_stored.handle),
        Some(twenty_eighth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_ninth = PutMeta {
        name: "ad.jpg".to_string(),
        size: 0,
        sha256: "ad".to_string(),
        ..twenty_eighth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_ninth, b"m", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_eighth_stored.handle),
        Some(twenty_eighth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_eighth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirtieth = PutMeta {
        name: "ae.jpg".to_string(),
        size: 0,
        sha256: "ae".to_string(),
        ..twenty_ninth.clone()
    };
    let thirtieth_body = b"l";
    let thirtieth_stored = queue
        .put_leaving_reserve(&thirtieth, thirtieth_body, 202, 200)
        .expect("accepted");
    assert!(thirtieth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_first = PutMeta {
        name: "af.jpg".to_string(),
        size: 0,
        sha256: "af".to_string(),
        ..thirtieth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_first, b"kj", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_second = PutMeta {
        name: "ag.jpg".to_string(),
        size: 0,
        sha256: "ag".to_string(),
        ..thirty_first.clone()
    };
    let thirty_second_body = b"i";
    let thirty_second_stored = queue
        .put_leaving_reserve(&thirty_second, thirty_second_body, 202, 200)
        .expect("accepted");
    assert!(thirty_second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirty_second_stored.handle),
        Some(thirty_second_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_third = PutMeta {
        name: "ah.jpg".to_string(),
        size: 0,
        sha256: "ah".to_string(),
        ..thirty_second.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_third, b"h", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirty_second_stored.handle),
        Some(thirty_second_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(thirty_second_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_fourth = PutMeta {
        name: "ai.jpg".to_string(),
        size: 0,
        sha256: "ai".to_string(),
        ..thirty_third.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_fourth, b"ih", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_fifth = PutMeta {
        name: "aj.jpg".to_string(),
        size: 0,
        sha256: "aj".to_string(),
        ..thirty_fourth.clone()
    };
    let thirty_fifth_body = b"g";
    let thirty_fifth_stored = queue
        .put_leaving_reserve(&thirty_fifth, thirty_fifth_body, 202, 200)
        .expect("accepted");
    assert!(thirty_fifth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirty_fifth_stored.handle),
        Some(thirty_fifth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_sixth = PutMeta {
        name: "ak.jpg".to_string(),
        size: 0,
        sha256: "ak".to_string(),
        ..thirty_fifth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_sixth, b"f", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirty_fifth_stored.handle),
        Some(thirty_fifth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(thirty_fifth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(thirty_fifth_stored.handle), None);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_seventh = PutMeta {
        name: "al.jpg".to_string(),
        size: 0,
        sha256: "al".to_string(),
        ..thirty_sixth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_seventh, b"gf", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_fifth_stored.handle), None);
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_eighth = PutMeta {
        name: "am.jpg".to_string(),
        size: 0,
        sha256: "am".to_string(),
        ..thirty_seventh.clone()
    };
    let thirty_eighth_body = b"e";
    let thirty_eighth_stored = queue
        .put_leaving_reserve(&thirty_eighth, thirty_eighth_body, 202, 200)
        .expect("accepted");
    assert!(thirty_eighth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirty_eighth_stored.handle),
        Some(thirty_eighth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_fifth_stored.handle), None);
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_ninth = PutMeta {
        name: "an.jpg".to_string(),
        size: 0,
        sha256: "an".to_string(),
        ..thirty_eighth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_ninth, b"d", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirty_eighth_stored.handle),
        Some(thirty_eighth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_fifth_stored.handle), None);
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(thirty_eighth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(thirty_eighth_stored.handle), None);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_fifth_stored.handle), None);
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fortieth = PutMeta {
        name: "ao.jpg".to_string(),
        size: 0,
        sha256: "ao".to_string(),
        ..thirty_ninth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&fortieth, b"ed", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_eighth_stored.handle), None);
    assert_eq!(queue.body(thirty_fifth_stored.handle), None);
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);
}

#[test]
fn a_one_byte_body_fills_the_slack_after_this_cancel() {
    let mut queue = UploadQueue::default();
    let two = PutMeta {
        name: "a.jpg".to_string(),
        size: 0,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let two_body = b"xy";
    let stored = queue
        .put_leaving_reserve(&two, two_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(two_body.as_slice()));

    queue.cancel(stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(stored.handle), None);

    let first = PutMeta {
        name: "b.jpg".to_string(),
        size: 0,
        sha256: "b".to_string(),
        ..two.clone()
    };
    let first_body = b"z";
    let first_stored = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let second = PutMeta {
        name: "c.jpg".to_string(),
        size: 0,
        sha256: "c".to_string(),
        ..two.clone()
    };
    let second_body = b"w";
    let second_stored = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let third = PutMeta {
        name: "d.jpg".to_string(),
        size: 0,
        sha256: "d".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&third, b"v", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(first_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    let fourth = PutMeta {
        name: "e.jpg".to_string(),
        size: 0,
        sha256: "e".to_string(),
        ..two.clone()
    };
    let fourth_body = b"u";
    let fourth_stored = queue
        .put_leaving_reserve(&fourth, fourth_body, 202, 200)
        .expect("accepted");
    assert!(fourth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifth = PutMeta {
        name: "f.jpg".to_string(),
        size: 0,
        sha256: "f".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&fifth, b"t", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(second_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(fourth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let sixth = PutMeta {
        name: "g.jpg".to_string(),
        size: 0,
        sha256: "g".to_string(),
        ..two.clone()
    };
    let sixth_body = b"sr";
    let sixth_stored = queue
        .put_leaving_reserve(&sixth, sixth_body, 202, 200)
        .expect("accepted");
    assert!(sixth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let seventh = PutMeta {
        name: "h.jpg".to_string(),
        size: 0,
        sha256: "h".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&seventh, b"q", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(sixth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eighth = PutMeta {
        name: "i.jpg".to_string(),
        size: 0,
        sha256: "i".to_string(),
        ..two.clone()
    };
    let eighth_body = b"p";
    let eighth_stored = queue
        .put_leaving_reserve(&eighth, eighth_body, 202, 200)
        .expect("accepted");
    assert!(eighth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let ninth = PutMeta {
        name: "j.jpg".to_string(),
        size: 0,
        sha256: "j".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&ninth, b"nm", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let tenth = PutMeta {
        name: "k.jpg".to_string(),
        size: 0,
        sha256: "k".to_string(),
        ..two.clone()
    };
    let tenth_body = b"o";
    let tenth_stored = queue
        .put_leaving_reserve(&tenth, tenth_body, 202, 200)
        .expect("accepted");
    assert!(tenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eleventh = PutMeta {
        name: "l.jpg".to_string(),
        size: 0,
        sha256: "l".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&eleventh, b"l", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(tenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twelfth = PutMeta {
        name: "m.jpg".to_string(),
        size: 0,
        sha256: "m".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twelfth, b"kj", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirteenth = PutMeta {
        name: "n.jpg".to_string(),
        size: 0,
        sha256: "n".to_string(),
        ..two.clone()
    };
    let thirteenth_body = b"i";
    let thirteenth_stored = queue
        .put_leaving_reserve(&thirteenth, thirteenth_body, 202, 200)
        .expect("accepted");
    assert!(thirteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(eighth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fourteenth = PutMeta {
        name: "o.jpg".to_string(),
        size: 0,
        sha256: "o".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&fourteenth, b"hg", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifteenth = PutMeta {
        name: "p.jpg".to_string(),
        size: 0,
        sha256: "p".to_string(),
        ..two.clone()
    };
    let fifteenth_body = b"f";
    let fifteenth_stored = queue
        .put_leaving_reserve(&fifteenth, fifteenth_body, 202, 200)
        .expect("accepted");
    assert!(fifteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fifteenth_stored.handle),
        Some(fifteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(thirteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(
        queue.body(fifteenth_stored.handle),
        Some(fifteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(fifteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let sixteenth = PutMeta {
        name: "q.jpg".to_string(),
        size: 0,
        sha256: "q".to_string(),
        ..two.clone()
    };
    let sixteenth_body = b"ed";
    let sixteenth_stored = queue
        .put_leaving_reserve(&sixteenth, sixteenth_body, 202, 200)
        .expect("accepted");
    assert!(sixteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(sixteenth_stored.handle),
        Some(sixteenth_body.as_slice())
    );
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let seventeenth = PutMeta {
        name: "r.jpg".to_string(),
        size: 0,
        sha256: "r".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&seventeenth, b"c", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(sixteenth_stored.handle),
        Some(sixteenth_body.as_slice())
    );
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(sixteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eighteenth = PutMeta {
        name: "s.jpg".to_string(),
        size: 0,
        sha256: "s".to_string(),
        ..two
    };
    let eighteenth_body = b"b";
    let eighteenth_stored = queue
        .put_leaving_reserve(&eighteenth, eighteenth_body, 202, 200)
        .expect("accepted");
    assert!(eighteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let nineteenth = PutMeta {
        name: "t.jpg".to_string(),
        size: 0,
        sha256: "t".to_string(),
        ..eighteenth.clone()
    };
    let nineteenth_body = b"";
    let nineteenth_stored = queue
        .put_leaving_reserve(&nineteenth, nineteenth_body, 202, 200)
        .expect("accepted");
    assert!(nineteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(nineteenth_stored.handle),
        Some(nineteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twentieth = PutMeta {
        name: "u.jpg".to_string(),
        size: 0,
        sha256: "u".to_string(),
        ..eighteenth
    };
    assert!(queue
        .put_leaving_reserve(&twentieth, b"az", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(nineteenth_stored.handle),
        Some(nineteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(nineteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_first = PutMeta {
        name: "v.jpg".to_string(),
        size: 0,
        sha256: "v".to_string(),
        ..twentieth.clone()
    };
    let twenty_first_body = b"a";
    let twenty_first_stored = queue
        .put_leaving_reserve(&twenty_first, twenty_first_body, 202, 200)
        .expect("accepted");
    assert!(twenty_first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_second = PutMeta {
        name: "w.jpg".to_string(),
        size: 0,
        sha256: "w".to_string(),
        ..twenty_first.clone()
    };
    let twenty_second_body = b"";
    let twenty_second_stored = queue
        .put_leaving_reserve(&twenty_second, twenty_second_body, 202, 200)
        .expect("accepted");
    assert!(twenty_second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_second_stored.handle),
        Some(twenty_second_body.as_slice())
    );
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_second_stored.handle);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_third = PutMeta {
        name: "x.jpg".to_string(),
        size: 0,
        sha256: "x".to_string(),
        ..twenty_second.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_third, b"y", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_first_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_fourth = PutMeta {
        name: "y.jpg".to_string(),
        size: 0,
        sha256: "y".to_string(),
        ..twenty_third.clone()
    };
    let twenty_fourth_body = b"z";
    let twenty_fourth_stored = queue
        .put_leaving_reserve(&twenty_fourth, twenty_fourth_body, 202, 200)
        .expect("accepted");
    assert!(twenty_fourth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_fifth = PutMeta {
        name: "z.jpg".to_string(),
        size: 0,
        sha256: "z".to_string(),
        ..twenty_fourth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_fifth, b"d", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(eighteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_sixth = PutMeta {
        name: "aa.jpg".to_string(),
        size: 0,
        sha256: "aa".to_string(),
        ..twenty_fifth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_sixth, b"qp", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_seventh = PutMeta {
        name: "ab.jpg".to_string(),
        size: 0,
        sha256: "ab".to_string(),
        ..twenty_sixth.clone()
    };
    let twenty_seventh_body = b"e";
    let twenty_seventh_stored = queue
        .put_leaving_reserve(&twenty_seventh, twenty_seventh_body, 202, 200)
        .expect("accepted");
    assert!(twenty_seventh_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_seventh_stored.handle),
        Some(twenty_seventh_body.as_slice())
    );
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_fourth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(
        queue.body(twenty_seventh_stored.handle),
        Some(twenty_seventh_body.as_slice())
    );
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_seventh_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_eighth = PutMeta {
        name: "ac.jpg".to_string(),
        size: 0,
        sha256: "ac".to_string(),
        ..twenty_seventh.clone()
    };
    let twenty_eighth_body = b"on";
    let twenty_eighth_stored = queue
        .put_leaving_reserve(&twenty_eighth, twenty_eighth_body, 202, 200)
        .expect("accepted");
    assert!(twenty_eighth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_eighth_stored.handle),
        Some(twenty_eighth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_ninth = PutMeta {
        name: "ad.jpg".to_string(),
        size: 0,
        sha256: "ad".to_string(),
        ..twenty_eighth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_ninth, b"m", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_eighth_stored.handle),
        Some(twenty_eighth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_eighth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirtieth = PutMeta {
        name: "ae.jpg".to_string(),
        size: 0,
        sha256: "ae".to_string(),
        ..twenty_ninth.clone()
    };
    let thirtieth_body = b"l";
    let thirtieth_stored = queue
        .put_leaving_reserve(&thirtieth, thirtieth_body, 202, 200)
        .expect("accepted");
    assert!(thirtieth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_first = PutMeta {
        name: "af.jpg".to_string(),
        size: 0,
        sha256: "af".to_string(),
        ..thirtieth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_first, b"kj", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_second = PutMeta {
        name: "ag.jpg".to_string(),
        size: 0,
        sha256: "ag".to_string(),
        ..thirty_first.clone()
    };
    let thirty_second_body = b"i";
    let thirty_second_stored = queue
        .put_leaving_reserve(&thirty_second, thirty_second_body, 202, 200)
        .expect("accepted");
    assert!(thirty_second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirty_second_stored.handle),
        Some(thirty_second_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_third = PutMeta {
        name: "ah.jpg".to_string(),
        size: 0,
        sha256: "ah".to_string(),
        ..thirty_second.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_third, b"h", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirty_second_stored.handle),
        Some(thirty_second_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(thirty_second_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_fourth = PutMeta {
        name: "ai.jpg".to_string(),
        size: 0,
        sha256: "ai".to_string(),
        ..thirty_third.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_fourth, b"ih", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_fifth = PutMeta {
        name: "aj.jpg".to_string(),
        size: 0,
        sha256: "aj".to_string(),
        ..thirty_fourth.clone()
    };
    let thirty_fifth_body = b"g";
    let thirty_fifth_stored = queue
        .put_leaving_reserve(&thirty_fifth, thirty_fifth_body, 202, 200)
        .expect("accepted");
    assert!(thirty_fifth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirty_fifth_stored.handle),
        Some(thirty_fifth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_sixth = PutMeta {
        name: "ak.jpg".to_string(),
        size: 0,
        sha256: "ak".to_string(),
        ..thirty_fifth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_sixth, b"f", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirty_fifth_stored.handle),
        Some(thirty_fifth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(thirty_fifth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(thirty_fifth_stored.handle), None);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_seventh = PutMeta {
        name: "al.jpg".to_string(),
        size: 0,
        sha256: "al".to_string(),
        ..thirty_sixth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_seventh, b"gf", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_fifth_stored.handle), None);
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_eighth = PutMeta {
        name: "am.jpg".to_string(),
        size: 0,
        sha256: "am".to_string(),
        ..thirty_seventh.clone()
    };
    let thirty_eighth_body = b"e";
    let thirty_eighth_stored = queue
        .put_leaving_reserve(&thirty_eighth, thirty_eighth_body, 202, 200)
        .expect("accepted");
    assert!(thirty_eighth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirty_eighth_stored.handle),
        Some(thirty_eighth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_fifth_stored.handle), None);
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_ninth = PutMeta {
        name: "an.jpg".to_string(),
        size: 0,
        sha256: "an".to_string(),
        ..thirty_eighth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_ninth, b"d", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirty_eighth_stored.handle),
        Some(thirty_eighth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_fifth_stored.handle), None);
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(thirty_eighth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(thirty_eighth_stored.handle), None);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_fifth_stored.handle), None);
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fortieth = PutMeta {
        name: "ao.jpg".to_string(),
        size: 0,
        sha256: "ao".to_string(),
        ..thirty_ninth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&fortieth, b"ed", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_eighth_stored.handle), None);
    assert_eq!(queue.body(thirty_fifth_stored.handle), None);
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let forty_first = PutMeta {
        name: "ap.jpg".to_string(),
        size: 0,
        sha256: "ap".to_string(),
        ..fortieth.clone()
    };
    let forty_first_body = b"c";
    let forty_first_stored = queue
        .put_leaving_reserve(&forty_first, forty_first_body, 202, 200)
        .expect("accepted");
    assert!(forty_first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(forty_first_stored.handle),
        Some(forty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_eighth_stored.handle), None);
    assert_eq!(queue.body(thirty_fifth_stored.handle), None);
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let forty_second = PutMeta {
        name: "aq.jpg".to_string(),
        size: 0,
        sha256: "aq".to_string(),
        ..forty_first.clone()
    };
    assert!(queue
        .put_leaving_reserve(&forty_second, b"b", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(forty_first_stored.handle),
        Some(forty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_eighth_stored.handle), None);
    assert_eq!(queue.body(thirty_fifth_stored.handle), None);
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);
}

#[test]
fn a_two_byte_body_still_misses_after_this_filled_byte_is_canceled() {
    let mut queue = UploadQueue::default();
    let two = PutMeta {
        name: "a.jpg".to_string(),
        size: 0,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let two_body = b"xy";
    let stored = queue
        .put_leaving_reserve(&two, two_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(two_body.as_slice()));

    queue.cancel(stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(stored.handle), None);

    let first = PutMeta {
        name: "b.jpg".to_string(),
        size: 0,
        sha256: "b".to_string(),
        ..two.clone()
    };
    let first_body = b"z";
    let first_stored = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let second = PutMeta {
        name: "c.jpg".to_string(),
        size: 0,
        sha256: "c".to_string(),
        ..two.clone()
    };
    let second_body = b"w";
    let second_stored = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let third = PutMeta {
        name: "d.jpg".to_string(),
        size: 0,
        sha256: "d".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&third, b"v", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(first_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    let fourth = PutMeta {
        name: "e.jpg".to_string(),
        size: 0,
        sha256: "e".to_string(),
        ..two.clone()
    };
    let fourth_body = b"u";
    let fourth_stored = queue
        .put_leaving_reserve(&fourth, fourth_body, 202, 200)
        .expect("accepted");
    assert!(fourth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifth = PutMeta {
        name: "f.jpg".to_string(),
        size: 0,
        sha256: "f".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&fifth, b"t", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(second_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(fourth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let sixth = PutMeta {
        name: "g.jpg".to_string(),
        size: 0,
        sha256: "g".to_string(),
        ..two.clone()
    };
    let sixth_body = b"sr";
    let sixth_stored = queue
        .put_leaving_reserve(&sixth, sixth_body, 202, 200)
        .expect("accepted");
    assert!(sixth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let seventh = PutMeta {
        name: "h.jpg".to_string(),
        size: 0,
        sha256: "h".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&seventh, b"q", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(sixth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eighth = PutMeta {
        name: "i.jpg".to_string(),
        size: 0,
        sha256: "i".to_string(),
        ..two.clone()
    };
    let eighth_body = b"p";
    let eighth_stored = queue
        .put_leaving_reserve(&eighth, eighth_body, 202, 200)
        .expect("accepted");
    assert!(eighth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let ninth = PutMeta {
        name: "j.jpg".to_string(),
        size: 0,
        sha256: "j".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&ninth, b"nm", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let tenth = PutMeta {
        name: "k.jpg".to_string(),
        size: 0,
        sha256: "k".to_string(),
        ..two.clone()
    };
    let tenth_body = b"o";
    let tenth_stored = queue
        .put_leaving_reserve(&tenth, tenth_body, 202, 200)
        .expect("accepted");
    assert!(tenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eleventh = PutMeta {
        name: "l.jpg".to_string(),
        size: 0,
        sha256: "l".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&eleventh, b"l", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(tenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twelfth = PutMeta {
        name: "m.jpg".to_string(),
        size: 0,
        sha256: "m".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twelfth, b"kj", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirteenth = PutMeta {
        name: "n.jpg".to_string(),
        size: 0,
        sha256: "n".to_string(),
        ..two.clone()
    };
    let thirteenth_body = b"i";
    let thirteenth_stored = queue
        .put_leaving_reserve(&thirteenth, thirteenth_body, 202, 200)
        .expect("accepted");
    assert!(thirteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(eighth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fourteenth = PutMeta {
        name: "o.jpg".to_string(),
        size: 0,
        sha256: "o".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&fourteenth, b"hg", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifteenth = PutMeta {
        name: "p.jpg".to_string(),
        size: 0,
        sha256: "p".to_string(),
        ..two.clone()
    };
    let fifteenth_body = b"f";
    let fifteenth_stored = queue
        .put_leaving_reserve(&fifteenth, fifteenth_body, 202, 200)
        .expect("accepted");
    assert!(fifteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fifteenth_stored.handle),
        Some(fifteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(thirteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(
        queue.body(fifteenth_stored.handle),
        Some(fifteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(fifteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let sixteenth = PutMeta {
        name: "q.jpg".to_string(),
        size: 0,
        sha256: "q".to_string(),
        ..two.clone()
    };
    let sixteenth_body = b"ed";
    let sixteenth_stored = queue
        .put_leaving_reserve(&sixteenth, sixteenth_body, 202, 200)
        .expect("accepted");
    assert!(sixteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(sixteenth_stored.handle),
        Some(sixteenth_body.as_slice())
    );
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let seventeenth = PutMeta {
        name: "r.jpg".to_string(),
        size: 0,
        sha256: "r".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&seventeenth, b"c", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(sixteenth_stored.handle),
        Some(sixteenth_body.as_slice())
    );
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(sixteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eighteenth = PutMeta {
        name: "s.jpg".to_string(),
        size: 0,
        sha256: "s".to_string(),
        ..two
    };
    let eighteenth_body = b"b";
    let eighteenth_stored = queue
        .put_leaving_reserve(&eighteenth, eighteenth_body, 202, 200)
        .expect("accepted");
    assert!(eighteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let nineteenth = PutMeta {
        name: "t.jpg".to_string(),
        size: 0,
        sha256: "t".to_string(),
        ..eighteenth.clone()
    };
    let nineteenth_body = b"";
    let nineteenth_stored = queue
        .put_leaving_reserve(&nineteenth, nineteenth_body, 202, 200)
        .expect("accepted");
    assert!(nineteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(nineteenth_stored.handle),
        Some(nineteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twentieth = PutMeta {
        name: "u.jpg".to_string(),
        size: 0,
        sha256: "u".to_string(),
        ..eighteenth
    };
    assert!(queue
        .put_leaving_reserve(&twentieth, b"az", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(nineteenth_stored.handle),
        Some(nineteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(nineteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_first = PutMeta {
        name: "v.jpg".to_string(),
        size: 0,
        sha256: "v".to_string(),
        ..twentieth.clone()
    };
    let twenty_first_body = b"a";
    let twenty_first_stored = queue
        .put_leaving_reserve(&twenty_first, twenty_first_body, 202, 200)
        .expect("accepted");
    assert!(twenty_first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_second = PutMeta {
        name: "w.jpg".to_string(),
        size: 0,
        sha256: "w".to_string(),
        ..twenty_first.clone()
    };
    let twenty_second_body = b"";
    let twenty_second_stored = queue
        .put_leaving_reserve(&twenty_second, twenty_second_body, 202, 200)
        .expect("accepted");
    assert!(twenty_second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_second_stored.handle),
        Some(twenty_second_body.as_slice())
    );
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_second_stored.handle);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_third = PutMeta {
        name: "x.jpg".to_string(),
        size: 0,
        sha256: "x".to_string(),
        ..twenty_second.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_third, b"y", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_first_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_fourth = PutMeta {
        name: "y.jpg".to_string(),
        size: 0,
        sha256: "y".to_string(),
        ..twenty_third.clone()
    };
    let twenty_fourth_body = b"z";
    let twenty_fourth_stored = queue
        .put_leaving_reserve(&twenty_fourth, twenty_fourth_body, 202, 200)
        .expect("accepted");
    assert!(twenty_fourth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_fifth = PutMeta {
        name: "z.jpg".to_string(),
        size: 0,
        sha256: "z".to_string(),
        ..twenty_fourth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_fifth, b"d", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(eighteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_sixth = PutMeta {
        name: "aa.jpg".to_string(),
        size: 0,
        sha256: "aa".to_string(),
        ..twenty_fifth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_sixth, b"qp", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_seventh = PutMeta {
        name: "ab.jpg".to_string(),
        size: 0,
        sha256: "ab".to_string(),
        ..twenty_sixth.clone()
    };
    let twenty_seventh_body = b"e";
    let twenty_seventh_stored = queue
        .put_leaving_reserve(&twenty_seventh, twenty_seventh_body, 202, 200)
        .expect("accepted");
    assert!(twenty_seventh_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_seventh_stored.handle),
        Some(twenty_seventh_body.as_slice())
    );
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_fourth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(
        queue.body(twenty_seventh_stored.handle),
        Some(twenty_seventh_body.as_slice())
    );
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_seventh_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_eighth = PutMeta {
        name: "ac.jpg".to_string(),
        size: 0,
        sha256: "ac".to_string(),
        ..twenty_seventh.clone()
    };
    let twenty_eighth_body = b"on";
    let twenty_eighth_stored = queue
        .put_leaving_reserve(&twenty_eighth, twenty_eighth_body, 202, 200)
        .expect("accepted");
    assert!(twenty_eighth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_eighth_stored.handle),
        Some(twenty_eighth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_ninth = PutMeta {
        name: "ad.jpg".to_string(),
        size: 0,
        sha256: "ad".to_string(),
        ..twenty_eighth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_ninth, b"m", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_eighth_stored.handle),
        Some(twenty_eighth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_eighth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirtieth = PutMeta {
        name: "ae.jpg".to_string(),
        size: 0,
        sha256: "ae".to_string(),
        ..twenty_ninth.clone()
    };
    let thirtieth_body = b"l";
    let thirtieth_stored = queue
        .put_leaving_reserve(&thirtieth, thirtieth_body, 202, 200)
        .expect("accepted");
    assert!(thirtieth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_first = PutMeta {
        name: "af.jpg".to_string(),
        size: 0,
        sha256: "af".to_string(),
        ..thirtieth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_first, b"kj", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_second = PutMeta {
        name: "ag.jpg".to_string(),
        size: 0,
        sha256: "ag".to_string(),
        ..thirty_first.clone()
    };
    let thirty_second_body = b"i";
    let thirty_second_stored = queue
        .put_leaving_reserve(&thirty_second, thirty_second_body, 202, 200)
        .expect("accepted");
    assert!(thirty_second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirty_second_stored.handle),
        Some(thirty_second_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_third = PutMeta {
        name: "ah.jpg".to_string(),
        size: 0,
        sha256: "ah".to_string(),
        ..thirty_second.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_third, b"h", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirty_second_stored.handle),
        Some(thirty_second_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(thirty_second_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_fourth = PutMeta {
        name: "ai.jpg".to_string(),
        size: 0,
        sha256: "ai".to_string(),
        ..thirty_third.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_fourth, b"ih", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_fifth = PutMeta {
        name: "aj.jpg".to_string(),
        size: 0,
        sha256: "aj".to_string(),
        ..thirty_fourth.clone()
    };
    let thirty_fifth_body = b"g";
    let thirty_fifth_stored = queue
        .put_leaving_reserve(&thirty_fifth, thirty_fifth_body, 202, 200)
        .expect("accepted");
    assert!(thirty_fifth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirty_fifth_stored.handle),
        Some(thirty_fifth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_sixth = PutMeta {
        name: "ak.jpg".to_string(),
        size: 0,
        sha256: "ak".to_string(),
        ..thirty_fifth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_sixth, b"f", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirty_fifth_stored.handle),
        Some(thirty_fifth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(thirty_fifth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(thirty_fifth_stored.handle), None);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_seventh = PutMeta {
        name: "al.jpg".to_string(),
        size: 0,
        sha256: "al".to_string(),
        ..thirty_sixth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_seventh, b"gf", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_fifth_stored.handle), None);
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_eighth = PutMeta {
        name: "am.jpg".to_string(),
        size: 0,
        sha256: "am".to_string(),
        ..thirty_seventh.clone()
    };
    let thirty_eighth_body = b"e";
    let thirty_eighth_stored = queue
        .put_leaving_reserve(&thirty_eighth, thirty_eighth_body, 202, 200)
        .expect("accepted");
    assert!(thirty_eighth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirty_eighth_stored.handle),
        Some(thirty_eighth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_fifth_stored.handle), None);
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_ninth = PutMeta {
        name: "an.jpg".to_string(),
        size: 0,
        sha256: "an".to_string(),
        ..thirty_eighth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_ninth, b"d", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirty_eighth_stored.handle),
        Some(thirty_eighth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_fifth_stored.handle), None);
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(thirty_eighth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(thirty_eighth_stored.handle), None);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_fifth_stored.handle), None);
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fortieth = PutMeta {
        name: "ao.jpg".to_string(),
        size: 0,
        sha256: "ao".to_string(),
        ..thirty_ninth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&fortieth, b"ed", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_eighth_stored.handle), None);
    assert_eq!(queue.body(thirty_fifth_stored.handle), None);
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let forty_first = PutMeta {
        name: "ap.jpg".to_string(),
        size: 0,
        sha256: "ap".to_string(),
        ..fortieth.clone()
    };
    let forty_first_body = b"c";
    let forty_first_stored = queue
        .put_leaving_reserve(&forty_first, forty_first_body, 202, 200)
        .expect("accepted");
    assert!(forty_first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(forty_first_stored.handle),
        Some(forty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_eighth_stored.handle), None);
    assert_eq!(queue.body(thirty_fifth_stored.handle), None);
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let forty_second = PutMeta {
        name: "aq.jpg".to_string(),
        size: 0,
        sha256: "aq".to_string(),
        ..forty_first.clone()
    };
    assert!(queue
        .put_leaving_reserve(&forty_second, b"b", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(forty_first_stored.handle),
        Some(forty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_eighth_stored.handle), None);
    assert_eq!(queue.body(thirty_fifth_stored.handle), None);
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(forty_first_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(forty_first_stored.handle), None);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_eighth_stored.handle), None);
    assert_eq!(queue.body(thirty_fifth_stored.handle), None);
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let forty_third = PutMeta {
        name: "ar.jpg".to_string(),
        size: 0,
        sha256: "ar".to_string(),
        ..forty_second.clone()
    };
    assert!(queue
        .put_leaving_reserve(&forty_third, b"cb", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(forty_first_stored.handle), None);
    assert_eq!(queue.body(thirty_eighth_stored.handle), None);
    assert_eq!(queue.body(thirty_fifth_stored.handle), None);
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);
}

#[test]
fn a_one_byte_body_fills_the_slack_after_this_filled_byte_is_canceled() {
    let mut queue = UploadQueue::default();
    let two = PutMeta {
        name: "a.jpg".to_string(),
        size: 0,
        sha256: "a".to_string(),
        content_type: "image/jpeg".to_string(),
        tags: vec!["raw".to_string()],
    };
    let two_body = b"xy";
    let stored = queue
        .put_leaving_reserve(&two, two_body, 202, 200)
        .expect("accepted");
    assert!(stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(stored.handle), Some(two_body.as_slice()));

    queue.cancel(stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(stored.handle), None);

    let first = PutMeta {
        name: "b.jpg".to_string(),
        size: 0,
        sha256: "b".to_string(),
        ..two.clone()
    };
    let first_body = b"z";
    let first_stored = queue
        .put_leaving_reserve(&first, first_body, 202, 200)
        .expect("accepted");
    assert!(first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let second = PutMeta {
        name: "c.jpg".to_string(),
        size: 0,
        sha256: "c".to_string(),
        ..two.clone()
    };
    let second_body = b"w";
    let second_stored = queue
        .put_leaving_reserve(&second, second_body, 202, 200)
        .expect("accepted");
    assert!(second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(queue.body(stored.handle), None);

    let third = PutMeta {
        name: "d.jpg".to_string(),
        size: 0,
        sha256: "d".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&third, b"v", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(first_stored.handle), Some(first_body.as_slice()));
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(first_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(stored.handle), None);

    let fourth = PutMeta {
        name: "e.jpg".to_string(),
        size: 0,
        sha256: "e".to_string(),
        ..two.clone()
    };
    let fourth_body = b"u";
    let fourth_stored = queue
        .put_leaving_reserve(&fourth, fourth_body, 202, 200)
        .expect("accepted");
    assert!(fourth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifth = PutMeta {
        name: "f.jpg".to_string(),
        size: 0,
        sha256: "f".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&fifth, b"t", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(second_stored.handle),
        Some(second_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(second_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(
        queue.body(fourth_stored.handle),
        Some(fourth_body.as_slice())
    );
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(fourth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let sixth = PutMeta {
        name: "g.jpg".to_string(),
        size: 0,
        sha256: "g".to_string(),
        ..two.clone()
    };
    let sixth_body = b"sr";
    let sixth_stored = queue
        .put_leaving_reserve(&sixth, sixth_body, 202, 200)
        .expect("accepted");
    assert!(sixth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let seventh = PutMeta {
        name: "h.jpg".to_string(),
        size: 0,
        sha256: "h".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&seventh, b"q", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(sixth_stored.handle), Some(sixth_body.as_slice()));
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(sixth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eighth = PutMeta {
        name: "i.jpg".to_string(),
        size: 0,
        sha256: "i".to_string(),
        ..two.clone()
    };
    let eighth_body = b"p";
    let eighth_stored = queue
        .put_leaving_reserve(&eighth, eighth_body, 202, 200)
        .expect("accepted");
    assert!(eighth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let ninth = PutMeta {
        name: "j.jpg".to_string(),
        size: 0,
        sha256: "j".to_string(),
        ..two.clone()
    };
    assert!(queue.put_leaving_reserve(&ninth, b"nm", 202, 200).is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let tenth = PutMeta {
        name: "k.jpg".to_string(),
        size: 0,
        sha256: "k".to_string(),
        ..two.clone()
    };
    let tenth_body = b"o";
    let tenth_stored = queue
        .put_leaving_reserve(&tenth, tenth_body, 202, 200)
        .expect("accepted");
    assert!(tenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eleventh = PutMeta {
        name: "l.jpg".to_string(),
        size: 0,
        sha256: "l".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&eleventh, b"l", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(tenth_stored.handle), Some(tenth_body.as_slice()));
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(tenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twelfth = PutMeta {
        name: "m.jpg".to_string(),
        size: 0,
        sha256: "m".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twelfth, b"kj", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirteenth = PutMeta {
        name: "n.jpg".to_string(),
        size: 0,
        sha256: "n".to_string(),
        ..two.clone()
    };
    let thirteenth_body = b"i";
    let thirteenth_stored = queue
        .put_leaving_reserve(&thirteenth, thirteenth_body, 202, 200)
        .expect("accepted");
    assert!(thirteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighth_stored.handle),
        Some(eighth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(eighth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fourteenth = PutMeta {
        name: "o.jpg".to_string(),
        size: 0,
        sha256: "o".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&fourteenth, b"hg", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fifteenth = PutMeta {
        name: "p.jpg".to_string(),
        size: 0,
        sha256: "p".to_string(),
        ..two.clone()
    };
    let fifteenth_body = b"f";
    let fifteenth_stored = queue
        .put_leaving_reserve(&fifteenth, fifteenth_body, 202, 200)
        .expect("accepted");
    assert!(fifteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(fifteenth_stored.handle),
        Some(fifteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirteenth_stored.handle),
        Some(thirteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(thirteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(
        queue.body(fifteenth_stored.handle),
        Some(fifteenth_body.as_slice())
    );
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(fifteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let sixteenth = PutMeta {
        name: "q.jpg".to_string(),
        size: 0,
        sha256: "q".to_string(),
        ..two.clone()
    };
    let sixteenth_body = b"ed";
    let sixteenth_stored = queue
        .put_leaving_reserve(&sixteenth, sixteenth_body, 202, 200)
        .expect("accepted");
    assert!(sixteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(sixteenth_stored.handle),
        Some(sixteenth_body.as_slice())
    );
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let seventeenth = PutMeta {
        name: "r.jpg".to_string(),
        size: 0,
        sha256: "r".to_string(),
        ..two.clone()
    };
    assert!(queue
        .put_leaving_reserve(&seventeenth, b"c", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(sixteenth_stored.handle),
        Some(sixteenth_body.as_slice())
    );
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(sixteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let eighteenth = PutMeta {
        name: "s.jpg".to_string(),
        size: 0,
        sha256: "s".to_string(),
        ..two
    };
    let eighteenth_body = b"b";
    let eighteenth_stored = queue
        .put_leaving_reserve(&eighteenth, eighteenth_body, 202, 200)
        .expect("accepted");
    assert!(eighteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let nineteenth = PutMeta {
        name: "t.jpg".to_string(),
        size: 0,
        sha256: "t".to_string(),
        ..eighteenth.clone()
    };
    let nineteenth_body = b"";
    let nineteenth_stored = queue
        .put_leaving_reserve(&nineteenth, nineteenth_body, 202, 200)
        .expect("accepted");
    assert!(nineteenth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(nineteenth_stored.handle),
        Some(nineteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twentieth = PutMeta {
        name: "u.jpg".to_string(),
        size: 0,
        sha256: "u".to_string(),
        ..eighteenth
    };
    assert!(queue
        .put_leaving_reserve(&twentieth, b"az", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(
        queue.body(nineteenth_stored.handle),
        Some(nineteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(nineteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_first = PutMeta {
        name: "v.jpg".to_string(),
        size: 0,
        sha256: "v".to_string(),
        ..twentieth.clone()
    };
    let twenty_first_body = b"a";
    let twenty_first_stored = queue
        .put_leaving_reserve(&twenty_first, twenty_first_body, 202, 200)
        .expect("accepted");
    assert!(twenty_first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_second = PutMeta {
        name: "w.jpg".to_string(),
        size: 0,
        sha256: "w".to_string(),
        ..twenty_first.clone()
    };
    let twenty_second_body = b"";
    let twenty_second_stored = queue
        .put_leaving_reserve(&twenty_second, twenty_second_body, 202, 200)
        .expect("accepted");
    assert!(twenty_second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_second_stored.handle),
        Some(twenty_second_body.as_slice())
    );
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_second_stored.handle);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_third = PutMeta {
        name: "x.jpg".to_string(),
        size: 0,
        sha256: "x".to_string(),
        ..twenty_second.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_third, b"y", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_first_stored.handle),
        Some(twenty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_first_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_fourth = PutMeta {
        name: "y.jpg".to_string(),
        size: 0,
        sha256: "y".to_string(),
        ..twenty_third.clone()
    };
    let twenty_fourth_body = b"z";
    let twenty_fourth_stored = queue
        .put_leaving_reserve(&twenty_fourth, twenty_fourth_body, 202, 200)
        .expect("accepted");
    assert!(twenty_fourth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_fifth = PutMeta {
        name: "z.jpg".to_string(),
        size: 0,
        sha256: "z".to_string(),
        ..twenty_fourth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_fifth, b"d", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(eighteenth_stored.handle),
        Some(eighteenth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(eighteenth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_sixth = PutMeta {
        name: "aa.jpg".to_string(),
        size: 0,
        sha256: "aa".to_string(),
        ..twenty_fifth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_sixth, b"qp", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_seventh = PutMeta {
        name: "ab.jpg".to_string(),
        size: 0,
        sha256: "ab".to_string(),
        ..twenty_sixth.clone()
    };
    let twenty_seventh_body = b"e";
    let twenty_seventh_stored = queue
        .put_leaving_reserve(&twenty_seventh, twenty_seventh_body, 202, 200)
        .expect("accepted");
    assert!(twenty_seventh_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_seventh_stored.handle),
        Some(twenty_seventh_body.as_slice())
    );
    assert_eq!(
        queue.body(twenty_fourth_stored.handle),
        Some(twenty_fourth_body.as_slice())
    );
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_fourth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(
        queue.body(twenty_seventh_stored.handle),
        Some(twenty_seventh_body.as_slice())
    );
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_seventh_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_eighth = PutMeta {
        name: "ac.jpg".to_string(),
        size: 0,
        sha256: "ac".to_string(),
        ..twenty_seventh.clone()
    };
    let twenty_eighth_body = b"on";
    let twenty_eighth_stored = queue
        .put_leaving_reserve(&twenty_eighth, twenty_eighth_body, 202, 200)
        .expect("accepted");
    assert!(twenty_eighth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_eighth_stored.handle),
        Some(twenty_eighth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let twenty_ninth = PutMeta {
        name: "ad.jpg".to_string(),
        size: 0,
        sha256: "ad".to_string(),
        ..twenty_eighth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&twenty_ninth, b"m", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(twenty_eighth_stored.handle),
        Some(twenty_eighth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(twenty_eighth_stored.handle);
    assert_eq!(queue.queued_bytes(), 0);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirtieth = PutMeta {
        name: "ae.jpg".to_string(),
        size: 0,
        sha256: "ae".to_string(),
        ..twenty_ninth.clone()
    };
    let thirtieth_body = b"l";
    let thirtieth_stored = queue
        .put_leaving_reserve(&thirtieth, thirtieth_body, 202, 200)
        .expect("accepted");
    assert!(thirtieth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_first = PutMeta {
        name: "af.jpg".to_string(),
        size: 0,
        sha256: "af".to_string(),
        ..thirtieth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_first, b"kj", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_second = PutMeta {
        name: "ag.jpg".to_string(),
        size: 0,
        sha256: "ag".to_string(),
        ..thirty_first.clone()
    };
    let thirty_second_body = b"i";
    let thirty_second_stored = queue
        .put_leaving_reserve(&thirty_second, thirty_second_body, 202, 200)
        .expect("accepted");
    assert!(thirty_second_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirty_second_stored.handle),
        Some(thirty_second_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_third = PutMeta {
        name: "ah.jpg".to_string(),
        size: 0,
        sha256: "ah".to_string(),
        ..thirty_second.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_third, b"h", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirty_second_stored.handle),
        Some(thirty_second_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(thirty_second_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_fourth = PutMeta {
        name: "ai.jpg".to_string(),
        size: 0,
        sha256: "ai".to_string(),
        ..thirty_third.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_fourth, b"ih", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_fifth = PutMeta {
        name: "aj.jpg".to_string(),
        size: 0,
        sha256: "aj".to_string(),
        ..thirty_fourth.clone()
    };
    let thirty_fifth_body = b"g";
    let thirty_fifth_stored = queue
        .put_leaving_reserve(&thirty_fifth, thirty_fifth_body, 202, 200)
        .expect("accepted");
    assert!(thirty_fifth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirty_fifth_stored.handle),
        Some(thirty_fifth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_sixth = PutMeta {
        name: "ak.jpg".to_string(),
        size: 0,
        sha256: "ak".to_string(),
        ..thirty_fifth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_sixth, b"f", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirty_fifth_stored.handle),
        Some(thirty_fifth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(thirty_fifth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(thirty_fifth_stored.handle), None);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_seventh = PutMeta {
        name: "al.jpg".to_string(),
        size: 0,
        sha256: "al".to_string(),
        ..thirty_sixth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_seventh, b"gf", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_fifth_stored.handle), None);
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_eighth = PutMeta {
        name: "am.jpg".to_string(),
        size: 0,
        sha256: "am".to_string(),
        ..thirty_seventh.clone()
    };
    let thirty_eighth_body = b"e";
    let thirty_eighth_stored = queue
        .put_leaving_reserve(&thirty_eighth, thirty_eighth_body, 202, 200)
        .expect("accepted");
    assert!(thirty_eighth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirty_eighth_stored.handle),
        Some(thirty_eighth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_fifth_stored.handle), None);
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let thirty_ninth = PutMeta {
        name: "an.jpg".to_string(),
        size: 0,
        sha256: "an".to_string(),
        ..thirty_eighth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&thirty_ninth, b"d", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(thirty_eighth_stored.handle),
        Some(thirty_eighth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_fifth_stored.handle), None);
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(thirty_eighth_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(thirty_eighth_stored.handle), None);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_fifth_stored.handle), None);
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let fortieth = PutMeta {
        name: "ao.jpg".to_string(),
        size: 0,
        sha256: "ao".to_string(),
        ..thirty_ninth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&fortieth, b"ed", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_eighth_stored.handle), None);
    assert_eq!(queue.body(thirty_fifth_stored.handle), None);
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let forty_first = PutMeta {
        name: "ap.jpg".to_string(),
        size: 0,
        sha256: "ap".to_string(),
        ..fortieth.clone()
    };
    let forty_first_body = b"c";
    let forty_first_stored = queue
        .put_leaving_reserve(&forty_first, forty_first_body, 202, 200)
        .expect("accepted");
    assert!(forty_first_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(forty_first_stored.handle),
        Some(forty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_eighth_stored.handle), None);
    assert_eq!(queue.body(thirty_fifth_stored.handle), None);
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let forty_second = PutMeta {
        name: "aq.jpg".to_string(),
        size: 0,
        sha256: "aq".to_string(),
        ..forty_first.clone()
    };
    assert!(queue
        .put_leaving_reserve(&forty_second, b"b", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(forty_first_stored.handle),
        Some(forty_first_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_eighth_stored.handle), None);
    assert_eq!(queue.body(thirty_fifth_stored.handle), None);
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    queue.cancel(forty_first_stored.handle);
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(queue.body(forty_first_stored.handle), None);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(thirty_eighth_stored.handle), None);
    assert_eq!(queue.body(thirty_fifth_stored.handle), None);
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let forty_third = PutMeta {
        name: "ar.jpg".to_string(),
        size: 0,
        sha256: "ar".to_string(),
        ..forty_second.clone()
    };
    assert!(queue
        .put_leaving_reserve(&forty_third, b"cb", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 1);
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(forty_first_stored.handle), None);
    assert_eq!(queue.body(thirty_eighth_stored.handle), None);
    assert_eq!(queue.body(thirty_fifth_stored.handle), None);
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let forty_fourth = PutMeta {
        name: "as.jpg".to_string(),
        size: 0,
        sha256: "as".to_string(),
        ..forty_third.clone()
    };
    let forty_fourth_body = b"a";
    let forty_fourth_stored = queue
        .put_leaving_reserve(&forty_fourth, forty_fourth_body, 202, 200)
        .expect("accepted");
    assert!(forty_fourth_stored.wrote);
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(forty_fourth_stored.handle),
        Some(forty_fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(forty_first_stored.handle), None);
    assert_eq!(queue.body(thirty_eighth_stored.handle), None);
    assert_eq!(queue.body(thirty_fifth_stored.handle), None);
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);

    let forty_fifth = PutMeta {
        name: "at.jpg".to_string(),
        size: 0,
        sha256: "at".to_string(),
        ..forty_fourth.clone()
    };
    assert!(queue
        .put_leaving_reserve(&forty_fifth, b"`", 202, 200)
        .is_none());
    assert_eq!(queue.queued_bytes(), 2);
    assert_eq!(
        queue.body(forty_fourth_stored.handle),
        Some(forty_fourth_body.as_slice())
    );
    assert_eq!(
        queue.body(thirtieth_stored.handle),
        Some(thirtieth_body.as_slice())
    );
    assert_eq!(queue.body(forty_first_stored.handle), None);
    assert_eq!(queue.body(thirty_eighth_stored.handle), None);
    assert_eq!(queue.body(thirty_fifth_stored.handle), None);
    assert_eq!(queue.body(thirty_second_stored.handle), None);
    assert_eq!(queue.body(twenty_eighth_stored.handle), None);
    assert_eq!(queue.body(twenty_seventh_stored.handle), None);
    assert_eq!(queue.body(twenty_fourth_stored.handle), None);
    assert_eq!(queue.body(eighteenth_stored.handle), None);
    assert_eq!(queue.body(twenty_first_stored.handle), None);
    assert_eq!(queue.body(twenty_second_stored.handle), None);
    assert_eq!(queue.body(nineteenth_stored.handle), None);
    assert_eq!(queue.body(sixteenth_stored.handle), None);
    assert_eq!(queue.body(fifteenth_stored.handle), None);
    assert_eq!(queue.body(thirteenth_stored.handle), None);
    assert_eq!(queue.body(eighth_stored.handle), None);
    assert_eq!(queue.body(tenth_stored.handle), None);
    assert_eq!(queue.body(sixth_stored.handle), None);
    assert_eq!(queue.body(fourth_stored.handle), None);
    assert_eq!(queue.body(second_stored.handle), None);
    assert_eq!(queue.body(first_stored.handle), None);
    assert_eq!(queue.body(stored.handle), None);
}
