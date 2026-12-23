use dioxus::core::spawn_forever;
use dioxus::prelude::*;
#[cfg(feature = "web")]
use wasm_bindgen::{JsCast, JsValue};
#[cfg(feature = "web")]
use wasm_bindgen_futures::JsFuture;
#[cfg(feature = "web")]
use web_sys::{File, Url};

use super::Player;
#[cfg(feature = "web")]
use super::describe_js;
use super::entry::AttachedSubtitle;
use super::open::Import;
use crate::address::Requested;
use crate::i18n::t;
use crate::playlist::format::{self, Item};
use crate::subtitle;

impl Player {
    /// Opens what the page's address asks for (see [`Requested`]): one new playlist of the playlist's entries and then each media address that is not among them, with the settings for this visit. Every problem shows in one warning.
    pub fn open_requested(self, requested: Requested) {
        self.apply_requested(&requested);
        if !requested.opens_media() {
            if !requested.problems.is_empty() {
                self.warn(requested.problems.join("; "));
            }
            return;
        }
        spawn_forever(self.open_addresses(requested, Vec::new(), Import::default()));
    }

    /// Takes the settings asked for, for this visit only: a shared link or the command line must not change the saved ones.
    pub(super) fn apply_requested(mut self, requested: &Requested) {
        if let Some(visuals) = requested.visuals.clone() {
            self.visuals.set(visuals);
            self.sync_layers();
        }
        // Each track takes the speed when it loads, and the media output the volume.
        if let Some(rate) = requested.speed {
            self.apply_speed(rate);
        }
        if let Some(volume) = requested.volume {
            self.set_volume(volume);
        }
    }

    /// Imports `items`, which `import` belongs to, and then what the web addresses of `requested` give.
    pub(super) async fn open_addresses(
        mut self,
        requested: Requested,
        mut items: Vec<Item>,
        mut import: Import,
    ) {
        import.problems.splice(0..0, requested.problems);
        if let Some(text) = &requested.playlist {
            match fetch_playlist(text).await {
                Ok(listed) => items.extend(listed),
                Err(err) => import.problems.push(err),
            }
        }
        for (text, subtitles) in &requested.media {
            let url = match web_address(text) {
                Ok(url) => url,
                Err(err) => {
                    import.problems.push(err);
                    continue;
                }
            };
            import.fetch_subtitles(&url, subtitles).await;
            if !items.iter().any(|item| item.location == url) {
                items.push(Item::at(url));
            }
        }
        if items.is_empty() {
            if import.problems.is_empty() {
                import.problems.push(t!("no playable files found").into());
            }
            self.fail(import.problems.join("; "));
            return;
        }
        self.pending_start.set(requested.start);
        import.shuffle = requested.shuffle;
        import.repeat = requested.repeat;
        self.import(items, import);
    }
}

impl Import {
    /// Fetches the subtitles given for the entry at `location`.
    pub(super) async fn fetch_subtitles(&mut self, location: &str, subtitles: &[String]) {
        for subtitle in subtitles {
            match fetch_subtitle(subtitle).await {
                Ok(file) => self.subtitles.push((location.to_owned(), file)),
                Err(err) => self.problems.push(err),
            }
        }
    }
}

/// Returns the web address in `text` in full, or why it is not one that the player opens.
///
/// An address without a scheme, such as `example.com/song.mp3`, gets `https://`; it then needs a dot in its host name, or to be `localhost`, so a stray word is not taken for one.
pub fn web_address(text: &str) -> Result<String, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err(t!("no web address given").into());
    }
    let bare = !text.contains("://");
    let full = if bare {
        format!("https://{text}")
    } else {
        text.to_string()
    };
    let not_one = || {
        t!(
            "not a web address: {text}; hint: for example, example.com/song.mp3",
            text
        )
    };
    let url = parse_url(&full).ok_or_else(not_one)?;
    if !matches!(url.scheme.as_str(), "http" | "https") {
        let scheme = format!("{}:", url.scheme);
        return Err(t!(
            "cannot play {scheme}// addresses: {text}; hint: browsers play only http:// and https:// addresses",
            scheme,
            text
        ));
    }
    if bare && !(url.host.contains(['.', '[']) || url.host == "localhost") {
        return Err(not_one());
    }
    Ok(url.href)
}

struct ParsedUrl {
    href: String,
    /// Without the colon, such as `https`.
    scheme: String,
    host: String,
    last_segment: String,
}

#[cfg(feature = "web")]
fn parse_url(text: &str) -> Option<ParsedUrl> {
    let url = Url::new(text).ok()?;
    let path = url.pathname();
    let last = path.rsplit('/').next().unwrap_or_default();
    let last_segment = js_sys::decode_uri_component(last)
        .ok()
        .and_then(|name| name.as_string())
        .unwrap_or_else(|| last.to_string());
    Some(ParsedUrl {
        scheme: url.protocol().trim_end_matches(':').to_string(),
        host: url.hostname(),
        href: url.href(),
        last_segment,
    })
}

