//! Preserve opaque JSON values exactly while rejecting duplicate keys at every
//! depth. No numeric conversion of guest arguments or prepared values.
use serde::de::{self, MapAccess, Visitor};
use serde::Deserialize;
use serde_json::value::RawValue;
use std::{collections::HashSet, fmt};

#[derive(Clone)]
pub(super) struct Object(Vec<(String, Box<RawValue>)>);

impl<'de> Deserialize<'de> for Object {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct ObjectVisitor;
        impl<'de> Visitor<'de> for ObjectVisitor {
            type Value = Object;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("unique JSON object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Object, A::Error> {
                let mut fields = Vec::new();
                let mut seen = HashSet::new();
                while let Some((key, value)) = map.next_entry::<String, Box<RawValue>>()? {
                    if !seen.insert(key.clone()) {
                        return Err(de::Error::custom("Duplicate key"));
                    }
                    fields.push((key, value));
                }
                Ok(Object(fields))
            }
        }
        d.deserialize_map(ObjectVisitor)
    }
}
fn valid(raw: &RawValue, depth: usize) -> bool {
    if depth > 64 {
        return false;
    }
    match raw.get().as_bytes().first() {
        Some(b'{') => serde_json::from_str::<Object>(raw.get()).is_ok_and(|v| v.valid(depth + 1)),
        Some(b'[') => serde_json::from_str::<Vec<Box<RawValue>>>(raw.get())
            .is_ok_and(|v| v.iter().all(|item| valid(item, depth + 1))),
        Some(b'"') => serde_json::from_str::<String>(raw.get()).is_ok(),
        _ => true, // RawValue's JSON scanner already validates primitive syntax.
    }
}
impl Object {
    pub(super) fn parse(raw: &[u8]) -> Option<Self> {
        let object: Self = serde_json::from_slice(raw).ok()?;
        object.valid(0).then_some(object)
    }
    fn valid(&self, depth: usize) -> bool {
        self.0.iter().all(|(_, v)| valid(v, depth))
    }
    pub(super) fn get(&self, key: &str) -> Option<&RawValue> {
        self.0
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_ref())
    }
    pub(super) fn string(&self, key: &str) -> Option<String> {
        serde_json::from_str(self.get(key)?.get()).ok()
    }
    pub(super) fn bool(&self, key: &str) -> Option<bool> {
        serde_json::from_str(self.get(key)?.get()).ok()
    }
    pub(super) fn int(&self, key: &str) -> Option<u64> {
        serde_json::from_str(self.get(key)?.get()).ok()
    }
    pub(super) fn object(&self, key: &str) -> Option<Self> {
        Self::parse(self.get(key)?.get().as_bytes())
    }
    pub(super) fn fields(&self, required: &[&str], optional: &[&str]) -> bool {
        required.iter().all(|k| self.get(k).is_some())
            && self
                .0
                .iter()
                .all(|(k, _)| required.contains(&k.as_str()) || optional.contains(&k.as_str()))
    }
    pub(super) fn keys(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(|(k, _)| k.as_str())
    }
    pub(super) fn set_str(&mut self, key: &str, value: &str) {
        self.set(
            key,
            RawValue::from_string(serde_json::to_string(value).expect("string"))
                .expect("JSON string"),
        )
    }
    pub(super) fn set(&mut self, key: &str, value: Box<RawValue>) {
        if let Some((_, v)) = self.0.iter_mut().find(|(k, _)| k == key) {
            *v = value
        } else {
            self.0.push((key.into(), value))
        }
    }
    pub(super) fn json(&self) -> String {
        let mut out = String::from("{");
        for (i, (key, value)) in self.0.iter().enumerate() {
            if i != 0 {
                out.push(',')
            }
            out.push_str(&serde_json::to_string(key).expect("key"));
            out.push(':');
            out.push_str(value.get())
        }
        out.push('}');
        out
    }
    pub(super) fn empty(&self) -> bool {
        self.0.is_empty()
    }
}

pub(super) fn value(raw: &str) -> Option<Box<RawValue>> {
    let v: Box<RawValue> = serde_json::from_str(raw).ok()?;
    valid(&v, 0).then_some(v)
}
