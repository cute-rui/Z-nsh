//! Camera control sets can travel with encrypted presets. Never store a
//! device address, Wi-Fi credential, device ID or serial in this directory.
use crate::ptp::{Camera, DeviceInfo, Transport, PROPERTIES};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Profile {
    schema: u8,
    make: String,
    model: String,
    name: String,
    values: BTreeMap<u16, i64>,
}
fn folder(root: &Path) -> Result<PathBuf> {
    let mut dir = root.to_owned();
    for part in ["presets", "camera"] {
        dir.push(part);
        ensure!(!dir.is_symlink(), "Unsafe preset folder");
    }
    Ok(dir)
}
impl Profile {
    pub fn matches_model(&self, model: &str) -> bool {
        self.model == model
    }
    pub fn controls(&self) -> &BTreeMap<u16, i64> {
        &self.values
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    fn validate(&self, info: &DeviceInfo) -> Result<()> {
        ensure!(
            self.schema == 1
                && !self.model.is_empty()
                && self.make == info.make
                && self.model == info.model,
            "Preset belongs to a different camera model"
        );
        ensure!(
            !self.name.trim().is_empty()
                && self.name.len() <= 120
                && !self.name.chars().any(char::is_control),
            "Choose a short preset name"
        );
        ensure!(
            !self.values.is_empty()
                && self
                    .values
                    .keys()
                    .all(|id| *id != 0x5001 && PROPERTIES.iter().any(|(code, _)| id == code)),
            "Preset includes unsupported camera settings"
        );
        Ok(())
    }
    fn path(&self, dir: &Path) -> Result<PathBuf> {
        let key = serde_json::to_vec(&(&self.make, &self.model, &self.name))?;
        Ok(dir.join(format!("{:x}.json", Sha256::digest(key))))
    }
    pub fn save(
        root: &Path,
        info: &DeviceInfo,
        name: &str,
        values: BTreeMap<u16, i64>,
    ) -> Result<()> {
        let profile = Self {
            schema: 1,
            make: info.make.clone(),
            model: info.model.clone(),
            name: name.trim().into(),
            values,
        };
        profile.validate(info)?;
        let dir = folder(root)?;
        fs::create_dir_all(&dir)?;
        let path = profile.path(&dir)?;
        ensure!(!path.is_symlink(), "Unsafe preset path");
        if path.try_exists()? {
            let existing = Self::read(&path, info)?;
            ensure!(
                existing.name == profile.name,
                "Check the existing camera preset"
            );
        }
        let mut tmp = tempfile::NamedTempFile::new_in(&dir)?;
        serde_json::to_writer(&mut tmp, &profile)?;
        tmp.as_file().sync_all()?;
        tmp.persist(path)?;
        Ok(())
    }
    fn read(path: &Path, info: &DeviceInfo) -> Result<Self> {
        ensure!(
            !path.is_symlink() && path.is_file() && path.metadata()?.len() <= 16_384,
            "Invalid profile file"
        );
        let profile: Self = serde_json::from_reader(fs::File::open(path)?)?;
        profile.validate(info)?;
        Ok(profile)
    }
    pub fn list(root: &Path, info: &DeviceInfo) -> Result<BTreeMap<String, Self>> {
        let dir = folder(root)?;
        let mut items = BTreeMap::new();
        if dir.try_exists()? {
            for entry in fs::read_dir(&dir)?.take(2048) {
                let path = entry?.path();
                if path.extension().and_then(|x| x.to_str()) != Some("json") {
                    continue;
                }
                if let Ok(p) = Self::read(&path, info) {
                    if p.path(&dir)? == path {
                        items.insert(p.name.clone(), p);
                    }
                }
            }
        }
        Ok(items)
    }

    pub fn apply<T: Transport>(&self, camera: &mut Camera<T>) -> Result<usize> {
        self.validate(&camera.info)?;
        let mut changes = Vec::new();
        // Check every property and capture the original settings before the
        // first write. Exposure mode can affect dependent ranges.
        for (&code, &value) in &self.values {
            let p = camera.property(code)?;
            p.encode(value)?;
            if p.current != value {
                changes.push((code, p.current, value))
            }
        }
        changes.sort_by_key(|&(code, _, _)| code != 0x500e);
        for (index, &(code, _, value)) in changes.iter().enumerate() {
            if let Err(err) = camera.set(code, value) {
                let mut complete = true;
                for &(key, original, _) in changes[..=index].iter().rev() {
                    // The failed operation may have reached the camera.
                    let restored = camera.property(key).and_then(|now| {
                        if now.current == original {
                            Ok(())
                        } else {
                            camera.set(key, original).map(|_| ())
                        }
                    });
                    complete &= restored.is_ok();
                }
                return Err(err).context(if complete{"Preset failed. Previous settings restored."}
                    else{"Preset failed. Check the camera before shooting. Some settings could not be restored."});
            }
        }
        Ok(changes.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ptp::Event;
    struct Body {
        values: BTreeMap<u16, u16>,
        writes: usize,
        fail: Option<u16>,
    }
    impl Transport for Body {
        fn operation(
            &mut self,
            op: u16,
            params: &[u32],
            out: Option<&[u8]>,
            _: usize,
        ) -> Result<Vec<u8>> {
            let code = params[0] as u16;
            if op == 0x1016 {
                self.writes += 1;
                self.values
                    .insert(code, u16::from_le_bytes(out.unwrap().try_into()?));
                if self.fail == Some(code) {
                    self.fail = None;
                    anyhow::bail!("Lost confirmation")
                }
                return Ok(vec![]);
            }
            assert_eq!(op, 0x1014);
            let mut buf = code.to_le_bytes().to_vec();
            buf.extend([4, 0, 1, 0, 0]);
            buf.extend(self.values[&code].to_le_bytes());
            buf.extend([1, 0, 0, 100, 0, 1, 0]);
            Ok(buf)
        }
        fn poll(&mut self) -> Result<Vec<Event>> {
            Ok(vec![])
        }
    }
    #[test]
    fn presets_are_model_scoped_preflighted_and_rolled_back() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let info = DeviceInfo {
            vendor: 1,
            make: "Fixture".into(),
            model: "One".into(),
            serial: "Private".into(),
            firmware: "1".into(),
            operations: vec![0x1014, 0x1016],
            properties: vec![0x5007, 0x500f],
            events: vec![],
            formats: vec![],
        };
        for i in 0..12 {
            Profile::save(
                dir.path(),
                &info,
                &format!("Profile {i}"),
                BTreeMap::from([(0x5007, 8), (0x500f, 80)]),
            )?;
        }
        let mut items = Profile::list(dir.path(), &info)?;
        assert_eq!(items.len(), 12);
        let mut p = items.remove("Profile 2").unwrap();
        assert!(!serde_json::to_string(&p)?.contains("Private"));
        let mut camera = Camera {
            info,
            transport: Body {
                values: BTreeMap::from([(0x5007, 1), (0x500f, 2)]),
                writes: 0,
                fail: Some(0x500f),
            },
        };
        camera.info.model = "Other".into();
        assert!(Profile::list(dir.path(), &camera.info)?.is_empty());
        assert!(p.apply(&mut camera).is_err());
        camera.info.model = "One".into();
        p.values.insert(0x500f, 101);
        assert!(p.apply(&mut camera).is_err());
        assert_eq!(camera.transport.writes, 0);
        p.values.insert(0x500f, 80);
        assert!(p.apply(&mut camera).is_err());
        assert_eq!(
            camera.transport.values,
            BTreeMap::from([(0x5007, 1), (0x500f, 2)])
        );
        assert_eq!(p.apply(&mut camera)?, 2);
        assert_eq!(p.apply(&mut camera)?, 0);
        Ok(())
    }
}
