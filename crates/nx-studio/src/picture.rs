//! Versioned creative transforms and user-supplied calibration profiles.
//! A built-in ID always resolves to the same tables, independent of a library's files.
use crate::{
    bounded,
    calibration::{self, BINS},
    relative,
};
use anyhow::{ensure, Context, Result};
use nx_contract::{ColorProfile, LUT_SIZE};
use nx_render::ProfileLut;
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

const STYLES: [&str; 4] = [
    "znsh-v1-natural",
    "znsh-v1-flat",
    "znsh-v1-vivid",
    "znsh-v1-portrait",
];
static BUILT_INS: [OnceLock<Arc<Transform>>; 4] = [const { OnceLock::new() }; 4];

pub(crate) fn built_in(id: &str) -> bool {
    STYLES.contains(&id)
}
fn path(root: &Path, id: &str) -> Result<PathBuf> {
    ensure!(
        !id.is_empty() && id.len() <= 100 && !id.contains('/') && !built_in(id),
        "Choose a custom profile ID"
    );
    relative(root, &format!("color-profiles/{id}.json"))
}

pub(crate) struct Transform {
    tone: Vec<f64>,
    matrix: Vec<[f64; 4]>,
    lut: ProfileLut,
}

impl Transform {
    pub(crate) fn custom(profile: ColorProfile) -> Result<Self> {
        ensure!(
            profile.schema.value() == 1 && (2..=65536).contains(&profile.bins),
            "Unsupported profile version or tone table"
        );
        let lut =
            ProfileLut::from_data(&profile.lut3d.data).context("Invalid RGB16 color profile")?;
        Ok(Self {
            tone: profile.tone,
            matrix: profile.matrix,
            lut,
        })
    }
    fn tables(index: usize) -> (Vec<f64>, Vec<[f64; 4]>) {
        // Contrast, chroma and hue rotation (degrees). Attenuate chroma
        // changes near the gamut ends and preserve the neutral axis.
        let (contrast, sat, degrees): (f64, f64, f64) = [
            (0.08, 1.035, 0.),
            (-0.42, 0.77, 0.),
            (0.52, 1.26, -1.8),
            (0.12, 0.91, 2.1),
        ][index];
        (0..BINS)
            .map(|k| {
                let t = k as f64 / (BINS - 1) as f64;
                let weight = 4. * t * (1. - t);
                let q = t + contrast * (t - 0.5) * weight * 0.5;
                let gain = 1. + (sat - 1.) * weight;
                let (s, c) = (degrees.to_radians() * weight).sin_cos();
                (q * 65535., [gain * c, -gain * s, gain * s, gain * c])
            })
            .unzip()
    }
    fn creative(index: usize) -> Self {
        Self::fitted(Self::tables(index))
    }
    pub(crate) fn fitted((tone, matrix): (Vec<f64>, Vec<[f64; 4]>)) -> Self {
        let lut = ProfileLut::new(LUT_SIZE, calibration::lattice(&tone, &matrix))
            .expect("65 cubed samples");
        Self { tone, matrix, lut }
    }
    #[inline]
    pub(crate) fn sample16(&self, rgb: [u16; 3]) -> [u16; 3] {
        let [r, g, b] = rgb;
        let range = r.max(g).max(b) - r.min(g).min(b);
        if range >= 256 {
            return self.lut.sample16(rgb);
        }
        // At grid cell boundaries trilinear interpolation can bias near
        // neutrals. Evaluate the fitted model there and taper into the cube.
        let exact = calibration::map(rgb, &self.tone, &self.matrix);
        if range <= 16 {
            return exact;
        }
        let cube = self.lut.sample16(rgb);
        let weight = (range - 16) as u32;
        std::array::from_fn(|i| {
            ((u32::from(exact[i]) * (240 - weight) + u32::from(cube[i]) * weight + 120) / 240)
                as u16
        })
    }
}

fn read(path: &Path) -> Result<(ColorProfile, Vec<u8>)> {
    let data = bounded(path, 12 << 20)?;
    let profile = ColorProfile::from_json(std::str::from_utf8(&data)?)?;
    ensure!(
        profile.schema.value() == 1 && (2..=65536).contains(&profile.bins),
        "Unsupported color profile"
    );
    Ok((profile, data))
}

pub(crate) fn load(root: &Path, id: &str) -> Result<Arc<Transform>> {
    if let Some(index) = STYLES.iter().position(|s| *s == id) {
        return Ok(BUILT_INS[index]
            .get_or_init(|| Arc::new(Transform::creative(index)))
            .clone());
    }
    let (profile, _) = read(&path(root, id)?)?;
    ensure!(profile.id == id, "Color profile ID mismatch");
    Ok(Arc::new(Transform::custom(profile)?))
}

