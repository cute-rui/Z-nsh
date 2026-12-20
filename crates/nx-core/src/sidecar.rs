use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;

use nx_contract::{Adjust, Crop, Error, Label, Rating, SchemaVersion, Sidecar};
use serde_json::{Map, Value};

const MAX_SIDECAR_BYTES: usize = 256 * 1024;

#[derive(Debug)]
pub enum SidecarError {
    TooLarge,
    AbsolutePath,
    Credential,
    Io(io::Error),
    Contract(Error),
}

impl std::fmt::Display for SidecarError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SidecarError::TooLarge => f.write_str("sidecar document is larger than 256 KB"),
            SidecarError::AbsolutePath => f.write_str("sidecar would store an absolute path"),
            SidecarError::Credential => f.write_str("sidecar would store a credential"),
            SidecarError::Io(err) => write!(f, "{err}"),
            SidecarError::Contract(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for SidecarError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            SidecarError::Io(err) => Some(err),
            SidecarError::Contract(err) => Some(err),
            SidecarError::TooLarge | SidecarError::AbsolutePath | SidecarError::Credential => None,
        }
    }
}

pub fn write_sidecar(path: &Path, document: &[u8]) -> Result<(), SidecarError> {
    if document.len() > MAX_SIDECAR_BYTES {
        return Err(SidecarError::TooLarge);
    }
    let value = crate::sidecar_value(document)?;
    let data = crate::sidecar_bytes(&value)?;
    if path.try_exists().map_err(SidecarError::Io)? {
        let current = read_bounded(path)?;
        if crate::sidecar_value(&current)?["schema"]
            .as_u64()
            .is_some_and(|v| v > 2)
        {
            return Err(SidecarError::Contract(Error::Schema));
        }
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut tmp = tempfile::NamedTempFile::new_in(parent).map_err(SidecarError::Io)?;
    use std::io::Write;
    let bytes = if value["schema"] == 1 {
        document
    } else {
        &data
    };
    tmp.write_all(bytes).map_err(SidecarError::Io)?;
    tmp.as_file().sync_all().map_err(SidecarError::Io)?;
    tmp.persist(path).map_err(|e| SidecarError::Io(e.error))?;
    Ok(())
}

fn read_bounded(path: &Path) -> Result<Vec<u8>, SidecarError> {
    use std::io::Read;
    let mut data = Vec::new();
    fs::File::open(path)
        .map_err(SidecarError::Io)?
        .take(MAX_SIDECAR_BYTES as u64 + 1)
        .read_to_end(&mut data)
        .map_err(SidecarError::Io)?;
    if data.len() > MAX_SIDECAR_BYTES {
        return Err(SidecarError::TooLarge);
    }
    Ok(data)
}

pub fn read_sidecar(path: &Path) -> Result<Sidecar, SidecarError> {
    decode_value(crate::sidecar_value(&read_bounded(path)?)?)
}

pub fn guard(value: &Value) -> Result<(), SidecarError> {
    match value {
        Value::Null | Value::Bool(_) | Value::Number(_) => Ok(()),
        Value::String(text) => {
            if stores_absolute_path(text) {
                return Err(SidecarError::AbsolutePath);
            }
            if credential_value(text) {
                return Err(SidecarError::Credential);
            }
            Ok(())
        }
        Value::Array(items) => {
            for item in items {
                guard(item)?;
            }
            Ok(())
        }
        Value::Object(map) => {
            for (key, child) in map {
                if stores_absolute_path(key) {
                    return Err(SidecarError::AbsolutePath);
                }
                if credential_key(key) {
                    return Err(SidecarError::Credential);
                }
                guard(child)?;
            }
            Ok(())
        }
    }
}

fn stores_absolute_path(text: &str) -> bool {
    text.split(|ch: char| ch.is_whitespace() || matches!(ch, '"' | '\'' | ',' | ';'))
        .any(is_absolute_path)
}

fn is_absolute_path(text: &str) -> bool {
    let text = text.trim();
    if text.starts_with('/') || text.starts_with('\\') {
        return true;
    }
    let bytes = text.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
}

fn credential_key(key: &str) -> bool {
    let folded: String = key
        .chars()
        .filter(|ch| *ch != '_' && *ch != '-')
        .map(|ch| ch.to_ascii_lowercase())
        .collect();
    [
        "password",
        "token",
        "secret",
        "credential",
        "privatekey",
        "recoverykey",
        "accesskeyid",
        "signature",
    ]
    .iter()
    .any(|suffix| folded.ends_with(suffix))
        || matches!(
            folded.as_str(),
            "password"
                | "recovery"
                | "recoverykey"
                | "gittoken"
                | "mediasecret"
                | "passphrase"
                | "passwd"
                | "secret"
                | "token"
                | "credential"
                | "credentials"
                | "apikey"
                | "authorization"
                | "authtoken"
                | "accesstoken"
                | "accesskey"
                | "privatekey"
                | "secretkey"
        )
}

fn credential_value(text: &str) -> bool {
    let trimmed = text.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("x-amz-signature=")
        || lower
            .split_once("://")
            .is_some_and(|(_, tail)| tail.split('/').next().is_some_and(|v| v.contains('@')))
        || lower.contains("age-secret-key-")
        || lower.contains("ghp_")
        || lower.contains("github_pat_")
        || lower.contains("glpat-")
        || lower.starts_with("bearer ")
        || lower.starts_with("basic ")
        || trimmed.contains("-----BEGIN ")
    {
        return true;
    }
    const MARKERS: &[&str] = &[
        "password=",
        "passwd=",
        "secret=",
        "token=",
        "api_key=",
        "apikey=",
        "api-key=",
        "password:",
        "passwd:",
        "secret:",
        "token:",
        "api_key:",
        "apikey:",
        "api-key:",
    ];
    MARKERS.iter().any(|marker| lower.contains(marker))
}

pub fn decode_value(value: Value) -> Result<Sidecar, SidecarError> {
    let mut map = match value {
        Value::Object(map) => map,
        _ => return Err(SidecarError::Contract(Error::Json)),
    };
    let schema = take_schema(&mut map)?;
    let editor = take_required_string(&mut map, "editor")?;
    let style_id = take_string(&mut map, "styleId")?;
    let adjust = take_adjust(&mut map)?;
    let crop = match take_string(&mut map, "crop")? {
        Some(text) => Some(Crop::parse(&text).map_err(SidecarError::Contract)?),
        None => None,
    };
    let rating = take_rating(&mut map)?;
    let label = match map.remove("label") {
        Some(n) => Some(
            Label::new(n.as_i64().ok_or(SidecarError::Contract(Error::Shape))?)
                .map_err(SidecarError::Contract)?,
        ),
        None => None,
    };
    let protect = take_bool(&mut map, "protect")?;
    let subject = take_subject(&mut map)?;
    let rights = take_string(&mut map, "rights")?;
    let headline = take_string(&mut map, "headline")?;
    let caption = take_string(&mut map, "caption")?;
    let author = take_string(&mut map, "author")?;
    let mut extra = BTreeMap::new();
    for (key, leftover) in map {
        match leftover {
            Value::String(text) => {
                extra.insert(key, text);
            }
            _ => return Err(SidecarError::Contract(Error::Shape)),
        }
    }
    Ok(Sidecar {
        schema,
        editor,
        style_id,
        adjust,
        crop,
        rating,
        label,
        protect,
        subject,
        rights,
        headline,
        caption,
        author,
        extra,
    })
}

fn take_schema(map: &mut Map<String, Value>) -> Result<SchemaVersion, SidecarError> {
    let value = map
        .remove("schema")
        .ok_or(SidecarError::Contract(Error::Shape))?;
    let number = value
        .as_i64()
        .ok_or(SidecarError::Contract(Error::Schema))?;
    SchemaVersion::parse(number).map_err(SidecarError::Contract)
}

fn take_required_string(map: &mut Map<String, Value>, key: &str) -> Result<String, SidecarError> {
    take_string(map, key)?.ok_or(SidecarError::Contract(Error::Shape))
}

fn take_string(map: &mut Map<String, Value>, key: &str) -> Result<Option<String>, SidecarError> {
    match map.remove(key) {
        None => Ok(None),
        Some(Value::String(text)) => Ok(Some(text)),
        Some(_) => Err(SidecarError::Contract(Error::Shape)),
    }
}

fn take_bool(map: &mut Map<String, Value>, key: &str) -> Result<Option<bool>, SidecarError> {
    match map.remove(key) {
        None => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(value)),
        Some(_) => Err(SidecarError::Contract(Error::Shape)),
    }
}

