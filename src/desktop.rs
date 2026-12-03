//! Desktop webview integration: native window configuration, custom `/ffplayx/` binary frame and cover-art asset handler, and the canvas/keyboard event bridge.

use std::sync::OnceLock;

use dioxus::desktop::wry::http::{Response, StatusCode};
use dioxus::desktop::{Config, LogicalSize, WindowBuilder, icon_from_memory, use_asset_handler};
use dioxus::prelude::*;
use ffplayx::engine::{
    FRAME_KIND_IDLE, FRAME_KIND_VIDEO, FRAME_KIND_VIDEO_YUV, FRAME_KIND_VISUALS, FrameQuery,
    LAYER_MODE_BARS_OPAQUE, LAYER_MODE_BARS_OVERLAY, LAYER_MODE_RECTS,
};

use ffplayx::noted::OrNote;

use crate::cli::Launch;
use crate::keys::{self, KeyPress};
use crate::player::Player;

/// The scripts that the web view runs: the canvas renderer, which pulls `/ffplayx/frame` on each animation frame and needs the constant `K` of the payload kinds and layer modes; the key bridge, which needs the constant `KEYS`; and the debug overlay.
const CANVAS_JS: &str = include_str!("../assets/js/desktop-canvas.js");
const KEYS_JS: &str = include_str!("../assets/js/desktop-keys.js");

/// Startup CLI arguments passed from `main` into `App`.
static LAUNCH: OnceLock<Launch> = OnceLock::new();

pub fn set_launch(launch: Launch) {
    LAUNCH
        .set(launch)
        .map_err(|_| "set already")
        .or_note("keep the command line");
}

pub fn take_launch() -> Option<Launch> {
    LAUNCH.get().cloned()
}

pub fn window_config() -> Config {
    let head = format!(
        "<style>{}\n{}\n{}\n{}\n{}</style>{}",
        include_str!("../assets/css/player.css"),
        include_str!("../assets/css/controls.css"),
        include_str!("../assets/css/menus.css"),
        include_str!("../assets/css/panel.css"),
        include_str!("../assets/css/overlays.css"),
        crate::page::head_script(),
    );
    let mut builder = WindowBuilder::new()
        .with_title("FFplayx")
        .with_decorations(false)
        .with_resizable(true)
        .with_inner_size(LogicalSize::new(1120.0, 680.0))
        .with_min_inner_size(LogicalSize::new(400.0, 320.0));
    match icon_from_memory(include_bytes!("../public/icon-512.png")) {
        Ok(icon) => builder = builder.with_window_icon(Some(icon)),
        Err(err) => ffplayx::noted::note("the window icon cannot be read", &err),
    }
    Config::new()
        .with_window(builder)
        .with_custom_head(head)
        .with_background_color((0, 0, 0, 255))
        .with_menu(None)
        .with_disable_context_menu(!cfg!(debug_assertions))
        .with_disable_dma_buf_on_wayland(false)
}

pub fn use_frame_handler(player: Player) {
    use_asset_handler("ffplayx", move |request, responder| {
        let uri = request.uri();
        let path = uri.path();
        if path == "/ffplayx/frame" {
            let query = parse_frame_query(uri.query().unwrap_or_default());
            let (payload, idle, wait_ms) = match player.engine.peek().as_ref() {
                Some(e) => {
                    let (p, wait_ms) = e.next_frame(query);
                    let idle = p.is_none() && !e.is_playing();
                    (p, idle, wait_ms)
                }
                None => (None, true, 0),
            };
            let with_wait = |mut builder: dioxus::desktop::wry::http::response::Builder| {
                if wait_ms > 0 {
                    builder = builder.header("X-Next-Ms", wait_ms.to_string());
                }
                builder
            };
            let resp = match payload {
                Some(bytes) => with_wait(
                    Response::builder()
                        .status(StatusCode::OK)
                        .header("Content-Type", "application/octet-stream")
                        .header("Cache-Control", "no-store"),
                )
                .body(bytes),
                None if idle => Response::builder()
                    .status(StatusCode::OK)
                    .header("Content-Type", "application/octet-stream")
                    .header("Cache-Control", "no-store")
                    .body(vec![FRAME_KIND_IDLE]),
                None => with_wait(
                    Response::builder()
                        .status(StatusCode::NO_CONTENT)
                        .header("Cache-Control", "no-store"),
                )
                .body(Vec::new()),
            };
            respond(responder, resp);
            return;
        }
        if path == "/ffplayx/preview" {
            let (seq, seconds) = parse_preview_query(uri.query().unwrap_or_default());
            let engine = player.engine.peek().clone();
            tokio::task::spawn_blocking(move || {
                let bmp = engine.and_then(|e| e.preview_bmp(seq, seconds));
                let resp = match bmp {
                    Some(bytes) => Response::builder()
                        .status(StatusCode::OK)
                        .header("Content-Type", "image/bmp")
                        .header("Cache-Control", "no-store")
                        .body(bytes),
                    None => Response::builder()
                        .status(StatusCode::NO_CONTENT)
                        .header("Cache-Control", "no-store")
                        .body(Vec::new()),
                };
                respond(responder, resp);
            });
            return;
        }
        if let Some(id_str) = path.strip_prefix("/ffplayx/cover/")
            && let Ok(wanted) = id_str.parse::<u64>()
            && let Ok(slot) = player.cover_data.peek().lock()
            && let Some((id, mime, bytes)) = slot.as_ref()
            && *id == wanted
            && let Ok(resp) = Response::builder()
                .status(StatusCode::OK)
                .header("Content-Type", mime.as_str())
                .header("Cache-Control", "no-store")
                .body(bytes.clone())
        {
            responder.respond(resp);
            return;
        }
        respond(
            responder,
            Response::builder()
                .status(StatusCode::NOT_FOUND)
                .body(Vec::new()),
        );
    });
}

