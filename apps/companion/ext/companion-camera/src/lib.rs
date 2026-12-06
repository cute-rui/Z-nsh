use nsh_core::prelude::*;
use nx_camera::{CameraId, ObjectId, Objects, Pairing, PtpSession, Radio, SessionConfig};
use nx_contract::{NetworkConfig, PASSPHRASE_OCTETS, SSID_OCTETS};

const MOCK_ID: &str = "mock";

struct OpenCamera {
    camera: String,
    objects: Objects,
    session: PtpSession,
}

/// The in-memory camera behind the companion home.
#[class]
pub struct MockCamera {
    open: Option<OpenCamera>,
}

#[class]
impl MockCamera {
    /// A home with no camera paired.
    pub fn new() -> Self {
        Self { open: None }
    }

    /// Pairs the mock camera and returns its id.
    pub fn pair(&mut self) -> Result<String, String> {
        if let Some(open) = &self.open {
            return Ok(open.camera.clone());
        }
        let open = open_mock()?;
        let camera = open.camera.clone();
        self.open = Some(open);
        Ok(camera)
    }

    /// Releases the shutter and returns the new object id.
    pub fn shutter(&mut self) -> Result<String, String> {
        let Some(open) = self.open.as_mut() else {
            return Err("no camera is paired".to_owned());
        };
        let shot = open
            .objects
            .shutter(&open.session)
            .map_err(|err| err.to_string())?;
        Ok(display_object_id(shot.id()))
    }
}

fn open_mock() -> Result<OpenCamera, String> {
    let radio = Radio::ready();
    let camera_id = CameraId::new(MOCK_ID).expect("mock id");
    let network = NetworkConfig {
        ssid: [1; SSID_OCTETS],
        passphrase: [2; PASSPHRASE_OCTETS],
        mode: 1,
    };
    let mut pairing = Pairing::start(camera_id);
    pairing.auth(&radio).map_err(|err| err.to_string())?;
    pairing
        .network(&network, &network.passphrase)
        .map_err(|err| err.to_string())?;
    let paired = pairing.confirm().map_err(|err| err.to_string())?;
    let session =
        PtpSession::open(SessionConfig::default(), &radio).map_err(|err| err.to_string())?;
    let objects = Objects::open(&paired);
    Ok(OpenCamera {
        camera: paired.id().as_str().to_owned(),
        objects,
        session,
    })
}

fn display_object_id(id: ObjectId) -> String {
    let mut raw = 0u64;
    loop {
        if ObjectId::from_raw(raw) == id {
            return raw.to_string();
        }
        raw = match raw.checked_add(1) {
            Some(next) => next,
            None => return format!("{id:?}"),
        };
    }
}

#[native_module("companion-camera")]
fn native(registry: &mut Registry) {
    registry.class::<MockCamera>();
}
