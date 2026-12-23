//! What the web view of one platform needs beyond what the window library does.

/// Tells the page that it is hidden while the window is minimized, which `WebView2` does not find out by itself, so that it stops drawing and playback counts the time out of view.
#[cfg(windows)]
pub(super) fn use_hidden_page_while_minimized() {
    use dioxus::desktop::tao::event::{Event, WindowEvent};
    use ffplayx::noted::OrNote;

    let mut shown = true;
    dioxus::desktop::use_wry_event_handler(move |event, _| {
        let Event::WindowEvent {
            event: WindowEvent::Resized(size),
            ..
        } = event
        else {
            return;
        };
        // A minimized window measures nothing.
        let show = size.width > 0 && size.height > 0;
        if show == shown {
            return;
        }
        shown = show;
        let desktop = dioxus::desktop::window();
        desktop
            .webview
            .set_visible(show)
            .or_note("tell the page whether it shows");
        if show && desktop.window.is_focused() {
            // The page was hidden as the window got the focus back.
            desktop.webview.focus().or_note("focus the page");
        }
    });
}

#[cfg(target_os = "linux")]
pub(super) fn unlock_high_refresh_rate() {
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
