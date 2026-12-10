use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::error::Error;
use crate::json::{self, Object};
use crate::schema::SchemaVersion;

pub const LUT_SIZE: u32 = 65;
pub const LUT_ENCODING: &str = "srgb16";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LutEncoding {
    Srgb16,
}

impl LutEncoding {
    pub fn as_str(self) -> &'static str {
        match self {
            LutEncoding::Srgb16 => LUT_ENCODING,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lut3d {
    pub encoding: LutEncoding,
    pub data: String,
}

impl Lut3d {
    pub fn size(&self) -> u32 {
        LUT_SIZE
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ColorProfile {
    pub id: String,
    pub schema: SchemaVersion,
    pub bins: usize,
    pub tone: Vec<f64>,
    pub matrix: Vec<[f64; 4]>,
    pub lut3d: Lut3d,
    frozen: bool,
}

impl ColorProfile {
    pub fn from_json(text: &str) -> Result<Self, Error> {
        let mut map = json::parse_object(text)?;
        let profile = ColorProfile {
            id: json::req_string(&mut map, "id")?,
            schema: SchemaVersion::from_json(json::req(&mut map, "schema")?)?,
            bins: parse_bins(&json::req(&mut map, "bins")?)?,
            tone: parse_tone(json::req(&mut map, "tone")?)?,
            matrix: parse_matrix(json::req(&mut map, "matrix")?)?,
            lut3d: parse_lut(json::req(&mut map, "lut3d")?)?,
            frozen: false,
        };
        profile.check()?;
        Ok(profile)
    }

    pub fn freeze(&mut self) {
        self.frozen = true;
    }

    pub fn is_frozen(&self) -> bool {
        self.frozen
    }

    pub fn to_json(&self) -> Result<String, Error> {
        if self.frozen {
            return Err(Error::Shape);
        }
        self.check()?;
        let mut map = Object::new();
        map.insert("id".to_string(), Value::String(self.id.clone()));
        map.insert("schema".to_string(), self.schema.to_json());
        let bins = u64::try_from(self.bins).map_err(|_| Error::Shape)?;
        map.insert("bins".to_string(), Value::Number(bins.into()));
        let mut tone = Vec::with_capacity(self.tone.len());
        for sample in &self.tone {
            tone.push(json::f64_value(*sample)?);
        }
        map.insert("tone".to_string(), Value::Array(tone));
        let mut matrix = Vec::with_capacity(self.matrix.len());
        for row in &self.matrix {
            matrix.push(Value::Array(vec![
                json::f64_value(row[0])?,
                json::f64_value(row[1])?,
                json::f64_value(row[2])?,
                json::f64_value(row[3])?,
            ]));
        }
        map.insert("matrix".to_string(), Value::Array(matrix));
        let mut lut = Object::new();
        lut.insert(
            "size".to_string(),
            Value::Number(serde_json::Number::from(LUT_SIZE)),
        );
        lut.insert(
            "encoding".to_string(),
            Value::String(self.lut3d.encoding.as_str().to_string()),
        );
        lut.insert("data".to_string(), Value::String(self.lut3d.data.clone()));
        map.insert("lut3d".to_string(), Value::Object(lut));
        json::to_text(&Value::Object(map))
    }

    fn check(&self) -> Result<(), Error> {
        if self.tone.len() != self.bins || self.matrix.len() != self.bins {
            return Err(Error::Shape);
        }
        let mut previous: Option<f64> = None;
        for sample in &self.tone {
            if !sample.is_finite() {
                return Err(Error::Shape);
            }
            if !(0.0..=65535.0).contains(sample) {
                return Err(Error::Shape);
            }
            if let Some(previous) = previous {
                if *sample < previous {
                    return Err(Error::Shape);
                }
            }
            previous = Some(*sample);
        }
        for row in &self.matrix {
            if row.iter().any(|value| !value.is_finite()) {
                return Err(Error::Shape);
            }
        }
        check_srgb16_cube(&self.lut3d.data)
    }
}

fn check_srgb16_cube(data: &str) -> Result<(), Error> {
    let mut samples = 0usize;
    let mut channel = 0usize;
    for part in data.split(',') {
        if part.parse::<u16>().is_err() {
            return Err(Error::Shape);
        }
        channel += 1;
        if channel == 3 {
            samples += 1;
            channel = 0;
        }
    }
    if channel != 0 || samples != (LUT_SIZE as usize).pow(3) {
        return Err(Error::Shape);
    }
    Ok(())
}

fn parse_bins(value: &Value) -> Result<usize, Error> {
    let number = json::integer(value)?;
    if number < 0 {
        return Err(Error::Shape);
    }
    usize::try_from(number).map_err(|_| Error::Shape)
}

fn parse_tone(value: Value) -> Result<Vec<f64>, Error> {
    let Value::Array(items) = value else {
        return Err(Error::Shape);
    };
    let mut tone = Vec::with_capacity(items.len());
    for item in items {
        tone.push(json::finite_f64(item)?);
    }
    Ok(tone)
}

fn parse_matrix(value: Value) -> Result<Vec<[f64; 4]>, Error> {
    let Value::Array(rows) = value else {
        return Err(Error::Shape);
    };
    let mut matrix = Vec::with_capacity(rows.len());
    for row in rows {
        let Value::Array(items) = row else {
            return Err(Error::Shape);
        };
        let Ok([a, b, c, d]) = <[Value; 4]>::try_from(items) else {
            return Err(Error::Shape);
        };
        matrix.push([
            json::finite_f64(a)?,
            json::finite_f64(b)?,
            json::finite_f64(c)?,
            json::finite_f64(d)?,
        ]);
    }
    Ok(matrix)
}

fn parse_lut(value: Value) -> Result<Lut3d, Error> {
    let mut map = match value {
        Value::Object(map) => map,
        _ => return Err(Error::Shape),
    };
    let size = json::req(&mut map, "size")?;
    match json::integer(&size) {
        Ok(65) => {}
        _ => return Err(Error::LutSize),
    }
    let encoding = json::req(&mut map, "encoding")?;
    let Value::String(encoding) = encoding else {
        return Err(Error::LutEncoding);
    };
    if encoding != LUT_ENCODING {
        return Err(Error::LutEncoding);
    }
    let data = json::req_string(&mut map, "data")?;
    Ok(Lut3d {
        encoding: LutEncoding::Srgb16,
        data,
    })
}

pub fn profile_file(dir: &Path, id: &str, revision: u32) -> Result<PathBuf, Error> {
    if id.is_empty() || revision == 0 {
        return Err(Error::Shape);
    }
    Ok(dir.join(format!("{id}.r{revision}.json")))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::error::Error;

    use super::{profile_file, ColorProfile, LUT_SIZE};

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
    fn frozen_profile_is_not_written() {
        let data = srgb16_cube((LUT_SIZE as usize).pow(3));
        let text = format!(
            r#"{{"id":"standard","schema":1,"bins":1,"tone":[0],"matrix":[[1,0,0,1]],"lut3d":{{"size":{size},"encoding":"srgb16","data":"{data}"}}}}"#,
            size = LUT_SIZE,
        );
        let mut profile = ColorProfile::from_json(&text).unwrap();
        assert!(!profile.is_frozen());
        let written = profile.to_json().unwrap();
        profile.freeze();
        assert!(profile.is_frozen());
        assert_eq!(profile.to_json(), Err(Error::Shape));
        assert!(!ColorProfile::from_json(&written).unwrap().is_frozen());
    }

    #[test]
    fn each_profile_revision_keeps_its_own_file() {
        let dir = Path::new("color-profiles");
        assert_eq!(profile_file(dir, "", 1), Err(Error::Shape));
        assert_eq!(profile_file(dir, "standard", 0), Err(Error::Shape));
        let first = profile_file(dir, "standard", 1).unwrap();
        let second = profile_file(dir, "standard", 2).unwrap();
        assert_eq!(first, dir.join("standard.r1.json"));
        assert_eq!(second, dir.join("standard.r2.json"));
        assert_ne!(first, second);
    }
}
