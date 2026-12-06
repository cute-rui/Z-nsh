use nx_contract::{ColorProfile, Exposure, Nxa};
use nx_render::{
    export, passes_precision_gate, preview, render, render_nxa, thumbnail, ChromaMatrix, Image,
    OutputSize, ToneTable,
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
fn nxa_exposure_plus_one_previews_mid_gray_at_162() {
    let image = Image::new(1, 1, vec![118, 118, 118]).unwrap();
    let nxa = Nxa::from_json(r#"{"schema":1,"name":"grade","adjust":{"exposure":1}}"#).unwrap();
    let bytes = render_nxa(&image, &nxa, frame(1, 1));
    assert_eq!(bytes, [162, 162, 162]);
}

#[test]
fn nxa_exposure_zero_keeps_mid_gray() {
    let image = Image::new(1, 1, vec![118, 118, 118]).unwrap();
    let nxa = Nxa::from_json(r#"{"schema":1,"name":"grade","adjust":{"exposure":0}}"#).unwrap();
    let bytes = render_nxa(&image, &nxa, frame(1, 1));
    assert_eq!(bytes, [118, 118, 118]);
}

#[test]
fn nxa_without_exposure_keeps_mid_gray() {
    let image = Image::new(1, 1, vec![118, 118, 118]).unwrap();
    let nxa = Nxa::from_json(r#"{"schema":1,"name":"grade"}"#).unwrap();
    let bytes = render_nxa(&image, &nxa, frame(1, 1));
    assert_eq!(bytes, [118, 118, 118]);
}

#[test]
fn identity_matrix_keeps_exposed_mid_gray() {
    let image = Image::new(1, 1, vec![118, 118, 118])
        .unwrap()
        .with_chroma(ChromaMatrix::new(1.0, 0.0, 0.0, 1.0).unwrap());
    let bytes = preview(&image, Exposure::new(1.0).unwrap(), frame(1, 1));
    assert_eq!(bytes, [162, 162, 162]);
}

#[test]
fn chroma_matrix_keeps_a_gray_pixel() {
    let image = Image::new(1, 1, vec![118, 118, 118])
        .unwrap()
        .with_chroma(ChromaMatrix::new(0.5, 0.0, 0.0, 0.5).unwrap());
    let bytes = preview(&image, Exposure::new(0.0).unwrap(), frame(1, 1));
    assert_eq!(bytes, [118, 118, 118]);
}

#[test]
fn half_chroma_pulls_a_saturated_pixel_toward_gray() {
    let matrix = ChromaMatrix::new(0.5, 0.0, 0.0, 0.5).unwrap();
    let source = [100_u8, 0, 200];
    let image = Image::new(1, 1, source.to_vec())
        .unwrap()
        .with_chroma(matrix);
    let exposure = Exposure::new(0.0).unwrap();
    let size = frame(1, 1);
    let rendered = render(&image, exposure, size);
    let mean = (u16::from(source[0]) + u16::from(source[1]) + u16::from(source[2])) / 3;
    let halfway = |channel: u8| ((u16::from(channel) + mean) / 2) as u8;
    assert_eq!(
        rendered,
        [halfway(source[0]), halfway(source[1]), halfway(source[2])]
    );
    assert_eq!(rendered, preview(&image, exposure, size));
    assert_eq!(rendered, export(&image, exposure, size));
    assert_eq!(rendered, thumbnail(&image, exposure, size));
}

#[test]
fn chroma_matrix_rejects_a_non_finite_coefficient() {
    assert!(ChromaMatrix::new(f64::NAN, 0.0, 0.0, 1.0).is_none());
    assert!(ChromaMatrix::new(1.0, f64::INFINITY, 0.0, 1.0).is_none());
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
fn profile_tone_maps_exposed_mid_gray() {
    let profile = ColorProfile::from_json(
        r#"{
      "id": "four",
      "schema": 1,
      "bins": 4,
      "tone": [0, 20, 40, 80],
      "matrix": [[1, 0, 0, 1], [1, 0, 0, 1], [1, 0, 0, 1], [1, 0, 0, 1]],
      "lut3d": { "size": 65, "encoding": "srgb16", "data": "AA" }
    }"#,
    )
    .unwrap();
    let image = Image::new(1, 1, vec![118, 118, 118])
        .unwrap()
        .with_profile(&profile)
        .unwrap();
    let exposure = Exposure::new(1.0).unwrap();
    let size = frame(1, 1);
    let rendered = preview(&image, exposure, size);
    assert_eq!(rendered, [40, 40, 40]);
    assert_eq!(rendered, render(&image, exposure, size));
    assert_eq!(rendered, export(&image, exposure, size));
    assert_eq!(rendered, thumbnail(&image, exposure, size));
    let nxa = Nxa::from_json(r#"{"schema":1,"name":"grade","adjust":{"exposure":1}}"#).unwrap();
    assert_eq!(rendered, render_nxa(&image, &nxa, size));
}

fn profile_with_matrix(row: impl Fn(usize) -> [f64; 4]) -> ColorProfile {
    let tone = (0..256)
        .map(|code| code.to_string())
        .collect::<Vec<_>>()
        .join(",");
    let matrix = (0..256)
        .map(|bin| {
            let [m11, m12, m21, m22] = row(bin);
            format!("[{m11},{m12},{m21},{m22}]")
        })
        .collect::<Vec<_>>()
        .join(",");
    let json = format!(
        r#"{{"id":"grade","schema":1,"bins":256,"tone":[{tone}],"matrix":[{matrix}],"lut3d":{{"size":65,"encoding":"srgb16","data":"AA"}}}}"#
    );
    ColorProfile::from_json(&json).unwrap()
}

#[test]
fn profile_identity_matrix_keeps_exposed_mid_gray() {
    let profile = profile_with_matrix(|_| [1.0, 0.0, 0.0, 1.0]);
    let image = Image::new(1, 1, vec![118, 118, 118])
        .unwrap()
        .with_profile(&profile)
        .unwrap();
    let bytes = preview(&image, Exposure::new(1.0).unwrap(), frame(1, 1));
    assert_eq!(bytes, [162, 162, 162]);
}

#[test]
fn profile_identity_matrix_keeps_a_saturated_pixel() {
    let profile = profile_with_matrix(|_| [1.0, 0.0, 0.0, 1.0]);
    let source = [100_u8, 0, 200];
    let image = Image::new(1, 1, source.to_vec())
        .unwrap()
        .with_profile(&profile)
        .unwrap();
    let bytes = preview(&image, Exposure::new(0.0).unwrap(), frame(1, 1));
    assert_eq!(bytes, source);
}

#[test]
fn profile_chroma_matrix_keeps_a_gray_pixel() {
    let profile = profile_with_matrix(|_| [0.5, 0.0, 0.0, 0.5]);
    let image = Image::new(1, 1, vec![118, 118, 118])
        .unwrap()
        .with_profile(&profile)
        .unwrap();
    let bytes = preview(&image, Exposure::new(0.0).unwrap(), frame(1, 1));
    assert_eq!(bytes, [118, 118, 118]);
}

#[test]
fn profile_half_chroma_pulls_a_saturated_pixel_toward_gray() {
    let profile = profile_with_matrix(|_| [0.5, 0.0, 0.0, 0.5]);
    let source = [100_u8, 0, 200];
    let image = Image::new(1, 1, source.to_vec())
        .unwrap()
        .with_profile(&profile)
        .unwrap();
    let exposure = Exposure::new(0.0).unwrap();
    let size = frame(1, 1);
    let rendered = render(&image, exposure, size);
    let mean = (u16::from(source[0]) + u16::from(source[1]) + u16::from(source[2])) / 3;
    let halfway = |channel: u8| ((u16::from(channel) + mean) / 2) as u8;
    assert_eq!(
        rendered,
        [halfway(source[0]), halfway(source[1]), halfway(source[2])]
    );
    assert_eq!(rendered, preview(&image, exposure, size));
    assert_eq!(rendered, export(&image, exposure, size));
    assert_eq!(rendered, thumbnail(&image, exposure, size));
    let nxa = Nxa::from_json(r#"{"schema":1,"name":"grade","adjust":{"exposure":0}}"#).unwrap();
    assert_eq!(rendered, render_nxa(&image, &nxa, size));
}

#[test]
fn profile_chroma_uses_the_matrix_at_the_pixel_mean() {
    let profile = profile_with_matrix(|bin| {
        if bin == 100 {
            [0.5, 0.0, 0.0, 0.5]
        } else {
            [1.0, 0.0, 0.0, 1.0]
        }
    });
    let source = [100_u8, 0, 200];
    let image = Image::new(1, 1, source.to_vec())
        .unwrap()
        .with_profile(&profile)
        .unwrap();
    let exposure = Exposure::new(0.0).unwrap();
    let size = frame(1, 1);
    let rendered = preview(&image, exposure, size);
    let mean = (u16::from(source[0]) + u16::from(source[1]) + u16::from(source[2])) / 3;
    let halfway = |channel: u8| ((u16::from(channel) + mean) / 2) as u8;
    assert_eq!(
        rendered,
        [halfway(source[0]), halfway(source[1]), halfway(source[2])]
    );

    let bright = [200_u8, 100, 255];
    let bright_image = Image::new(1, 1, bright.to_vec())
        .unwrap()
        .with_profile(&profile)
        .unwrap();
    assert_eq!(preview(&bright_image, exposure, size), bright);
}

#[test]
fn profile_with_an_empty_matrix_is_refused() {
    let mut profile = ColorProfile::from_json(
        r#"{
      "id": "plain",
      "schema": 1,
      "bins": 1,
      "tone": [118],
      "matrix": [[1, 0, 0, 1]],
      "lut3d": { "size": 65, "encoding": "srgb16", "data": "AA" }
    }"#,
    )
    .unwrap();
    profile.matrix.clear();
    let image = Image::new(1, 1, vec![118, 118, 118]).unwrap();
    assert!(image.with_profile(&profile).is_none());
}

#[test]
fn profile_tone_rejects_a_sample_past_255() {
    let profile = ColorProfile::from_json(
        r#"{
      "id": "wide",
      "schema": 1,
      "bins": 1,
      "tone": [300],
      "matrix": [[1, 0, 0, 1]],
      "lut3d": { "size": 65, "encoding": "srgb16", "data": "AA" }
    }"#,
    )
    .unwrap();
    let image = Image::new(1, 1, vec![118, 118, 118]).unwrap();
    assert!(image.with_profile(&profile).is_none());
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
