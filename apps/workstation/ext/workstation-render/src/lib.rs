use nsh_core::prelude::*;
mod discovery;

/// A library worker with bounded request and event queues.
#[class]
pub struct Workstation {
    studio: nx_studio::Studio,
}

#[class]
impl Workstation {
    /// Start with no library selected and no filesystem access.
    pub fn new() -> Self {
        Self {
            studio: nx_studio::Studio::start(),
        }
    }

    /// Send an operation, poll for the next event, or cancel active work.
    pub fn command(&self, request: String) -> String {
        self.studio.command(&request)
    }
}

/// Encrypted library sync on a dedicated worker.
#[class]
pub struct CloudSync {
    service: nx_sync::SyncService,
}

#[class]
impl CloudSync {
    /// Connect only to a configured library.
    pub fn new() -> Self {
        Self {
            service: nx_sync::SyncService::with_releases(
                "workstation",
                include_str!("../../../nsh.json"),
                None,
            ),
        }
    }
    /// Enqueue an operation or read public status.
    pub fn command(&mut self, request: String) -> String {
        self.service.command(request)
    }
}

/// Explicitly selected PTP/IP import. No remote control or card mutation.
#[class]
pub struct CameraImport {
    worker: nx_camera::controller::Controller,
    discovery: discovery::Discovery,
}
#[class]
impl CameraImport {
    /// Create a disconnected importer.
    pub fn new() -> Self {
        Self {
            worker: nx_camera::controller::Controller::desktop_import(),
            discovery: Default::default(),
        }
    }
    /// Browse services and transfer selected media on separate workers.
    pub fn command(&mut self, request: String) -> String {
        match request.as_str() {
            "discover" => self.discovery.start(),
            "discovery" => self.discovery.take(),
            _ => self.worker.command(&request),
        }
    }
}

#[native_module("workstation-render")]
fn native(registry: &mut Registry) {
    registry.class::<CameraImport>();
    registry.class::<CloudSync>();
    registry.class::<Workstation>();
}

#[test]
fn desktop_presentation_shader_compiles_with_the_runtime() {
    let source = include_str!("../../../../sync-panel/Compare.tsx");
    let (_, rest) = source.split_once("const presentationShader = `").unwrap();
    let (shader, _) = rest.split_once('`').unwrap();
    nsh_core::shader::Shader::compile(shader).expect("Desktop presentation pass");
}
