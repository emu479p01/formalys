//! Gates that later packages fill in. Each one passes or refuses as Emu does when
//! nothing is configured. Callers name the gate; P8, P6 and P9 supply the settings.
use super::files::UploadError;

/// Licences loaded for this instance, by app. Empty means no app declares a licence.
#[derive(Debug, Default, Clone)]
pub struct Licences {
    /// App name to the reasons its licence refuses writes.
    pub read_only: Vec<(String, Vec<String>)>,
}

/// P9 licence gate, Emu's `assertArtifactWritable`: without a licence, nothing is read-only.
/// When an app's licence refuses writes, the message names the app and the reasons.
pub fn licence_read_only_reason(licences: &Licences, app: &str) -> Option<String> {
    licences
        .read_only
        .iter()
        .find(|(name, _)| name == app)
        .map(|(name, reasons)| format!("App '{name}' is read-only: {}", reasons.join("; ")))
}

/// Where a font comes from. Bundled fonts need nothing; Google fonts need a configured key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FontSource {
    Bundled,
    Google,
}

/// P8 font gate, Emu's font install: bundled fonts always pass; a Google font is refused
/// with the same message as Emu while no API key is configured.
pub fn font_install_refusal(source: FontSource, api_key_configured: bool) -> Option<&'static str> {
    match source {
        FontSource::Bundled => None,
        FontSource::Google if api_key_configured => None,
        FontSource::Google => Some("Google Fonts API key is not configured"),
    }
}

/// P6 function-image gate: an image a function receives must be JPEG, PNG or WebP, and
/// its leading bytes must match the declared type.
pub fn function_image_check(mime: &str, head: &[u8]) -> Result<(), UploadError> {
    let normalized = mime
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if !matches!(
        normalized.as_str(),
        "image/jpeg" | "image/png" | "image/webp"
    ) {
        return Err(UploadError::Type(
            "Only JPEG, PNG and WebP images are supported".into(),
        ));
    }
    if super::files::image_matches(&normalized, head) {
        Ok(())
    } else {
        Err(UploadError::Signature)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_licence_means_nothing_is_read_only() {
        assert_eq!(
            licence_read_only_reason(&Licences::default(), "sales"),
            None
        );
        let licences = Licences {
            read_only: vec![("sales".into(), vec!["expired".into()])],
        };
        assert_eq!(
            licence_read_only_reason(&licences, "sales").as_deref(),
            Some("App 'sales' is read-only: expired")
        );
        assert_eq!(licence_read_only_reason(&licences, "hr"), None);
    }

    #[test]
    fn bundled_fonts_pass_and_google_fonts_need_a_key() {
        assert_eq!(font_install_refusal(FontSource::Bundled, false), None);
        assert_eq!(
            font_install_refusal(FontSource::Google, false),
            Some("Google Fonts API key is not configured")
        );
        assert_eq!(font_install_refusal(FontSource::Google, true), None);
    }

    #[test]
    fn function_images_are_jpeg_png_or_webp_with_a_matching_signature() {
        assert!(function_image_check("image/png", b"\x89PNG\r\n\x1a\nxx").is_ok());
        assert!(function_image_check("IMAGE/JPEG; q=1", b"\xff\xd8\xffxx").is_ok());
        assert!(matches!(
            function_image_check("image/gif", b"GIF89a"),
            Err(UploadError::Type(_))
        ));
        assert!(matches!(
            function_image_check("image/png", b"\xff\xd8\xffxx"),
            Err(UploadError::Signature)
        ));
    }
}
