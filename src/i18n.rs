//! Text in the page's language, with [`wording`]. The script in `index.html` picks the language; `public/locales/` has a table for each language but English.

pub(crate) use wording::{n, t, text};

/// The supported language tags, English first, then one for each table in `public/locales/`.
pub(crate) const LANGUAGES: [&str; 8] = ["en", "zh-Hans", "zh-Hant", "ja", "ko", "de", "fr", "es"];

/// Where the browser fetches the language tables.
#[cfg(test)]
const BASE: &str = "locales/";

/// The page's language tag, for other documents such as the picture-in-picture window.
#[cfg(feature = "web")]
pub fn lang() -> &'static str {
    wording::chain().first().copied().unwrap_or(LANGUAGES[0])
}

/// Loads the system language table on desktop using `wording`'s ICU4X negotiation.
#[cfg(feature = "desktop")]
pub fn init() {
    let tables: [(&str, &str); 7] = [
        ("zh-Hans", include_str!("../public/locales/zh-Hans.json")),
        ("zh-Hant", include_str!("../public/locales/zh-Hant.json")),
        ("ja", include_str!("../public/locales/ja.json")),
        ("ko", include_str!("../public/locales/ko.json")),
        ("de", include_str!("../public/locales/de.json")),
        ("fr", include_str!("../public/locales/fr.json")),
        ("es", include_str!("../public/locales/es.json")),
    ];
    let requested = system_languages();
    let chosen = wording::lang::negotiate(&LANGUAGES, &requested, wording::lang::maximize);
    if let Some((_, json)) = tables.iter().find(|(tag, _)| *tag == chosen)
        && let Ok(table) = wording::insert(chosen, json)
    {
        wording::set(vec![table]);
    }
}

/// Reads preferred BCP 47 tags from POSIX locale environment variables.
#[cfg(feature = "desktop")]
fn system_languages() -> Vec<String> {
    let mut tags = Vec::new();
    if let Ok(list) = std::env::var("LANGUAGE") {
        for part in list.split(':').filter(|s| !s.is_empty()) {
            if let Some(tag) = posix_to_bcp47(part) {
                tags.push(tag);
            }
        }
    }
    for var in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(val) = std::env::var(var)
            && let Some(tag) = posix_to_bcp47(&val)
        {
            tags.push(tag);
            break;
        }
    }
    tags
}

/// Converts a POSIX locale such as `zh_CN` or `sr_RS@latin` into a BCP 47 tag.
#[cfg(feature = "desktop")]
fn posix_to_bcp47(locale: &str) -> Option<String> {
    let base = locale.split('.').next()?.split('@').next()?.trim();
    if base.is_empty() || base.eq_ignore_ascii_case("C") || base.eq_ignore_ascii_case("POSIX") {
        return None;
    }
    Some(base.replace('_', "-"))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{BASE, LANGUAGES};

    #[test]
    fn every_language_has_every_text() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let report =
            wording::check::check(&root.join("src"), &root.join("public/locales")).unwrap();
        assert!(
            report.texts.len() > 100,
            "found only {} texts",
            report.texts.len()
        );
        let problems = report.problems(|_| true);
        assert!(problems.is_empty(), "{problems:#?}");

        let html = std::fs::read_to_string(root.join("index.html")).unwrap();
        let script = wording::check::page_script(&html).expect("lang.js script in index.html");
        assert_eq!(script.languages, LANGUAGES);
        assert_eq!(script.base.as_deref(), Some(BASE));
        assert_eq!(script.cookie, None);

        assert_eq!(LANGUAGES[0], "en", "English comes first");
        let mut listed: Vec<&str> = LANGUAGES[1..].to_vec();
        listed.sort_unstable();
        let tables: Vec<&str> = report.tables.keys().map(String::as_str).collect();
        assert_eq!(listed, tables, "LANGUAGES has each table");
    }
}
