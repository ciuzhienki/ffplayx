<!-- region TEMPLATE MANAGED -->
<!-- endregion -->

# Contributing

Follow the guides in [`docs/style/`](docs/style/).

## Ways to Contribute

- To ask for a language, or to report a translation that seems wrong, open an issue that names the language and, for a wrong one, the text; the maintainer translates or checks it with an LLM, so it needs no pull request. Languages written right to left or needing complex shaping are not supported yet.
- For anything else, open an issue or a pull request, whichever suits the change. A pull request that fixes a bug comes with a native unit test for platform-free modules, an engine test under `--features desktop` for FFmpeg behavior, or a check in `scripts/smoke.mjs` for browser behavior.

## Architecture

One Cargo package holds a library (`src/lib.rs`) and the player binary (`src/main.rs`), split into three layers that depend only downward and compiled for one mutually exclusive target feature at a time: `web` (default, WebAssembly in the browser) or `desktop` (native `dioxus` desktop window with FFmpeg, in `WebKitGTK` on Linux and `WebView2` on Windows).

`viz` is pure Rust (`realfft`) and holds the `Visualizer` trait, the RGBA `Frame` buffer, the shared FFplay `Welch`-windowed FFT, and the `Rdft` and `Bars` modes. Because it uses no platform types, native unit tests cover the math in milliseconds on every feature set.

The media backend layer swaps by Cargo feature. Under `web`, `scope` (`web-sys`) taps one `<video>` element through Web Audio, mixes down to stereo into two `AnalyserNode`s, and drives stacked canvas layers on each animation frame (or a 20 ms timer while hidden for picture-in-picture). Under `desktop`, `engine` (`ffmpeg-next` and `cpal`) reads local and remote media on a worker thread, runs an FFmpeg `abuffer`/`atempo`/`aformat` filter graph for pitch-preserving speed and sample-rate conversion, taps samples directly in the `cpal` output callback for sample-accurate sync, decodes video frames and embedded text subtitles, and packs dirty visual regions or scaled RGBA video frames into binary payloads served through a custom `dioxus-desktop` asset handler (`/ffplayx/frame`).

The player UI (`src/app/`, `src/player/`, `src/bar/`, and panels, using `dioxus`) is shared across both features. Under `web`, startup enforces the release content security policy, loads the browser's language table from `wording` (`web` feature), and connects Media Session, the service worker, and Document Picture-in-Picture. Under `desktop`, startup parses CLI arguments (`src/cli.rs`), picks the system locale from embedded tables via `wording` (`icu` feature), embeds stylesheets into the window `<head>`, and bridges global shortcuts and `requestAnimationFrame` canvas fetches from the `WebKitGTK` view. Pointer work that a round trip to Rust would slow down, lives in `public/ui.js` for both features, dragging the playlist and its rows in `public/panel.js`, and what the page does with the picture of the stage (frame steps, pictures, and the statistics it measures) in `public/stage.js`: the page loads all three before the app starts, and `src/page.rs` calls their functions through `wasm-bindgen` on web and from `document::eval` on desktop, whose window runs the scripts from its `<head>`.

When a track plays, audio and visual updates flow across the three layers as follows:

```mermaid
flowchart LR
  source["Media source"] --> backend["Backend: scope (web) or engine (desktop)"]
  backend --> speakers["Speakers"]
  backend -->|"L and R samples"| viz["Analysis and modes (viz)"]
  viz -->|"changed regions"| canvas["Canvas layers (DOM or /ffplayx/frame)"]
  player["Shared player UI (dioxus)"] -->|"state and layers"| backend
```

### Decisions

FFplay derives its FFT size and visible band from window height and sample rate, whereas browsers and sound servers run at the device rate (often 48 kHz) in windows of any size. `viz` keeps the device sample rate, sizes its FFT to match the time span of FFplay at the file's own rate (from its tags, at most 48 kHz, or the device rate when they do not say), and maps bins from `screen.height` to canvas rows on both targets. A frame that comes late draws its columns from the older audio of their own time (`viz::CatchUp`), so a stall leaves no run of identical columns.

