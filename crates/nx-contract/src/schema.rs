use serde_json::{Number, Value};

use crate::error::Error;
use crate::json::integer;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenPolicy {
    ReadWrite,
    ReadOnly,
    Reject,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SchemaVersion {
    value: u32,
}

impl SchemaVersion {
    pub fn parse(value: i64) -> Result<Self, Error> {
        let Ok(value) = u32::try_from(value) else {
            return Err(Error::Schema);
        };
        if value == 0 {
            return Err(Error::Schema);
        }
        Ok(Self { value })
    }

    pub fn value(self) -> u32 {
        self.value
    }

    pub fn is_newer(self) -> bool {
        self.value > 1
    }

    pub fn open_policy(found: u32) -> OpenPolicy {
        match found {
            0 => OpenPolicy::Reject,
            1 => OpenPolicy::ReadWrite,
            2.. => OpenPolicy::ReadOnly,
        }
    }

    pub(crate) fn from_json(value: Value) -> Result<Self, Error> {
        let number = integer(&value).map_err(|_| Error::Schema)?;
        Self::parse(number)
    }

    pub(crate) fn to_json(self) -> Value {
        Value::Number(Number::from(self.value))
    }
}

#[cfg(test)]
mod tests {
    use super::{OpenPolicy, SchemaVersion};

    #[test]
    fn open_policy_classifies_the_three_schema_bounds() {
        let cases = [
            (0, OpenPolicy::Reject),
            (1, OpenPolicy::ReadWrite),
            (2, OpenPolicy::ReadOnly),
        ];
        for (found, want) in cases {
            assert_eq!(SchemaVersion::open_policy(found), want, "found={found}");
        }
    }
}
