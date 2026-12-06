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

#[derive(Debug)]
pub struct PtpSession {
    port: u16,
    link_up: bool,
    attempts: u8,
}

impl PtpSession {
    pub fn open(config: SessionConfig, radio: &Radio) -> Result<Self, LinkFailure> {
        radio.join_gate()?;
        Ok(Self {
            port: config.port,
            link_up: true,
            attempts: 0,
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn is_up(&self) -> bool {
        self.link_up
    }

    pub fn attempts(&self) -> u8 {
        self.attempts
    }

    pub fn drop_link(&mut self) {
        self.link_up = false;
    }

    pub fn reconnect(&mut self) -> Result<(), LinkFailure> {
        if self.link_up {
            return Ok(());
        }
        if self.attempts >= RECONNECT_LIMIT {
            return Err(LinkFailure::Timeout);
        }
        self.attempts += 1;
        Err(LinkFailure::Timeout)
    }
}
