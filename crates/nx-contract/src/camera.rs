pub const PTP_MDNS_SERVICE: &str = "_ptp._tcp";
pub const BLE_CONFIG_BASE: u16 = 0xDE00;
pub const BLE_DEVICE_INFO: u16 = 0x180A;
pub const DEFAULT_PTP_PORT: u16 = 15740;
pub const SSID_OCTETS: usize = 32;
pub const PASSPHRASE_OCTETS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UvcBackend {
    Libusb,
    V4l2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameSource {
    Uvc(UvcBackend),
    PtpLiveView,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigCharacteristic {
    Auth,
    Network,
    Confirm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NetworkConfig {
    pub ssid: [u8; SSID_OCTETS],
    pub passphrase: [u8; PASSPHRASE_OCTETS],
    pub mode: u8,
}

const MODEL_OPERATIONS: &[(&str, &[&str])] = &[
    ("zn-1000", &["capture"]),
    ("zn-2000", &["capture", "live-view"]),
];

pub fn allows(model: &str, operation: &str) -> bool {
    for &(known, operations) in MODEL_OPERATIONS {
        if known == model {
            return operations.contains(&operation);
        }
    }
    false
}

pub fn visible(model: &str, operation: &str) -> bool {
    allows(model, operation)
}

#[cfg(test)]
mod tests {
    use crate::{allows, visible};

    #[test]
    fn hides_operations_the_model_does_not_list() {
        let cases = [
            ("zn-1000", "capture", true),
            ("zn-1000", "live-view", false),
            ("zn-unknown", "capture", false),
        ];
        for (model, operation, shown) in cases {
            assert_eq!(allows(model, operation), shown, "{model} {operation}");
            assert_eq!(visible(model, operation), shown, "{model} {operation}");
        }
    }
}
