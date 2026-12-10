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

#[derive(Debug, Clone, PartialEq)]
pub struct Applied {
    pub current: Nxa,
    pub previous: Nxa,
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

    pub fn is_read_only(&self) -> bool {
        self.schema.is_newer()
    }

    pub fn to_json(&self) -> Result<String, Error> {
        if self.is_read_only() {
            return Err(Error::Schema);
        }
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

    pub fn apply_over(&self, incoming: &Nxa) -> Result<Applied, Error> {
        if incoming.is_read_only() {
            return Err(Error::Schema);
        }
        Ok(Applied {
            current: incoming.clone(),
            previous: self.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::Nxa;
    use crate::Error;

    #[test]
    fn nxa_schema_one_writes_and_two_is_read_only() {
        let cases = [(1u32, false), (2, true)];
        for (schema, read_only) in cases {
            let text = format!(r#"{{"schema":{schema},"name":"n"}}"#);
            let doc = Nxa::from_json(&text).expect("load");
            assert_eq!(doc.schema.value(), schema);
            assert_eq!(doc.is_read_only(), read_only, "schema={schema}");
            if read_only {
                assert_eq!(doc.to_json(), Err(Error::Schema));
            } else {
                let again = Nxa::from_json(&doc.to_json().expect("write")).expect("reread");
                assert_eq!(again, doc);
            }
        }
    }

    #[test]
    fn apply_over_keeps_previous_and_rejects_schema_two() {
        let current = Nxa::from_json(
            r#"{"schema":1,"name":"held","adjust":{"exposure":0.3}}"#,
        )
        .expect("current");
        let cases = [(1u32, true), (2, false)];
        for (schema, replaces) in cases {
            let incoming = Nxa::from_json(&format!(
                r#"{{"schema":{schema},"name":"next","adjust":{{"exposure":1.0}}}}"#
            ))
            .expect("incoming");
            let result = current.apply_over(&incoming);
            if replaces {
                let applied = result.expect("apply");
                assert_eq!(applied.current, incoming);
                assert_eq!(applied.previous, current);
                assert_eq!(
                    applied
                        .previous
                        .adjust
                        .as_ref()
                        .and_then(|adjust| adjust.exposure)
                        .map(|exposure| exposure.value()),
                    Some(0.3)
                );
            } else {
                assert_eq!(result, Err(Error::Schema));
            }
        }
    }
}
