use serde::Deserialize;
use sha2::{Digest, Sha256};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Package {
    schema: i64,
    app: String,
    pub(crate) version: i64,
    title: String,
}

pub(crate) fn ident(s: &str) -> Result<(), String> {
    if s.len() > 48
        || s.is_empty()
        || !s.as_bytes()[0].is_ascii_lowercase()
        || !s
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
    {
        Err("invalid identifier".into())
    } else {
        Ok(())
    }
}

pub(crate) fn validate_url(s: &str) -> Result<(), String> {
    let Some(host) = s.strip_prefix("https://") else {
        return Err("invalid DEV URL".into());
    };
    if host.is_empty() || host.contains('/') || host.contains([':', '@', '?', '#']) {
        return Err("invalid DEV URL".into());
    }
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() < 2 || labels.last() != Some(&"test") {
        return Err("invalid DEV URL".into());
    }
    if host.len() > 253
        || labels.iter().any(|label| {
            label.is_empty()
                || label.len() > 63
                || label.starts_with('-')
                || label.ends_with('-')
                || !label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
    {
        return Err("invalid DEV URL".into());
    }
    Ok(())
}

pub(crate) fn parse(bytes: &[u8], app: &str) -> Result<Package, String> {
    if bytes.len() > 16_384 {
        return Err("package too large".into());
    }
    let package: Package = serde_json::from_slice(bytes).map_err(|_| "invalid package")?;
    if package.schema != 1
        || package.app != app
        || !(1..=2_147_483_647).contains(&package.version)
        || package.title.trim() != package.title
        || package.title.is_empty()
        || package.title.chars().count() > 80
        || package.title.chars().any(char::is_control)
    {
        return Err("invalid package".into());
    }
    Ok(package)
}

pub(crate) fn hash(parts: &[&[u8]]) -> String {
    let mut digest = Sha256::new();
    for part in parts {
        digest.update((part.len() as u64).to_be_bytes());
        digest.update(part);
    }
    format!("{:x}", digest.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_valid_dev_urls() {
        assert!(validate_url("https://sandbox.test").is_ok());
        assert!(validate_url("https://api.sandbox.test").is_ok());
        for invalid in [
            "http://sandbox.test",
            "https://sandbox.com",
            "https://-bad.test",
            "https://bad-.test",
            "https://bad..test",
            "https://bad.test/",
            "https://user@sandbox.test",
            "https://bad:443.test",
            "https://UP.test",
        ] {
            assert!(validate_url(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn validates_package_shape_and_limits() {
        let valid = br#"{"schema":1,"app":"demo","version":1,"title":"Demo"}"#;
        assert_eq!(parse(valid, "demo").unwrap().version, 1);
        assert!(parse(valid, "other").is_err());
        assert!(
            parse(
                br#"{"schema":1,"app":"demo","version":1,"title":" Demo"}"#,
                "demo"
            )
            .is_err()
        );
        assert!(
            parse(
                br#"{"schema":1,"app":"demo","version":0,"title":"Demo"}"#,
                "demo"
            )
            .is_err()
        );
        assert!(parse(&vec![b' '; 16_385], "demo").is_err());
    }

    #[test]
    fn identifiers_and_hashes_are_stable() {
        assert!(ident("a_2-z").is_ok());
        assert!(ident("2bad").is_err());
        assert_eq!(hash(&[b"a", b"bc"]), hash(&[b"a", b"bc"]));
        assert_ne!(hash(&[b"a", b"bc"]), hash(&[b"ab", b"c"]));
    }
}
