use std::collections::{BTreeMap, BTreeSet};

use nx_contract::BLE_CONFIG_BASE;

use crate::failure::{LinkFailure, Radio};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CameraId(String);

impl CameraId {
    pub fn new(raw: &str) -> Option<Self> {
        if raw.is_empty() {
            None
        } else {
            Some(Self(raw.to_owned()))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Advertisement {
    pub id: CameraId,
    pub model: String,
    pub firmware: String,
    pub service: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisInfo {
    pub manufacturer: String,
    pub model: String,
    pub serial: String,
    pub firmware: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub id: CameraId,
    pub model: String,
    pub firmware: String,
    pub manufacturer: String,
    pub serial: String,
}

impl Device {
    pub fn apply(&mut self, info: DisInfo) {
        self.manufacturer = info.manufacturer;
        self.model = info.model;
        self.serial = info.serial;
        self.firmware = info.firmware;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ScanSource {
    System,
    Multicast,
}

const SCAN_WINDOW_MS: u64 = 10_000;

fn scan_open(start_ms: u64, now_ms: u64) -> bool {
    now_ms >= start_ms && now_ms < start_ms + SCAN_WINDOW_MS
}

#[derive(Debug, Default)]
pub struct Discovery {
    devices: BTreeMap<CameraId, Device>,
    sources: BTreeMap<CameraId, BTreeSet<ScanSource>>,
}

impl Discovery {
    pub fn observe(&mut self, ad: Advertisement, start_ms: u64, now_ms: u64) {
        self.record(None, ad, start_ms, now_ms);
    }

    pub fn observe_from(
        &mut self,
        source: ScanSource,
        ad: Advertisement,
        start_ms: u64,
        now_ms: u64,
    ) {
        self.record(Some(source), ad, start_ms, now_ms);
    }

    fn record(
        &mut self,
        source: Option<ScanSource>,
        ad: Advertisement,
        start_ms: u64,
        now_ms: u64,
    ) {
        if !scan_open(start_ms, now_ms) {
            return;
        }
        if ad.service != BLE_CONFIG_BASE {
            return;
        }
        let id = ad.id.clone();
        self.devices.insert(
            id.clone(),
            Device {
                id: ad.id,
                model: ad.model,
                firmware: ad.firmware,
                manufacturer: String::new(),
                serial: String::new(),
            },
        );
        if let Some(source) = source {
            self.sources.entry(id).or_default().insert(source);
        }
    }

    pub fn sources(&self, id: &CameraId) -> BTreeSet<ScanSource> {
        self.sources.get(id).cloned().unwrap_or_default()
    }

    pub fn scan(&mut self, radio: &Radio, ads: &[Advertisement]) -> Result<(), LinkFailure> {
        radio.discover_gate()?;
        for ad in ads {
            self.observe(ad.clone(), 0, 0);
        }
        Ok(())
    }

    pub fn get(&self, id: &CameraId) -> Option<&Device> {
        self.devices.get(id)
    }

    pub fn get_mut(&mut self, id: &CameraId) -> Option<&mut Device> {
        self.devices.get_mut(id)
    }

    pub fn len(&self) -> usize {
        self.devices.len()
    }

    pub fn is_empty(&self) -> bool {
        self.devices.is_empty()
    }

    pub fn devices(&self) -> impl Iterator<Item = &Device> {
        self.devices.values()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use nx_contract::BLE_CONFIG_BASE;

    use super::*;

    #[test]
    fn apply_device_info_reports_manufacturer_model_serial_and_firmware() {
        let id = CameraId::new("cam-1").expect("camera id");
        let mut discovery = Discovery::default();
        discovery.observe(
            Advertisement {
                id: id.clone(),
                model: "Z 9".to_owned(),
                firmware: "1.00".to_owned(),
                service: BLE_CONFIG_BASE,
            },
            0,
            0,
        );

        let found = discovery.get(&id).expect("camera");
        assert_eq!(found.manufacturer, "");
        assert_eq!(found.serial, "");
        assert_eq!(found.model, "Z 9");
        assert_eq!(found.firmware, "1.00");

        discovery.get_mut(&id).expect("camera").apply(DisInfo {
            manufacturer: "Nikon".to_owned(),
            model: "Z 8".to_owned(),
            serial: "3001234".to_owned(),
            firmware: "2.10".to_owned(),
        });

        let found = discovery.get(&id).expect("camera");
        assert_eq!(found.manufacturer, "Nikon");
        assert_eq!(found.model, "Z 8");
        assert_eq!(found.serial, "3001234");
        assert_eq!(found.firmware, "2.10");
    }

    #[test]
    fn scan_window_closes_after_ten_seconds() {
        let start_ms = 5_000;
        let cases = [
            (start_ms - 1, false),
            (start_ms + 9_999, true),
            (start_ms + 10_000, false),
        ];
        for (now_ms, open) in cases {
            assert_eq!(scan_open(start_ms, now_ms), open, "now={now_ms}");
        }

        let id = CameraId::new("cam-1").expect("camera id");
        let mut discovery = Discovery::default();
        discovery.observe(
            Advertisement {
                id: id.clone(),
                model: "Z 9".to_owned(),
                firmware: "1.00".to_owned(),
                service: BLE_CONFIG_BASE,
            },
            start_ms,
            start_ms + 10_000,
        );
        assert!(discovery.get(&id).is_none());
    }

    #[test]
    fn same_id_from_system_and_multicast_is_one_device() {
        let start_ms = 1_000;
        let shared = CameraId::new("cam-shared").expect("camera id");
        let system_only = CameraId::new("cam-system").expect("camera id");
        let late = CameraId::new("cam-late").expect("camera id");
        let mut discovery = Discovery::default();
        let sightings = [
            (ScanSource::System, shared.clone(), start_ms),
            (ScanSource::Multicast, shared.clone(), start_ms + 9_999),
            (ScanSource::System, system_only.clone(), start_ms),
            (ScanSource::Multicast, late.clone(), start_ms + 10_000),
        ];
        for (source, id, now_ms) in sightings {
            discovery.observe_from(
                source,
                Advertisement {
                    id,
                    model: "Z 9".to_owned(),
                    firmware: "1.00".to_owned(),
                    service: BLE_CONFIG_BASE,
                },
                start_ms,
                now_ms,
            );
        }

        assert_eq!(discovery.len(), 2);
        assert!(discovery.get(&shared).is_some());
        assert_eq!(
            discovery.sources(&shared),
            BTreeSet::from([ScanSource::System, ScanSource::Multicast])
        );
        assert_eq!(
            discovery.sources(&system_only),
            BTreeSet::from([ScanSource::System])
        );
        assert!(discovery.get(&late).is_none());
        assert!(discovery.sources(&late).is_empty());
    }
}
