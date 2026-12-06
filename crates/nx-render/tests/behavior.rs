use nx_contract::Exposure;
use nx_render::{
    export, passes_precision_gate, preview, render, thumbnail, Image, OutputSize, ToneTable,
};

fn frame(width: u32, height: u32) -> OutputSize {
    OutputSize { width, height }
}

// IEC 61966-2-1 sRGB, 8-bit.
// Channel 118 is mid-gray, linear 0.1811642442.
// Exposure +1 doubles it to 0.3623284885, which encodes to 162.

#[test]
fn exposure_zero_keeps_mid_gray() {
    let image = Image::new(1, 1, vec![118, 118, 118]).unwrap();
    let bytes = preview(&image, Exposure::new(0.0).unwrap(), frame(1, 1));
    assert_eq!(bytes, [118, 118, 118]);
}

#[test]
fn exposure_plus_one_doubles_linear_before_encode() {
    let image = Image::new(1, 1, vec![118, 118, 118]).unwrap();
    let bytes = preview(&image, Exposure::new(1.0).unwrap(), frame(1, 1));
    assert_eq!(bytes, [162, 162, 162]);
}

#[test]
fn tone_table_maps_exposed_mid_gray() {
    let tone = ToneTable::new(vec![0, 20, 40, 80]).unwrap();
    let image = Image::new(1, 1, vec![118, 118, 118])
        .unwrap()
        .with_tone(tone);
    let exposure = Exposure::new(1.0).unwrap();
    let size = frame(1, 1);
    let rendered = render(&image, exposure, size);
    assert_eq!(rendered, [40, 40, 40]);
    assert_eq!(rendered, preview(&image, exposure, size));
    assert_eq!(rendered, export(&image, exposure, size));
    assert_eq!(rendered, thumbnail(&image, exposure, size));
}

#[test]
fn tone_table_requires_a_monotonic_series() {
    assert!(ToneTable::new(vec![]).is_none());
    assert!(ToneTable::new(vec![2, 1]).is_none());
    assert!(ToneTable::new(vec![0, 0, 1]).is_some());
}

#[test]
fn preview_and_export_return_equal_bytes_for_the_same_size() {
    let image = Image::new(2, 2, vec![118, 118, 118, 20, 40, 60, 200, 10, 10, 0, 0, 0]).unwrap();
    let exposure = Exposure::new(1.0).unwrap();
    let size = frame(3, 1);
    let rendered = render(&image, exposure, size);
    assert_eq!(rendered, preview(&image, exposure, size));
    assert_eq!(rendered, export(&image, exposure, size));
    assert_eq!(rendered, thumbnail(&image, exposure, size));
    assert_eq!(rendered.len(), 9);
}

#[test]
fn precision_gate_passes_a_chosen_pair() {
    assert!(passes_precision_gate(0.015, 37.0));
}

#[test]
fn precision_gate_fails_a_chosen_pair() {
    assert!(!passes_precision_gate(0.016, 37.0));
}
