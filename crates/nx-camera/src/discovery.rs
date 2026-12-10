use std::collections::BTreeMap;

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

#[derive(Debug, Default)]
pub struct Discovery {
    devices: BTreeMap<CameraId, Device>,
}

impl Discovery {
    pub fn observe(&mut self, ad: Advertisement) {
        if ad.service != BLE_CONFIG_BASE {
            return;
        }
        self.devices.insert(
            ad.id.clone(),
            Device {
                id: ad.id,
                model: ad.model,
                firmware: ad.firmware,
                manufacturer: String::new(),
                serial: String::new(),
            },
        );
    }

    pub fn scan(&mut self, radio: &Radio, ads: &[Advertisement]) -> Result<(), LinkFailure> {
        radio.discover_gate()?;
        for ad in ads {
            self.observe(ad.clone());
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
    use nx_contract::BLE_CONFIG_BASE;

    use super::*;

    #[test]
    fn apply_device_info_reports_manufacturer_model_serial_and_firmware() {
        let id = CameraId::new("cam-1").expect("camera id");
        let mut discovery = Discovery::default();
        discovery.observe(Advertisement {
            id: id.clone(),
            model: "Z 9".to_owned(),
            firmware: "1.00".to_owned(),
            service: BLE_CONFIG_BASE,
        });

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
}
