//! Finds the FFmpeg DLL files of the Windows desktop player, which it does not ship. `build.rs`
//! makes them load on first use, from the folders that Windows searches, `PATH` last; this
//! adds the folder of an FFmpeg that a package manager installed to `PATH` first.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The file names of the DLL files, such as `avcodec-62.dll`, from `build.rs`.
const DLLS: &str = env!("FFPLAYX_FFMPEG_DLLS");
/// The major version of FFmpeg that the DLL files come with, such as 9, from `build.rs`.
const MAJOR: &str = env!("FFPLAYX_FFMPEG_MAJOR");

/// Makes the FFmpeg DLL files loadable, or says how to install them. Call it before any other
/// thread starts, since it changes the environment.
pub fn locate() -> Result<(), String> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let searched = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
        .into_iter()
        .chain(std::env::split_paths(&path));
    if searched.into_iter().any(|dir| complete(&dir)) {
        return Ok(());
    }
    let Some(found) = installed().into_iter().find(|dir| complete(dir)) else {
        return Err(format!(
            "ffplayx needs the shared DLLs of FFmpeg {MAJOR} ({}), which it finds next to \
             ffplayx.exe, on PATH, in FFMPEG_DIR, or where WinGet installs them. Install them \
             with `scoop install ffmpeg-shared`, or find a build with \
             `winget search BtbN.FFmpeg.LGPL.Shared.{MAJOR}.` and install it with \
             `winget install <its ID>`, then start ffplayx again.",
            DLLS.replace(';', ", ")
        ));
    };
    let mut joined = OsString::from(found.as_os_str());
    if !path.is_empty() {
        joined.push(";");
        joined.push(&path);
    }
    // SAFETY: `main` calls this before it starts any thread, so nothing reads the environment
    // at the same time.
    unsafe { std::env::set_var("PATH", joined) };
    Ok(())
}

/// Whether `dir` holds every DLL.
fn complete(dir: &Path) -> bool {
    DLLS.split(';').all(|name| dir.join(name).is_file())
}

/// The `bin` folders of FFmpeg from Scoop, which sets `FFMPEG_DIR`, and from WinGet, which
/// unpacks a portable package into a folder of its archive under
/// `Microsoft\WinGet\Packages\<id>_<source>` of the local app data for the user, or
/// `WinGet\Packages` of Program Files for every user.
fn installed() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("FFMPEG_DIR")
        .map(|dir| PathBuf::from(dir).join("bin"))
        .into_iter()
        .collect();
    let roots = [
        std::env::var_os("LOCALAPPDATA")
            .map(|d| PathBuf::from(d).join(r"Microsoft\WinGet\Packages")),
        std::env::var_os("ProgramFiles").map(|d| PathBuf::from(d).join(r"WinGet\Packages")),
    ];
    for root in roots.into_iter().flatten() {
        let Ok(packages) = std::fs::read_dir(&root) else {
            continue;
        };
        let mut found: Vec<PathBuf> = packages
            .filter_map(Result::ok)
            .filter(|package| {
                let name = package.file_name().to_string_lossy().to_ascii_lowercase();
                name.contains("ffmpeg") && name.contains("shared")
            })
            .filter_map(|package| std::fs::read_dir(package.path()).ok())
            .flatten()
            .filter_map(Result::ok)
            .map(|folder| folder.path().join("bin"))
            .collect();
        // The newest build of a release branch sorts last by its folder name.
        found.sort();
        found.reverse();
        dirs.extend(found);
    }
    dirs
}