Drawing in device pixels made single dark specks sharp on HiDPI screens instead of softened as SDL linear scaling does, and CSS `mix-blend-mode: screen` dropped Chromium from 60 to 20 fps without a GPU. Drawing in CSS pixels and uploading overlay layers with `viz::brightness_to_alpha` keeps 60 fps while leaving the bottom layer pixel-identical to FFplay.

Browsers allow one Web Audio source per media element, resizing a canvas restarts the spectrogram, and moving `<video>` into a Document Picture-in-Picture window breaks `dioxus` event delegation. Keeping one `<video>` element on a full-page stage beneath floating panels and drawing frames onto a PiP canvas avoids all three.

On desktop, pushing frames over `document::eval` would require base64 encoding and could queue backpressure behind slow paints. Serving raw binary `ArrayBuffer` payloads from `use_asset_handler("ffplayx", ...)` on a `requestAnimationFrame` pull loop avoids serialization overhead, skips unchanged frames with HTTP 204, and embeds the four stylesheets and locale tables into one self-contained binary for clean RPM packaging.

Using FFmpeg's `abuffer`/`atempo`/`aformat` filter graph instead of a separate rate converter and pitch shifter handles arbitrary channel layouts, sample formats, output rates, and `0.1x` to `16x` playback speed in one pipeline. Tapping PCM inside the `cpal` callback rather than on decode keeps the spectrogram locked to the audio leaving the speakers.

The release page's content security policy allows no `'unsafe-eval'`, so `document::eval`, which builds a `Function` from a string, fails on web; shared code calls `public/ui.js` and the scripts beside it through `src/page.rs` instead, and only desktop-only code evaluates scripts. The scripts are classic ones under `public/` rather than a `wasm-bindgen` module snippet because `dx` hashes the main JavaScript file by the glue alone, so a changed snippet would keep the name of the old one under immutable caching.

`web-sys` puts Media Session behind `--cfg=web_sys_unstable_apis` and lacks Document PiP, so `session` and `pip` bind the few APIs directly to keep the web build free of extra flags. Release web builds inject the `<meta>` CSP before `dioxus` starts, while debug builds skip it because `dx` injects an inline script and web font. `Cargo.toml` overrides `dx`'s default size profile with `opt-level = 3` and LTO in `wasm-release` because spectrum analysis runs every frame, and `mise.toml` turns on WebAssembly SIMD (`CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS`) for the per-pixel loops, because Git ignores `.cargo/config.toml`. The `release` profile uses thin LTO so that a desktop build to try stays quick, while the packages build with the `dist` profile (full LTO, one codegen unit) for about 15% less binary.

The Windows packages leave out FFmpeg, which Scoop or WinGet installs beside them, rather than ship its DLL files in each MSI. Windows refuses to start a program whose DLL files it cannot find, without saying where they should be, so `build.rs` delays them to their first use, and `src/ffmpeg_dlls.rs` finds them first, in folders that Windows would not search, or names the package to install. The DLL names change with the major version of FFmpeg, which must stay that of `ffmpeg-sys-next` in `Cargo.lock`; the Windows build of `ffplayx-packaging` takes the newest build of BtbN in that version. `ffplayx.exe` stays a console program, which a shell waits for and prints the output of, as the CLI needs; its manifest asks Windows 11 24H2 and later to open no console window when Explorer starts it, and on older Windows `main` closes the window that opens.

### Invariants

