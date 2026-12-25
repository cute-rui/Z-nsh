use super::{basic, client, endpoint, now, read_limited, Error, Result};
use rust_git::client::{fetch_request, FetchResponse, Push, Remote};
use rust_git::object::{
    encode_tree, parse_tree, Commit, Identity, ObjectKind, TreeEntry, TreeMode,
};
use rust_git::pack::{self, Deepen};
use rust_git::refs::{valid_ref_name, RefUpdate, Report};
use rust_git::store::{block_on, write_object, MemoryStore, Store, Transaction};
use rust_git::{Limits, Oid};
use std::collections::BTreeMap;
use zeroize::Zeroizing;

pub type Files = BTreeMap<String, Vec<u8>>;
pub trait ConfigStore {
    /// A missing branch is distinct from an existing empty or foreign tree.
    fn pull(&mut self) -> Result<Option<Files>>;
    /// Must compare against the head observed by the last pull.
    fn publish(&mut self, files: &Files) -> Result<()>;
}

// A new device fetches the *entire* tip, even if this device only
// needs to send one changed blob. Keep the pull and push budgets together.
const TIP: Limits = Limits {
    objects: 100_000 + 4, // records, vault, two trees and a commit
    object_size: 32 << 20,
    expanded_size: 128 << 20,
    delta_depth: 50,
};
// Incompressible age envelopes incur per-object and packet overhead.
const WIRE_LIMIT: usize = TIP.expanded_size + (16 << 20);

fn check_tip(entries: impl ExactSizeIterator<Item = (usize, usize)>, limits: Limits) -> Result<()> {
    if entries.len() > limits.objects.saturating_sub(3) {
        return Err(Error::CatalogLimit);
    }
    // Bound the fixed root tree and our single-parent commit together.
    let mut total = 1024usize;
    let mut tree = 0usize;
    for (name, blob) in entries {
        // Mode, space, name, NUL and up to 32 bytes for an object ID.
        tree = tree.saturating_add(name).saturating_add(8 + 32);
        total = total.saturating_add(blob);
        if tree > limits.object_size
            || blob > limits.object_size
            || total.saturating_add(tree) > limits.expanded_size
        {
            return Err(Error::CatalogLimit);
        }
    }
    Ok(())
}

struct Checkout {
    store: MemoryStore,
    head: Option<Oid>,
    shallow: Vec<Oid>,
}

pub struct GitStore {
    agent: ureq::Agent,
    base: String,
    auth: Zeroizing<String>,
    branch: String,
    checkout: Option<Checkout>,
}

impl GitStore {
    pub fn new(url: &str, branch: &str, user: &str, token: &str) -> Result<Self> {
        let branch = format!("refs/heads/{branch}");
        if !valid_ref_name(&branch) || user.is_empty() {
            return Err(Error::InvalidConfig);
        }
        Ok(Self {
            base: endpoint(url)?.as_str().trim_end_matches('/').to_owned(),
            branch,
            auth: Zeroizing::new(basic(user, token)?),
            agent: client(),
            checkout: None,
        })
    }
    pub(crate) fn matches(&self, other: &Self) -> bool {
        self.base == other.base
            && self.branch == other.branch
            && self.auth.as_str() == other.auth.as_str()
    }
    fn advertise(&self, service: &str) -> Result<Remote> {
        let url = format!("{}/info/refs?service=git-{service}-pack", self.base);
        let response = self
            .agent
            .get(&url)
            .set("Authorization", &self.auth)
            .call()?;
        let bytes = read_limited(response.into_reader(), 8 << 20)?;
        Ok(Remote::parse(&bytes)?)
    }
    fn post(&self, service: &str, body: &[u8]) -> Result<Vec<u8>> {
        let response = self
            .agent
            .post(&format!("{}/git-{service}-pack", self.base))
            .set("Authorization", &self.auth)
            .set(
                "Content-Type",
                &format!("application/x-git-{service}-pack-request"),
            )
            .set(
                "Accept",
                &format!("application/x-git-{service}-pack-result"),
            )
            .send_bytes(body)?;
        read_limited(response.into_reader(), WIRE_LIMIT).map_err(|e| {
            if e == Error::TooLarge {
                Error::CatalogLimit
            } else {
                e
            }
        })
    }
}

fn read_tree(store: &MemoryStore, head: Oid) -> Result<Files> {
    let format = store.format();
    let tip = block_on(store.read(head))?.ok_or(Error::Integrity)?;
    let tree = Commit::parse(&tip.body).ok_or(Error::Integrity)?.tree;
    let tree = block_on(store.read(tree))?.ok_or(Error::Integrity)?;
    let root = parse_tree(format, &tree.body).ok_or(Error::Integrity)?;
    if root.len() != 1 || root[0].name != b"znsh" || root[0].mode != TreeMode::Tree {
        return Err(Error::VaultMismatch);
    }
    let dir = block_on(store.read(root[0].oid))?.ok_or(Error::Integrity)?;
    let entries = parse_tree(format, &dir.body).ok_or(Error::Integrity)?;
    let mut files = Files::new();
    for entry in entries {
        if entry.mode != TreeMode::Regular {
            return Err(Error::Integrity);
        }
        let name = std::str::from_utf8(entry.name).map_err(|_| Error::Integrity)?;
        let data = block_on(store.read(entry.oid))?.ok_or(Error::Integrity)?;
        if files.insert(name.to_owned(), data.body.to_vec()).is_some() {
            return Err(Error::Integrity);
        }
    }
    Ok(files)
}

