use std::collections::BTreeMap;

use serde_json::{Map, Number, Value};

use crate::error::Error;

pub(crate) type Object = Map<String, Value>;

pub(crate) fn parse_document(text: &str) -> Result<Value, Error> {
    serde_json::from_str(text).map_err(|_| Error::Json)
}

pub(crate) fn parse_object(text: &str) -> Result<Object, Error> {
    match parse_document(text)? {
        Value::Object(map) => Ok(map),
        _ => Err(Error::Json),
    }
}

pub(crate) fn integer(value: &Value) -> Result<i64, Error> {
    match value {
        Value::Number(number) if number.is_i64() || number.is_u64() => {
            number.as_i64().ok_or(Error::Shape)
        }
        _ => Err(Error::Shape),
    }
}

pub(crate) fn finite_f64(value: Value) -> Result<f64, Error> {
    match value {
        Value::Number(number) => {
            let parsed = number.as_f64().ok_or(Error::Shape)?;
            if parsed.is_finite() {
                Ok(parsed)
            } else {
                Err(Error::Shape)
            }
        }
        _ => Err(Error::Shape),
    }
}

pub(crate) fn opt_string(map: &mut Object, key: &str) -> Result<Option<String>, Error> {
    match map.remove(key) {
        None => Ok(None),
        Some(Value::String(text)) => Ok(Some(text)),
        Some(_) => Err(Error::Shape),
    }
}

pub(crate) fn req_string(map: &mut Object, key: &str) -> Result<String, Error> {
    opt_string(map, key)?.ok_or(Error::Shape)
}

pub(crate) fn opt_bool(map: &mut Object, key: &str) -> Result<Option<bool>, Error> {
    match map.remove(key) {
        None => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(value)),
        Some(_) => Err(Error::Shape),
    }
}

pub(crate) fn req_bool(map: &mut Object, key: &str) -> Result<bool, Error> {
    opt_bool(map, key)?.ok_or(Error::Shape)
}

pub(crate) fn req(map: &mut Object, key: &str) -> Result<Value, Error> {
    map.remove(key).ok_or(Error::Shape)
}

pub(crate) fn opt_array(map: &mut Object, key: &str) -> Result<Option<Vec<Value>>, Error> {
    match map.remove(key) {
        None => Ok(None),
        Some(Value::Array(items)) => Ok(Some(items)),
        Some(_) => Err(Error::Shape),
    }
}

pub(crate) fn leftover(map: Object) -> BTreeMap<String, Value> {
    map.into_iter().collect()
}

pub(crate) fn put_extra(map: &mut Object, extra: &BTreeMap<String, Value>, known: &[&str]) {
    for (key, value) in extra {
        if !known.contains(&key.as_str()) {
            map.insert(key.clone(), value.clone());
        }
    }
}

pub(crate) fn f64_value(value: f64) -> Result<Value, Error> {
    Number::from_f64(value)
        .map(Value::Number)
        .ok_or(Error::Shape)
}

pub(crate) fn to_text(value: &Value) -> Result<String, Error> {
    serde_json::to_string(value).map_err(|_| Error::Json)
}
