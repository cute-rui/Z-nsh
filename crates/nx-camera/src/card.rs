//! Optional session-local card index. A fast browse never needs to inspect
//! the entire card. An explicit scan can associate even nonadjacent siblings.
use crate::{ptp::Photo, rules::card_groups};
use anyhow::{ensure, Result};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

pub(crate) struct Index {
    handles: Vec<u32>,
    // Retain a compact identity for each object. Re-read the visible page
    // before presenting it. Handles alone can refer to a replacement card.
    groups: Vec<Vec<(u32, [u8; 32])>>,
}

fn identity(photo: &Photo, parent: u32) -> [u8; 32] {
    let mut digest = Sha256::new();
    for field in [photo.storage, parent, photo.bytes, photo.format as u32] {
        digest.update(field.to_le_bytes());
    }
    digest.update(photo.name.as_bytes());
    digest.update([0]);
    digest.update(photo.captured.as_bytes());
    digest.finalize().into()
}

impl Index {
    pub fn scan(
        handles: Vec<u32>,
        mut read: impl FnMut(usize, u32) -> Result<(Photo, u32)>,
    ) -> Result<Self> {
        ensure!(
            handles.len() <= 50_000,
            "Use quick browse for cards with more than 50,000 objects"
        );
        let mut unique = HashSet::new();
        let mut files = Vec::new();
        for (i, &id) in handles.iter().rev().enumerate() {
            ensure!(
                id != 0 && id != u32::MAX && unique.insert(id),
                "Invalid camera object handle"
            );
            let (photo, parent) = read(i, id)?;
            if photo.format != 0x3001 {
                files.push((
                    id,
                    identity(&photo, parent),
                    photo.storage,
                    parent,
                    photo.name,
                ));
            }
        }
        let groups = card_groups(
            files
                .iter()
                .map(|(_, _, storage, parent, name)| (*storage, *parent, name.as_str())),
        )
        .into_iter()
        .map(|indices| {
            indices
                .into_iter()
                .map(|i| (files[i].0, files[i].1))
                .collect()
        })
        .collect();
        Ok(Self { handles, groups })
    }

    pub fn page(
        &self,
        handles: &[u32],
        offset: usize,
        mut read: impl FnMut(u32) -> Result<(Photo, u32)>,
    ) -> Result<(Vec<Photo>, Vec<Vec<usize>>, usize)> {
        ensure!(
            handles == self.handles,
            "Card changed. Refresh or scan the card again."
        );
        let mut files = vec![];
        let mut groups = vec![];
        for group in self.groups.iter().skip(offset).take(24) {
            let start = files.len();
            for &(id, expected) in group {
                let (photo, parent) = read(id)?;
                ensure!(
                    identity(&photo, parent) == expected,
                    "Card changed. Refresh or scan the card again."
                );
                files.push(photo);
            }
            groups.push((start..files.len()).collect());
        }
        Ok((files, groups, self.groups.len()))
    }
}

#[test]
fn nonadjacent_siblings_cross_page_boundaries_and_stale_cards_are_rejected() -> Result<()> {
    let ids: Vec<u32> = (1..=28).collect();
    let read = |id| {
        Ok((
            Photo {
                handle: id,
                storage: 1,
                format: if id == 4 { 0x3001 } else { 0x3801 },
                protected: false,
                bytes: 12,
                name: match id {
                    28 => "DSC.NEF".into(),
                    1 => "dsc.jpg".into(),
                    _ => format!("frame{id}.JPG"),
                },
                captured: String::new(),
                width: 10,
                height: 10,
                thumb: 0,
            },
            9,
        ))
    };
    let index = Index::scan(ids.clone(), |_, id| read(id))?;
    let (files, groups, total) = index.page(&ids, 0, read)?;
    assert_eq!(total, 26);
    assert_eq!(groups[0], vec![0, 1]);
    assert_eq!((files[0].handle, files[1].handle), (28, 1));
    let (next, groups, _) = index.page(&ids, 24, read)?;
    assert_eq!(groups.len(), 2);
    assert_eq!(
        next.iter().map(|photo| photo.handle).collect::<Vec<_>>(),
        [3, 2]
    );
    assert!(index.page(&ids[1..], 0, read).is_err());
    assert!(index.page(&ids, 0, |id| Ok((read(id)?.0, 10))).is_err());
    assert!(Index::scan(vec![1, 1], |_, id| read(id)).is_err());
    Ok(())
}