fn take_rating(map: &mut Map<String, Value>) -> Result<Option<Rating>, SidecarError> {
    match map.remove("rating") {
        None => Ok(None),
        Some(Value::Number(number)) => {
            let value = number
                .as_i64()
                .ok_or(SidecarError::Contract(Error::Shape))?;
            Rating::new(value).map(Some).map_err(SidecarError::Contract)
        }
        Some(_) => Err(SidecarError::Contract(Error::Shape)),
    }
}

fn take_adjust(map: &mut Map<String, Value>) -> Result<Option<Adjust>, SidecarError> {
    match map.remove("adjust") {
        None => Ok(None),
        Some(value) => {
            let text =
                serde_json::to_string(&value).map_err(|_| SidecarError::Contract(Error::Json))?;
            Adjust::from_json(&text)
                .map(Some)
                .map_err(SidecarError::Contract)
        }
    }
}

fn take_subject(map: &mut Map<String, Value>) -> Result<Vec<String>, SidecarError> {
    match map.remove("subject") {
        None => Ok(Vec::new()),
        Some(Value::Array(items)) => {
            let mut subject = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    Value::String(text) => subject.push(text),
                    _ => return Err(SidecarError::Contract(Error::Shape)),
                }
            }
            Ok(subject)
        }
        Some(_) => Err(SidecarError::Contract(Error::Shape)),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidecarWinner {
    Sidecar,
    Row,
}

pub fn prefer_newer(sidecar_mtime: i64, row_mtime: i64) -> SidecarWinner {
    if sidecar_mtime >= row_mtime {
        SidecarWinner::Sidecar
    } else {
        SidecarWinner::Row
    }
}

#[cfg(test)]
mod tests {
    use super::{prefer_newer, SidecarWinner};

    #[test]
    fn prefer_newer_keeps_the_later_mtime() {
        let cases = [
            (0, 0, SidecarWinner::Sidecar),
            (1, 0, SidecarWinner::Sidecar),
            (0, 1, SidecarWinner::Row),
        ];
        for (sidecar_mtime, row_mtime, want) in cases {
            assert_eq!(
                prefer_newer(sidecar_mtime, row_mtime),
                want,
                "sidecar_mtime={sidecar_mtime} row_mtime={row_mtime}"
            );
        }
    }
}
