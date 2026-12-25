use crate::{atomic, basic, client, endpoint, Error, Result};
use rusty_s3::{
    actions::{CompleteMultipartUpload, CreateMultipartUpload, UploadPart},
    Bucket, Credentials, S3Action, UrlStyle,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom},
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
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

/// One token per run of the user queue. A pause retires that token, so
/// an immediate resume cannot accidentally re-enable an old request.
#[derive(Clone, Default)]
pub(crate) struct TransferControl {
    paused: Arc<AtomicBool>,
    offline: Arc<AtomicBool>,
}
impl TransferControl {
    pub fn pause(&self) {
        self.paused.store(true, Ordering::Release);
    }
    pub fn set_wifi(&self, connected: bool) {
        self.offline.store(!connected, Ordering::Release);
    }
    pub fn no_wifi(&self) -> bool {
        self.offline.load(Ordering::Acquire)
    }
    pub fn running(&self) -> Result<()> {
        if self.paused.load(Ordering::Acquire) {
            return Err(Error::Paused);
        }
        Ok(())
    }
    pub fn allowed(&self) -> Result<()> {
        self.running()?;
        if self.no_wifi() {
            return Err(Error::NeedsMedia);
        }
        Ok(())
    }
    fn read<R: Read>(&self, source: R) -> Controlled<'_, R> {
        Controlled {
            source,
            control: self,
        }
    }
    fn send<R: Read>(&self, req: ureq::Request, input: R) -> Result<ureq::Response> {
        self.allowed()?;
        let result = req.send(self.read(input));
        if result.is_err() {
            self.allowed()?;
        }
        success(result?)
    }
}

struct Controlled<'a, R> {
    source: R,
    control: &'a TransferControl,
}
impl<R: Read> Read for Controlled<'_, R> {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        self.control.allowed().map_err(std::io::Error::other)?;
        let n = self.source.read(bytes)?;
        // A socket read may have been blocked when Pause was pressed.
        self.control.allowed().map_err(std::io::Error::other)?;
        Ok(n)
    }
}

pub struct RemoteMedia {
    pub(crate) control: TransferControl,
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

#[derive(Clone, Copy)]
enum Receipt {
    Started,
    Completed,
}

impl Receipt {
    fn read(self, response: ureq::Response, bucket: &Bucket, key: &str) -> Result<String> {
        let bytes = crate::read_limited(response.into_reader(), 64 << 10)?;
        let xml = std::str::from_utf8(&bytes).map_err(|_| Error::Integrity)?;
        self.parse(xml, bucket.name(), key)
    }

    fn parse(self, xml: &str, bucket: &str, key: &str) -> Result<String> {
        // Some self-hosted services return unqualified XML. Validate the
        // operation, fields and object identity even on an HTTP 200 response.
        let doc = roxmltree::Document::parse_with_options(
            xml,
            roxmltree::ParsingOptions {
                allow_dtd: false,
                nodes_limit: 256,
                ..Default::default()
            },
        )
        .map_err(|_| Error::Integrity)?;
        let root = doc.root_element();
        let ns = root.tag_name().namespace();
        if ns.is_some_and(|v| v != "http://s3.amazonaws.com/doc/2006-03-01/")
            || root
                .descendants()
                .any(|n| n.is_element() && n.tag_name().name() == "Error")
        {
            return Err(Error::Integrity);
        }
        let (field, require_identity) = match (self, root.tag_name().name(), ns) {
            (Self::Started, "InitiateMultipartUploadResult", _) => ("UploadId", false),
            (Self::Started, "InitiateMultipartUpload", None) => ("UploadId", true),
            (Self::Completed, "CompleteMultipartUploadResult", _) => ("ETag", false),
            _ => return Err(Error::Integrity),
        };
        let read = |name: &str| -> Result<Option<String>> {
            let mut fields = root
                .children()
                .filter(|n| n.is_element() && n.tag_name().name() == name);
            let Some(node) = fields.next() else {
                return Ok(None);
            };
            if fields.next().is_some()
                || node.tag_name().namespace() != ns
                || node.children().count() != 1
                || node.first_child().is_none_or(|child| !child.is_text())
            {
                return Err(Error::Integrity);
            }
            let text = node.text().ok_or(Error::Integrity)?;
            if text.trim().is_empty() || text.chars().any(char::is_control) {
                return Err(Error::Integrity);
            }
            Ok(Some(text.to_owned()))
        };
        for (tag, expected) in [("Bucket", bucket), ("Key", key)] {
            match read(tag)? {
                Some(value) if value != expected => return Err(Error::Integrity),
                None if require_identity => return Err(Error::Integrity),
                _ => {}
            }
        }
        read(field)?.ok_or(Error::Integrity)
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
            control: TransferControl::default(),
            agent: client(),
            prefix: prefix(dir)?,
            backend: Backend::S3(bucket, Credentials::new(access, secret)),
        })
    }
    pub fn webdav(url: &str, dir: &str, user: &str, password: &str) -> Result<Self> {
        Ok(Self {
            control: TransferControl::default(),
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
            self.control.allowed()?;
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
        // Reuse the same random object's staging URL on retries. An
        // interrupted PUT is replaced before MOVE can publish it.
        let stage = dav_url(&base, &format!("{object}.part"))?;
        let input = File::open(src)?;
        let req = self
            .agent
            .put(stage.as_str())
            .set("Authorization", auth)
            .set("Content-Length", &input.metadata()?.len().to_string());
        self.control.send(req, input)?;
        self.control.allowed()?;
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
            self.control.allowed()?;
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
            let response = success(self.agent.post(url.as_str()).call()?)?;
            let upload = Receipt::Started.read(response, b, key)?;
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
            let request = self
                .agent
                .put(action.sign(TTL).as_str())
                .set("Content-Length", &n.to_string());
            let response = self.control.send(request, (&mut input).take(n))?;
            state
                .tags
                .push(response.header("ETag").ok_or(Error::Integrity)?.to_owned());
            atomic(checkpoint, &serde_json::to_vec(&state)?)?;
            pos += n;
        }
        self.control.allowed()?;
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
        Receipt::Completed.read(response, b, key)?;
        fs::remove_file(checkpoint)?;
        Ok(())
    }
}

