use nsh_core::prelude::*;
use nx_contract::Nxa;
use nx_render::{Image, OutputSize, render_nxa};

const MID_GRAY: u8 = 118;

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

#[native_module("workstation-render")]
fn native(registry: &mut Registry) {
    registry.class::<ExposurePreview>();
}
