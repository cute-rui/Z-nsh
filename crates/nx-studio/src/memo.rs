//! Voice notes are same-stem WAV files, shared by both members of a photo pair.
use crate::{
    bounded,
    catalog::{format, stamp, Catalog},
    relative,
};
use anyhow::{ensure, Context, Result};
use std::{io::Write, path::Path};

impl Catalog {
    pub fn save_voice(&self, photo: &str, identity: &str, pcm: &Path) -> Result<()> {
        let (side, _) = self.asset(photo)?;
        let src = relative(&self.root, photo)?;
        ensure!(
            !matches!(format(&src), None | Some("Audio" | "Video")),
            "Choose a photo"
        );
        let (mtime,size,digest,exists):(i64,u64,String,bool)=self.db.query_row(
            "SELECT f.mtime,f.size,f.sha1_head,EXISTS(SELECT 1 FROM file m WHERE m.folder_id=f.folder_id AND m.stem=f.stem AND m.format='Audio') FROM file f WHERE f.path=?",
            [photo],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
        ensure!(
            identity == digest && mtime == stamp(&src)? && size == src.metadata()?.len(),
            "Photo changed while recording"
        );
        ensure!(!exists, "Move the existing voice memo to local trash first");
        ensure!(
            pcm.is_absolute()
                && !pcm.is_symlink()
                && pcm.is_file()
                && pcm
                    .file_name()
                    .and_then(|v| v.to_str())
                    .is_some_and(|n| n.starts_with("znsh-voice-") && n.ends_with(".pcm")),
            "Choose the recorded clip"
        );
        let samples = bounded(pcm, 60 * 32000)?;
        ensure!(
            samples.len() >= 3200 && samples.len() % 2 == 0,
            "Invalid recording length"
        );
        let length = samples.len() as u32;
        let dest = relative(&self.root, &side)?.with_extension("wav");
        let folder = dest.parent().context("No photo directory")?;
        let mut output = tempfile::NamedTempFile::new_in(folder)?;
        output.write_all(b"RIFF")?;
        output.write_all(&(36 + length).to_le_bytes())?;
        output.write_all(b"WAVEfmt ")?;
        output.write_all(&16u32.to_le_bytes())?;
        for value in [1u16, 1] {
            output.write_all(&value.to_le_bytes())?;
        }
        for value in [16000u32, 32000] {
            output.write_all(&value.to_le_bytes())?;
        }
        for value in [2u16, 16] {
            output.write_all(&value.to_le_bytes())?;
        }
        output.write_all(b"data")?;
        output.write_all(&length.to_le_bytes())?;
        output.write_all(&samples)?;
        output.as_file().sync_all()?;
        output.persist_noclobber(dest)?;
        Ok(())
    }
}
