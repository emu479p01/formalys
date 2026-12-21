//! Locale canonicalization and translation fallback.
use formalys::meta::{LocaleResolver, build_registry, locale_chain, normalize_locale};
use serde_json::json;

#[test]
fn normalize_locale_canonicalizes_and_rejects() {
    assert_eq!(normalize_locale("th-th", "locale").unwrap(), "th-TH");
    assert_eq!(normalize_locale("EN", "locale").unwrap(), "en");
    assert_eq!(normalize_locale("en-gb", "locale").unwrap(), "en-GB");
    assert!(
        normalize_locale("th_TH", "defaultLocale")
            .unwrap_err()
            .contains("defaultLocale")
    );
    assert!(
        normalize_locale("", "locale")
            .unwrap_err()
            .contains("required")
    );
    assert!(normalize_locale("not a locale!", "locale").is_err());
    // Formalys canonicalizes case only. Emu's Intl mapping of `iw` to `he` is
    // a documented difference; the structural tag `iw` stays `iw`.
    assert_eq!(normalize_locale("iw", "locale").unwrap(), "iw");
}

#[test]
fn fallback_chain_is_deduplicated() {
    assert_eq!(
        locale_chain("en-GB", "th-TH"),
        vec!["en-GB", "en", "th-TH", "th"]
    );
    assert_eq!(locale_chain("th", "th-TH"), vec!["th", "th-TH"]);
    assert_eq!(locale_chain("th-TH", "th"), vec!["th-TH", "th"]);
}

#[test]
fn translation_fallback_uses_user_then_app_locale() {
    let registry = build_registry(&[
        json!({"kind":"app","name":"sales","defaultLocale":"th-TH","models":[{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"}]}),
        json!({"kind":"translation","name":"SALES_Custom_Th","app":"sales","model":"Custom","layer":"CUS","locale":"th","resources":{"table.SALES_Customer.label":"ลูกค้า"}}),
        json!({"kind":"translation","name":"SALES_Custom_En","app":"sales","model":"Custom","layer":"CUS","locale":"en","resources":{"table.SALES_Customer.label":"Customer"}}),
    ])
    .unwrap();
    let resolver = LocaleResolver::new(&registry);
    assert_eq!(
        resolver
            .resolve("table.SALES_Customer.label", Some("sales"), "th-TH")
            .as_deref(),
        Some("ลูกค้า")
    );
    assert_eq!(
        resolver
            .resolve("table.SALES_Customer.label", Some("sales"), "en-GB")
            .as_deref(),
        Some("Customer")
    );
}

#[test]
fn business_apps_cannot_override_ui_keys() {
    let registry = build_registry(&[
        json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"translation","name":"SALES_Custom_Ui","app":"sales","model":"Custom","layer":"CUS","locale":"en","resources":{"ui.save":"Nope"}}),
    ])
    .unwrap();
    let resolver = LocaleResolver::new(&registry);
    assert_eq!(resolver.resolve("ui.save", Some("system"), "en"), None);
}
