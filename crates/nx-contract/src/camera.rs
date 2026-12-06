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
