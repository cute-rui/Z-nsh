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
pub struct Device {
    pub id: CameraId,
    pub model: String,
    pub firmware: String,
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
