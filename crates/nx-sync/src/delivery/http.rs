//! HTTPS delivery. URLs (including creation receipts) and request headers stay
//! in the device vault. Never pass a raw transport error to the task list.
use super::{Mode, Progress, Target, UploadTarget};
use crate::{Error, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use std::io::{Cursor, Read, Seek, SeekFrom};
use url::Url;

const CHUNK: u64 = 4 << 20;

pub(super) fn parse(raw: &str) -> Result<Url> {
    let url = Url::parse(raw).map_err(|_| Error::InvalidConfig)?;
    if !(url.scheme() == "https"
        || (cfg!(test) && url.scheme() == "http" && url.host_str() == Some("127.0.0.1")))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.host_str().is_none()
        || raw.chars().any(char::is_control)
        || raw.len() > 8192
    {
        return Err(Error::InvalidConfig);
    }
    Ok(url)
}
pub(super) fn validate(target: &Target) -> Result<String> {
    super::route::proxy(&target.proxy)?;
    super::route::fingerprints(&target.certificates)?;
    if !target.account.is_empty()
        && (!crate::opaque(&target.account)
            || !target.auth.is_empty()
            || target.header.eq_ignore_ascii_case("authorization"))
    {
        return Err(Error::InvalidConfig);
    }
    if target.mode == Mode::Cloud {
        super::parts::validate(target)?;
    }
    let origin = parse(&target.url)?.origin();
    if !target.resource.is_empty() && parse(&target.resource)?.origin() != origin {
        return Err(Error::InvalidConfig);
    }
    let mut names = std::collections::HashSet::new();
    for (key, value) in [
        ("Authorization", &target.auth),
        (target.header.as_str(), &target.value),
    ] {
        if value.is_empty() && matches!(key, "" | "Authorization") {
            continue;
        }
        let lower = key.to_ascii_lowercase();
        if !(matches!(lower.as_str(), "authorization" | "api-key") || lower.starts_with("x-"))
            || !names.insert(lower)
            || key.is_empty()
            || key.len() > 128
            || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            || value.is_empty()
            || value.len() > 4096
            || !value.bytes().all(|b| (32..127).contains(&b))
        {
            return Err(Error::InvalidConfig);
        }
    }
    if !target.mime.is_empty()
        && (target.mime.len() > 128
            || !target.mime.contains('/')
            || !target
                .mime
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-/+.".contains(&c)))
    {
        return Err(Error::InvalidConfig);
    }
    Ok(origin.ascii_serialization())
}

pub(super) struct Http;
pub(super) fn http(
    result: std::result::Result<ureq::Response, ureq::Error>,
) -> Result<ureq::Response> {
    match result {
        Ok(r) if (200..300).contains(&r.status()) => Ok(r),
        Err(ureq::Error::Status(408 | 500..=599, _)) => Err(Error::Network),
        Err(e) => Err(e.into()),
        _ => Err(Error::Unsupported),
    }
}
fn offset(response: &ureq::Response, code: u16) -> Result<u64> {
    if response.status() != code || response.header("Tus-Resumable") != Some("1.0.0") {
        return Err(Error::Unsupported);
    }
    response
        .header("Upload-Offset")
        .and_then(|s| s.parse().ok())
        .ok_or(Error::Integrity)
}
pub(super) fn request(
    agent: &ureq::Agent,
    target: &Target,
    method: &str,
    url: &str,
) -> ureq::Request {
    let mut req = agent.request(method, url);
    if !target.bearer.is_empty() {
        req = req.set("Authorization", &target.bearer)
    } else if !target.auth.is_empty() {
        req = req.set("Authorization", &target.auth)
    }
    if !target.header.is_empty() {
        req = req.set(&target.header, &target.value)
    }
    if target.mode == Mode::Tus {
        req = req.set("Tus-Resumable", "1.0.0")
    }
    req
}

impl UploadTarget for Http {
    fn put(
        &self,
        target: &mut Target,
        data: &mut std::fs::File,
        progress: &Progress,
    ) -> Result<()> {
        validate(target)?;
        let job = &progress.job;
        let agent = super::route::agent(target)?;
        let name = job.path.rsplit('/').next().ok_or(Error::InvalidPath)?;
        let mime = if target.mime.is_empty() {
            "application/octet-stream"
        } else {
            &target.mime
        };
        match target.mode {
            Mode::Sftp | Mode::Ftps => return Err(Error::InvalidConfig),
            Mode::Cloud => return super::parts::put(&agent, target, data, progress),
            Mode::Put => {
                let mut req = request(&agent, target, "PUT", &target.url)
                    .set("Content-Length", &job.bytes.to_string());
                if !target.mime.is_empty() {
                    req = req.set("Content-Type", mime)
                }
                http(req.send(progress.meter(data.take(job.bytes), 0)))?;
            }
            Mode::Form => {
                let boundary = format!("znsh{}", job.id);
                let prefix=format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{}\"\r\nContent-Type: {mime}\r\n\r\n",name.replace('"',"%22"));
                let suffix = format!("\r\n--{boundary}--\r\n");
                let length = job
                    .bytes
                    .checked_add((prefix.len() + suffix.len()) as u64)
                    .ok_or(Error::TooLarge)?;
                let body = Cursor::new(prefix.into_bytes())
                    .chain(progress.meter(data.take(job.bytes), 0))
                    .chain(Cursor::new(suffix.into_bytes()));
                http(
                    request(&agent, target, "POST", &target.url)
                        .set(
                            "Content-Type",
                            &format!("multipart/form-data; boundary={boundary}"),
                        )
                        .set("Idempotency-Key", &job.id)
                        .set("Content-Length", &length.to_string())
                        .send(body),
                )?;
            }
            Mode::Tus => {
                let mut start = 0;
                if target.resource.is_empty() {
                    let metadata = format!(
                        "filename {},sha256 {}",
                        STANDARD.encode(name),
                        STANDARD.encode(&target.sha256)
                    );
                    let res = http(
                        request(&agent, target, "POST", &target.url)
                            .set("Upload-Length", &job.bytes.to_string())
                            .set("Upload-Metadata", &metadata)
                            .set("Idempotency-Key", &job.id)
                            .set("Content-Length", "0")
                            .call(),
                    )?;
                    if res.status() != 201 || res.header("Tus-Resumable") != Some("1.0.0") {
                        return Err(Error::Unsupported);
                    }
                    let url = parse(&target.url)?
                        .join(res.header("Location").ok_or(Error::Unsupported)?)
                        .map_err(|_| Error::InvalidConfig)?;
                    target.resource = url.to_string();
                    validate(target)?;
                    progress.save(target)?;
                } else {
                    let res = http(request(&agent, target, "HEAD", &target.resource).call())?;
                    start = offset(&res, res.status())?;
                    if !matches!(res.status(), 200 | 204)
                        || start > job.bytes
                        || res
                            .header("Upload-Length")
                            .and_then(|n| n.parse::<u64>().ok())
                            != Some(job.bytes)
                    {
                        return Err(Error::Integrity);
                    }
                    data.seek(SeekFrom::Start(start))?;
                }
                while start < job.bytes {
                    progress.check()?;
                    let n = CHUNK.min(job.bytes - start);
                    let res = http(
                        request(&agent, target, "PATCH", &target.resource)
                            .set("Upload-Offset", &start.to_string())
                            .set("Content-Type", "application/offset+octet-stream")
                            .set("Content-Length", &n.to_string())
                            .send(progress.meter(data.take(n), start)),
                    )?;
                    if offset(&res, 204)? != start + n {
                        return Err(Error::Integrity);
                    }
                    start += n;
                }
            }
        }
        Ok(())
    }
}
