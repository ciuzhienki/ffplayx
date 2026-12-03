//! The page as an installable web app: the content security policy that keeps it off the
//! network, the service worker that keeps its own files for offline use, and files that the
//! system opens with it or shares with it.

use js_sys::{Array, Function, Promise, Reflect};
use wasm_bindgen::prelude::*;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{File, UrlSearchParams};

use crate::files::Picked;
use ffplayx::noted::OrNote;

/// What the page may load: its own files, files the user picks (blob URLs), and media at
/// web addresses the user adds or a playlist names. Everything else, including `fetch` to
/// other servers, is blocked by the browser; only a playlist that the page's address names
/// may be fetched from its server (see [`crate::address::Requested`]).
pub const POLICY: &str = "default-src 'none'; \
    script-src 'self' 'wasm-unsafe-eval'; \
    style-src 'self' 'unsafe-inline'; \
    img-src 'self' blob: data:; \
    media-src 'self' blob: http: https:; \
    connect-src 'self'; \
    font-src 'self'; \
    manifest-src 'self'; \
    worker-src 'self'; \
    base-uri 'none'; \
    form-action 'none'";

/// Puts [`POLICY`] in force, with `connect` (origins such as `https://example.com`) added to
/// what `fetch` may reach; call it before anything else runs.
///
/// The policy goes in as a `<meta>` element, which browsers enforce from then on and which
/// cannot be loosened later. Debug builds skip it: the `dx` development server adds an
/// inline script and a web font, which it would block.
pub fn enforce_policy(connect: &[String]) -> Result<(), JsValue> {
    if cfg!(debug_assertions) {
        return Ok(());
    }
    let document = web_sys::window()
        .and_then(|w| w.document())
        .ok_or_else(|| JsValue::from_str("no document"))?;
    let meta = document.create_element("meta")?;
    meta.set_attribute("http-equiv", "Content-Security-Policy")?;
    let policy = if connect.is_empty() {
        POLICY.to_string()
    } else {
        POLICY.replace(
            "connect-src 'self';",
            &format!("connect-src 'self' {};", connect.join(" ")),
        )
    };
    meta.set_attribute("content", &policy)?;
    document
        .head()
        .ok_or_else(|| JsValue::from_str("no head"))?
        .prepend_with_node_1(&meta)
}

/// Registers the service worker, which serves the page's own files when offline. Debug
/// builds skip it, so the development server's reloads are never served from a cache.
pub async fn register_worker() -> Result<(), JsValue> {
    if cfg!(debug_assertions) {
        return Ok(());
    }
    let navigator: JsValue = web_sys::window()
        .ok_or_else(|| JsValue::from_str("no window"))?
        .navigator()
        .into();
    let container = Reflect::get(&navigator, &"serviceWorker".into())?;
    // Plain HTTP pages other than localhost have no service workers.
    if container.is_undefined() {
        return Ok(());
    }
    let registered = Reflect::get(&container, &"register".into())?
        .dyn_into::<Function>()?
        .call1(&container, &"./sw.js".into())?
        .dyn_into::<Promise>()?;
    JsFuture::from(registered).await.map(drop)
}

/// Calls `open` with the files each time the system opens files with the installed app, in
/// Chromium-based browsers; elsewhere it does nothing.
pub fn on_launch(open: impl Fn(Vec<Picked>) + 'static) -> Result<(), JsValue> {
    let window: JsValue = web_sys::window()
        .ok_or_else(|| JsValue::from_str("no window"))?
        .into();
    let queue = Reflect::get(&window, &"launchQueue".into())?;
    if queue.is_undefined() {
        return Ok(());
    }
    let open = std::rc::Rc::new(open);
    let consumer = Closure::<dyn FnMut(JsValue)>::new(move |params: JsValue| {
        let open = open.clone();
        wasm_bindgen_futures::spawn_local(async move {
            match launched_files(&params).await {
                Ok(files) if !files.is_empty() => open(files),
                Ok(_) => {}
                Err(err) => web_sys::console::error_2(&"E read launched files:".into(), &err),
            }
        });
    });
    Reflect::get(&queue, &"setConsumer".into())?
        .dyn_into::<Function>()?
        .call1(&queue, consumer.as_ref())?;
    // The queue keeps calling the consumer for the page's whole life.
    consumer.forget();
    Ok(())
}

