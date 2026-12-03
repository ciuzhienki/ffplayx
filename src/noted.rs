//! Failures that leave the user nothing to do, such as one while letting go of a resource
//! that is not needed any more: they go to the browser's console or the terminal, so that
//! they are not lost, rather than to a message.

use std::fmt::Debug;

/// Logs the failure of what `context` names, unless `self` succeeded.
pub trait OrNote {
    fn or_note(self, context: &str);
}

impl<T, E: Debug> OrNote for Result<T, E> {
    fn or_note(self, context: &str) {
        if let Err(err) = self {
            note(context, &err);
        }
    }
}

/// Logs that what `context` names failed with `detail`.
pub fn note(context: &str, detail: &dyn Debug) {
    let text = format!("W ffplayx: {context}: {detail:?}");
    #[cfg(all(target_arch = "wasm32", feature = "web"))]
    web_sys::console::warn_1(&text.into());
    #[cfg(not(all(target_arch = "wasm32", feature = "web")))]
    eprintln!("{text}");
}
