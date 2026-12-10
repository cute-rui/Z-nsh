use std::collections::BTreeMap;

use serde_json::Value;

use crate::error::Error;
use crate::json::{self, Object};

const KEYS: &[&str] = &[
    "exposure",
    "contrast",
    "highlights",
    "shadows",
    "whitePoint",
    "blackPoint",
    "curve",
    "wb",
    "hue",
    "saturation",
    "lch",
    "sharpen",
    "nr",
    "lens",
    "local",
    "luts",
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Exposure(f64);

impl Exposure {
    pub const MIN: f64 = -5.0;
    pub const MAX: f64 = 5.0;

    pub fn new(value: f64) -> Result<Self, Error> {
        if value.is_finite() && (Self::MIN..=Self::MAX).contains(&value) {
            Ok(Self(value))
        } else {
            Err(Error::Exposure)
        }
    }

    pub fn value(self) -> f64 {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Percent100(f64);

impl Percent100 {
    pub const MIN: f64 = -100.0;
    pub const MAX: f64 = 100.0;

    pub fn new(value: f64) -> Result<Self, Error> {
        if value.is_finite() && (Self::MIN..=Self::MAX).contains(&value) {
            Ok(Self(value))
        } else {
            Err(Error::Range)
        }
    }

    pub fn value(self) -> f64 {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Unit100(f64);

impl Unit100 {
    pub const MIN: f64 = 0.0;
    pub const MAX: f64 = 100.0;

    pub fn new(value: f64) -> Result<Self, Error> {
        if value.is_finite() && (Self::MIN..=Self::MAX).contains(&value) {
            Ok(Self(value))
        } else {
            Err(Error::Range)
        }
    }

    pub fn value(self) -> f64 {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CurvePoint {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WhiteBalance {
    pub mode: Option<String>,
    pub temp: Option<f64>,
    pub tint: Option<f64>,
    pub gains: Option<[f64; 3]>,
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LchBand {
    pub h: f64,
    pub m: f64,
    pub c: f64,
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Sharpen {
    pub amount: Option<f64>,
    pub radius: Option<f64>,
    pub threshold: Option<f64>,
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NoiseReduction {
    pub method: Option<String>,
    pub mode: Option<String>,
    pub luma: Option<f64>,
    pub chroma: Option<f64>,
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Lens {
    pub vignette: Option<f64>,
    pub distortion: Option<f64>,
    pub ca: Option<f64>,
    pub fisheye: Option<f64>,
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LocalAdjust {
    pub kind: String,
    pub geometry: Value,
    pub params: Value,
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LutMode {
    Rgb,
    Lab,
}

impl LutMode {
    pub fn as_str(self) -> &'static str {
        match self {
            LutMode::Rgb => "rgb",
            LutMode::Lab => "lab",
        }
    }

    fn parse(text: &str) -> Result<Self, Error> {
        match text {
            "rgb" => Ok(LutMode::Rgb),
            "lab" => Ok(LutMode::Lab),
            _ => Err(Error::Shape),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct UserLut {
    pub path: String,
    pub mode: LutMode,
    pub bypass: bool,
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Adjust {
    pub exposure: Option<Exposure>,
    pub contrast: Option<Percent100>,
    pub highlights: Option<Percent100>,
    pub shadows: Option<Percent100>,
    pub white_point: Option<Unit100>,
    pub black_point: Option<Unit100>,
    pub curve: Vec<CurvePoint>,
    pub wb: Option<WhiteBalance>,
    pub hue: Option<Percent100>,
    pub saturation: Option<Percent100>,
    pub lch: Vec<LchBand>,
    pub sharpen: Option<Sharpen>,
    pub nr: Option<NoiseReduction>,
    pub lens: Option<Lens>,
    pub local: Vec<LocalAdjust>,
    pub luts: Vec<UserLut>,
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdjustField {
    Exposure,
    Contrast,
    Highlights,
    Shadows,
    WhiteBalance,
    Saturation,
    Curve,
}

impl Adjust {
    pub fn from_json(text: &str) -> Result<Self, Error> {
        Self::from_map(json::parse_object(text)?)
    }

    pub fn to_json(&self) -> Result<String, Error> {
        json::to_text(&self.to_value()?)
    }

    pub fn copy_subset(&self, fields: &[AdjustField]) -> Adjust {
        let mut copy = Adjust::default();
        for field in fields {
            match field {
                AdjustField::Exposure => copy.exposure = self.exposure.clone(),
                AdjustField::Contrast => copy.contrast = self.contrast.clone(),
                AdjustField::Highlights => copy.highlights = self.highlights.clone(),
                AdjustField::Shadows => copy.shadows = self.shadows.clone(),
                AdjustField::WhiteBalance => copy.wb = self.wb.clone(),
                AdjustField::Saturation => copy.saturation = self.saturation.clone(),
                AdjustField::Curve => copy.curve = self.curve.clone(),
            }
        }
        copy
    }

    pub(crate) fn from_value(value: Value) -> Result<Self, Error> {
        match value {
            Value::Object(map) => Self::from_map(map),
            _ => Err(Error::Shape),
        }
    }

    fn from_map(mut map: Object) -> Result<Self, Error> {
        let adjust = Adjust {
            exposure: take_exposure(&mut map)?,
            contrast: take_percent(&mut map, "contrast")?,
            highlights: take_percent(&mut map, "highlights")?,
            shadows: take_percent(&mut map, "shadows")?,
            white_point: take_unit(&mut map, "whitePoint")?,
            black_point: take_unit(&mut map, "blackPoint")?,
            curve: match json::opt_array(&mut map, "curve")? {
                Some(items) => parse_curve(items)?,
                None => Vec::new(),
            },
            wb: match map.remove("wb") {
                None => None,
                Some(value) => Some(parse_wb(value)?),
            },
            hue: take_percent(&mut map, "hue")?,
            saturation: take_percent(&mut map, "saturation")?,
            lch: match json::opt_array(&mut map, "lch")? {
                Some(items) => {
                    let bands = parse_lch(items)?;
                    if bands.len() != 6 {
                        return Err(Error::Shape);
                    }
                    bands
                }
                None => Vec::new(),
            },
            sharpen: match map.remove("sharpen") {
                None => None,
                Some(value) => Some(parse_sharpen(value)?),
            },
            nr: match map.remove("nr") {
                None => None,
                Some(value) => Some(parse_nr(value)?),
            },
            lens: match map.remove("lens") {
                None => None,
                Some(value) => Some(parse_lens(value)?),
            },
            local: match json::opt_array(&mut map, "local")? {
                Some(items) => parse_local(items)?,
                None => Vec::new(),
            },
            luts: match json::opt_array(&mut map, "luts")? {
                Some(items) => parse_luts(items)?,
                None => Vec::new(),
            },
            extra: json::leftover(map),
        };
        adjust.check()?;
        Ok(adjust)
    }

    pub(crate) fn to_value(&self) -> Result<Value, Error> {
        self.check()?;
        let mut map = Object::new();
        if let Some(exposure) = self.exposure {
            map.insert("exposure".to_string(), json::f64_value(exposure.value())?);
        }
        put_percent(&mut map, "contrast", self.contrast)?;
        put_percent(&mut map, "highlights", self.highlights)?;
        put_percent(&mut map, "shadows", self.shadows)?;
        put_unit(&mut map, "whitePoint", self.white_point)?;
        put_unit(&mut map, "blackPoint", self.black_point)?;
        if !self.curve.is_empty() {
            let mut points = Vec::with_capacity(self.curve.len());
            for point in &self.curve {
                points.push(Value::Array(vec![
                    json::f64_value(point.x)?,
                    json::f64_value(point.y)?,
                ]));
            }
            map.insert("curve".to_string(), Value::Array(points));
        }
        if let Some(wb) = &self.wb {
            map.insert("wb".to_string(), wb.to_value()?);
        }
        put_percent(&mut map, "hue", self.hue)?;
        put_percent(&mut map, "saturation", self.saturation)?;
        if !self.lch.is_empty() {
            let mut bands = Vec::with_capacity(self.lch.len());
            for band in &self.lch {
                let mut item = Object::new();
                item.insert("h".to_string(), json::f64_value(band.h)?);
                item.insert("m".to_string(), json::f64_value(band.m)?);
                item.insert("c".to_string(), json::f64_value(band.c)?);
                UnknownKeys::put(&mut item, &band.extra, &["h", "m", "c"]);
                bands.push(Value::Object(item));
            }
            map.insert("lch".to_string(), Value::Array(bands));
        }
        if let Some(sharpen) = &self.sharpen {
            map.insert("sharpen".to_string(), sharpen.to_value()?);
        }
        if let Some(nr) = &self.nr {
            map.insert("nr".to_string(), nr.to_value()?);
        }
        if let Some(lens) = &self.lens {
            map.insert("lens".to_string(), lens.to_value()?);
        }
        if !self.local.is_empty() {
            let mut items = Vec::with_capacity(self.local.len());
            for item in &self.local {
                let mut object = Object::new();
                object.insert("type".to_string(), Value::String(item.kind.clone()));
                object.insert("geometry".to_string(), item.geometry.clone());
                object.insert("params".to_string(), item.params.clone());
                UnknownKeys::put(&mut object, &item.extra, &["type", "geometry", "params"]);
                items.push(Value::Object(object));
            }
            map.insert("local".to_string(), Value::Array(items));
        }
        if !self.luts.is_empty() {
            let mut items = Vec::with_capacity(self.luts.len());
            for lut in &self.luts {
                let mut object = Object::new();
                object.insert("path".to_string(), Value::String(lut.path.clone()));
                object.insert(
                    "mode".to_string(),
                    Value::String(lut.mode.as_str().to_string()),
                );
                object.insert("bypass".to_string(), Value::Bool(lut.bypass));
                UnknownKeys::put(&mut object, &lut.extra, &["path", "mode", "bypass"]);
                items.push(Value::Object(object));
            }
            map.insert("luts".to_string(), Value::Array(items));
        }
        json::put_extra(&mut map, &self.extra, KEYS);
        Ok(Value::Object(map))
    }

    fn check(&self) -> Result<(), Error> {
        if self.curve.len() > 16 {
            return Err(Error::Shape);
        }
        let mut previous_x: Option<f64> = None;
        for point in &self.curve {
            if !point.x.is_finite() || !point.y.is_finite() {
                return Err(Error::Shape);
            }
            if let Some(previous) = previous_x {
                if point.x < previous {
                    return Err(Error::Shape);
                }
            }
            previous_x = Some(point.x);
        }
        if !self.lch.is_empty() && self.lch.len() != 6 {
            return Err(Error::Shape);
        }
        for band in &self.lch {
            if !band.h.is_finite() || !band.m.is_finite() || !band.c.is_finite() {
                return Err(Error::Shape);
            }
        }
        if let Some(wb) = &self.wb {
            wb.check()?;
        }
        if let Some(sharpen) = &self.sharpen {
            finite_opts(&[sharpen.amount, sharpen.radius, sharpen.threshold])?;
        }
        if let Some(nr) = &self.nr {
            finite_opts(&[nr.luma, nr.chroma])?;
        }
        if let Some(lens) = &self.lens {
            finite_opts(&[lens.vignette, lens.distortion, lens.ca, lens.fisheye])?;
        }
        Ok(())
    }
}

fn finite_opts(values: &[Option<f64>]) -> Result<(), Error> {
    for value in values.iter().flatten() {
        if !value.is_finite() {
            return Err(Error::Shape);
        }
    }
    Ok(())
}

fn take_number(map: &mut Object, key: &str) -> Result<Option<f64>, Error> {
    match map.remove(key) {
        None => Ok(None),
        Some(Value::Number(number)) => number.as_f64().ok_or(Error::Shape).map(Some),
        Some(_) => Err(Error::Shape),
    }
}

fn take_exposure(map: &mut Object) -> Result<Option<Exposure>, Error> {
    match take_number(map, "exposure")? {
        Some(value) => Ok(Some(Exposure::new(value)?)),
        None => Ok(None),
    }
}

fn take_percent(map: &mut Object, key: &str) -> Result<Option<Percent100>, Error> {
    match take_number(map, key)? {
        Some(value) => Ok(Some(Percent100::new(value)?)),
        None => Ok(None),
    }
}

fn take_unit(map: &mut Object, key: &str) -> Result<Option<Unit100>, Error> {
    match take_number(map, key)? {
        Some(value) => Ok(Some(Unit100::new(value)?)),
        None => Ok(None),
    }
}

fn put_percent(map: &mut Object, key: &str, value: Option<Percent100>) -> Result<(), Error> {
    if let Some(value) = value {
        map.insert(key.to_string(), json::f64_value(value.value())?);
    }
    Ok(())
}

fn put_unit(map: &mut Object, key: &str, value: Option<Unit100>) -> Result<(), Error> {
    if let Some(value) = value {
        map.insert(key.to_string(), json::f64_value(value.value())?);
    }
    Ok(())
}

fn parse_curve(items: Vec<Value>) -> Result<Vec<CurvePoint>, Error> {
    let mut points = Vec::with_capacity(items.len());
    for item in items {
        let Value::Array(pair) = item else {
            return Err(Error::Shape);
        };
        let Ok([x, y]) = <[Value; 2]>::try_from(pair) else {
            return Err(Error::Shape);
        };
        points.push(CurvePoint {
            x: json::finite_f64(x)?,
            y: json::finite_f64(y)?,
        });
    }
    Ok(points)
}

fn parse_wb(value: Value) -> Result<WhiteBalance, Error> {
    let mut map = match value {
        Value::Object(map) => map,
        _ => return Err(Error::Shape),
    };
    let wb = WhiteBalance {
        mode: json::opt_string(&mut map, "mode")?,
        temp: take_number(&mut map, "temp")?,
        tint: take_number(&mut map, "tint")?,
        gains: parse_gains(map.remove("gains"))?,
        extra: UnknownKeys::take(map),
    };
    wb.check()?;
    Ok(wb)
}

fn parse_gains(value: Option<Value>) -> Result<Option<[f64; 3]>, Error> {
    let Some(value) = value else {
        return Ok(None);
    };
    let Value::Array(items) = value else {
        return Err(Error::Shape);
    };
    let Ok([a, b, c]) = <[Value; 3]>::try_from(items) else {
        return Err(Error::Shape);
    };
    Ok(Some([
        json::finite_f64(a)?,
        json::finite_f64(b)?,
        json::finite_f64(c)?,
    ]))
}

impl WhiteBalance {
    fn check(&self) -> Result<(), Error> {
        finite_opts(&[self.temp, self.tint])?;
        if let Some(gains) = self.gains {
            if gains.iter().any(|value| !value.is_finite()) {
                return Err(Error::Shape);
            }
        }
        Ok(())
    }

    fn to_value(&self) -> Result<Value, Error> {
        self.check()?;
        let mut map = Object::new();
        if let Some(mode) = &self.mode {
            map.insert("mode".to_string(), Value::String(mode.clone()));
        }
        if let Some(temp) = self.temp {
            map.insert("temp".to_string(), json::f64_value(temp)?);
        }
        if let Some(tint) = self.tint {
            map.insert("tint".to_string(), json::f64_value(tint)?);
        }
        if let Some(gains) = self.gains {
            map.insert(
                "gains".to_string(),
                Value::Array(vec![
                    json::f64_value(gains[0])?,
                    json::f64_value(gains[1])?,
                    json::f64_value(gains[2])?,
                ]),
            );
        }
        UnknownKeys::put(&mut map, &self.extra, &["mode", "temp", "tint", "gains"]);
        Ok(Value::Object(map))
    }
}

fn parse_lch(items: Vec<Value>) -> Result<Vec<LchBand>, Error> {
    let mut bands = Vec::with_capacity(items.len());
    for item in items {
        let mut map = match item {
            Value::Object(map) => map,
            _ => return Err(Error::Shape),
        };
        let band = LchBand {
            h: json::finite_f64(json::req(&mut map, "h")?)?,
            m: json::finite_f64(json::req(&mut map, "m")?)?,
            c: json::finite_f64(json::req(&mut map, "c")?)?,
            extra: UnknownKeys::take(map),
        };
        bands.push(band);
    }
    Ok(bands)
}

fn optional_object(value: Value) -> Result<Object, Error> {
    match value {
        Value::Object(map) => Ok(map),
        _ => Err(Error::Shape),
    }
}

fn parse_sharpen(value: Value) -> Result<Sharpen, Error> {
    let mut map = optional_object(value)?;
    let sharpen = Sharpen {
        amount: take_number(&mut map, "amount")?,
        radius: take_number(&mut map, "radius")?,
        threshold: take_number(&mut map, "threshold")?,
        extra: UnknownKeys::take(map),
    };
    finite_opts(&[sharpen.amount, sharpen.radius, sharpen.threshold])?;
    Ok(sharpen)
}

impl Sharpen {
    fn to_value(&self) -> Result<Value, Error> {
        finite_opts(&[self.amount, self.radius, self.threshold])?;
        let mut map = Object::new();
        put_raw(&mut map, "amount", self.amount)?;
        put_raw(&mut map, "radius", self.radius)?;
        put_raw(&mut map, "threshold", self.threshold)?;
        UnknownKeys::put(&mut map, &self.extra, &["amount", "radius", "threshold"]);
        Ok(Value::Object(map))
    }
}

fn parse_nr(value: Value) -> Result<NoiseReduction, Error> {
    let mut map = optional_object(value)?;
    let nr = NoiseReduction {
        method: json::opt_string(&mut map, "method")?,
        mode: json::opt_string(&mut map, "mode")?,
        luma: take_number(&mut map, "luma")?,
        chroma: take_number(&mut map, "chroma")?,
        extra: UnknownKeys::take(map),
    };
    finite_opts(&[nr.luma, nr.chroma])?;
    Ok(nr)
}

impl NoiseReduction {
    fn to_value(&self) -> Result<Value, Error> {
        finite_opts(&[self.luma, self.chroma])?;
        let mut map = Object::new();
        if let Some(method) = &self.method {
            map.insert("method".to_string(), Value::String(method.clone()));
        }
        if let Some(mode) = &self.mode {
            map.insert("mode".to_string(), Value::String(mode.clone()));
        }
        put_raw(&mut map, "luma", self.luma)?;
        put_raw(&mut map, "chroma", self.chroma)?;
        UnknownKeys::put(&mut map, &self.extra, &["method", "mode", "luma", "chroma"]);
        Ok(Value::Object(map))
    }
}

fn parse_lens(value: Value) -> Result<Lens, Error> {
    let mut map = optional_object(value)?;
    let lens = Lens {
        vignette: take_number(&mut map, "vignette")?,
        distortion: take_number(&mut map, "distortion")?,
        ca: take_number(&mut map, "ca")?,
        fisheye: take_number(&mut map, "fisheye")?,
        extra: UnknownKeys::take(map),
    };
    finite_opts(&[lens.vignette, lens.distortion, lens.ca, lens.fisheye])?;
    Ok(lens)
}

impl Lens {
    fn to_value(&self) -> Result<Value, Error> {
        finite_opts(&[self.vignette, self.distortion, self.ca, self.fisheye])?;
        let mut map = Object::new();
        put_raw(&mut map, "vignette", self.vignette)?;
        put_raw(&mut map, "distortion", self.distortion)?;
        put_raw(&mut map, "ca", self.ca)?;
        put_raw(&mut map, "fisheye", self.fisheye)?;
        UnknownKeys::put(
            &mut map,
            &self.extra,
            &["vignette", "distortion", "ca", "fisheye"],
        );
        Ok(Value::Object(map))
    }
}

fn put_raw(map: &mut Object, key: &str, value: Option<f64>) -> Result<(), Error> {
    if let Some(value) = value {
        map.insert(key.to_string(), json::f64_value(value)?);
    }
    Ok(())
}

fn parse_local(items: Vec<Value>) -> Result<Vec<LocalAdjust>, Error> {
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let mut map = optional_object(item)?;
        out.push(LocalAdjust {
            kind: json::req_string(&mut map, "type")?,
            geometry: json::req(&mut map, "geometry")?,
            params: json::req(&mut map, "params")?,
            extra: UnknownKeys::take(map),
        });
    }
    Ok(out)
}

fn parse_luts(items: Vec<Value>) -> Result<Vec<UserLut>, Error> {
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let mut map = optional_object(item)?;
        out.push(UserLut {
            path: json::req_string(&mut map, "path")?,
            mode: LutMode::parse(&json::req_string(&mut map, "mode")?)?,
            bypass: json::req_bool(&mut map, "bypass")?,
            extra: UnknownKeys::take(map),
        });
    }
    Ok(out)
}

struct UnknownKeys;

impl UnknownKeys {
    fn take(map: Object) -> BTreeMap<String, Value> {
        json::leftover(map)
    }

    fn put(map: &mut Object, extra: &BTreeMap<String, Value>, known: &[&str]) {
        json::put_extra(map, extra, known);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn unknown_keys_inside_wb_and_sharpen_round_trip() {
        let adjust = Adjust::from_json(
            r#"{
                "exposure": 0.3,
                "wb": { "mode": "custom", "temp": 5200, "vendor": "keep-wb" },
                "sharpen": {
                    "amount": 40,
                    "radius": 1.2,
                    "threshold": 4,
                    "vendor": "keep-sharpen"
                }
            }"#,
        )
        .expect("parse");
        let again = Adjust::from_json(&adjust.to_json().expect("write")).expect("reread");
        let wb = again.wb.expect("wb");
        assert_eq!(wb.mode.as_deref(), Some("custom"));
        assert_eq!(wb.temp, Some(5200.0));
        assert_eq!(
            wb.extra.get("vendor").and_then(Value::as_str),
            Some("keep-wb")
        );
        let sharpen = again.sharpen.expect("sharpen");
        assert_eq!(sharpen.amount, Some(40.0));
        assert_eq!(sharpen.radius, Some(1.2));
        assert_eq!(sharpen.threshold, Some(4.0));
        assert_eq!(
            sharpen.extra.get("vendor").and_then(Value::as_str),
            Some("keep-sharpen")
        );
        assert_eq!(again.exposure.map(Exposure::value), Some(0.3));
    }

    #[test]
    fn copy_subset_copies_named_fields_only() {
        let source = Adjust {
            exposure: Some(Exposure::new(0.4).expect("exposure")),
            contrast: Some(Percent100::new(15.0).expect("contrast")),
            saturation: Some(Percent100::new(-20.0).expect("saturation")),
            ..Adjust::default()
        };
        let copied = source.copy_subset(&[AdjustField::Exposure, AdjustField::Contrast]);
        assert_eq!(
            copied,
            Adjust {
                exposure: source.exposure,
                contrast: source.contrast,
                ..Adjust::default()
            }
        );
        assert_eq!(source.copy_subset(&[]), Adjust::default());
    }
}
