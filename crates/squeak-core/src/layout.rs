//! Report layouts: what a compiled device spec boils down to.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Everything needed to talk to one USB device. Stored as JSON on the user's machine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceProfile {
    /// Spec the profile came from, e.g. `aerox_5_wireless_mouse`.
    pub name: String,
    pub vendor_id: u16,
    pub product_id: u16,
    pub usage_page: u16,
    pub usage: u16,
    pub commands: BTreeMap<String, Command>,
    /// Sensor value for each supported DPI.
    #[serde(default)]
    pub dpi_table: BTreeMap<u32, u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Command {
    /// Report size including the report ID byte.
    pub report_len: usize,
    pub request: Vec<Field>,
    #[serde(default)]
    pub reply: Vec<Field>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Field {
    pub name: String,
    pub kind: Kind,
    #[serde(default = "one")]
    pub repeat: usize,
    #[serde(default)]
    pub rule: Rule,
}

fn one() -> usize {
    1
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    U8,
    U16,
    U32,
    Bytes(usize),
    Struct(Vec<Field>),
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rule {
    #[default]
    Any,
    Constant(u32),
    Range(u32, u32),
    OneOf(Vec<u32>),
}

/// Data for one command, matched to fields by name.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Int(u32),
    Bytes(Vec<u8>),
    List(Vec<Value>),
    Map(BTreeMap<String, Value>),
}

impl Value {
    pub fn map<const N: usize>(entries: [(&str, Value); N]) -> Self {
        Value::Map(entries.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
    }
}

impl From<u32> for Value {
    fn from(n: u32) -> Self {
        Value::Int(n)
    }
}

#[derive(Debug, PartialEq, thiserror::Error)]
pub enum LayoutError {
    #[error("no value for {0}")]
    Missing(String),
    #[error("unknown field {0}")]
    Unknown(String),
    #[error("{value} is not allowed for {field}")]
    NotAllowed { field: String, value: u32 },
    #[error("wrong kind or size of value for {0}")]
    WrongShape(String),
    #[error("report is longer than {0} bytes")]
    TooLong(usize),
}

impl Command {
    /// Builds the full report, report ID first, padded with zeros.
    pub fn encode(&self, values: &Value) -> Result<Vec<u8>, LayoutError> {
        let mut out = Vec::with_capacity(self.report_len);
        encode_fields(&self.request, values, &mut out)?;
        if out.len() > self.report_len {
            return Err(LayoutError::TooLong(self.report_len));
        }
        out.resize(self.report_len, 0);
        Ok(out)
    }

    /// Offset and allowed values of a fixed-position byte in the reply.
    pub fn reply_byte(&self, name: &str) -> Option<(usize, &Field)> {
        let mut offset = 0;
        for field in &self.reply {
            if field.name == name {
                return Some((offset, field));
            }
            offset += field.size();
        }
        None
    }
}

impl Field {
    pub fn size(&self) -> usize {
        let one = match &self.kind {
            Kind::U8 => 1,
            Kind::U16 => 2,
            Kind::U32 => 4,
            Kind::Bytes(n) => *n,
            Kind::Struct(fields) => fields.iter().map(Field::size).sum(),
        };
        one * self.repeat
    }
}

impl Rule {
    pub fn allows(&self, value: u32) -> bool {
        match self {
            Rule::Any => true,
            Rule::Constant(c) => value == *c,
            Rule::Range(low, high) => (*low..=*high).contains(&value),
            Rule::OneOf(values) => values.contains(&value),
        }
    }
}

fn encode_fields(fields: &[Field], values: &Value, out: &mut Vec<u8>) -> Result<(), LayoutError> {
    let Value::Map(map) = values else { return Err(LayoutError::WrongShape("command".into())) };
    if let Some(extra) = map.keys().find(|k| !fields.iter().any(|f| f.name == **k)) {
        return Err(LayoutError::Unknown(extra.clone()));
    }
    for field in fields {
        let shape = || LayoutError::WrongShape(field.name.clone());
        let value = match (&field.rule, map.get(&field.name)) {
            (Rule::Constant(c), None) => &Value::Int(*c),
            (_, Some(value)) => value,
            (_, None) => return Err(LayoutError::Missing(field.name.clone())),
        };
        if field.repeat == 1 {
            encode_one(field, value, out)?;
            continue;
        }
        let Value::List(items) = value else { return Err(shape()) };
        if items.len() > field.repeat {
            return Err(shape());
        }
        // Missing trailing items are left as zeros.
        let end = out.len() + field.size();
        for item in items {
            encode_one(field, item, out)?;
        }
        out.resize(end, 0);
    }
    Ok(())
}

fn encode_one(field: &Field, value: &Value, out: &mut Vec<u8>) -> Result<(), LayoutError> {
    let shape = || LayoutError::WrongShape(field.name.clone());
    match (&field.kind, value) {
        (Kind::Struct(fields), _) => encode_fields(fields, value, out)?,
        (Kind::Bytes(size), Value::Bytes(bytes)) if bytes.len() <= *size => {
            let end = out.len() + size;
            out.extend(bytes);
            out.resize(end, 0);
        }
        (Kind::U8 | Kind::U16 | Kind::U32, Value::Int(n)) => {
            if !field.rule.allows(*n) {
                return Err(LayoutError::NotAllowed { field: field.name.clone(), value: *n });
            }
            match field.kind {
                Kind::U8 => out.push(u8::try_from(*n).map_err(|_| shape())?),
                Kind::U16 => out.extend(u16::try_from(*n).map_err(|_| shape())?.to_le_bytes()),
                _ => out.extend(n.to_le_bytes()),
            }
        }
        _ => return Err(shape()),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(name: &str, kind: Kind, repeat: usize, rule: Rule) -> Field {
        Field { name: name.into(), kind, repeat, rule }
    }

    fn command() -> Command {
        Command {
            report_len: 12,
            request: vec![
                field("op", Kind::U8, 1, Rule::Constant(9)),
                field("mode", Kind::U8, 1, Rule::Range(1, 3)),
                field("time", Kind::U32, 1, Rule::Any),
                field(
                    "pairs",
                    Kind::Struct(vec![field("a", Kind::U8, 1, Rule::Any), field("b", Kind::U8, 1, Rule::Any)]),
                    2,
                    Rule::Any,
                ),
            ],
            reply: vec![],
        }
    }

    #[test]
    fn encodes_nested_little_endian_and_pads() {
        let pair = Value::map([("a", 7.into()), ("b", 8.into())]);
        let values = Value::map([("mode", 2.into()), ("time", 0x01020304.into()), ("pairs", Value::List(vec![pair]))]);
        assert_eq!(command().encode(&values).unwrap(), [9, 2, 4, 3, 2, 1, 7, 8, 0, 0, 0, 0]);
    }

    #[test]
    fn rejects_bad_values() {
        let with = |mode: u32| Value::map([("mode", mode.into()), ("time", 0.into()), ("pairs", Value::List(vec![]))]);
        assert_eq!(command().encode(&with(4)), Err(LayoutError::NotAllowed { field: "mode".into(), value: 4 }));
        assert_eq!(command().encode(&Value::map([])), Err(LayoutError::Missing("mode".into())));
        assert_eq!(command().encode(&Value::map([("typo", 1.into())])), Err(LayoutError::Unknown("typo".into())));
    }
}
