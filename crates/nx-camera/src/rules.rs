//! Camera-local, explicitly enabled import rules. Unknown attributes never
//! satisfy an active predicate.
use crate::ptp::{Camera, CameraError, Photo, Transport};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub enum Kind {
    #[default]
    JPEG,
    RAW,
    Photo,
    Video,
    All,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Rule {
    pub enabled: bool,
    pub kind: Kind,
    pub protected: bool,
    pub rating: u8,
    pub from: String,
    pub until: String,
    pub wifi_only: bool,
}
impl Default for Rule {
    fn default() -> Self {
        Self {
            enabled: false,
            kind: Kind::JPEG,
            protected: false,
            rating: 0,
            from: String::new(),
            until: String::new(),
            wifi_only: true,
        }
    }
}

fn date(input: &str) -> Option<u32> {
    let b = input.as_bytes();
    if b.len() != 10
        || b[4] != b'-'
        || b[7] != b'-'
        || !b
            .iter()
            .enumerate()
            .all(|(i, v)| i == 4 || i == 7 || v.is_ascii_digit())
    {
        return None;
    }
    let year = input[..4].parse::<u32>().ok()?;
    let month = input[5..7].parse::<u32>().ok()?;
    let day = input[8..].parse::<u32>().ok()?;
    let days = match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => return None,
    };
    (year > 0 && day > 0 && day <= days).then_some(year * 10000 + month * 100 + day)
}
impl Rule {
    pub fn validate(&self) -> Result<()> {
        ensure!(self.rating <= 5, "Choose a rating from 0 to 5");
        ensure!(
            (self.from.is_empty() || date(&self.from).is_some())
                && (self.until.is_empty() || date(&self.until).is_some())
                && (self.until.is_empty() || self.from <= self.until),
            "Use a valid date range in YYYY-MM-DD"
        );
        Ok(())
    }
    pub fn accepts(&self, photo: &Photo, wifi: bool, stars: Option<u8>) -> bool {
        if !crate::transfer_allowed(self.wifi_only, wifi, self.enabled)
            || photo.format == 0x3001
            || photo.bytes == 0
            || self.protected && !photo.protected
            || self.rating > stars.unwrap_or(0)
        {
            return false;
        }
        if !self.from.is_empty() || !self.until.is_empty() {
            let Some(text) = photo
                .captured
                .get(..8)
                .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
            else {
                return false;
            };
            let Some(captured) = date(&format!("{}-{}-{}", &text[..4], &text[4..6], &text[6..]))
            else {
                return false;
            };
            if captured < date(&self.from).unwrap_or(0)
                || captured > date(&self.until).unwrap_or(u32::MAX)
            {
                return false;
            }
        }
        let ext = photo
            .name
            .rsplit_once('.')
            .map(|(_, ext)| ext.to_ascii_lowercase())
            .unwrap_or_default();
        let jpeg = matches!(ext.as_str(), "jpg" | "jpeg");
        let raw = matches!(
            ext.as_str(),
            "nef" | "nrw" | "nefx" | "dng" | "cr2" | "cr3" | "arw" | "orf" | "rw2" | "raf"
        );
        let image = jpeg
            || raw
            || matches!(
                ext.as_str(),
                "mpo" | "bmp" | "png" | "tif" | "tiff" | "heic" | "heif" | "webp"
            );
        let movie = matches!(ext.as_str(), "mp4" | "mov" | "avi" | "m4v" | "mkv");
        match self.kind {
            Kind::JPEG => jpeg,
            Kind::RAW => raw,
            Kind::Photo => image,
            Kind::Video => movie,
            Kind::All => image || movie,
        }
    }
}

