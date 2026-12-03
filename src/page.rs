//! Calls into `public/ui.js`, `public/panel.js`, and `public/stage.js`, the scripts that do in the page what is
//! faster there than a round trip to Rust, the same way on both targets.
//!
//! The page loads the scripts before the app starts (`index.html`); the desktop window runs
//! them from its `<head>` ([`head_script`]). Web calls its functions through `wasm-bindgen`, as the
//! release page's content security policy forbids evaluating strings, which `document::eval`
//! does; desktop evaluates one short line per call.

use std::fmt::Write as _;

use ffplayx::noted::OrNote;
#[cfg(feature = "web")]
use futures_channel::mpsc::{UnboundedReceiver, unbounded};
#[cfg(feature = "web")]
use wasm_bindgen::prelude::*;

/// The scripts as they are, in the order the page loads them, for the desktop window's
/// `<head>`.
#[cfg(any(feature = "desktop", test))]
const SCRIPTS: [&str; 3] = [
    include_str!("../public/ui.js"),
    include_str!("../public/panel.js"),
    include_str!("../public/stage.js"),
];

/// The `<script>` elements for the desktop window's `<head>`.
#[cfg(feature = "desktop")]
pub fn head_script() -> String {
    SCRIPTS
        .iter()
        .map(|script| format!("<script>\n{script}</script>"))
        .collect()
}

/// A value passed to a function of the script.
#[derive(Clone, Debug)]
pub enum Arg {
    Number(f64),
    Text(String),
}

impl From<f64> for Arg {
    fn from(value: f64) -> Self {
        Self::Number(value)
    }
}

impl From<u32> for Arg {
    fn from(value: u32) -> Self {
        Self::Number(f64::from(value))
    }
}

impl From<usize> for Arg {
    fn from(value: usize) -> Self {
        Self::Number(value as f64)
    }
}

impl From<String> for Arg {
    fn from(value: String) -> Self {
        Self::Text(value)
    }
}

impl From<&str> for Arg {
    fn from(value: &str) -> Self {
        Self::Text(value.to_string())
    }
}

#[cfg(feature = "web")]
impl From<&Arg> for JsValue {
    fn from(arg: &Arg) -> Self {
        match arg {
            Arg::Number(n) => Self::from_f64(*n),
            Arg::Text(text) => Self::from_str(text),
        }
    }
}

/// Writes `args` as JavaScript literals, separated by commas.
#[cfg_attr(not(any(feature = "desktop", test)), allow(dead_code))]
fn js_args(args: &[Arg]) -> String {
    let mut out = String::new();
    for (i, arg) in args.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        match arg {
            Arg::Number(n) if n.is_finite() => {
                write!(out, "{n}").or_note("write a number");
            }
            Arg::Number(_) => out.push_str("NaN"),
            Arg::Text(text) => {
                out.push('"');
                for c in text.chars() {
                    match c {
                        '"' | '\\' => {
                            out.push('\\');
                            out.push(c);
                        }
                        c if c.is_control() || c == '<' => {
                            write!(out, "\\u{:04x}", u32::from(c)).or_note("escape a character");
                        }
                        c => out.push(c),
                    }
                }
                out.push('"');
            }
        }
    }
    out
}

#[cfg(feature = "web")]
#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = window, js_name = __ffplayxUi)]
    fn js_call(name: &str, args: js_sys::Array);
}

/// Calls the function `name` of the script with `args`.
pub fn call(name: &str, args: &[Arg]) {
    #[cfg(feature = "web")]
    js_call(name, args.iter().map(JsValue::from).collect());
    #[cfg(feature = "desktop")]
    {
        let _ = dioxus::document::eval(&format!(
            "window.__ffplayxUi({name:?}, [{}]);",
            js_args(args)
        ));
    }
}

/// What a function of the script sends, as [`listen`] starts it.
pub struct Messages {
    #[cfg(feature = "web")]
    receiver: UnboundedReceiver<String>,
    #[cfg(feature = "desktop")]
    eval: dioxus::document::Eval,
}

impl Messages {
    /// Waits for the next message; `None` once there will be none.
    pub async fn next(&mut self) -> Option<String> {
        #[cfg(feature = "web")]
        {
            self.receiver.recv().await.ok()
        }
        #[cfg(feature = "desktop")]
        {
            self.eval.recv::<String>().await.ok()
        }
    }
}

/// Calls the function `name` of the script with `args` and a function that sends a string
/// to the returned [`Messages`]. Messages sent after it is dropped are lost.
pub fn listen(name: &str, args: &[Arg]) -> Messages {
    #[cfg(feature = "web")]
    {
        let (sender, receiver) = unbounded();
        // JavaScript owns the function, which its garbage collector drops with the listeners
        // that hold it.
        let send = Closure::<dyn Fn(String)>::new(move |message| {
            sender
                .unbounded_send(message)
                .or_note("send a page message, whose listener may be gone");
        })
        .into_js_value();
        let list: js_sys::Array = args.iter().map(JsValue::from).collect();
        list.push(&send);
        js_call(name, list);
        Messages { receiver }
    }
    #[cfg(feature = "desktop")]
    {
        let separator = if args.is_empty() { "" } else { ", " };
        let eval = dioxus::document::eval(&format!(
            "window.__ffplayxUi({name:?}, [{}{separator}(message) => dioxus.send(message)]);",
            js_args(args)
        ));
        Messages { eval }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scripts_can_sit_in_script_tags() {
        assert!(SCRIPTS[0].contains("window.__ffplayxUi = "));
        for script in &SCRIPTS[1..] {
            assert!(script.contains("Object.assign(window.__ffplayxFunctions"));
        }
        for script in SCRIPTS {
            assert!(!script.to_ascii_lowercase().contains("</script"));
        }
    }

    #[test]
    fn arguments_become_javascript_literals() {
        let args = [
            Arg::from(4.5),
            Arg::from(3_u32),
            Arg::from("a \"b\"\\</script>\n"),
            Arg::Number(f64::NAN),
        ];
        assert_eq!(
            js_args(&args),
            r#"4.5, 3, "a \"b\"\\\u003c/script>\u000a", NaN"#
        );
    }
}
