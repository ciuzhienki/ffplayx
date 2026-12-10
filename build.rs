//! For the Windows desktop player only: the icon, from `packaging/windows/ffplayx.rc`; the FFmpeg DLL files load on first use instead of at start, so that `src/ffmpeg_dlls.rs` can find them in a folder that a package manager chose and explain what is missing, where Windows would only refuse to start the program. The DLL names, whose major versions change with FFmpeg, come from the `bin` folder of the shared build in `FFMPEG_DIR`, which `ffmpeg-sys-next` links against. The manifest of the program, `packaging/windows/ffplayx.manifest`, goes in too.

use std::path::PathBuf;

/// The libraries that the `ffmpeg-next` features of Cargo.toml link, and `swresample`, which `avfilter` loads.
const LIBRARIES: [&str; 6] = [
    "avcodec",
    "avfilter",
    "avformat",
    "avutil",
    "swresample",
    "swscale",
];

fn main() {
    println!("cargo:rerun-if-env-changed=FFMPEG_DIR");
    let windows = std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows");
    if !windows || std::env::var_os("CARGO_FEATURE_DESKTOP").is_none() {
        return;
    }
    let Some(bin) = std::env::var_os("FFMPEG_DIR").map(|dir| PathBuf::from(dir).join("bin")) else {
        fail(
            "FFMPEG_DIR is not set (hint: point it at a shared FFmpeg build, which has bin/ and lib/)",
        );
    };
    let names: Vec<String> = std::fs::read_dir(&bin)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
                .filter(|name| {
                    LIBRARIES.iter().any(|library| {
                        name.strip_prefix(library)
                            .and_then(|rest| rest.strip_prefix('-'))
                            .and_then(|rest| rest.strip_suffix(".dll"))
                            .is_some_and(|major| major.bytes().all(|b| b.is_ascii_digit()))
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    if names.len() != LIBRARIES.len() {
        fail(&format!(
            "{} lacks some of the DLLs of {} (hint: use a shared FFmpeg build)",
            bin.display(),
            LIBRARIES.join(", ")
        ));
    }
    // The player calls no function of `swresample`, which loads with `avfilter`, on first use too; a /DELAYLOAD of it would only draw the warning LNK4199 of the linker.
    for name in names.iter().filter(|name| !name.starts_with("swresample-")) {
        println!("cargo:rustc-link-arg-bins=/DELAYLOAD:{name}");
    }
    println!("cargo:rustc-link-arg-bins=delayimp.lib");
    // The manifest, which keeps Explorer from opening a console window beside the player.
    let manifest = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap_or_default())
        .join("packaging")
        .join("windows")
        .join("ffplayx.manifest");
    println!("cargo:rerun-if-changed={}", manifest.display());
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!(
        "cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}",
        manifest.display()
    );
    // The icon, which Explorer, the Start menu, and the types of file that `--register` or the MSI offers the player for take from the executable, as `ffplayx.exe,0`; the window sets its own at run time (src/desktop.rs), so without it only a start from a terminal shows one.
    println!("cargo:rerun-if-changed=packaging/windows/ffplayx.ico");
    if let Err(err) = embed_resource::compile("packaging/windows/ffplayx.rc", embed_resource::NONE)
        .manifest_required()
    {
        fail(&format!(
            "cannot compile packaging/windows/ffplayx.rc: {err}"
        ));
    }
    println!("cargo:rustc-env=FFPLAYX_FFMPEG_DLLS={}", names.join(";"));
    // The major version of FFmpeg, from a line such as `#define FFMPEG_VERSION "n9.1-2-g..."`, for the player to say which build to install.
    let header = bin
        .with_file_name("include")
        .join("libavutil")
        .join("ffversion.h");
    let major = std::fs::read_to_string(&header).ok().and_then(|text| {
        let version = text.split("FFMPEG_VERSION \"").nth(1)?;
        let digits: String = version
            .trim_start_matches('n')
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        (!digits.is_empty()).then_some(digits)
    });
    let Some(major) = major else {
        fail(&format!("{} names no FFmpeg version", header.display()));
    };
    println!("cargo:rustc-env=FFPLAYX_FFMPEG_MAJOR={major}");
}

fn fail(message: &str) -> ! {
    println!("cargo:warning={message}");
    std::process::exit(1);
}
