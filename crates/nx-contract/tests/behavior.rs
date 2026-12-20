use nx_contract::{
    Adjust, CaptureTime, ColorProfile, Crop, Error, Exposure, Gps, Label, Nxa, PutMeta, Rating,
    Retry, SchemaVersion, UploadErrorCode, UploadKind, Value,
};

const EXAMPLE: &str = r#"{
  "schema": 1,
  "name": "婚礼-暖调",
  "styleId": "standard",
  "adjust": { "exposure": 0.3, "wb": { "mode": "custom", "temp": 5200 } },
  "createdAt": "2026-12-06T08:00:00Z"
}"#;

#[test]
fn nxa_example_round_trips() {
    let doc = Nxa::from_json(EXAMPLE).expect("example");
    assert_eq!(doc.schema, SchemaVersion::parse(1).unwrap());
    assert!(!doc.schema.is_newer());
    assert_eq!(doc.schema.value(), 1);
    assert_eq!(doc.name, "婚礼-暖调");
    assert_eq!(doc.style_id.as_deref(), Some("standard"));
    assert_eq!(doc.created_at.as_deref(), Some("2026-12-06T08:00:00Z"));
    let adjust = doc.adjust.as_ref().expect("adjust");
    assert_eq!(adjust.exposure.map(Exposure::value), Some(0.3));
    let wb = adjust.wb.as_ref().expect("wb");
    assert_eq!(wb.mode.as_deref(), Some("custom"));
    assert_eq!(wb.temp, Some(5200.0));
    assert!(doc.extra.is_empty());
    assert!(adjust.extra.is_empty());

    let again = Nxa::from_json(&doc.to_json().expect("write")).expect("reread");
    assert_eq!(again, doc);
}

#[test]
fn unknown_keys_survive_on_nxa_and_adjust() {
    let text = r#"{
      "schema": 1,
      "name": "婚礼-暖调",
      "keepMe": "yes",
      "adjust": { "exposure": 0.3, "mystery": 7 }
    }"#;
    let doc = Nxa::from_json(text).expect("parse");
    let again = Nxa::from_json(&doc.to_json().expect("write")).expect("reread");
    assert_eq!(
        again.extra.get("keepMe").and_then(Value::as_str),
        Some("yes")
    );
    let adjust = again.adjust.expect("adjust");
    assert_eq!(adjust.extra.get("mystery").and_then(Value::as_i64), Some(7));
    assert_eq!(adjust.exposure.map(Exposure::value), Some(0.3));
}

