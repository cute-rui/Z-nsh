use nsh_core::prelude::*;

#[cfg(target_os = "android")]
mod android;

#[cfg(any(target_os = "android", all(test, target_os = "linux")))]
mod direct_video;

/// Camera sessions use dedicated command and event sockets.
#[class]
pub struct CameraLink {
    controller: nx_camera::controller::Controller,
}

#[class]
impl CameraLink {
    /// Start disconnected. Discovery and connections require an explicit action.
    pub fn new() -> Self {
        #[cfg(target_os = "android")]
        let platform = android::Wifi;
        #[cfg(not(target_os = "android"))]
        let platform = nx_camera::ptpip::Direct;
        Self {
            controller: nx_camera::controller::Controller::start(platform),
        }
    }
    /// Submit a request or read the next camera event.
    pub fn command(&self, request: String) -> String {
        self.controller.command(&request)
    }
}

/// The phone and desktop share the library index and sidecar writer.
#[class]
pub struct Gallery {
    studio: nx_studio::Studio,
}

#[class]
impl Gallery {
    /// Start without opening any files.
    pub fn new() -> Self {
        #[cfg(target_os = "android")]
        nx_studio::register_still_decoder(android::decode_still);
        Self {
            studio: nx_studio::Studio::start(),
        }
    }
    /// Submit a gallery action or read the next thumbnail.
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
    /// Start an idle worker. It connects only to a configured library.
    pub fn new() -> Self {
        #[cfg(target_os = "android")]
        let installer: Option<nx_sync::Installer> =
            if option_env!("ZNSH_ANDROID_SIDELOAD") == Some("1") {
                Some(android::install)
            } else {
                None
            };
        #[cfg(not(target_os = "android"))]
        let installer = None;
        #[cfg(target_os = "android")]
        let (product, source) = if option_env!("ZNSH_UPDATE_FEED").is_some() {
            (
                android::installed_product().unwrap_or_default(),
                android::package_path(),
            )
        } else {
            (String::new(), None)
        };
        #[cfg(not(target_os = "android"))]
        let (product, source) = (include_str!("../../../nsh.json"), None);
        let service =
            nx_sync::SyncService::with_installed_package("companion", &product, installer, source);
        #[cfg(target_os = "android")]
        let service = service.with_session_counts(android::session_counts);
        Self { service }
    }

    /// Enqueue an operation or read the most recent public status.
    pub fn command(&mut self, request: String) -> String {
        #[cfg(target_os = "android")]
        if let Some(action) = request.strip_prefix("scan:") {
            return android::scan(action);
        }
        self.service.command(request)
    }
}

#[native_module("companion-camera")]
fn native(registry: &mut Registry) {
    registry.class::<CloudSync>();
    registry.class::<CameraLink>();
    registry.class::<Gallery>();
}
