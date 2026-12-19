<!-- region TEMPLATE MANAGED -->

# Contributing

Follow the style guides in [`docs/style/`](docs/style/).
<!-- endregion -->

<!-- The channels for contributions and communication. By default, write: "Open an issue before adding a feature; pull requests are welcome for other changes." -->

Open an issue before adding a feature; pull requests are welcome for other changes.

<!-- Optional. Some exceptions. -->

## Table of Contents

<!-- Update based on the headings, and add anchors for easy reference. -->

- [Contributing](#contributing)
  - [Table of Contents](#table-of-contents)
  - [Architecture](#architecture)
  - [Development Setup](#development-setup)
  - [Workflow](#workflow)
  - [Decisions](#decisions)

## Architecture

<!-- The project hierarchy with text or diagrams and key concepts. -->

One Cargo package compiles for one mutually exclusive feature at a time: `web` (default, WebAssembly in the browser) or `desktop` (native `dioxus` window with FFmpeg). The code splits into three downward-only layers: pure-Rust visual analysis (`viz`), a feature-selected media backend (`scope` on web, `engine` on desktop), and the shared `dioxus` player UI. When a track plays, audio and visual updates flow across them as follows:

```mermaid
flowchart LR
  source["Media source"] --> backend["Backend: scope (web) or engine (desktop)"]
  backend --> speakers["Speakers"]
  backend -->|"L and R samples"| viz["Analysis and modes (viz)"]
  viz -->|"changed regions"| canvas["Canvas layers (DOM or /ffplayx/frame)"]
  player["Shared player UI (dioxus)"] -->|"state and layers"| backend
```

`viz` uses no platform APIs, so native unit tests verify the FFT math and visual modes on every target. Under `web`, `scope` taps a single `<video>` element through Web Audio to drive stacked canvases; under `desktop`, `engine` decodes media on a worker thread with FFmpeg, taps PCM in the audio output callback for speaker-locked sync, and serves binary frame payloads over a custom asset handler (`/ffplayx/frame`). Shared UI components drive either backend, delegating pointer-heavy and stage interactions to classic scripts under `public/` through `src/page.rs`.

<!-- Optional. The code map. Where to start reading, and the main entry points by the names of Architecture, without the layout that `general.md` gives. -->

Start at `src/lib.rs` (`viz/`, `scope/`, `engine/`) and `src/main.rs` (feature entry point), then follow `src/app/` and `src/player/` for the shared UI and state, and `src/page.rs` for the bridge into `public/`. Headless browser and accessibility checks live in `scripts/smoke` and `scripts/smoke.mjs`.

The types of file that the player opens are the lines of `packaging/media-types.tsv`: `src/media_types/mod.rs` reads them, `mise run fmt:media-types` writes them into the desktop file and the web manifest, and the Windows packages of `ffplayx-packaging` take them. A new type is a line there, whose last column says whether the web app opens it always, never, or as the browser says.

## Development Setup

<!-- Optional. What developers install by hand first. -->

Install `rustup` and [mise](https://mise.jdx.dev), and activate mise in your shell. For the `desktop` feature on Fedora, run `mise run setup:fedora` for system libraries; on Windows, provide a shared FFmpeg build (`FFMPEG_DIR`) matching `ffmpeg-sys-next` in `Cargo.lock`, LLVM (`LIBCLANG_PATH`), and `RUSTFLAGS="-C link-arg=/STACK:8388608"` for `bindgen`.

<!-- The commands that lead to one visible result, with what confirms that they worked. Outline any security considerations, if applicable. -->

```sh
mise trust && mise run setup:rust
mise install
mise run init
mise run serve:dioxus
```

Opening the local URL served by `dx` confirms the web build works; run `mise run serve:desktop -- <file>` to try the desktop build. `dx` must match the minor version of `dioxus` (`mise run check` verifies this).

## Workflow

<!-- One ordinary change from local testing through checks and pull request to release, naming only the steps of this project. -->

Keep platform-free logic in shared modules so `mise run test` covers both targets natively alongside `test:a11y`. Before opening a pull request, run `mise run ci` and `mise run smoke` (pass `ONLINE=1` when checking the example link in `README.md`).

CI runs `mise run ci` and `mise run smoke` on Fedora, and on release tags publishes the signed web bundle while desktop packages build in [`ffplayx-packaging`](https://github.com/ciuzhienki/ffplayx-packaging). Deploy the static web bundle with `mise run deploy:dioxus -- <host> [<dir>]` over HTTPS, with no CDN or proxy script injection (blocked by the release CSP).

<!-- Optional. The rules that a change could break without a test failing, and what breaks. -->

- Copy a `dioxus` signal into a local before calling an action that writes it, or the live read guard panics with `AlreadyBorrowed`.
- Open and close Document PiP from a zero-delay timer in `dioxus` handlers (otherwise Firefox re-entrant events panic with `RefCell already borrowed`), ignore clicks while opening, and cast PiP objects with `unchecked_into`.
- Keep `keys::handle` and `keys::ALL` in sync for both features; no test compares them, so mismatches make the help panel and `aria-keyshortcuts` lie.
- Format numbers in Rust before `t!`, and keep `index.html`, `src/i18n.rs`, and `public/locales/` aligned.
- Preserve `ffplay -showmode rdft` fidelity, including phase-cancellation specks and CSS-pixel canvases.

## Decisions

<!-- The few choices that a newcomer would question, each with its problem, the rejected alternative, and the trade-off. By default, write: "There are none so far." -->

Devices often run at 48 kHz in arbitrary window sizes, whereas FFplay derives its FFT window and visible band from the file's sample rate and window height. The default spectrogram, bars and persistence spectrum size their FFT windows to match FFplay's time span at the file rate. The reassigned spectrogram uses the output rate for both frequency and time. The screen height still sets the visible band. To keep up during playback, this layer keeps the full time axis but draws up to 720 rows. At 48 kHz the short window stops at 2048 samples. Higher output rates allow a longer window so that successive windows still overlap. Switching file rates keeps the same FFT plan. All layers use older audio to fill late frames (`viz::CatchUp`).

Drawing in HiDPI device pixels sharpened single dark specks instead of matching SDL linear scaling, and CSS `mix-blend-mode: screen` dropped Chromium to 20 fps without a GPU. Drawing in CSS pixels and compositing overlays via `viz::brightness_to_alpha` keeps 60 fps while staying pixel-identical to FFplay.

A spectrum of hundreds of bars changes in as many places a frame, and copying each place into its own `ImageData` for `putImageData` held the page to about a dozen frames a second. A visual that sets `Visualizer::draws_bars` hands over the rectangles of its bars instead, which the desktop script draws with `WebGL` and the page with a few gradient fills a bar, the same colors as the pixels. The pixels of the others change in one place a frame, and stay as they were.

The desktop player and the page step the visuals alike: lock the columns to the display, fit each layer, read the audio once for the columns that are due, and draw each layer from it, step by step after a stall. `viz::Stage` does all that for both, and each target only reads the audio and shows what `viz::Layer::update` says changed, so that a fix to the beat is made once.

Browsers allow one Web Audio source per media element, resizing a canvas resets the spectrogram, and moving `<video>` into a Document PiP window breaks `dioxus` event delegation. Keeping one `<video>` beneath floating panels and painting frames onto a PiP canvas avoids all three.

On desktop, pushing frames through `document::eval` requires base64 encoding and can queue backpressure behind slow paints. Pulling raw `ArrayBuffer` payloads from `use_asset_handler` on `requestAnimationFrame` avoids serialization overhead and skips unchanged frames with HTTP 204.

The release CSP forbids `'unsafe-eval'`, ruling out `document::eval` on web, and `dx` hashes the main JavaScript bundle by its glue alone so changed `wasm-bindgen` module snippets would keep stale immutable URLs. Putting shared page helpers in classic scripts under `public/` and bridging them through `src/page.rs` avoids both.
