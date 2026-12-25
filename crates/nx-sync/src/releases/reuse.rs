//! Signed ranges identify identical bytes in a previous package. Never trust
//! a filename alone, and never patch a running program or unpack an archive.
use super::*;
use std::io::{Seek, SeekFrom};

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Reuse {
    pub sha256: String,
    pub size: u64,
    // [target offset, old offset, byte count]
    pub spans: Vec<[u64; 3]>,
}

impl Reuse {
    pub fn valid(&self, entry: &Entry) -> bool {
        if entry.platform == "firmware"
            || self.size == 0
            || self.size > MAX
            || self.spans.is_empty()
            || self.spans.len() > 1024
            || self.sha256.len() != 64
            || !self
                .sha256
                .bytes()
                .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
        {
            return false;
        }
        let mut cursor = 0;
        for &[target, source, len] in &self.spans {
            if len < 32768
                || target < cursor
                || target.checked_add(len).is_none_or(|end| end > entry.size)
                || source.checked_add(len).is_none_or(|end| end > self.size)
            {
                return false;
            }
            cursor = target + len;
        }
        true
    }
    fn open(&self, path: &Path) -> Result<File> {
        guard_link(path)?;
        let mut input = File::open(path)?;
        let meta = input.metadata()?;
        if !meta.is_file() || meta.len() != self.size {
            return Err(Error::Integrity);
        }
        let mut hash = Sha256::new();
        std::io::copy(&mut input, &mut hash)?;
        if format!("{:x}", hash.finalize()) != self.sha256 {
            return Err(Error::Integrity);
        }
        Ok(input)
    }
}

pub(super) struct Source<'a> {
    input: File,
    spans: &'a [[u64; 3]],
}
impl<'a> Source<'a> {
    pub fn find(entry: &'a Entry, dir: &Path, ext: &str, installed: Option<&Path>) -> Option<Self> {
        let reuse = entry.reuse.as_ref().filter(|r| r.valid(entry))?;
        let cached = dir.join(format!("{}.{ext}", reuse.sha256));
        let input = installed
            .into_iter()
            .chain([cached.as_path()])
            .find_map(|p| reuse.open(p).ok())?;
        Some(Self {
            input,
            spans: &reuse.spans,
        })
    }

    /// Returns the next network boundary, or copies a bounded matching span.
    pub fn next(&mut self, offset: u64, end: u64, output: &mut File) -> Result<(u64, u64)> {
        let Some(&[target, source, len]) = self.spans.iter().find(|[p, _, n]| *p + *n > offset)
        else {
            return Ok((end, 0));
        };
        if offset < target {
            return Ok((end.min(target), 0));
        }
        let skip = offset - target;
        let count = (len - skip).min(end - offset);
        self.input.seek(SeekFrom::Start(source + skip))?;
        if std::io::copy(&mut (&mut self.input).take(count), output)? != count {
            return Err(Error::Integrity);
        }
        Ok((end, count))
    }
}
