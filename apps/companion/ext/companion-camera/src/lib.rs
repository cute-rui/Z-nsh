use nsh_core::prelude::*;
use nx_camera::{handoff, CameraId, Objects, Pairing, PtpSession, Radio, SessionConfig};
use nx_contract::{NetworkConfig, PASSPHRASE_OCTETS, SSID_OCTETS};
use nx_core::UploadQueue;

const MOCK_ID: &str = "mock";

struct OpenCamera {
    camera: String,
    objects: Objects,
    queue: UploadQueue,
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

    /// Returns the debug text of the put handle.
    pub fn shutter(&mut self) -> Result<String, String> {
        let Some(open) = self.open.as_mut() else {
            return Err("no camera is paired".to_owned());
        };
        let shot = open
            .objects
            .shutter(&open.session)
            .map_err(|err| err.to_string())?;
        let put = handoff(&mut open.queue, &shot, |_meta, _body| Ok(()))
            .map_err(|retry| format!("{retry:?}"))?;
        Ok(format!("{:?}", put.handle))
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
        queue: UploadQueue::default(),
        session,
    })
}

#[native_module("companion-camera")]
fn native(registry: &mut Registry) {
    registry.class::<MockCamera>();
}
