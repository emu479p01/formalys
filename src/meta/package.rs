//! Emu metadata envelope integrity. This is not a signature, authorization,
//! schema validation, or permission to execute any imported artifact.
use indexmap::IndexMap;
use serde_json::{Value, value::RawValue};
use sha2::{Digest, Sha256};

const FORMAT: &str = "emuframework-metadata";

// ECMAScript enumerates array index property names first, then all other
// keys in insertion order. The maximum u32 value is not an array index.
fn index(key: &str) -> u32 {
    match key.parse::<u32>() {
        Ok(i) if i.to_string() == key => i,
        _ => u32::MAX,
    }
}

type Fields<'a> = IndexMap<String, &'a RawValue>;

// Keep property order local to the wire format. Other Formalys records
// depend on serde_json's default sorted maps for stable snapshots.
fn object(map: Fields<'_>, out: &mut String) -> Result<(), &'static str> {
    let mut entries: Vec<_> = map.into_iter().collect();
    entries.sort_by_key(|(key, _)| index(key));
    out.push('{');
    for (i, (key, child)) in entries.into_iter().enumerate() {
        if i != 0 {
            out.push(',');
        }
        out.push_str(&serde_json::to_string(&key).unwrap());
        out.push(':');
        stringify(child, out)?;
    }
    out.push('}');
    Ok(())
}

fn stringify(raw: &RawValue, out: &mut String) -> Result<(), &'static str> {
    let text = raw.get();
    match text.as_bytes()[0] {
        b'{' => object(
            serde_json::from_str(text).map_err(|_| "invalid object")?,
            out,
        )?,
        b'[' => {
            let items: Vec<&RawValue> = serde_json::from_str(text).map_err(|_| "invalid array")?;
            out.push('[');
            for (i, child) in items.into_iter().enumerate() {
                if i != 0 {
                    out.push(',');
                }
                stringify(child, out)?;
            }
            out.push(']');
        }
        b'"' => out.push_str(
            &serde_json::to_string(
                &serde_json::from_str::<String>(text).map_err(|_| "invalid string")?,
            )
            .unwrap(),
        ),
        b't' | b'f' | b'n' => out.push_str(text),
        _ => {
            let n = serde_json::from_str::<f64>(text).map_err(|_| "invalid number")?;
            out.push_str(ryu_js::Buffer::new().format_finite(n));
        }
    }
    Ok(())
}

fn digest(bytes: &str) -> String {
    format!("{:x}", Sha256::digest(bytes.as_bytes()))
}

fn validate_envelope(payload: &Value) -> Result<(), &'static str> {
    let scope = &payload["scope"];
    let named = |v: &Value| v.as_str().is_some_and(|s| !s.trim().is_empty());
    if payload["format"] != FORMAT
        || !named(&scope["app"])
        || !payload["artifacts"]
            .as_array()
            .is_some_and(|a| !a.is_empty())
    {
        return Err("invalid metadata envelope");
    }
    match (scope["type"].as_str(), payload["schemaVersion"].as_u64()) {
        (Some("app"), Some(1)) => Ok(()),
        (Some("model"), Some(1)) if named(&scope["model"]) => Ok(()),
        (Some("models"), Some(2))
            if matches!(scope["mode"].as_str(), Some("vendor" | "promotion"))
                && scope["models"].as_array().is_some_and(|a| !a.is_empty()) =>
        {
            Ok(())
        }
        _ => Err("invalid scope or schema version"),
    }
}

/// Check transport integrity and return the unsigned payload for semantic validation.
pub fn unpack(input: &[u8]) -> Result<Value, &'static str> {
    if input.len() > crate::http::limits::METADATA_PACKAGE {
        return Err("metadata package too large");
    }
    let mut payload: Value = serde_json::from_slice(input).map_err(|_| "invalid JSON")?;
    // Parse to Value first to enforce the standard nesting limit.
    let expected = payload
        .as_object_mut()
        .and_then(|o| o.remove("checksum"))
        .ok_or("missing checksum")?;
    validate_envelope(&payload)?;
    let mut fields: Fields<'_> = serde_json::from_slice(input).map_err(|_| "invalid fields")?;
    fields.shift_remove("checksum");
    let mut canonical = String::new();
    object(fields, &mut canonical)?;
    if expected != digest(&canonical) {
        return Err("metadata checksum mismatch");
    }
    Ok(payload)
}

/// Encode a previously validated, unsigned envelope in Emu's wire format.
pub fn pack(payload: Value) -> Result<String, &'static str> {
    validate_envelope(&payload)?;
    if payload.get("checksum").is_some() {
        return Err("expected unsigned envelope");
    }
    let raw = serde_json::value::to_raw_value(&payload).map_err(|_| "invalid payload")?;
    let mut out = String::new();
    stringify(&raw, &mut out)?;
    let checksum = digest(&out);
    out.pop();
    out.push_str(&format!(r#","checksum":"{checksum}"}}"#));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ecmascript_keys_and_numbers() {
        let v: &RawValue = serde_json::from_str(r#"{"z":-0.0,"10":1e21,"2":0.000001,"01":1e-7,"4294967295":1.0,"0":9007199254740993,"a":"ก"}"#).unwrap();
        let mut s = String::new();
        stringify(v, &mut s).unwrap();
        assert_eq!(
            s,
            r#"{"0":9007199254740992,"2":0.000001,"10":1e+21,"z":0,"01":1e-7,"4294967295":1,"a":"ก"}"#
        );
    }
    #[test]
    fn reference_packages() {
        for bytes in [
            include_bytes!("../../tests/fixtures/emu/app.json").as_slice(),
            include_bytes!("../../tests/fixtures/emu/model.json").as_slice(),
            include_bytes!("../../tests/fixtures/emu/models.json").as_slice(),
        ] {
            let v = unpack(bytes).unwrap();
            assert_eq!(unpack(pack(v.clone()).unwrap().as_bytes()).unwrap(), v);
            let mut bad: Value = serde_json::from_slice(bytes).unwrap();
            bad["scope"]["app"] = "changed".into();
            assert_eq!(
                unpack(bad.to_string().as_bytes()),
                Err("metadata checksum mismatch")
            );
            let mut wrong = v;
            wrong["schemaVersion"] = 3.into();
            assert!(pack(wrong).is_err());
        }
    }
}
