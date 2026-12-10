use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use crate::adjust::Adjust;
use crate::error::Error;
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

    use super::nxs_path;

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
}
