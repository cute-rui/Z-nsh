use std::collections::BTreeMap;
use std::fmt;

use nx_contract::{ConfigCharacteristic, NetworkConfig, PASSPHRASE_OCTETS};

use crate::discovery::CameraId;
use crate::failure::{LinkFailure, Radio};

#[derive(Clone, PartialEq, Eq)]
pub struct Paired {
    id: CameraId,
    network: NetworkConfig,
}

impl Paired {
    pub fn id(&self) -> &CameraId {
        &self.id
    }

    pub fn network(&self) -> &NetworkConfig {
        &self.network
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairError {
    Link(LinkFailure),
    Early,
}

impl fmt::Display for PairError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PairError::Link(failure) => write!(f, "{failure}"),
            PairError::Early => f.write_str("pairing step is early"),
        }
    }
}

impl std::error::Error for PairError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            PairError::Link(failure) => Some(failure),
            PairError::Early => None,
        }
    }
}

impl From<LinkFailure> for PairError {
    fn from(failure: LinkFailure) -> Self {
        PairError::Link(failure)
    }
}

enum Phase {
    Auth,
    Network,
    Confirm(NetworkConfig),
    Done(Paired),
}

pub struct Pairing {
    id: CameraId,
    phase: Phase,
}

impl Pairing {
    pub fn start(id: CameraId) -> Self {
        Self {
            id,
            phase: Phase::Auth,
        }
    }

    pub fn characteristic(&self) -> Option<ConfigCharacteristic> {
        match self.phase {
            Phase::Auth => Some(ConfigCharacteristic::Auth),
            Phase::Network => Some(ConfigCharacteristic::Network),
            Phase::Confirm(_) => Some(ConfigCharacteristic::Confirm),
            Phase::Done(_) => None,
        }
    }

    pub fn auth(&mut self, radio: &Radio) -> Result<(), PairError> {
        if !matches!(self.phase, Phase::Auth) {
            return Ok(());
        }
        radio.auth_gate()?;
        self.phase = Phase::Network;
        Ok(())
    }

    pub fn network(
        &mut self,
        config: &NetworkConfig,
        expected: &[u8; PASSPHRASE_OCTETS],
    ) -> Result<(), PairError> {
        match self.phase {
            Phase::Auth => return Err(PairError::Early),
            Phase::Confirm(_) | Phase::Done(_) => return Ok(()),
            Phase::Network => {}
        }
        if config.passphrase != *expected {
            return Err(PairError::Link(LinkFailure::BadPassword));
        }
        self.phase = Phase::Confirm(*config);
        Ok(())
    }

    pub fn confirm(&mut self) -> Result<Paired, PairError> {
        let network = match &self.phase {
            Phase::Auth | Phase::Network => return Err(PairError::Early),
            Phase::Done(paired) => return Ok(paired.clone()),
            Phase::Confirm(network) => *network,
        };
        let paired = Paired {
            id: self.id.clone(),
            network,
        };
        self.phase = Phase::Done(paired.clone());
        Ok(paired)
    }
}

#[derive(Default)]
pub struct PairingStore {
    rows: BTreeMap<CameraId, NetworkConfig>,
}

impl PairingStore {
    pub fn save(&mut self, paired: &Paired) {
        self.rows.insert(paired.id.clone(), paired.network);
    }

    pub fn delete(&mut self, id: &CameraId) {
        self.rows.remove(id);
    }

    pub fn get(&self, id: &CameraId) -> Option<&NetworkConfig> {
        self.rows.get(id)
    }

    pub fn records(&self) -> impl Iterator<Item = (&CameraId, &NetworkConfig)> {
        self.rows.iter()
    }
}
