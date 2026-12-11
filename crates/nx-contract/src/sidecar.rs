use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::adjust::Adjust;
use crate::error::Error;
use crate::json::{self, Object};
use crate::schema::SchemaVersion;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rating(u8);

impl Rating {
    pub fn new(value: i64) -> Result<Self, Error> {
        if (0..=5).contains(&value) {
            Ok(Self(value as u8))
        } else {
            Err(Error::Rating)
        }
    }

    pub fn value(self) -> u8 {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Label {
    Red,
    Yellow,
    Green,
    Blue,
    Purple,
}

impl Label {
    pub fn parse(text: &str) -> Result<Self, Error> {
        match text {
            "red" => Ok(Label::Red),
            "yellow" => Ok(Label::Yellow),
            "green" => Ok(Label::Green),
            "blue" => Ok(Label::Blue),
            "purple" => Ok(Label::Purple),
            _ => Err(Error::Shape),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Label::Red => "red",
            Label::Yellow => "yellow",
            Label::Green => "green",
            Label::Blue => "blue",
            Label::Purple => "purple",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Orientation {
    Horizontal,
    Rotate90,
    Rotate180,
    Rotate270,
    FlipHorizontal,
    FlipVertical,
}

impl Orientation {
    pub const KEY: &str = "orientation";

    pub fn parse(text: &str) -> Result<Self, Error> {
        match text {
            "Horizontal" => Ok(Orientation::Horizontal),
            "Rotate90" => Ok(Orientation::Rotate90),
            "Rotate180" => Ok(Orientation::Rotate180),
            "Rotate270" => Ok(Orientation::Rotate270),
            "FlipHorizontal" => Ok(Orientation::FlipHorizontal),
            "FlipVertical" => Ok(Orientation::FlipVertical),
            _ => Err(Error::Shape),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Orientation::Horizontal => "Horizontal",
            Orientation::Rotate90 => "Rotate90",
            Orientation::Rotate180 => "Rotate180",
            Orientation::Rotate270 => "Rotate270",
            Orientation::FlipHorizontal => "FlipHorizontal",
            Orientation::FlipVertical => "FlipVertical",
        }
    }

    pub fn from_json(text: &str) -> Result<Self, Error> {
        let mut map = json::parse_object(text)?;
        match map.remove(Self::KEY) {
            None => Ok(Orientation::Horizontal),
            Some(Value::String(value)) => Orientation::parse(&value),
            Some(_) => Err(Error::Shape),
        }
    }

    pub fn to_json(self) -> Result<String, Error> {
        let mut map = Object::new();
        map.insert(Self::KEY.to_string(), Value::String(self.as_str().to_string()));
        json::to_text(&Value::Object(map))
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Crop {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub angle: f64,
}

impl Crop {
    pub fn parse(text: &str) -> Result<Self, Error> {
        let parts: Vec<&str> = text.split(',').collect();
        let Ok([x, y, w, h, angle]) = <[&str; 5]>::try_from(parts) else {
            return Err(Error::Shape);
        };
        Ok(Crop {
            x: parse_coord(x)?,
            y: parse_coord(y)?,
            w: parse_coord(w)?,
            h: parse_coord(h)?,
            angle: parse_coord(angle)?,
        })
    }

    pub fn inscribed(
        image_w: u32,
        image_h: u32,
        ratio_num: u32,
        ratio_den: u32,
    ) -> Result<Self, Error> {
        if image_w == 0 || image_h == 0 || ratio_den == 0 {
            return Err(Error::Shape);
        }
        let (unit_w, unit_h) = reduce_ratio(ratio_num, ratio_den);
        let scale = if unit_w == 0 {
            image_h / unit_h
        } else {
            (image_w / unit_w).min(image_h / unit_h)
        };
        let w = scale * unit_w;
        let h = scale * unit_h;
        Ok(Crop {
            x: ((image_w - w) / 2) as f64,
            y: ((image_h - h) / 2) as f64,
            w: w as f64,
            h: h as f64,
            angle: 0.0,
        })
    }

    pub fn reset() -> Self {
        Crop {
            x: 0.0,
            y: 0.0,
            w: 0.0,
            h: 0.0,
            angle: 0.0,
        }
    }
}

impl fmt::Display for Crop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{},{},{},{},{}",
            self.x, self.y, self.w, self.h, self.angle
        )
    }
}

fn reduce_ratio(num: u32, den: u32) -> (u32, u32) {
    let divisor = gcd(num, den);
    (num / divisor, den / divisor)
}

fn gcd(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        let next = a % b;
        a = b;
        b = next;
    }
    a
}

fn parse_coord(text: &str) -> Result<f64, Error> {
    let parsed: f64 = text.trim().parse().map_err(|_| Error::Shape)?;
    if parsed.is_finite() {
        Ok(parsed)
    } else {
        Err(Error::Shape)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gps {
    latitude: i32,
    longitude: i32,
}

impl Gps {
    pub const KEY: &str = "gps";

    pub fn new(latitude: i64, longitude: i64) -> Result<Self, Error> {
        if !(-90_000_000..=90_000_000).contains(&latitude)
            || !(-180_000_000..=180_000_000).contains(&longitude)
        {
            return Err(Error::Range);
        }
        Ok(Self {
            latitude: latitude as i32,
            longitude: longitude as i32,
        })
    }

    pub fn latitude(self) -> i32 {
        self.latitude
    }

    pub fn longitude(self) -> i32 {
        self.longitude
    }

    pub fn parse(text: &str) -> Result<Self, Error> {
        let Some((latitude, longitude)) = text.split_once(',') else {
            return Err(Error::Shape);
        };
        let latitude = latitude.trim().parse().map_err(|_| Error::Shape)?;
        let longitude = longitude.trim().parse().map_err(|_| Error::Shape)?;
        Self::new(latitude, longitude)
    }
}

impl fmt::Display for Gps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{},{}", self.latitude, self.longitude)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptureTime(u64);

impl CaptureTime {
    pub const KEY: &str = "captureTime";

    pub fn new(seconds: u64) -> Self {
        Self(seconds)
    }

    pub fn seconds(self) -> u64 {
        self.0
    }

    pub fn parse(text: &str) -> Result<Self, Error> {
        let seconds = text.trim().parse().map_err(|_| Error::Shape)?;
        Ok(Self::new(seconds))
    }
}

impl fmt::Display for CaptureTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Sidecar {
    pub schema: SchemaVersion,
    pub editor: String,
    pub style_id: Option<String>,
    pub adjust: Option<Adjust>,
    pub crop: Option<Crop>,
    pub rating: Option<Rating>,
    pub label: Option<Label>,
    pub protect: Option<bool>,
    pub subject: Vec<String>,
    pub rights: Option<String>,
    pub headline: Option<String>,
    pub caption: Option<String>,
    pub author: Option<String>,
    pub extra: BTreeMap<String, String>,
}

impl Sidecar {
    pub fn gps(&self) -> Result<Option<Gps>, Error> {
        match self.extra.get(Gps::KEY) {
            None => Ok(None),
            Some(text) => Gps::parse(text).map(Some),
        }
    }

    pub fn capture_time(&self) -> Result<Option<CaptureTime>, Error> {
        match self.extra.get(CaptureTime::KEY) {
            None => Ok(None),
            Some(text) => CaptureTime::parse(text).map(Some),
        }
    }
}

pub fn nxs_path(image: &Path) -> PathBuf {
    image.with_extension("nxs")
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{nxs_path, Crop, Orientation};
    use crate::error::Error;

    #[test]
    fn jpg_and_jpeg_end_in_img_nxs() {
        let cases = [
            ("C:/roll/img.JPG", "C:/roll/img.nxs"),
            ("img.jpeg", "img.nxs"),
        ];
        for (image, sidecar) in cases {
            assert_eq!(nxs_path(Path::new(image)), PathBuf::from(sidecar), "{image}");
        }
    }

    #[test]
    fn inscribed_crop_matches_ratio_and_reset_clears() {
        let crop = Crop::inscribed(4, 2, 1, 1).unwrap();
        assert_eq!((crop.x, crop.y, crop.w, crop.h, crop.angle), (1.0, 0.0, 2.0, 2.0, 0.0));
        assert_eq!(Crop::inscribed(4, 2, 1, 0), Err(Error::Shape));
        assert_eq!(Crop::inscribed(0, 2, 1, 1), Err(Error::Shape));
        let reset = Crop::reset();
        assert_eq!((reset.x, reset.y, reset.w, reset.h, reset.angle), (0.0, 0.0, 0.0, 0.0, 0.0));
    }

    #[test]
    fn orientation_json_missing_rotate90_and_unknown() {
        assert_eq!(Orientation::from_json("{}").unwrap(), Orientation::Horizontal);
        let stored = Orientation::Rotate90.to_json().unwrap();
        assert_eq!(stored, r#"{"orientation":"Rotate90"}"#);
        assert_eq!(Orientation::from_json(&stored).unwrap(), Orientation::Rotate90);
        assert_eq!(
            Orientation::from_json(r#"{"orientation":"nope"}"#),
            Err(Error::Shape)
        );
    }
}