impl<T: Transport> Camera<T> {
    pub fn stars(&mut self, handle: u32) -> Result<Option<u8>> {
        if !self.info.operations.contains(&0x9803) {
            return Ok(None);
        }
        let data = match self.transport.operation(0x9803, &[handle, 0xdc8a], None, 2) {
            Ok(d) => d,
            Err(e)
                if e.downcast_ref::<CameraError>()
                    .is_some_and(|e| matches!(e.0, 0x2005 | 0xa801 | 0xa80a)) =>
            {
                return Ok(None)
            }
            Err(e) => return Err(e),
        };
        let Ok(bytes) = data.try_into() else {
            return Ok(None);
        };
        Ok(match u16::from_le_bytes(bytes) {
            0 => Some(0),
            1..=12 => Some(1),
            13..=37 => Some(2),
            38..=62 => Some(3),
            63..=87 => Some(4),
            88..=99 => Some(5),
            _ => None,
        })
    }
}

// Object handles can change across sessions. A receipt identifies the camera
// (through its own queue), storage, name, capture time and file size.
pub(crate) fn receipt(photo: &Photo) -> String {
    let id = serde_json::to_vec(&(
        photo.storage,
        &photo.name,
        &photo.captured,
        photo.bytes,
        photo.captured.is_empty().then_some(photo.handle),
    ))
    .unwrap();
    format!("{:x}", Sha256::digest(id))
}

pub(crate) fn destination(
    root: &std::path::Path,
    model: &str,
    id: &str,
    photo: &Photo,
) -> Result<std::path::PathBuf> {
    let label: String = model
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(*c, '-' | '_'))
        .take(48)
        .collect();
    let camera = format!(
        "{}-{}",
        if label.is_empty() { "Camera" } else { &label },
        &id[..8]
    );
    let day = photo
        .captured
        .get(..8)
        .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
        .map(|v| format!("{}-{}-{}", &v[..4], &v[4..6], &v[6..]))
        .filter(|v| date(v).is_some())
        .unwrap_or_else(|| "Undated".to_string());
    let mut path = root.to_owned();
    for part in ["Pictures", "Z-nsh", &camera, &day] {
        path.push(part);
        ensure!(!path.is_symlink(), "Unexpected link in download directory");
        // Two independent sessions can create the shared parents on the same tick.
        std::fs::create_dir_all(&path)?;
        ensure!(
            !path.is_symlink() && path.is_dir(),
            "Invalid download directory"
        );
    }
    Ok(path)
}

/// Positions are only valid for this card page. Never store a parent handle in
/// a durable receipt because an object can get a new handle after reconnecting.
pub(crate) fn card_groups<'a>(files: impl Iterator<Item = (u32, u32, &'a str)>) -> Vec<Vec<usize>> {
    let mut candidates = std::collections::BTreeMap::new();
    let mut groups = Vec::new();
    for (i, (storage, parent, name)) in files.enumerate() {
        groups.push(vec![i]);
        let Some((stem, ext)) = name.rsplit_once('.') else {
            continue;
        };
        if stem.is_empty() || parent == u32::MAX {
            continue;
        }
        let jpeg = match ext.to_ascii_lowercase().as_str() {
            "jpeg" | "jpg" => true,
            "nef" | "nrw" | "nefx" | "dng" | "arw" | "cr2" | "cr3" | "orf" | "rw2" | "raf" => false,
            _ => continue,
        };
        candidates
            .entry((storage, parent, stem.to_lowercase()))
            .or_insert_with(Vec::new)
            .push((i, jpeg));
    }
    for items in candidates.values() {
        if let [(a, left), (b, right)] = items.as_slice() {
            if left != right {
                groups[*a].push(*b);
                groups[*b].clear();
            }
        }
    }
    groups.retain(|items| !items.is_empty());
    groups
}

#[test]
fn camera_pairs_preserve_card_order_and_reject_ambiguous_folders() {
    let list = [
        (1, 3, "shot.NEF"),
        (2, 3, "shot.jpg"),
        (1, 4, "shot.jpg"),
        (1, 3, "SHOT.jpeg"),
        (1, 2, "set.CR3"),
        (1, 2, "set.jpg"),
        (1, 2, "set.dng"),
        (1, 3, "shot.mov"),
    ];
    assert_eq!(
        card_groups(list.into_iter()),
        vec![
            vec![0, 3],
            vec![1],
            vec![2],
            vec![4],
            vec![5],
            vec![6],
            vec![7]
        ]
    );
}