- Copy a `dioxus` signal into a local before calling an action that writes it; keeping a read guard alive across the write panics at run time with `AlreadyBorrowed`.
- Open and close the Document Picture-in-Picture window from a zero-delay timer in `dioxus` handlers; Firefox dispatches re-entrant events during `requestWindow` and `close` that otherwise panic with `RefCell already borrowed` in `generational-box`.
- Ignore clicks while a PiP window is opening (otherwise the browser closes the first window and its `pagehide` tears down the second), and cast objects from the PiP document with `unchecked_into` because `instanceof` fails across realms.
- Keep `keys::handle` and `keys::ALL` in sync for both `web` and `desktop`; no test compares them, so a mismatch makes the help panel and `aria-keyshortcuts` lie.
- Format numbers in Rust before passing them to `t!`, and keep `data-languages` in `index.html`, `i18n::LANGUAGES`, the embedded table list in `src/i18n.rs`, and `public/locales/` aligned (`mise run test` checks tables and script attributes).
- Keep `viz` faithful to `ffplay -showmode rdft`, including dark specks from phase cancellation and CSS-pixel canvases; unit tests check the formulas and the smoke test checks rendered tones, not visual polish.

### Code Map

Start at `src/lib.rs` (`viz/`, `scope/` for `web`, `engine/` for `desktop`) and `src/main.rs` (feature selection and startup), with `App` in `src/app/` (the idle panels in `idle.rs`, and the browser-only effects in `web.rs`). Shared player state and actions live in `src/player/` (with desktop engine polling and CLI launch in `src/player/desktop.rs`), desktop window and canvas bridge glue in `src/desktop.rs` and `src/cli.rs`, UI components in `src/bar/`, `src/panel.rs`, `src/overlay.rs`, `src/widgets.rs`, `src/info.rs`, and `src/pip.rs`, and platform-free logic (`playlist/`, `subtitle.rs`, `speed.rs`, `visual.rs`, `tags.rs`, `address.rs`, `i18n.rs`) directly under `src/`. Static web bundle files live in `public/` (with `ui.js`, `panel.js`, and `stage.js`, the page scripts of both features, and their bridge `src/page.rs`), stylesheets in `assets/css/`, the desktop web view's canvas renderer and key bridge in `assets/js/`, the statistics panel of the backtick key in `src/stats.rs` with its data in `src/player/stats.rs`, the desktop entry and AppStream metadata that every package installs in `packaging/`, with the manifest that `build.rs` builds into the Windows program in `packaging/windows/`, the FFmpeg DLL files that `build.rs` delays and `src/ffmpeg_dlls.rs` finds at start, the offline PCM renderer in `examples/render.rs`, and the headless Chromium check in `scripts/smoke` and `scripts/smoke.mjs`, whose WCAG checks come from `scripts/test/a11y.mjs`.

## Development

### Setup