fn create(path: &Path, data: &[u8]) -> Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().context("Choose a destination")?)?;
    temp.write_all(data)?;
    temp.as_file().sync_all()?;
    temp.persist_noclobber(path)
        .context("Cannot save profile. Choose a new file name.")?;
    Ok(())
}

pub(crate) fn import(root: &Path, source: &Path) -> Result<String> {
    ensure!(
        source.is_absolute() && source.is_file(),
        "Select a profile JSON file"
    );
    let (profile, data) = read(source)?;
    if let Some(index) = STYLES.iter().position(|s| *s == profile.id) {
        ensure!(
            data == encoded(index)?,
            "Cannot replace a built-in picture style"
        );
        return Ok(profile.id);
    }
    let destination = path(root, &profile.id)?;
    fs::create_dir_all(destination.parent().unwrap())?;
    if destination.try_exists()? {
        ensure!(
            bounded(&destination, 12 << 20)? == data,
            "This ID belongs to a different profile. Choose a new ID."
        );
    } else {
        create(&destination, &data)?;
    }
    Ok(profile.id)
}

pub(crate) fn export(root: &Path, id: &str, target: &Path) -> Result<()> {
    ensure!(
        target.is_absolute()
            && target
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("json")),
        "Choose a new .json file"
    );
    let data = if let Some(index) = STYLES.iter().position(|s| *s == id) {
        encoded(index)?
    } else {
        let (profile, data) = read(&path(root, id)?)?;
        ensure!(profile.id == id, "Color profile ID mismatch");
        data
    };
    create(target, &data)
}

pub(crate) fn camera(root: &Path, id: &str) -> Result<String> {
    let (profile, bytes) = read(&path(root, id)?)?;
    ensure!(profile.id == id, "Color profile ID mismatch");
    let raw: Value = serde_json::from_slice(&bytes)?;
    let camera = raw["camera"]
        .as_str()
        .map(str::trim)
        .filter(|v| !v.is_empty() && v.len() <= 128)
        .context("Select a calibration profile with a camera model")?;
    ensure!(
        raw["calibrationVersion"]
            .as_str()
            .is_some_and(|v| !v.is_empty()),
        "The camera profile has no calibration version"
    );
    Ok(camera.into())
}

fn encoded(index: usize) -> Result<Vec<u8>> {
    let id = STYLES[index];
    let (tone, matrix) = Transform::tables(index);
    let samples = calibration::lattice(&tone, &matrix);
    Ok(serde_json::to_vec(
        &json!({"id":id,"schema":1,"bins":BINS,"tone":tone,"matrix":matrix,
            "lut3d":{"size":LUT_SIZE,"encoding":"srgb16","data":ProfileLut::data(&samples)}}),
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn neutral_ramp_is_monotone_and_all_three_channels_match() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut swatches = std::collections::BTreeSet::new();
        for id in STYLES {
            let style = load(root.path(), id)?;
            assert!(swatches.insert(style.sample16([24000, 16000, 48000])));
            let mut last = 0;
            for n in 0..=65535 {
                let [r, g, b] = style.sample16([n; 3]);
                assert!(r == g && g == b && r >= last);
                last = r;
            }
            assert_eq!(last, 65535);
        }
        Ok(())
    }

    #[test]
    fn exported_look_can_be_reused_but_existing_profiles_are_immutable() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let file = root.join("style.json");
        let id = STYLES[2];
        export(root, id, &file)?;
        assert!(export(root, id, &file).is_err());
        assert_eq!(import(root, &file)?, id);
        let mut profile: Value = serde_json::from_slice(&fs::read(&file)?)?;
        profile["id"] = json!("camera-test");
        profile["camera"] = json!("Test Model");
        profile["calibrationVersion"] = json!("2026-a");
        fs::write(&file, serde_json::to_vec(&profile)?)?;
        let custom = import(root, &file)?;
        assert_eq!(camera(root, &custom)?, "Test Model");
        let rgb = [14000, 64000, 11000];
        assert_eq!(
            load(root, id)?.sample16(rgb),
            load(root, &custom)?.sample16(rgb)
        );
        profile["camera"] = json!("Other");
        fs::write(&file, serde_json::to_vec(&profile)?)?;
        assert!(import(root, &file).is_err());
        assert_eq!(camera(root, &custom)?, "Test Model");
        profile["id"] = json!("../escape");
        fs::write(&file, serde_json::to_vec(&profile)?)?;
        assert!(import(root, &file).is_err());
        Ok(())
    }
}
