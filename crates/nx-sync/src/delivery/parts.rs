//! Versioned adapter for photo and video services. The provider allocates
//! short-lived URLs per part and retains the receipt list across retries.
//! Only the reviewed control origin gets an access token or custom headers.
use super::{
    http::{http, parse, request},
    Progress, Target,
};
use crate::{endpoint, Error, Result};
use serde_json::{json, Value};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    sync::atomic::Ordering::Relaxed,
};

const SIZE: u64 = 8 << 20;

pub(super) fn validate(target: &Target) -> Result<String> {
    let api = endpoint(&target.url)?;
    let storage = endpoint(&target.storage)?;
    if storage.path() != "/"
        || !matches!(
            target.visibility.as_str(),
            "private" | "unlisted" | "public"
        )
        || target.title.len() > 256
        || target.description.len() > 4096
        || target.title.chars().any(char::is_control)
        || target
            .description
            .chars()
            .any(|c| c.is_control() && c != '\n')
        || !target.resource.is_empty()
    {
        return Err(Error::InvalidConfig);
    }
    Ok(api.origin().ascii_serialization())
}

fn control(
    agent: &ureq::Agent,
    t: &Target,
    p: &Progress,
    operation: &str,
    detail: Value,
) -> Result<Value> {
    p.check()?;
    let job = &p.job;
    let data = json!({"schema":1,"action":operation,"upload":job.id,"bytes":job.bytes,"sha256":t.sha256,"detail":detail});
    let response = http(
        request(agent, t, "POST", &t.url)
            .set("Content-Type", "application/json")
            .send_bytes(&serde_json::to_vec(&data)?),
    )?;
    let mut body = Vec::new();
    response.into_reader().take(32769).read_to_end(&mut body)?;
    if body.len() > 32768 {
        return Err(Error::TooLarge);
    }
    let value: Value = serde_json::from_slice(&body)?;
    if value["upload"] != job.id {
        return Err(Error::Integrity);
    }
    Ok(value)
}

pub(super) fn put(
    agent: &ureq::Agent,
    t: &mut Target,
    file: &mut File,
    p: &Progress,
) -> Result<()> {
    let origin = validate(t)?;
    let job = &p.job;
    let storage = endpoint(&t.storage)?.origin();
    let parts = job.bytes.div_ceil(SIZE);
    if parts > 10_000 || t.committed > parts {
        return Err(Error::TooLarge);
    }
    let store_agent = if storage.ascii_serialization() == origin {
        agent.clone()
    } else {
        // Certificate fingerprints on the form refer to the control host.
        // Always validate the second TLS endpoint independently.
        let mut data = Target::default();
        data.proxy = t.proxy.clone();
        data.url = t.storage.clone();
        super::route::agent(&data)?
    };
    while t.committed < parts {
        let index = t.committed + 1;
        let offset = t.committed * SIZE;
        let length = SIZE.min(job.bytes - offset);
        let reply = control(
            agent,
            t,
            p,
            "sign",
            json!({"part":index,"length":length,"parts":parts,
            "filename":job.path.rsplit('/').next().ok_or(Error::InvalidPath)?,"mime":t.mime}),
        )?;
        if reply["part"] != index {
            return Err(Error::Integrity);
        }
        let url = parse(reply["url"].as_str().ok_or(Error::InvalidDocument)?)?;
        if url.origin() != storage {
            return Err(Error::InvalidConfig);
        }
        p.check()?;
        file.seek(SeekFrom::Start(offset))?;
        let result = http(
            store_agent
                .put(url.as_str())
                .set("Content-Length", &length.to_string())
                .send(p.meter(file.take(length), offset)),
        )?;
        let etag = result
            .header("ETag")
            .filter(|s| !s.is_empty() && s.len() <= 1024)
            .ok_or(Error::Integrity)?;
        let receipt = control(
            agent,
            t,
            p,
            "commit",
            json!({"part":index,"etag":etag,"length":length}),
        )?;
        if receipt["part"] != index || receipt["stored"] != true {
            return Err(Error::Integrity);
        }
        t.committed = index;
        p.save(t)?;
        p.ctrl.sent.store(offset + length, Relaxed);
    }
    let reply = control(
        agent,
        t,
        p,
        "complete",
        json!({"parts":parts,"title":t.title,"description":t.description,"visibility":t.visibility}),
    )?;
    if reply["sha256"] != t.sha256 || reply["completed"] != true {
        return Err(Error::Integrity);
    }
    if let Some(address) = reply["page"].as_str() {
        // Store only a provider page with no query, fragment or access grant.
        if address.len() > 1024 || endpoint(address)?.origin().ascii_serialization() != origin {
            return Err(Error::InvalidConfig);
        }
        *p.ctrl.page.lock().unwrap() = Some(address.into());
    }
    Ok(())
}