impl MediaStore for RemoteMedia {
    fn put(&self, object: &str, src: &Path, checkpoint: &Path) -> Result<()> {
        self.control.allowed()?;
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
                let request = self
                    .agent
                    .put(url.as_str())
                    .set("Content-Length", &len.to_string());
                self.control.send(request, file)?;
                Ok(())
            }
        }
    }
    fn get(&self, object: &str, partial: &Path, size: u64) -> Result<()> {
        self.control.allowed()?;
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
        self.control.allowed()?;
        let mut out = OpenOptions::new()
            .create(true)
            .write(true)
            .append(append)
            .truncate(!append)
            .open(partial)?;
        let remaining = size.saturating_sub(out.metadata()?.len());
        let mut reader = self
            .control
            .read(response.into_reader().take(remaining.saturating_add(1)));
        let copied = std::io::copy(&mut reader, &mut out);
        out.sync_all()?;
        self.control.allowed()?;
        copied?;
        if out.metadata()?.len() != size {
            return Err(Error::Integrity);
        }
        Ok(())
    }
    fn remove(&self, object: &str) -> Result<()> {
        self.control.allowed()?;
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
                control: self.control.clone(),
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

#[cfg(test)]
#[test]
fn multipart_receipts_check_the_operation_and_object_before_commit() {
    use Receipt::{Completed, Started};
    let legacy = "<InitiateMultipartUpload><Bucket>film</Bucket><Key>clip</Key><UploadId>p1</UploadId></InitiateMultipartUpload>";
    assert_eq!(Started.parse(legacy, "film", "clip").unwrap(), "p1");
    assert!(Started.parse(legacy, "film", "different").is_err());
    assert!(Completed.parse(legacy, "film", "clip").is_err());
    let xml="<CompleteMultipartUploadResult><ETag>&quot;one&quot;</ETag></CompleteMultipartUploadResult>";
    assert_eq!(Completed.parse(xml, "film", "clip").unwrap(), "\"one\"");
    for bad in [
        "<Error><Code>InvalidPart</Code></Error>",
        "<CompleteMultipartUploadResult><Error/><ETag>a</ETag></CompleteMultipartUploadResult>",
        "<CompleteMultipartUploadResult><ETag>a</ETag><ETag>b</ETag></CompleteMultipartUploadResult>",
        "<CompleteMultipartUploadResult><ETag/></CompleteMultipartUploadResult>",
        "<CompleteMultipartUploadResult><Bucket>wrong</Bucket><ETag>a</ETag></CompleteMultipartUploadResult>",
        "<CompleteMultipartUploadResult xmlns='urn:wrong'><ETag>a</ETag></CompleteMultipartUploadResult>",
        "<!DOCTYPE a [<!ENTITY n 'a'>]><CompleteMultipartUploadResult><ETag>&n;</ETag></CompleteMultipartUploadResult>",
    ] {
        assert!(matches!(Completed.parse(bad,"film","clip"),Err(Error::Integrity)));
    }
}

#[test]
fn an_upload_body_stops_before_consuming_another_block() {
    let control = TransferControl::default();
    let mut original = &b"abc"[..];
    let mut body = control.read(&mut original);
    let mut buffer = [0];
    body.read_exact(&mut buffer).unwrap();
    control.set_wifi(false);
    assert!(body.read_exact(&mut buffer).is_err());
    control.set_wifi(true);
    body.read_exact(&mut buffer).unwrap();
    assert_eq!(&buffer, b"b");
    control.pause();
    control.set_wifi(true);
    assert!(body.read_exact(&mut buffer).is_err());
    assert_eq!(original, b"c");
}
