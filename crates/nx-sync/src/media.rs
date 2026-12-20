use crate::{atomic, basic, client, endpoint, id, Error, Result};
use rusty_s3::{
    actions::{
        CompleteMultipartUpload, CompleteMultipartUploadResponse, CreateMultipartUpload, UploadPart,
    },
    Bucket, Credentials, S3Action, UrlStyle,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom},
    path::Path,
    time::Duration,
};
use url::Url;
use zeroize::Zeroizing;

const TTL: Duration = Duration::from_secs(3600);
const PART: u64 = 16 << 20;

pub trait MediaStore {
    fn put(&self, object: &str, source: &Path, checkpoint: &Path) -> Result<()>;
    fn get(&self, object: &str, partial: &Path, size: u64) -> Result<()>;
    fn remove(&self, object: &str) -> Result<()>;
}

enum Backend {
    S3(Bucket, Credentials),
    Dav(Url, Zeroizing<String>),
}

pub struct RemoteMedia {
    agent: ureq::Agent,
    prefix: String,
    backend: Backend,
}

fn prefix(raw: &str) -> Result<String> {
    if raw.is_empty() {
        return Ok("znsh/".to_owned());
    }
    crate::relative(raw)?;
    Ok(format!("{raw}/znsh/"))
}

fn dav_url(root: &Url, path: &str) -> Result<Url> {
    let mut url = root.clone();
    url.path_segments_mut()
        .map_err(|_| Error::InvalidConfig)?
        .pop_if_empty()
        .extend(path.split('/'));
    Ok(url)
}

fn success(r: ureq::Response) -> Result<ureq::Response> {
    if (200..300).contains(&r.status()) {
        Ok(r)
    } else {
        Err(Error::Network)
    }
}

impl RemoteMedia {
    pub fn s3(
        url: &str,
        bucket: &str,
        region: &str,
        path_style: bool,
        dir: &str,
        access: &str,
        secret: &str,
    ) -> Result<Self> {
        if [access, secret, bucket, region].contains(&"")
            || !bucket
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
        {
            return Err(Error::InvalidConfig);
        }
        let style = if path_style {
            UrlStyle::Path
        } else {
            UrlStyle::VirtualHost
        };
        let bucket = Bucket::new(endpoint(url)?, style, bucket.to_owned(), region.to_owned())
            .map_err(|_| Error::InvalidConfig)?;
        Ok(Self {
            agent: client(),
            prefix: prefix(dir)?,
            backend: Backend::S3(bucket, Credentials::new(access, secret)),
        })
    }
    pub fn webdav(url: &str, dir: &str, user: &str, password: &str) -> Result<Self> {
        Ok(Self {
            agent: client(),
            prefix: prefix(dir)?,
            backend: Backend::Dav(endpoint(url)?, Zeroizing::new(basic(user, password)?)),
        })
    }
    fn name(&self, object: &str) -> Result<String> {
        if !crate::opaque(object) {
            return Err(Error::InvalidPath);
        }
        Ok(format!("{}{object}", self.prefix))
    }
    fn dav_put(&self, url: &Url, auth: &str, object: &str, src: &Path) -> Result<()> {
        let mut base = url.clone();
        let probe = self
            .agent
            .request("PROPFIND", url.as_str())
            .set("Depth", "0")
            .set("Authorization", auth)
            .call()?;
        success(probe)?;
        for dir in self.prefix.trim_end_matches('/').split('/') {
            base = dav_url(&base, dir)?;
            match self
                .agent
                .request("MKCOL", base.as_str())
                .set("Authorization", auth)
                .call()
            {
                Err(ureq::Error::Status(405, _)) => (),
                other => {
                    success(other?)?;
                }
            }
        }
        let dest = dav_url(&base, object)?;
        self.dav_stage(&base, &dest, src, auth)
    }
    fn dav_stage(&self, base: &Url, dest: &Url, src: &Path, auth: &str) -> Result<()> {
        let stage = dav_url(base, &format!("{}.part", id()))?;
        let input = File::open(src)?;
        success(
            self.agent
                .put(stage.as_str())
                .set("Authorization", auth)
                .set("Content-Length", &input.metadata()?.len().to_string())
                .send(input)?,
        )?;
        let moved = self
            .agent
            .request("MOVE", stage.as_str())
            .set("Authorization", auth)
            .set("Destination", dest.as_str())
            .set("Overwrite", "F")
            .call()
            .map_err(Error::from)
            .and_then(success);
        if let Err(e) = moved {
            let _ = self
                .agent
                .delete(stage.as_str())
                .set("Authorization", auth)
                .call();
            return Err(e);
        }
        Ok(())
    }
    fn multipart(
        &self,
        b: &Bucket,
        c: &Credentials,
        key: &str,
        mut input: File,
        checkpoint: &Path,
    ) -> Result<()> {
        #[derive(Serialize, Deserialize)]
        struct Resume {
            upload: String,
            tags: Vec<String>,
        }
        let len = input.metadata()?.len();
        let chunk = PART.max(len.div_ceil(10_000));
        let mut state: Resume = if checkpoint.exists() {
            serde_json::from_slice(&fs::read(checkpoint)?)?
        } else {
            let url = CreateMultipartUpload::new(b, Some(c), key).sign(TTL);
            let xml = success(self.agent.post(url.as_str()).call()?)?.into_string()?;
            let upload = CreateMultipartUpload::parse_response(&xml)
                .map_err(|_| Error::Integrity)?
                .upload_id()
                .to_owned();
            let state = Resume {
                upload,
                tags: vec![],
            };
            atomic(checkpoint, &serde_json::to_vec(&state)?)?;
            state
        };
        let mut pos = chunk * state.tags.len() as u64;
        input.seek(SeekFrom::Start(pos))?;
        while pos < len {
            let n = (len - pos).min(chunk);
            let action =
                UploadPart::new(b, Some(c), key, state.tags.len() as u16 + 1, &state.upload);
            let r = self
                .agent
                .put(action.sign(TTL).as_str())
                .set("Content-Length", &n.to_string())
                .send((&mut input).take(n));
            let response = success(r?)?;
            state
                .tags
                .push(response.header("ETag").ok_or(Error::Integrity)?.to_owned());
            atomic(checkpoint, &serde_json::to_vec(&state)?)?;
            pos += n;
        }
        let action = CompleteMultipartUpload::new(
            b,
            Some(c),
            key,
            &state.upload,
            state.tags.iter().map(String::as_str),
        );
        let response = success(
            self.agent
                .post(action.sign(TTL).as_str())
                .send_string(&action.body())?,
        )?;
        CompleteMultipartUploadResponse::parse(&response.into_string()?)
            .map_err(|_| Error::Integrity)?;
        fs::remove_file(checkpoint)?;
        Ok(())
    }
}

