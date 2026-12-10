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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenameError {
    Empty,
    Unknown,
}

impl fmt::Display for RenameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            RenameError::Empty => "empty alias",
            RenameError::Unknown => "unknown camera",
        };
        f.write_str(text)
    }
}

impl std::error::Error for RenameError {}

struct Row {
    network: NetworkConfig,
    alias: Option<String>,
}

#[derive(Default)]
pub struct PairingStore {
    rows: BTreeMap<CameraId, Row>,
}

impl PairingStore {
    pub fn save(&mut self, paired: &Paired) {
        if let Some(row) = self.rows.get_mut(&paired.id) {
            row.network = paired.network;
            return;
        }
        self.rows.insert(
            paired.id.clone(),
            Row {
                network: paired.network,
                alias: None,
            },
        );
    }

    pub fn delete(&mut self, id: &CameraId) {
        self.rows.remove(id);
    }

    pub fn get(&self, id: &CameraId) -> Option<&NetworkConfig> {
        self.rows.get(id).map(|row| &row.network)
    }

    pub fn records(&self) -> impl Iterator<Item = (&CameraId, &NetworkConfig)> {
        self.rows.iter().map(|(id, row)| (id, &row.network))
    }

    pub fn rename(&mut self, id: &CameraId, alias: &str) -> Result<(), RenameError> {
        if alias.is_empty() {
            return Err(RenameError::Empty);
        }
        match self.rows.get_mut(id) {
            Some(row) => {
                row.alias = Some(alias.to_owned());
                Ok(())
            }
            None => Err(RenameError::Unknown),
        }
    }

    pub fn alias(&self, id: &CameraId) -> Option<&str> {
        self.rows.get(id).and_then(|row| row.alias.as_deref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nx_contract::SSID_OCTETS;

    fn camera(raw: &str) -> CameraId {
        CameraId::new(raw).expect("camera id")
    }

    fn paired(raw: &str, pass: u8) -> Paired {
        let network = NetworkConfig {
            ssid: [1; SSID_OCTETS],
            passphrase: [pass; PASSPHRASE_OCTETS],
            mode: 1,
        };
        let mut pairing = Pairing::start(camera(raw));
        pairing.auth(&Radio::ready()).expect("auth");
        pairing
            .network(&network, &network.passphrase)
            .expect("network");
        pairing.confirm().expect("confirm")
    }

    #[test]
    fn rename_replaces_the_alias_and_delete_drops_the_passphrase() {
        let mut store = PairingStore::default();
        let saved = paired("cam", 7);
        let id = saved.id().clone();
        let passphrase = saved.network().passphrase;
        store.save(&saved);
        assert!(store.alias(&id).is_none());
        assert_eq!(store.get(&id).expect("saved").passphrase, passphrase);

        assert_eq!(store.rename(&id, ""), Err(RenameError::Empty));
        assert!(store.alias(&id).is_none());

        store.rename(&id, "booth").expect("rename");
        assert_eq!(store.alias(&id), Some("booth"));

        assert_eq!(store.rename(&id, ""), Err(RenameError::Empty));
        assert_eq!(store.alias(&id), Some("booth"));

        store.rename(&id, "stage").expect("replace");
        assert_eq!(store.alias(&id), Some("stage"));

        let fresh = paired("cam", 9);
        store.save(&fresh);
        assert_eq!(store.alias(&id), Some("stage"));
        assert_eq!(
            store.get(&id).expect("resaved").passphrase,
            fresh.network().passphrase
        );

        let missing = camera("missing");
        assert_eq!(store.rename(&missing, "ghost"), Err(RenameError::Unknown));
        assert!(store.get(&missing).is_none());
        assert_eq!(store.alias(&id), Some("stage"));

        store.delete(&id);
        assert!(store.alias(&id).is_none());
        assert!(store.get(&id).is_none());
        assert!(!store.records().any(|(_, network)| {
            network.passphrase == passphrase || network.passphrase == fresh.network().passphrase
        }));
    }
}
