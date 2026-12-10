use serde_json::Value;

use crate::error::Error;
use crate::json::{self, Object};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UploadKind {
    Ftp,
    Sftp,
    Http,
    S3,
    Cloud,
}

impl UploadKind {
    pub fn parse(text: &str) -> Result<Self, Error> {
        match text {
            "ftp" => Ok(UploadKind::Ftp),
            "sftp" => Ok(UploadKind::Sftp),
            "http" => Ok(UploadKind::Http),
            "s3" => Ok(UploadKind::S3),
            "cloud" => Ok(UploadKind::Cloud),
            _ => Err(Error::Shape),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            UploadKind::Ftp => "ftp",
            UploadKind::Sftp => "sftp",
            UploadKind::Http => "http",
            UploadKind::S3 => "s3",
            UploadKind::Cloud => "cloud",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Retry {
    RefreshCredentials,
    Backoff,
    NoRetry,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UploadErrorCode {
    Auth,
    Network,
    RateLimit,
    Quota,
    Conflict,
    Integrity,
    Unsupported,
}

impl UploadErrorCode {
    pub fn parse(text: &str) -> Result<Self, Error> {
        match text {
            "AUTH" => Ok(UploadErrorCode::Auth),
            "NETWORK" => Ok(UploadErrorCode::Network),
            "RATE_LIMIT" => Ok(UploadErrorCode::RateLimit),
            "QUOTA" => Ok(UploadErrorCode::Quota),
            "CONFLICT" => Ok(UploadErrorCode::Conflict),
            "INTEGRITY" => Ok(UploadErrorCode::Integrity),
            "UNSUPPORTED" => Ok(UploadErrorCode::Unsupported),
            _ => Err(Error::UploadCode),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            UploadErrorCode::Auth => "AUTH",
            UploadErrorCode::Network => "NETWORK",
            UploadErrorCode::RateLimit => "RATE_LIMIT",
            UploadErrorCode::Quota => "QUOTA",
            UploadErrorCode::Conflict => "CONFLICT",
            UploadErrorCode::Integrity => "INTEGRITY",
            UploadErrorCode::Unsupported => "UNSUPPORTED",
        }
    }

    pub fn retry(self) -> Retry {
        match self {
            UploadErrorCode::Auth => Retry::RefreshCredentials,
            UploadErrorCode::Network | UploadErrorCode::RateLimit => Retry::Backoff,
            UploadErrorCode::Quota
            | UploadErrorCode::Conflict
            | UploadErrorCode::Integrity
            | UploadErrorCode::Unsupported => Retry::NoRetry,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PutMeta {
    pub name: String,
    pub size: u64,
    pub sha256: String,
    pub content_type: String,
    pub tags: Vec<String>,
}

impl PutMeta {
    pub fn from_json(text: &str) -> Result<Self, Error> {
        let mut map = json::parse_object(text)?;
        let size = json::integer(&json::req(&mut map, "size")?)?;
        if size < 0 {
            return Err(Error::Shape);
        }
        let meta = PutMeta {
            name: json::req_string(&mut map, "name")?,
            size: u64::try_from(size).map_err(|_| Error::Shape)?,
            sha256: json::req_string(&mut map, "sha256")?,
            content_type: json::req_string(&mut map, "contentType")?,
            tags: parse_tags(json::req(&mut map, "tags")?)?,
        };
        Ok(meta)
    }

    pub fn to_json(&self) -> Result<String, Error> {
        let mut map = Object::new();
        map.insert("name".to_string(), Value::String(self.name.clone()));
        map.insert("size".to_string(), Value::Number(self.size.into()));
        map.insert("sha256".to_string(), Value::String(self.sha256.clone()));
        map.insert(
            "contentType".to_string(),
            Value::String(self.content_type.clone()),
        );
        let tags = self
            .tags
            .iter()
            .map(|tag| Value::String(tag.clone()))
            .collect();
        map.insert("tags".to_string(), Value::Array(tags));
        json::to_text(&Value::Object(map))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostKeyPin(String);

impl HostKeyPin {
    pub fn new(fingerprint: &str) -> Result<Self, Error> {
        if fingerprint.is_empty() || !fingerprint.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(Error::Shape);
        }
        Ok(Self(fingerprint.to_ascii_lowercase()))
    }

    pub fn matches(&self, presented: &str) -> bool {
        self.0.eq_ignore_ascii_case(presented)
    }
}

pub fn remote_dir(
    template: &str,
    camera: &str,
    date: &str,
    name: &str,
) -> Result<String, Error> {
    if name.is_empty() {
        return Err(Error::Shape);
    }
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            return Err(Error::Shape);
        };
        let value = match &after[..close] {
            "camera" => camera,
            "date" => date,
            "name" => name,
            _ => return Err(Error::Shape),
        };
        out.push_str(value);
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

fn parse_tags(value: Value) -> Result<Vec<String>, Error> {
    let Value::Array(items) = value else {
        return Err(Error::Shape);
    };
    let mut tags = Vec::with_capacity(items.len());
    for item in items {
        let Value::String(tag) = item else {
            return Err(Error::Shape);
        };
        tags.push(tag);
    }
    Ok(tags)
}

#[cfg(test)]
mod tests {
    use super::{HostKeyPin, remote_dir};
    use crate::error::Error;

    #[test]
    fn host_key_pin_compares_hex_ignoring_case() {
        for text in ["", "z"] {
            assert_eq!(HostKeyPin::new(text), Err(Error::Shape), "text={text}");
        }

        let pin = HostKeyPin::new("aB").unwrap();
        let cases = [("Ab", true), ("aC", false), ("a", false)];
        for (presented, want) in cases {
            assert_eq!(pin.matches(presented), want, "presented={presented}");
        }
    }

    #[test]
    fn remote_dir_fills_camera_date_and_name() {
        let cases: [(&str, &str, &str, &str, Result<&str, Error>); 3] = [
            (
                "/{camera}/{date}/{name}",
                "Z9",
                "2026-12-10",
                "DSC_0001.NEF",
                Ok("/Z9/2026-12-10/DSC_0001.NEF"),
            ),
            ("{nope}", "Z9", "2026-12-10", "DSC_0001.NEF", Err(Error::Shape)),
            ("/{camera}/{date}/{name}", "Z9", "2026-12-10", "", Err(Error::Shape)),
        ];
        for (template, camera, date, name, want) in cases {
            assert_eq!(
                remote_dir(template, camera, date, name),
                want.map(str::to_string),
                "template={template} name={name}"
            );
        }
    }
}
