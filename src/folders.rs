//! Where the desktop player keeps files of its own.

use std::path::PathBuf;

/// Returns the folder of the player in the one that the environment variable `windows` names there, or `xdg` elsewhere, for which `under_home` in the home folder stands in.
pub fn own_folder(windows: &str, xdg: &str, under_home: &str) -> Option<PathBuf> {
    let named = |name: &str| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let base = if cfg!(windows) {
        named(windows)
    } else {
        named(xdg).or_else(|| named("HOME").map(|home| home.join(under_home)))
    };
    base.map(|base| base.join("ffplayx"))
}