impl MediaStore for RemoteMedia {
    fn put(&self, object: &str, src: &Path, checkpoint: &Path) -> Result<()> {
        let key = self.name(object)?;
        match &self.backend {
            Backend::Dav(url, auth) => self.dav_put(url, auth, object, src),
            Backend::S3(b, c) => {
                let file = File::open(src)?;
                let len = file.metadata()?.len();
                if len > PART {
                    let result = self.multipart(b, c, &key, file, checkpoint);
                    if matches!(result, Err(Error::NotFound)) {
                        let _ = fs::remove_file(checkpoint);
                    }
                    return result;
                }
                let url = b.put_object(Some(c), &key).sign(TTL);
                success(
                    self.agent
                        .put(url.as_str())
                        .set("Content-Length", &len.to_string())
                        .send(file)?,
                )?;
                Ok(())
            }
        }
    }
    fn get(&self, object: &str, partial: &Path, size: u64) -> Result<()> {
        let key = self.name(object)?;
        let mut request = match &self.backend {
            Backend::S3(b, c) => self
                .agent
                .get(b.get_object(Some(c), &key).sign(TTL).as_str()),
            Backend::Dav(url, auth) => self
                .agent
                .get(dav_url(url, &key)?.as_str())
                .set("Authorization", auth),
        };
        let offset = fs::metadata(partial).map(|m| m.len()).unwrap_or_default();
        if offset > 0 && offset < size {
            request = request.set("Range", &format!("bytes={offset}-"));
        }
        let response = success(request.call()?)?;
        let append = response.status() == 206;
        if append {
            // Validate the endpoint and total as well as the starting byte
            // before modifying an existing checkpoint.
            if offset == 0
                || offset >= size
                || !response
                    .header("Content-Range")
                    .is_some_and(|h| h == format!("bytes {offset}-{}/{size}", size - 1))
            {
                return Err(Error::Integrity);
            }
        } else if response.status() != 200 {
            return Err(Error::Network);
        }
        let mut out = OpenOptions::new()
            .create(true)
            .write(true)
            .append(append)
            .truncate(!append)
            .open(partial)?;
        let remaining = size.saturating_sub(out.metadata()?.len());
        std::io::copy(
            &mut response.into_reader().take(remaining.saturating_add(1)),
            &mut out,
        )?;
        out.sync_all()?;
        if out.metadata()?.len() != size {
            return Err(Error::Integrity);
        }
        Ok(())
    }
    fn remove(&self, object: &str) -> Result<()> {
        let key = self.name(object)?;
        let req = match &self.backend {
            Backend::S3(b, c) => self
                .agent
                .delete(b.delete_object(Some(c), &key).sign(TTL).as_str()),
            Backend::Dav(url, auth) => self
                .agent
                .delete(dav_url(url, &key)?.as_str())
                .set("Authorization", auth),
        };
        match req.call() {
            Err(ureq::Error::Status(404, _)) => Ok(()),
            other => success(other?).map(|_| ()),
        }
    }
}

impl RemoteMedia {
    pub(crate) fn share_store(&self) -> Result<(String, Self)> {
        use sha2::{Digest, Sha256};
        let Backend::S3(bucket, credentials) = &self.backend else {
            return Err(Error::Unsupported);
        };
        let prefix = format!("{}shares/", self.prefix);
        let identity = format!(
            "{:x}",
            Sha256::digest(bucket.object_url(&prefix).as_str().as_bytes())
        );
        Ok((
            identity,
            Self {
                agent: self.agent.clone(),
                prefix,
                backend: Backend::S3(bucket.clone(), credentials.clone()),
            },
        ))
    }

    pub(crate) fn signed_read(&self, object: &str, seconds: u64) -> Result<Zeroizing<String>> {
        if !(1..=604800).contains(&seconds) {
            return Err(Error::InvalidConfig);
        }
        let Backend::S3(bucket, credentials) = &self.backend else {
            return Err(Error::Unsupported);
        };
        let name = self.name(object)?;
        Ok(Zeroizing::new(
            bucket
                .get_object(Some(credentials), &name)
                .sign(Duration::from_secs(seconds))
                .to_string(),
        ))
    }
}