#[test]
fn exposure_outside_five_stops_fails() {
    assert_eq!(
        Adjust::from_json(r#"{"exposure":9}"#).unwrap_err(),
        Error::Exposure
    );
    assert_eq!(
        Nxa::from_json(r#"{"schema":1,"name":"n","adjust":{"exposure":9}}"#).unwrap_err(),
        Error::Exposure
    );
    assert_eq!(
        Adjust::from_json(r#"{"exposure":5.001}"#).unwrap_err(),
        Error::Exposure
    );
    assert_eq!(
        Adjust::from_json(r#"{"exposure":-5.001}"#).unwrap_err(),
        Error::Exposure
    );
    assert_eq!(
        Adjust::from_json(r#"{"exposure":5}"#)
            .unwrap()
            .exposure
            .unwrap()
            .value(),
        5.0
    );
    assert_eq!(
        Adjust::from_json(r#"{"exposure":-5}"#)
            .unwrap()
            .exposure
            .unwrap()
            .value(),
        -5.0
    );
}

#[test]
fn schema_above_one_is_newer_and_readable() {
    let doc = Nxa::from_json(r#"{"schema":2,"name":"later","adjust":{"exposure":1}}"#).unwrap();
    assert!(doc.schema.is_newer());
    assert_eq!(doc.schema.value(), 2);
    assert_eq!(doc.name, "later");
    assert_eq!(doc.adjust.unwrap().exposure.unwrap().value(), 1.0);
    assert_eq!(
        Nxa::from_json(r#"{"schema":0,"name":"n"}"#).unwrap_err(),
        Error::Schema
    );
    assert_eq!(
        Nxa::from_json(r#"{"schema":1.5,"name":"n"}"#).unwrap_err(),
        Error::Schema
    );
}

#[test]
fn upload_error_codes_are_closed() {
    assert_eq!(UploadErrorCode::parse("TIMEOUT"), Err(Error::UploadCode));
    assert_eq!(UploadErrorCode::parse("auth"), Err(Error::UploadCode));
    assert_eq!(
        UploadErrorCode::parse("AUTH").unwrap().retry(),
        Retry::RefreshCredentials
    );
    assert_eq!(
        UploadErrorCode::parse("NETWORK").unwrap().retry(),
        Retry::Backoff
    );
    assert_eq!(
        UploadErrorCode::parse("RATE_LIMIT").unwrap().retry(),
        Retry::Backoff
    );
    for code in ["QUOTA", "CONFLICT", "INTEGRITY", "UNSUPPORTED"] {
        let parsed = UploadErrorCode::parse(code).unwrap();
        assert_eq!(parsed.as_str(), code);
        assert_eq!(parsed.retry(), Retry::NoRetry);
    }
    assert_eq!(UploadKind::parse("sftp").unwrap().as_str(), "sftp");
    assert_eq!(UploadKind::parse("webdav"), Err(Error::Shape));

    let meta = PutMeta::from_json(
        r#"{"name":"a.jpg","size":3,"sha256":"abc","contentType":"image/jpeg","tags":["raw"]}"#,
    )
    .unwrap();
    assert_eq!(meta.name, "a.jpg");
    assert_eq!(meta.size, 3);
    assert_eq!(meta.tags, ["raw"]);
    assert_eq!(PutMeta::from_json(&meta.to_json().unwrap()).unwrap(), meta);
}

#[test]
fn adjust_bounds_follow_the_spec() {
    assert_eq!(
        Adjust::from_json(r#"{"contrast":101}"#).unwrap_err(),
        Error::Range
    );
    assert_eq!(
        Adjust::from_json(r#"{"whitePoint":-1}"#).unwrap_err(),
        Error::Range
    );
    assert!(Adjust::from_json(r#"{"contrast":-100,"whitePoint":0}"#).is_ok());
    assert_eq!(
        Adjust::from_json(r#"{"curve":[[1,0],[0,1]]}"#).unwrap_err(),
        Error::Shape
    );
    assert_eq!(
        Adjust::from_json(r#"{"lch":[]}"#).unwrap_err(),
        Error::Shape
    );
    assert_eq!(
        Adjust::from_json(r#"{"wb":{"gains":[1,2]}}"#).unwrap_err(),
        Error::Shape
    );
}

#[test]
fn gps_is_one_pair_of_microdegrees() {
    let south_west = Gps::new(-90_000_000, -180_000_000).unwrap();
    let north_east = Gps::new(90_000_000, 180_000_000).unwrap();
    assert_eq!(south_west.latitude(), -90_000_000);
    assert_eq!(south_west.longitude(), -180_000_000);
    assert_eq!(north_east.latitude(), 90_000_000);
    assert_eq!(north_east.longitude(), 180_000_000);
    assert_eq!(south_west.to_string(), "-90000000,-180000000");
    assert_eq!(Gps::parse(&north_east.to_string()).unwrap(), north_east);
    assert_eq!(Gps::new(90_000_001, 0), Err(Error::Range));
    assert_eq!(Gps::new(-90_000_001, 0), Err(Error::Range));
    assert_eq!(Gps::new(0, 180_000_001), Err(Error::Range));
    assert_eq!(Gps::new(0, -180_000_001), Err(Error::Range));
    assert_eq!(Gps::parse("90000000"), Err(Error::Shape));
}

#[test]
fn capture_time_is_unix_seconds() {
    let time = CaptureTime::new(1_700_000_000);
    assert_eq!(time.seconds(), 1_700_000_000);
    assert_eq!(time.to_string(), "1700000000");
    assert_eq!(CaptureTime::parse(&time.to_string()).unwrap(), time);
    assert_eq!(CaptureTime::parse("1700000000.5"), Err(Error::Shape));
    assert_eq!(CaptureTime::parse("-1"), Err(Error::Shape));
}

#[test]
fn rating_is_zero_through_five() {
    assert_eq!(Rating::new(0).unwrap().value(), 0);
    assert_eq!(Rating::new(5).unwrap().value(), 5);
    assert_eq!(Rating::new(6), Err(Error::Rating));
    assert_eq!(Rating::new(-1), Err(Error::Rating));
}

fn srgb16_cube(samples: usize) -> String {
    let mut data = String::with_capacity(samples * 6);
    for index in 0..samples {
        if index > 0 {
            data.push(',');
        }
        data.push_str("0,0,0");
    }
    data
}

#[test]
fn lut3d_is_size_65_srgb16() {
    let data = srgb16_cube(65 * 65 * 65);
    let ok = r#"{
      "id": "standard",
      "schema": 1,
      "bins": 1,
      "tone": [0],
      "matrix": [[1, 0, 0, 1]],
      "lut3d": { "size": 65, "encoding": "srgb16", "data": "AA" }
    }"#
    .replacen("AA", &data, 1);
    let profile = ColorProfile::from_json(&ok).unwrap();
    assert_eq!(profile.id, "standard");
    assert!(!profile.schema.is_newer());
    assert_eq!(profile.lut3d.size(), 65);
    assert_eq!(profile.lut3d.encoding.as_str(), "srgb16");
    assert_eq!(profile.lut3d.data, data);
    assert_eq!(
        ColorProfile::from_json(&profile.to_json().unwrap()).unwrap(),
        profile
    );

    let newer = ok.replace(r#""schema": 1"#, r#""schema": 2"#);
    let newer = ColorProfile::from_json(&newer).unwrap();
    assert!(newer.schema.is_newer());
    assert_eq!(newer.id, "standard");
    assert_eq!(newer.lut3d.data, data);

    let bad_size = ok.replace(r#""size": 65"#, r#""size": 33"#);
    assert_eq!(
        ColorProfile::from_json(&bad_size).unwrap_err(),
        Error::LutSize
    );
    let bad_encoding = ok.replace(r#""encoding": "srgb16""#, r#""encoding": "linear""#);
    assert_eq!(
        ColorProfile::from_json(&bad_encoding).unwrap_err(),
        Error::LutEncoding
    );

    let decreasing = r#"{
      "id": "standard",
      "schema": 1,
      "bins": 2,
      "tone": [2, 1],
      "matrix": [[1, 0, 0, 1], [1, 0, 0, 1]],
      "lut3d": { "size": 65, "encoding": "srgb16", "data": "AA" }
    }"#
    .replacen("AA", &data, 1);
    assert_eq!(
        ColorProfile::from_json(&decreasing).unwrap_err(),
        Error::Shape
    );
}

#[test]
fn color_profile_rejects_tone_or_cube_outside_u16() {
    let samples = 65 * 65 * 65;
    let cube = srgb16_cube(samples);
    let short = srgb16_cube(samples - 1);
    let wide = cube.replacen("0", "65536", 1);
    let cases = [
        ("tone 65535", "65535", cube.as_str(), true),
        ("tone 65536", "65536", cube.as_str(), false),
        ("tone below 0", "-1", cube.as_str(), false),
        ("cube short by one sample", "0", short.as_str(), false),
        ("channel 65536", "0", wide.as_str(), false),
    ];
    for (label, tone, data, accept) in cases {
        let json = format!(
            r#"{{"id":"standard","schema":1,"bins":1,"tone":[{tone}],"matrix":[[1,0,0,1]],"lut3d":{{"size":65,"encoding":"srgb16","data":"{data}"}}}}"#
        );
        let parsed = ColorProfile::from_json(&json);
        if accept {
            let profile = parsed.unwrap();
            assert_eq!(profile.tone, vec![tone.parse::<f64>().unwrap()], "{label}");
            assert_eq!(
                ColorProfile::from_json(&profile.to_json().unwrap()).unwrap(),
                profile,
                "{label}"
            );
        } else {
            assert_eq!(parsed.unwrap_err(), Error::Shape, "{label}");
        }
    }
}

#[test]
fn sidecar_label_and_crop_match_the_spec() {
    for (n,expected) in [(-1,None),(0,Some(0)),(9,Some(9)),(10,None)] {
        assert_eq!(Label::new(n).ok().map(Label::value),expected);
    }
    let crop = Crop::parse("1,2,3,4,0.5").unwrap();
    assert_eq!(
        (crop.x, crop.y, crop.w, crop.h, crop.angle),
        (1.0, 2.0, 3.0, 4.0, 0.5)
    );
    assert_eq!(Crop::parse("1,2,3,4"), Err(Error::Shape));
}
