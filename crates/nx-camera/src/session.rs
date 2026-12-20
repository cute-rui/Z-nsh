use nx_contract::DEFAULT_PTP_PORT;

use crate::failure::{LinkFailure, Radio};

pub const RECONNECT_LIMIT: u8 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionConfig {
    pub port: u16,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            port: DEFAULT_PTP_PORT,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkMode {
    Ble,
    WifiPtp,
    UsbPtp,
    Btc,
}

#[derive(Debug, Clone, Copy)]
enum Phase {
    Up { attempts: u8 },
    Down { attempts: u8 },
    Closed { attempts: u8 },
}

#[derive(Debug)]
pub struct PtpSession {
    port: u16,
    phase: Phase,
    mode: LinkMode,
    backoff_ms: u64,
}

impl PtpSession {
    pub fn open(config: SessionConfig, radio: &Radio) -> Result<Self, LinkFailure> {
        radio.join_gate()?;
        Ok(Self {
            port: config.port,
            phase: Phase::Up { attempts: 0 },
            mode: LinkMode::WifiPtp,
            backoff_ms: 0,
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn port_in_use(&self) -> Option<u16> {
        match self.mode {
            LinkMode::WifiPtp => Some(self.port),
            LinkMode::Ble | LinkMode::UsbPtp | LinkMode::Btc => None,
        }
    }

    pub fn is_up(&self) -> bool {
        matches!(self.phase, Phase::Up { .. })
    }

    pub fn mode(&self) -> LinkMode {
        self.mode
    }

    pub fn set_mode(&mut self, mode: LinkMode) {
        self.mode = mode;
    }

    pub fn attempts(&self) -> u8 {
        match self.phase {
            Phase::Up { attempts } | Phase::Down { attempts } | Phase::Closed { attempts } => {
                attempts
            }
        }
    }

    pub fn backoff_ms(&self) -> u64 {
        self.backoff_ms
    }

    pub fn drop_link(&mut self) {
        if !matches!(self.phase, Phase::Closed { .. }) {
            self.phase = Phase::Down { attempts: 0 };
        }
    }

    pub fn close(&mut self) {
        let attempts = self.attempts();
        self.phase = Phase::Closed { attempts };
    }

    pub fn reconnect(&mut self) -> Result<(), LinkFailure> {
        self.reconnect_with(|| true)
    }

    pub fn reconnect_with(&mut self, connect: impl FnOnce() -> bool) -> Result<(), LinkFailure> {
        let attempts = match self.phase {
            Phase::Up { .. } => return Ok(()),
            Phase::Down { attempts } if attempts < RECONNECT_LIMIT => attempts,
            _ => return Err(LinkFailure::Timeout),
        };
        if connect() {
            self.phase = Phase::Up { attempts: 0 };
            self.backoff_ms = 0;
            Ok(())
        } else {
            self.backoff_ms = 1000u64 << attempts;
            self.phase = Phase::Down {
                attempts: attempts + 1,
            };
            Err(LinkFailure::Timeout)
        }
    }

    pub fn heartbeat(&mut self, silent_ms: u64) -> Result<(), LinkFailure> {
        match self.phase {
            Phase::Closed { .. } | Phase::Down { .. } => Err(LinkFailure::Timeout),
            Phase::Up { .. } if silent_ms >= 10_000 => {
                self.phase = Phase::Down { attempts: 0 };
                Err(LinkFailure::Timeout)
            }
            Phase::Up { .. } => Ok(()),
        }
    }
}
