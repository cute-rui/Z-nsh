use nsh_core::prelude::*;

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

#[native_module("workstation-render")]
fn native(registry: &mut Registry) {
    registry.class::<CloudSync>();
    registry.class::<Workstation>();
}