/// Sends `resp`, or an empty error when it could not be built, so the page never waits.
fn respond(
    responder: dioxus::desktop::RequestAsyncResponder,
    resp: Result<Response<Vec<u8>>, dioxus::desktop::wry::http::Error>,
) {
    match resp {
        Ok(resp) => responder.respond(resp),
        Err(err) => {
            ffplayx::noted::note("cannot build the answer to the page", &err);
            let mut empty = Response::new(Vec::new());
            *empty.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
            responder.respond(empty);
        }
    }
}

pub fn use_desktop_bridge(player: Player, mut wake: impl FnMut() + Copy + 'static) {
    #[cfg(target_os = "linux")]
    use_hook(unlock_high_refresh_rate);

    use_effect(move || {
        let script = format!(
            "const K = {{ frameIdle: {FRAME_KIND_IDLE}, frameVideo: {FRAME_KIND_VIDEO}, \
             frameVideoYuv: {FRAME_KIND_VIDEO_YUV}, frameVisuals: {FRAME_KIND_VISUALS}, \
             layerRects: {LAYER_MODE_RECTS}, layerBarsOpaque: {LAYER_MODE_BARS_OPAQUE}, \
             layerBarsOverlay: {LAYER_MODE_BARS_OVERLAY} }};\n{CANVAS_JS}"
        );
        let _ = document::eval(&script);
    });

    use_effect(move || {
        let _ = (player.paused)();
        let _ = (player.active_seq)();
        let _ = player.visuals.read();
        let _ = (player.has_picture)();
        let _ = (player.speed)();
        player.wake_draw();
    });

    use_future(move || async move {
        let mut eval = document::eval(&format!(
            "const KEYS = {:?};\n{KEYS_JS}",
            keys::bound_keys()
        ));
        while let Ok(press) = eval.recv::<KeyPress>().await {
            if keys::handle(player, &press) {
                wake();
            }
        }
    });
}

#[cfg(target_os = "linux")]
fn unlock_high_refresh_rate() {
    use std::ffi::{c_char, c_int, c_void};

    use dioxus::desktop::wry::WebViewExtUnix;
    use webkit2gtk::WebViewExt;
    use webkit2gtk::glib::translate::ToGlibPtr;

    unsafe extern "C" {
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    }

    let Some(settings) = dioxus::desktop::window().webview.webview().settings() else {
        return;
    };
    let settings_ptr: *mut webkit2gtk::ffi::WebKitSettings = settings.to_glib_none().0;
    if settings_ptr.is_null() {
        return;
    }

    // WebKitGTK 2.42+ enables `PreferPageRenderingUpdatesNear60FPSEnabled` by default, dividing 120/144 Hz monitors down to 60/72 Hz. Resolve the feature API dynamically via `dlsym` so older WebKitGTK builds still load cleanly without missing symbols.
    unsafe {
        let get_all = dlsym(
            std::ptr::null_mut(),
            c"webkit_settings_get_all_features".as_ptr(),
        );
        let list_find = dlsym(std::ptr::null_mut(), c"webkit_feature_list_find".as_ptr());
        let set_enabled = dlsym(
            std::ptr::null_mut(),
            c"webkit_settings_set_feature_enabled".as_ptr(),
        );
        let list_unref = dlsym(std::ptr::null_mut(), c"webkit_feature_list_unref".as_ptr());
        if get_all.is_null() || list_find.is_null() || set_enabled.is_null() || list_unref.is_null()
        {
            return;
        }
        let get_all: unsafe extern "C" fn() -> *mut c_void = std::mem::transmute(get_all);
        let list_find: unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void =
            std::mem::transmute(list_find);
        let set_enabled: unsafe extern "C" fn(
            *mut webkit2gtk::ffi::WebKitSettings,
            *mut c_void,
            c_int,
        ) = std::mem::transmute(set_enabled);
        let list_unref: unsafe extern "C" fn(*mut c_void) = std::mem::transmute(list_unref);

        let features = get_all();
        if !features.is_null() {
            let feat = list_find(features, c"PreferPageRenderingUpdatesNear60FPS".as_ptr());
            if !feat.is_null() {
                set_enabled(settings_ptr, feat, 0);
            }
            list_unref(features);
        }
    }
}