fn commit(checkout: &Checkout, files: &Files) -> Result<Oid> {
    block_on(async {
        let mut txn = checkout.store.begin();
        let mut entries = Vec::new();
        for (name, data) in files {
            let oid = write_object(&mut txn, ObjectKind::Blob, data).await?;
            entries.push(TreeEntry {
                mode: TreeMode::Regular,
                name: name.as_bytes(),
                oid,
            });
        }
        let dir = write_object(&mut txn, ObjectKind::Tree, &encode_tree(&entries)).await?;
        let tree = write_object(
            &mut txn,
            ObjectKind::Tree,
            &encode_tree(&[TreeEntry {
                mode: TreeMode::Tree,
                name: b"znsh",
                oid: dir,
            }]),
        )
        .await?;
        let who = Identity {
            name: "Z-nsh".into(),
            email: "sync@localhost".into(),
            time: now() as i64,
            offset: 0,
        };
        let commit = Commit {
            tree,
            parents: checkout.head.into_iter().collect(),
            author: who.clone(),
            committer: who,
            message: "Sync encrypted library records\n".into(),
        };
        let oid = write_object(&mut txn, ObjectKind::Commit, &commit.to_bytes()).await?;
        txn.finish().await?;
        Ok(oid)
    })
}

impl ConfigStore for GitStore {
    fn pull(&mut self) -> Result<Option<Files>> {
        let remote = self.advertise("upload")?;
        let head = remote.get(&self.branch);
        if let (Some(tip), Some(cached)) = (head, self.checkout.as_ref()) {
            if cached.head == Some(tip) {
                return Ok(Some(read_tree(&cached.store, tip)?));
            }
        }
        self.checkout = None;
        let store = MemoryStore::new(remote.advertisement.format);
        let mut shallow = Vec::new();
        let files = if let Some(tip) = head {
            let request = fetch_request(&remote, &[tip], &[], &[], Some(&Deepen::Depth(1)))?
                .ok_or(Error::Integrity)?;
            let mut reader = FetchResponse::new(&remote);
            let mut received = Vec::new();
            reader.receive(&self.post("upload", &request)?, &mut received)?;
            reader.update_shallow(&mut shallow);
            reader.finish()?;
            let mut txn = store.begin();
            block_on(pack::ingest(&mut txn, &received, TIP, &shallow))?;
            block_on(txn.finish())?;
            Some(read_tree(&store, tip)?)
        } else {
            None
        };
        self.checkout = Some(Checkout {
            store,
            head,
            shallow,
        });
        Ok(files)
    }

    fn publish(&mut self, files: &Files) -> Result<()> {
        check_tip(
            files.iter().map(|(name, data)| (name.len(), data.len())),
            TIP,
        )?;
        let checkout = self.checkout.take().ok_or(Error::RemoteChanged)?;
        let remote = self.advertise("receive")?;
        if remote.get(&self.branch) != checkout.head {
            return Err(Error::RemoteChanged);
        }
        let oid = commit(&checkout, files)?;
        let updates = [RefUpdate {
            name: self.branch.clone(),
            old: checkout.head,
            new: Some(oid),
        }];
        let push = block_on(Push::new(
            &checkout.store,
            &remote,
            &updates,
            &checkout.shallow,
        ))?;
        let mut request = push.commands;
        if let Some(mut pack) = push.pack {
            while let Some(chunk) = block_on(pack.next())? {
                request.extend(chunk);
                if request.len() > WIRE_LIMIT {
                    return Err(Error::CatalogLimit);
                }
            }
        }
        if !Report::parse(&self.post("receive", &request)?)?.confirms(&updates) {
            return Err(Error::RemoteChanged);
        }
        Ok(())
    }
}

#[test]
fn incremental_push_must_still_fit_a_fresh_checkout() {
    let limits = Limits {
        objects: 5,
        object_size: 4096,
        expanded_size: 1024 + 2 * (40 + 9 + 1024),
        ..TIP
    };
    let vault = (9, 1024);
    let item = (9, 1024);
    assert_eq!(check_tip([vault, item].into_iter(), limits), Ok(()));
    for next in [vec![vault, (9, 1025)], vec![vault, (9, 1), (9, 1)]] {
        assert_eq!(
            check_tip(next.into_iter(), limits),
            Err(Error::CatalogLimit)
        );
    }
}
