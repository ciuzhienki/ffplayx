#[cfg(feature = "web")]
use js_sys::Reflect;
#[cfg(feature = "web")]
use wasm_bindgen::JsValue;
#[cfg(feature = "web")]
use web_sys::MediaError;

#[cfg(feature = "web")]
use crate::i18n::t;

#[cfg(feature = "web")]
pub fn js_name(err: &JsValue) -> Option<String> {
    Reflect::get(err, &"name".into()).ok()?.as_string()
}

#[cfg(feature = "web")]
pub fn describe_js(err: &JsValue) -> String {
    Reflect::get(err, &"message".into())
        .ok()
        .and_then(|m| m.as_string())
        .filter(|m| !m.is_empty())
        .or_else(|| err.as_string())
        .unwrap_or_else(|| format!("{err:?}"))
}

/// Formats seconds as `mm:ss`, or `h:mm:ss` from an hour, or `--:--` when unknown.
pub fn format_time(seconds: f64) -> String {
    if !seconds.is_finite() || seconds < 0.0 {
        return "--:--".into();
    }
    let total = seconds as u64;
    let (h, m, s) = (total / 3600, total / 60 % 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

#[cfg(feature = "web")]
pub(super) fn describe_error(error: MediaError) -> String {
    match error.code() {
        MediaError::MEDIA_ERR_ABORTED => t!("loading was aborted").into(),
        MediaError::MEDIA_ERR_NETWORK => t!("network error while loading").into(),
        MediaError::MEDIA_ERR_DECODE => {
            t!("the file is corrupt or uses an unsupported codec").into()
        }
        MediaError::MEDIA_ERR_SRC_NOT_SUPPORTED => t!(
            "unsupported format or blocked by the server; hint: convert local files with FFmpeg, for example to flac or opus"
        )
        .into(),
        code => t!("media error {code}", code),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_show_hours_only_from_an_hour_and_dashes_when_unknown() {
        assert_eq!(format_time(0.0), "00:00");
        assert_eq!(format_time(59.9), "00:59");
        assert_eq!(format_time(3599.0), "59:59");
        assert_eq!(format_time(3600.0), "1:00:00");
        assert_eq!(format_time(36_061.0), "10:01:01");
        for unknown in [f64::NAN, f64::INFINITY, -1.0] {
            assert_eq!(format_time(unknown), "--:--");
        }
    }
}
