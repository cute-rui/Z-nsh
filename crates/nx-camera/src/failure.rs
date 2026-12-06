use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LinkFailure {
    BluetoothOff,
    LocationOff,
    WifiDenied,
    CameraBusy,
    BadPassword,
    Timeout,
}

impl fmt::Display for LinkFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            LinkFailure::BluetoothOff => "bluetooth off",
            LinkFailure::LocationOff => "location off",
            LinkFailure::WifiDenied => "wifi denied",
            LinkFailure::CameraBusy => "camera busy",
            LinkFailure::BadPassword => "bad password",
            LinkFailure::Timeout => "timeout",
        };
        f.write_str(text)
    }
}

impl std::error::Error for LinkFailure {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Radio {
    pub bluetooth_on: bool,
    pub location_on: bool,
    pub wifi_permitted: bool,
    pub camera_busy: bool,
    pub timed_out: bool,
}

impl Radio {
    pub fn ready() -> Self {
        Self {
            bluetooth_on: true,
            location_on: true,
            wifi_permitted: true,
            camera_busy: false,
            timed_out: false,
        }
    }

    pub(crate) fn discover_gate(&self) -> Result<(), LinkFailure> {
        if !self.bluetooth_on {
            return Err(LinkFailure::BluetoothOff);
        }
        if !self.location_on {
            return Err(LinkFailure::LocationOff);
        }
        Ok(())
    }

    pub(crate) fn auth_gate(&self) -> Result<(), LinkFailure> {
        self.discover_gate()?;
        if self.camera_busy {
            return Err(LinkFailure::CameraBusy);
        }
        if self.timed_out {
            return Err(LinkFailure::Timeout);
        }
        Ok(())
    }

    pub(crate) fn join_gate(&self) -> Result<(), LinkFailure> {
        if !self.wifi_permitted {
            return Err(LinkFailure::WifiDenied);
        }
        if self.camera_busy {
            return Err(LinkFailure::CameraBusy);
        }
        if self.timed_out {
            return Err(LinkFailure::Timeout);
        }
        Ok(())
    }
}