#[cfg(feature = "desktop")]
fn parse_url(text: &str) -> Option<ParsedUrl> {
    let url = url::Url::parse(text).ok()?;
    let last = url
        .path_segments()
        .and_then(|mut segments| segments.next_back())
        .unwrap_or_default();
    let last_segment = percent_encoding::percent_decode_str(last)
        .decode_utf8()
        .map_or_else(|_| last.to_string(), String::from);
    Some(ParsedUrl {
        scheme: url.scheme().to_string(),
        host: url.host_str().unwrap_or_default().to_string(),
        last_segment,
        href: url.into(),
    })
}

fn address_name(address: &str) -> String {
    parse_url(address)
        .map(|url| url.last_segment)
        .unwrap_or_default()
}

#[cfg(feature = "web")]
async fn fetch_text(address: &str) -> Result<String, String> {
    let window = web_sys::window().ok_or("no window")?;
    let unreachable = |err: JsValue| {
        t!(
            "cannot load {address}: {reason}; hint: its server must let other sites read it (CORS)",
            address,
            reason = describe_js(&err)
        )
    };
    let response: web_sys::Response = JsFuture::from(window.fetch_with_str(address))
        .await
        .map_err(unreachable)?
        .unchecked_into();
    if !response.ok() {
        return Err(t!(
            "cannot load {address}: HTTP {status}",
            address,
            status = response.status()
        ));
    }
    Ok(JsFuture::from(response.text().map_err(unreachable)?)
        .await
        .map_err(unreachable)?
        .as_string()
        .unwrap_or_default())
}

/// Returns the HTTP client of the desktop player: the system's TLS and certificates, and a time limit so that a stalled server does not hold a request forever.
#[cfg(feature = "desktop")]
fn http_agent() -> &'static ureq::Agent {
    use std::sync::LazyLock;
    use std::time::Duration;
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

    static AGENT: LazyLock<ureq::Agent> = LazyLock::new(|| {
        let tls = TlsConfig::builder()
            .provider(TlsProvider::NativeTls)
            .root_certs(RootCerts::PlatformVerifier)
            .build();
        ureq::Agent::config_builder()
            .tls_config(tls)
            .timeout_global(Some(Duration::from_secs(30)))
            .build()
            .into()
    });
    &AGENT
}

#[cfg(feature = "desktop")]
async fn fetch_text(address: &str) -> Result<String, String> {
    let target = address.to_string();
    tokio::task::spawn_blocking(move || match http_agent().get(&target).call() {
        Ok(mut response) => response.body_mut().read_to_string().map_err(|err| {
            t!(
                "cannot load {address}: {reason}",
                address = target,
                reason = err
            )
        }),
        Err(ureq::Error::StatusCode(status)) => Err(t!(
            "cannot load {address}: HTTP {status}",
            address = target,
            status
        )),
        Err(err) => Err(t!(
            "cannot load {address}: {reason}",
            address = target,
            reason = err
        )),
    })
    .await
    .map_err(|err| err.to_string())?
}

async fn fetch_subtitle(text: &str) -> Result<AttachedSubtitle, String> {
    #[cfg(feature = "desktop")]
    {
        let path = std::path::Path::new(text);
        if path.is_file() {
            return Ok(AttachedSubtitle::File(path.to_path_buf()));
        }
    }
    let address = web_address(text)?;
    let body = fetch_text(&address).await?;
    let mut name = address_name(&address);
    if !subtitle::has_subtitle_extension(&name) {
        name = "subtitles.srt".into();
    }
    attach_subtitle(name, body)
}

#[cfg(feature = "web")]
fn attach_subtitle(name: String, body: String) -> Result<AttachedSubtitle, String> {
    File::new_with_str_sequence(&js_sys::Array::of1(&body.into()), &name).map_err(|err| {
        t!(
            "subtitle {name}: {reason}",
            name,
            reason = describe_js(&err)
        )
    })
}

#[cfg(feature = "desktop")]
#[expect(clippy::unnecessary_wraps, reason = "the web version can fail")]
fn attach_subtitle(name: String, body: String) -> Result<AttachedSubtitle, String> {
    Ok(AttachedSubtitle::Text { name, body })
}

async fn fetch_playlist(text: &str) -> Result<Vec<Item>, String> {
    let cannot_import = |reason: String| t!("cannot import the playlist: {reason}", reason);
    let address = web_address(text).map_err(cannot_import)?;
    let body = fetch_text(&address).await?;
    let mut items = format::parse(&address_name(&address), &body).map_err(cannot_import)?;
    for item in &mut items {
        if !format::is_url(&item.location)
            && !format::is_local_path(&item.location)
            && let Some(resolved) = resolve_relative_url(&item.location, &address)
        {
            item.location = resolved;
        }
    }
    Ok(items)
}

#[cfg(feature = "web")]
fn resolve_relative_url(relative: &str, base: &str) -> Option<String> {
    Url::new_with_base(relative, base).ok().map(|u| u.href())
}

#[cfg(feature = "desktop")]
fn resolve_relative_url(relative: &str, base: &str) -> Option<String> {
    url::Url::parse(base)
        .ok()?
        .join(relative)
        .ok()
        .map(Into::into)
}
