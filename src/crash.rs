//! What the desktop player leaves behind when it stops working: a panic is written to the terminal and to `$XDG_STATE_HOME/ffplayx/crash.txt`, since a player started from a menu has no terminal, and the next start says so and names the file.

use std::path::PathBuf;

use crate::i18n::t;

/// Writes each panic to the terminal and to [`crash_file`], after the hook set before.
pub fn record_panics() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        previous(info);
        let backtrace = std::backtrace::Backtrace::force_capture();
        let text = format!(
            "FFplayx {} stopped working: {info}\n\n{backtrace}\n",
            env!("CARGO_PKG_VERSION")
        );
        let Some(path) = crash_file() else {
            eprintln!("E ffplayx: no HOME or XDG_STATE_HOME to write the crash report in");
            return;
        };
        let written = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&path, text));
        match written {
            Ok(()) => eprintln!("E ffplayx: wrote {}", path.display()),
            Err(err) => eprintln!("E ffplayx: cannot write {}: {err}", path.display()),
        }
    }));
}

/// Returns what to tell about a crash of the last run, once: the report then moves to `crash-seen.txt`, where the next crash does not find it.
pub fn last_crash() -> Option<String> {
    let path = crash_file()?;
    let text = std::fs::read_to_string(&path).ok()?;
    let seen = path.with_file_name("crash-seen.txt");
    let kept = match std::fs::rename(&path, &seen) {
        Ok(()) => seen,
        Err(err) => {
            eprintln!("W ffplayx: cannot move {}: {err}", path.display());
            path
        }
    };
    let first = text.lines().next().unwrap_or_default();
    Some(t!(
        "{first}; the player closed then. Details: {path}",
        first,
        path = kept.display()
    ))
}

#[cfg(windows)]
fn crash_file() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .filter(|v| !v.is_empty())
        .map(|d| PathBuf::from(d).join("ffplayx").join("crash.txt"))
}

#[cfg(not(windows))]
fn crash_file() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|v| !v.is_empty())
                .map(|h| PathBuf::from(h).join(".local").join("state"))
        })?;
    Some(base.join("ffplayx").join("crash.txt"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_media::TestMedia;

    #[test]
    fn a_crash_is_written_and_told_once_at_the_next_start() {
        let media = TestMedia::new("crash");
        // SAFETY: `cargo nextest` runs each test in a process of its own, before any other thread reads the environment.
        unsafe { std::env::set_var("XDG_STATE_HOME", media.path("state")) };
        assert_eq!(last_crash(), None);
        record_panics();
        let crashed = std::thread::spawn(|| panic!("the test stops here")).join();
        assert!(crashed.is_err());
        let told = last_crash().unwrap();
        assert!(told.starts_with("FFplayx "), "{told}");
        assert!(told.contains("panicked at"), "{told}");
        let seen = media.path("state/ffplayx/crash-seen.txt");
        assert!(told.contains(&*seen.to_string_lossy()), "{told}");
        let report = std::fs::read_to_string(seen).unwrap();
        assert!(report.contains("the test stops here"), "{report}");
        assert_eq!(last_crash(), None);
    }
}
