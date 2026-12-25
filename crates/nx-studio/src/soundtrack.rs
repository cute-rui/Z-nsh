//! Short original instrumental loops generated locally for the desktop show.
use crate::{
    catalog::{subdir, Catalog},
    install, relative,
};
use anyhow::{ensure, Result};
use std::{f64::consts::TAU, path::Path};

const RATE: u32 = 24000;
fn music(notes: &[i32], step: f64) -> Vec<u8> {
    let samples = (step * RATE as f64).round() as u32;
    let len = notes.len() as u32 * samples * 2;
    let mut data = Vec::with_capacity(44 + len as usize);
    data.extend_from_slice(b"RIFF");
    data.extend_from_slice(&(36 + len).to_le_bytes());
    data.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    data.extend_from_slice(&RATE.to_le_bytes());
    data.extend_from_slice(&(2 * RATE).to_le_bytes());
    data.extend_from_slice(b"\x02\0\x10\0data");
    data.extend_from_slice(&len.to_le_bytes());
    for i in 0..len / 2 {
        let current = (i / samples) as usize;
        let mut amplitude = 0.;
        // Wrap sustained notes across the loop boundary. Each voice has a
        // soft attack and a release ending exactly at the next four beats.
        for age in 0..4 {
            let note = notes[(current + notes.len() - age) % notes.len()];
            let t = (i % samples) as f64 / RATE as f64 + age as f64 * step;
            let phase = t * TAU * 220. * 2f64.powf(note as f64 / 12.);
            let envelope = (t * 20.).min(1.) * (1. - t / (4. * step)).powi(3);
            amplitude +=
                (phase.sin() + 0.13 * (phase * 2.).sin() + 0.3 * (phase * 0.5).sin()) * envelope;
        }
        data.extend_from_slice(&((amplitude * 6500.) as i16).to_le_bytes());
    }
    data
}

pub(crate) fn track(catalog: &Catalog, kind: &str, file: &str) -> Result<String> {
    let path = if kind == "Custom" {
        let file = relative(&catalog.root, file)?;
        let ext = file
            .extension()
            .and_then(|v| v.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        ensure!(
            matches!(
                ext.as_str(),
                "wav" | "mp3" | "flac" | "aac" | "m4a" | "ogg" | "opus"
            ) && file.is_file(),
            "Choose an audio file inside this library"
        );
        file
    } else {
        let (notes, step) = match kind {
            "Tide" => (
                [0, 7, 12, 15, 10, 7, 3, 7, -5, 2, 7, 10, 14, 10, 7, 2],
                0.875,
            ),
            "Morning" => (
                [3, 10, 15, 19, 17, 10, 7, 3, -2, 5, 10, 14, 17, 12, 10, 5],
                0.625,
            ),
            _ => anyhow::bail!("Unknown music selection"),
        };
        let dir = subdir(&catalog.root, ".znsh")?;
        let path = dir.join(format!("show-{kind}-v1.wav"));
        ensure!(!path.is_symlink(), "Invalid audio cache");
        if !path.is_file() {
            let bytes = music(&notes, step);
            install(&path, &bytes)?;
        }
        path
    };
    Ok(url::Url::from_file_path(Path::new(&path))
        .map_err(|_| anyhow::anyhow!("Invalid audio path"))?
        .into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn loops_and_local_audio_stay_in_the_library() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let library = Catalog::open(dir.path())?;
        for (kind, seconds) in [("Tide", 14), ("Morning", 10)] {
            let url = track(&library, kind, "")?;
            let path = url::Url::parse(&url)?.to_file_path().unwrap();
            let bytes = std::fs::read(path)?;
            assert_eq!(&bytes[..4], b"RIFF");
            assert_eq!(bytes.len(), 44 + seconds * RATE as usize * 2);
            assert!(bytes[44..].iter().any(|&n| n != 0));
            assert_eq!(track(&library, kind, "")?, url);
        }
        std::fs::write(dir.path().join("My piece.wav"), music(&[1, 3, 5, 7], 0.25))?;
        assert!(track(&library, "Custom", "My piece.wav")?.ends_with("/My%20piece.wav"));
        for file in [
            "../out.wav",
            "absent.wav",
            "https://example.test/file.mp3",
            ".znsh/library.db",
        ] {
            assert!(track(&library, "Custom", file).is_err());
        }
        Ok(())
    }
}