Install `rustup` and [mise](https://mise.jdx.dev), activate mise in your shell, and run in each clone:

```sh
mise trust && mise run setup:rust
mise install
mise run init
mise run serve:dioxus
```

`setup:rust` installs the Rust toolchain unless `rustup` has one, with `clippy`, `rustfmt`, `llvm-tools-preview` for the coverage of `test:rust`, and the WebAssembly target. To build or test the `desktop` feature, and run every check on Fedora, install the system packages first, which `scripts/setup/fedora` lists; CI runs both on Fedora too:

```sh
mise run setup:fedora
```

To build the `desktop` feature on Windows, unpack a shared FFmpeg build of BtbN (`win64-lgpl-shared`) in the major version of `ffmpeg-sys-next` in `Cargo.lock`, set `FFMPEG_DIR` to its folder, `LIBCLANG_PATH` to the `bin` folder of LLVM, and `RUSTFLAGS` to `-C link-arg=/STACK:8388608`, without which `bindgen` overflows the stack of the build script of `ffmpeg-sys-next`, and run `cargo build --no-default-features --features desktop`; `build.rs` takes the DLL names from that build, and the player finds the DLL files on `PATH`.

`dx` must match the minor version of the `dioxus` crate (`mise run check` verifies this). To develop `wording` alongside the player, clone it next to this repository and patch it in `.cargo/config.toml` (which Git ignores):

```toml
[patch."https://github.com/ciuzhienki/wording.git"]
wording = { path = "../wording" }
```

### Workflow

Keep code that needs no platform API in shared modules so `mise run test` covers both `web` and `desktop` natively in seconds; its `test:a11y` also checks the release web bundle, which `build:dioxus` and the smoke test share, against WCAG in headless Chromium, and `mise run test:a11y:dev` checks the one of the dev profile, which builds again faster after a change. Run `mise run ci` before pushing or releasing; `.github/workflows/ci.yml` runs it with the smoke test on Fedora for each push and pull request, and for the tag of a release packs the web app with `package:web` and publishes it with `goreleaser`, which `.goreleaser.yaml` sets to write `SHA256SUMS` and sign it with `cosign`. The workflow only starts tasks and commands, and keeps the caches, among them the one of `sccache`, so that another CI service needs only a file of its own to run them; it sets `MISE_ENV=runner` for the tools of `mise.runner.toml`, which only the runners of CI need and which `mise install` skips elsewhere. Run `mise run serve:desktop -- <file>` to try the native player locally, which builds it with the `release` profile and starts it. The packages, the `Flatpak`, the RPM, and the Windows MSI, build in [`ffplayx-packaging`](https://github.com/ciuzhienki/ffplayx-packaging), from the source of FFplayx at a release, or at the main branch before the first; its weekly build finds what breaks one of them, such as a change that builds on Linux alone.

The desktop player keeps the FFmpeg libraries silent, as their warnings mean nothing to people watching; set `FFPLAYX_FFMPEG_LOG` to a level such as `warning` or `debug` to see them on the terminal. The backtick key's statistics show the engine's state, and the drawing times of the web view.

Run `mise run smoke` to drive the release web bundle in headless Chromium (requires `ffmpeg` with `libvpx` and `libopus`, `node`, `python3`, Chromium, and the `axe-core` that `mise install` puts in place). In each state it passes through, such as the playlist, help, menus, and a phone-sized window, `axe-core` checks the page against WCAG 2.2 A and AA, contrast included, and any violation fails the test. Pass `ONLINE=1 mise run smoke` to also verify the remote example link in `README.md`, or `PUBLIC=target/dx/ffplayx/debug/web/public scripts/smoke` to test a debug bundle.

To compare spectrogram output directly against `ffplay -showmode rdft` without a display, run `cargo run --release --example render -- <pcm> <width> <height>` on a 44.1 kHz stereo s16le file.

To add a language, copy `public/locales/zh-Hans.json` to `<tag>.json`, translate the values, add the tag to `data-languages` in `index.html`, `LANGUAGES` and the embedded table list in `src/i18n.rs`, and run `mise run test`; tags that share a language and script, such as `pt-BR` and `pt-PT`, need finer matching before both are added. To add a visual mode, implement `viz::Visualizer` in `src/viz/`, add a variant in `src/visual.rs`, and construct it in `visualizer` in `src/player/layers.rs`.

### Deploy

The site serves static files at <https://ffplayx.ciuzhienki.org>. `mise run deploy:dioxus -- <host> [<dir>]` rebuilds the release bundle from scratch, copies it over SSH into `<dir>/releases/<UTC timestamp>/` (hard-linking unchanged files), atomically switches `<dir>/current`, and keeps five releases (`-k`); pass `-n` to ship the existing bundle or `-b` to roll back. `<host>` is a `Host` entry in `~/.ssh/config`, and `<dir>` defaults to `/srv/ffplayx`.

The web server for `<dir>/current` needs HTTPS (for app installation and the service worker), MIME types for `.wasm` (`application/wasm`) and `.webmanifest` (`application/manifest+json`), `Cache-Control: public, max-age=31536000, immutable` for hashed files under `assets/`, and `Cache-Control: no-cache` for files without a hash (`index.html`, `sw.js`, `ui.js`, `manifest.webmanifest`, `locales/`, and icons). Disable any CDN or proxy script injection (such as Cloudflare Rocket Loader or Web Analytics), because the page's CSP blocks injected scripts. After deploying, verify headers on `/`, `/sw.js`, and a `.wasm` file under `/assets/` with `curl -sI`.
