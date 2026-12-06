use std::env;
use std::fs;

use nsh_core::prelude::*;
use nx_contract::Nxa;
use nx_library::Library;
use nx_render::{Image, OutputSize, render_nxa};

const MID_GRAY: u8 = 118;
const SIDECAR_STARS: i64 = 4;
const JPEG: &[u8] = &[0xFF, 0xD8, 0xFF, 0xD9];

/// One rendered pixel for the workstation home.
#[class]
pub struct ExposurePreview;

#[class]
impl ExposurePreview {
    /// The home's exposure preview.
    pub fn new() -> Self {
        Self
    }

    /// Renders one mid-gray pixel at exposure +1 and returns its first channel.
    pub fn channel(&self) -> u16 {
        let source = Image::new(1, 1, vec![MID_GRAY; 3]).expect("one pixel");
        let nxa = Nxa::from_json(r#"{"schema":1,"name":"grade","adjust":{"exposure":1}}"#)
            .expect("exposure +1");
        let rgb = render_nxa(
            &source,
            &nxa,
            OutputSize {
                width: 1,
                height: 1,
            },
        );
        u16::from(rgb[0])
    }
}

/// The star rating read back from a scanned jpeg sidecar.
#[class]
pub struct ScannedRating;

#[class]
impl ScannedRating {
    /// The home's scanned rating.
    pub fn new() -> Self {
        Self
    }

    /// Returns the scanned rating as text.
    pub fn text(&self) -> Result<String, String> {
        let dir = env::temp_dir().join("workstation-scanned-rating");
        fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
        let jpeg = dir.join("photo.jpg");
        fs::write(&jpeg, JPEG).map_err(|err| err.to_string())?;
        Library::set_rating(&jpeg, SIDECAR_STARS).map_err(|err| err.to_string())?;
        let mut library = Library::new();
        library.scan(&dir).map_err(|err| err.to_string())?;
        let rating = library
            .files()
            .find(|file| file.name == "photo.jpg")
            .and_then(|file| file.rating)
            .ok_or_else(|| "scan returned no rating".to_owned())?;
        Ok(rating.value().to_string())
    }
}

#[native_module("workstation-render")]
fn native(registry: &mut Registry) {
    registry.class::<ExposurePreview>();
    registry.class::<ScannedRating>();
}