/// Invisible border strips that start native window resizing for the desktop window.
#[component]
pub fn WindowEdges() -> Element {
    use dioxus::desktop::tao::window::ResizeDirection as Dir;
    use dioxus::html::input_data::MouseButton;

    let player = use_context::<Player>();
    if (player.fullscreen)() || (player.maximized)() {
        return rsx! {};
    }
    let edges = [
        ("edge-n", Dir::North),
        ("edge-s", Dir::South),
        ("edge-w", Dir::West),
        ("edge-e", Dir::East),
        ("edge-nw", Dir::NorthWest),
        ("edge-ne", Dir::NorthEast),
        ("edge-sw", Dir::SouthWest),
        ("edge-se", Dir::SouthEast),
    ];
    rsx! {
        for (cls, dir) in edges {
            div {
                class: "win-edge {cls}",
                onmousedown: move |event| {
                    if event.trigger_button() == Some(MouseButton::Primary) {
                        event.stop_propagation();
                        dioxus::desktop::window()
                            .window
                            .drag_resize_window(dir)
                            .or_note("resize the window");
                    }
                },
            }
        }
    }
}

fn parse_preview_query(query: &str) -> (u64, f64) {
    let (mut seq, mut ms) = (0u64, 0u64);
    for part in query.split('&') {
        let Some((k, v)) = part.split_once('=') else {
            continue;
        };
        match k {
            "seq" => seq = v.parse().unwrap_or(0),
            "t" => ms = v.parse().unwrap_or(0),
            _ => {}
        }
    }
    (seq, ms as f64 / 1000.0)
}

fn parse_frame_query(query: &str) -> FrameQuery {
    let mut out = FrameQuery {
        width: 0,
        height: 0,
        screen_height: 0,
        show_video: false,
        prefer_yuv: false,
        last_video_seq: 0,
    };
    for part in query.split('&') {
        let Some((k, v)) = part.split_once('=') else {
            continue;
        };
        match k {
            "w" => out.width = v.parse().unwrap_or(0),
            "h" => out.height = v.parse().unwrap_or(0),
            "sh" => out.screen_height = v.parse().unwrap_or(0),
            "video" => out.show_video = v == "1",
            "yuv" => out.prefer_yuv = v == "1",
            "vseq" => out.last_video_seq = v.parse().unwrap_or(0),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_asks_for_frames_and_previews_in_its_query() {
        let query = parse_frame_query("w=640&h=360&sh=1440&video=1&yuv=0&vseq=7&junk&x=1&w2=3");
        assert_eq!(
            (query.width, query.height, query.screen_height),
            (640, 360, 1440)
        );
        assert!(query.show_video && !query.prefer_yuv);
        assert_eq!(query.last_video_seq, 7);
        let empty = parse_frame_query("w=wide&video=yes");
        assert!(empty.width == 0 && !empty.show_video);

        assert_eq!(parse_preview_query("seq=3&t=1500"), (3, 1.5));
        assert_eq!(parse_preview_query("t=soon&seq"), (0, 0.0));
    }

    #[test]
    fn the_command_line_is_kept_for_the_app() {
        assert!(take_launch().is_none());
        set_launch(Launch::default());
        assert!(take_launch().is_some());
        // A second start keeps the first.
        set_launch(Launch::default());
        assert!(take_launch().is_some());
    }
}
