use std::collections::BTreeMap;

use serde_json::Value;

use crate::adjust::Adjust;
use crate::error::Error;
use crate::json::{self, Object};
use crate::schema::SchemaVersion;

const KEYS: &[&str] = &["schema", "name", "styleId", "adjust", "createdAt"];

#[derive(Debug, Clone, PartialEq)]
pub struct Nxa {
    pub schema: SchemaVersion,
    pub name: String,
    pub style_id: Option<String>,
    pub adjust: Option<Adjust>,
    pub created_at: Option<String>,
    pub extra: BTreeMap<String, Value>,
}

impl Nxa {
    pub fn from_json(text: &str) -> Result<Self, Error> {
        let mut map = json::parse_object(text)?;
        Ok(Nxa {
            schema: SchemaVersion::from_json(json::req(&mut map, "schema")?)?,
            name: json::req_string(&mut map, "name")?,
            style_id: json::opt_string(&mut map, "styleId")?,
            adjust: match map.remove("adjust") {
                None => None,
                Some(value) => Some(Adjust::from_value(value)?),
            },
            created_at: json::opt_string(&mut map, "createdAt")?,
            extra: json::leftover(map),
        })
    }

    pub fn to_json(&self) -> Result<String, Error> {
        let mut map = Object::new();
        map.insert("schema".to_string(), self.schema.to_json());
        map.insert("name".to_string(), Value::String(self.name.clone()));
        if let Some(style_id) = &self.style_id {
            map.insert("styleId".to_string(), Value::String(style_id.clone()));
        }
        if let Some(adjust) = &self.adjust {
            map.insert("adjust".to_string(), adjust.to_value()?);
        }
        if let Some(created_at) = &self.created_at {
            map.insert("createdAt".to_string(), Value::String(created_at.clone()));
        }
        json::put_extra(&mut map, &self.extra, KEYS);
        json::to_text(&Value::Object(map))
    }
}