/// Calls `open` once with the files shared with the installed app (the manifest's
/// `share_target`, on Android): the share opens the page at `?shared`, and the service
/// worker hands the files over when the page asks. Does nothing at any other address.
/// Shared links need nothing here: the worker opens the page with them as `url`.
pub fn on_shared(open: impl FnOnce(Vec<Picked>) + 'static) -> Result<(), JsValue> {
    let window = web_sys::window().ok_or_else(|| JsValue::from_str("no window"))?;
    if !UrlSearchParams::new_with_str(&window.location().search()?)?.has("shared") {
        return Ok(());
    }
    // The address only tells the page to ask; a reload must not ask again.
    let history = Reflect::get(&window, &"history".into())?;
    Reflect::get(&history, &"replaceState".into())?
        .dyn_into::<Function>()?
        .call3(&history, &JsValue::NULL, &"".into(), &"./".into())?;
    let navigator: JsValue = window.navigator().into();
    let container = Reflect::get(&navigator, &"serviceWorker".into())?;
    if container.is_undefined() {
        return Err(JsValue::from_str("this browser has no service workers"));
    }
    let open = std::cell::RefCell::new(Some(open));
    let receive = Closure::<dyn FnMut(JsValue)>::new(move |event: JsValue| {
        let files = Reflect::get(&event, &"data".into())
            .and_then(|data| Reflect::get(&data, &"shared".into()))
            .ok()
            .and_then(|files| files.dyn_into::<Array>().ok());
        // Other messages are not the answer.
        let Some(files) = files else {
            return;
        };
        let picked = files
            .iter()
            .filter_map(|file| file.dyn_into::<File>().ok())
            .map(|file| Picked {
                path: file.name(),
                file,
                from_folder: false,
            })
            .collect();
        if let Some(open) = open.borrow_mut().take() {
            open(picked);
        }
    });
    Reflect::get(&container, &"addEventListener".into())?
        .dyn_into::<Function>()?
        .call2(&container, &"message".into(), receive.as_ref())?;
    receive.forget();
    // Messages from the worker wait until the page says it listens.
    Reflect::get(&container, &"startMessages".into())?
        .dyn_into::<Function>()?
        .call0(&container)?;
    let ask = Closure::<dyn FnMut(JsValue)>::new(|registration: JsValue| {
        let worker = Reflect::get(&registration, &"active".into()).unwrap_or(JsValue::NULL);
        let post = Reflect::get(&worker, &"postMessage".into())
            .ok()
            .and_then(|f| f.dyn_into::<Function>().ok());
        if let Some(post) = post {
            post.call1(&worker, &"shared-files".into())
                .or_note("ask the service worker for shared files");
        }
    });
    // The promise of the answer, which `ask` handles.
    let _answered = Reflect::get(&container, &"ready".into())?
        .dyn_into::<Promise>()?
        .then(&ask);
    ask.forget();
    Ok(())
}

/// Reads the files of a launch, which come as file handles.
async fn launched_files(params: &JsValue) -> Result<Vec<Picked>, JsValue> {
    let handles: Array = Reflect::get(params, &"files".into())?.dyn_into()?;
    let mut files = Vec::new();
    for handle in handles.iter() {
        let read = Reflect::get(&handle, &"getFile".into())?
            .dyn_into::<Function>()?
            .call0(&handle)?
            .dyn_into::<Promise>()?;
        let file: File = JsFuture::from(read).await?.dyn_into()?;
        files.push(Picked {
            path: file.name(),
            file,
            from_folder: false,
        });
    }
    Ok(files)
}
