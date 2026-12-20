//! This device owns individual copies under a separate prefix. Only their
//! encrypted local receipts enter state.age. Presigned URLs are short-lived
//! bearer credentials and are never saved or included in the sync report.
use super::*;
use crate::{now, RemoteMedia};
use serde_json::{json, Value};
use zeroize::Zeroizing;

#[derive(Serialize, Deserialize)]
pub(super) struct Share {
    store: String,
    path: String,
    expires: u64,
}

impl LibrarySync {
    pub(crate) fn create_share(
        &mut self,
        backend: &RemoteMedia,
        path: &str,
        ttl: u64,
    ) -> Result<String> {
        let (store, shares) = backend.share_store()?;
        if !matches!(ttl, 900 | 3600 | 86400 | 604800)
            || self.state.shares.len() >= 256
            || self.mode(path) == Policy::Off
        {
            return Err(Error::InvalidConfig);
        }
        let image = self.asset(path)?;
        let file = self.path(path)?;
        if !file.is_file() {
            return Err(Error::NotFound);
        }
        // Upload an immutable, verified snapshot of the synced version.
        let mut copy = tempfile::NamedTempFile::new_in(&self.work)?;
        let bytes = std::io::copy(&mut fs::File::open(&file)?, copy.as_file_mut())?;
        if bytes != image.size || digest(copy.path())? != image.sha {
            return Err(Error::Conflict);
        }
        let object = id();
        // Record an expired entry before starting the PUT. If it fails or the
        // app exits, the next successful sync can delete the orphan safely.
        self.state.shares.insert(
            object.clone(),
            Share {
                store,
                path: path.to_owned(),
                expires: 0,
            },
        );
        self.save()?;
        let checkpoint = self.work.join(format!("share-{object}.upload"));
        guard_link(&checkpoint)?;
        shares.put(&object, copy.path(), &checkpoint)?;
        self.state.shares.get_mut(&object).unwrap().expires = now() + ttl;
        self.save()?;
        Ok(object)
    }

    pub(crate) fn share_url(
        &self,
        backend: &RemoteMedia,
        object: &str,
    ) -> Result<Zeroizing<String>> {
        let (store, shares) = backend.share_store()?;
        let entry = self
            .state
            .shares
            .get(object)
            .filter(|s| s.store == store && s.expires > now())
            .ok_or(Error::NotFound)?;
        shares.signed_read(object, entry.expires.saturating_sub(now()))
    }

    pub(crate) fn revoke_share(&mut self, backend: &RemoteMedia, object: &str) -> Result<()> {
        let (store, shares) = backend.share_store()?;
        if self
            .state
            .shares
            .get(object)
            .is_none_or(|s| s.store != store)
            || !opaque(object)
        {
            return Err(Error::NotFound);
        }
        shares.remove(object)?;
        let checkpoint = self.work.join(format!("share-{object}.upload"));
        guard_link(&checkpoint)?;
        if checkpoint.try_exists()? {
            fs::remove_file(checkpoint)?
        }
        self.state.shares.remove(object);
        self.save()
    }

    pub(crate) fn shares(&mut self, backend: &RemoteMedia, cleanup: bool) -> Result<Vec<Value>> {
        let (store, _) = backend.share_store()?;
        if cleanup {
            let expired = self
                .state
                .shares
                .iter()
                .filter(|(_, s)| s.store == store && s.expires <= now())
                .map(|(id, _)| id.clone())
                .take(8)
                .collect::<Vec<_>>();
            for id in expired {
                // Keep unsuccessful cleanup visible and retry on the next sync.
                if self.revoke_share(backend, &id).is_err() {
                    break;
                }
            }
        }
        Ok(self
            .state
            .shares
            .iter()
            .filter(|(_, s)| s.store == store)
            .map(|(id, s)| json!({"id":id,"path":s.path,"expires":s.expires}))
            .collect())
    }
}
