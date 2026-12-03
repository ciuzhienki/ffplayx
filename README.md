<!-- region TEMPLATE MANAGED -->
<!-- endregion -->

# FFplayx

A private media player that draws the FFplay spectrogram for music and video in the browser or on desktop.

FFplayx rests on three ideas:

- It looks like a modern web player and works like a common local audio and video player, with playlists, tags, subtitles, keyboard shortcuts, and picture-in-picture.
- Its audio visuals and statistics take both their function and their look from FFplay, such as the spectrogram of `ffplay -showmode rdft`, which it draws pixel for pixel, and the stream list and status line that FFplay prints.
- It builds on the speed and portability of Rust, so that one code base runs in the browser as WebAssembly and on the desktop as a native app that decodes with FFmpeg.

The web app runs in any current desktop or mobile browser, installs for offline use, and keeps every file on your computer. The desktop app runs on Linux, as an RPM or `Flatpak` package, and on Windows, as an MSI that uses the FFmpeg that Scoop or WinGet installs. The packages build in [`ffplayx-packaging`](https://github.com/ciuzhienki/ffplayx-packaging).

## Table of Contents

- [FFplayx](#ffplayx)
  - [Table of Contents](#table-of-contents)
  - [Background](#background)
    - [How It Works](#how-it-works)
  - [Install](#install)
    - [Web App](#web-app)
    - [Linux Package](#linux-package)
    - [Windows Package](#windows-package)
  - [Usage](#usage)
    - [Open Local Files and Playlists](#open-local-files-and-playlists)
    - [Control Playback](#control-playback)
    - [Open Media from a Link](#open-media-from-a-link)
    - [CLI](#cli)
    - [Troubleshoot](#troubleshoot)
  - [Contributing](#contributing)
  - [License](#license)

## Background

`ffplay -showmode rdft` draws a clear stereo spectrogram, but running it from a terminal offers no playlists, tag details, or subtitle switching. FFplayx brings that same picture into a lightweight player that works offline in a browser or natively on Linux and Windows with FFmpeg.

Choose the web build when you want zero installation on any modern browser or mobile device. Choose the native desktop build when you need formats browsers reject (WMA, APE, AIFF, MKA, AVI, and transport streams), embedded MKV or MP4 subtitle tracks, direct disk paths in playlists, or direct command-line launching. Choose `mpv` when you need custom video filters, hardware pipelines, or scripting.

### How It Works

In the browser, picked files stay on disk and play through temporary object URLs, while audio tags (MP3, FLAC, `Ogg`, Opus, M4A, WAV, AIFF, APE, and WavPack) are read from only the bytes that hold them, and a strict content security policy blocks every connection you do not ask for. On desktop, FFplayx links FFmpeg directly to decode audio, video, tags, and embedded subtitles, plays audio through the system sound server, and renders both visuals and video frames into its window while storing settings under `~/.config/ffplayx/settings` (`%APPDATA%\ffplayx\settings` on Windows).

The spectrogram plots low frequencies at the bottom, coloring the left channel red, the right channel green, and their average blue, so sound in both channels shows gray to white, and sizes its frequency range to the screen as `ffplay -fs` does so its proportions stay consistent in any window. Dark specks in noise-like sound (reverb, breath, or hiss) appear where frequencies briefly cancel out, matching FFplay rather than smoothing them away. The interface follows your browser or system locale when a matching BCP 47 table exists in `public/locales/`.

## Install

### Web App

Open <https://ffplayx.ciuzhienki.org> in a current desktop or mobile browser. To use it offline, choose Install in the browser's address bar or menu; the installed app also appears in the system's Open With menu for audio, video, playlist, and subtitle files (or the share menu on Android; iOS and iPadOS offer neither).

The page and installed app update automatically when opened online. Clearing site data for `ffplayx.ciuzhienki.org` removes both the offline copy and saved settings.

To host it yourself, serve the files of `ffplayx-<version>-web.tar.gz` from a [release](https://github.com/ciuzhienki/ffplayx/releases) at the root of a site, with any static web server: the page loads its code from `/assets/`. Its `SHA256SUMS` lists the checksums, which `cosign` shows that the CI of the release signed:

```sh
cosign verify-blob --bundle SHA256SUMS.sigstore.json \
  --certificate-identity-regexp '^https://github.com/ciuzhienki/ffplayx/' \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com SHA256SUMS
sha256sum -c --ignore-missing SHA256SUMS
```

### Linux Package

On Fedora, install the RPM of [`ffplayx-packaging`](https://github.com/ciuzhienki/ffplayx-packaging):

```sh
sudo dnf install ./ffplayx-<version>.x86_64.rpm
```

The package installs `/usr/bin/ffplayx`, its application icon, and a desktop entry so file managers list FFplayx in Open With menus.

On other Linux distributions, install its `Flatpak` instead. It runs in the GNOME runtime from `Flathub`, which holds FFmpeg and `WebKitGTK`, so the first install downloads the runtime unless another app already uses it.

### Windows Package

The Windows package holds no FFmpeg, so install its shared DLL files first, in the major version that FFplayx was built with, which it names at start when they are missing. Scoop installs the latest version and puts it on `PATH`, while WinGet keeps one package for each release branch, as for FFmpeg 9:

```powershell
scoop install ffmpeg-shared
# or
winget search BtbN.FFmpeg.LGPL.Shared.9.
winget install BtbN.FFmpeg.LGPL.Shared.9.0
```

Then install the MSI of [`ffplayx-packaging`](https://github.com/ciuzhienki/ffplayx-packaging):

```powershell
msiexec /i ffplayx-<version>-x64.msi
```

The MSI installs `ffplayx.exe` under `Program Files` with a Start menu shortcut, and adds its folder to `PATH` for the command line. At start, FFplayx looks for the FFmpeg DLL files next to itself, on `PATH`, in `FFMPEG_DIR` (which Scoop sets), and where WinGet unpacks packages. Windows before 11 24H2 shows a console window for a moment when the player starts from the Start menu.

## Usage

### Open Local Files and Playlists

Drop audio or video files, folders, subtitles (SRT or WebVTT), a playlist, or a link onto the window, or open them from the `+` button.

On the web, imported M3U, M3U8, and PLS playlists match local entries once you add the folder that holds them; exported M3U8 playlists store paths relative to the chosen folder so `mpv`, VLC, and FFplay can open them. On desktop, imported local playlists resolve relative and absolute paths on disk directly, sidecar `.srt` and `.vtt` subtitles load next to local tracks automatically, and exporting writes an M3U8 file through a native save dialog.

A subtitle file named after a track, such as `movie.en.srt` for `movie.mkv`, goes with that track; any other goes with the track that plays, and stays with it. The playlist marks tracks that have subtitles, and exported playlists keep the files that go with a track whatever their names, in `#EXTVLCOPT:sub-file=` lines as VLC writes them.

### Control Playback

Press `h` for every shortcut. Besides seeking, `,` and `.` pause and step one frame of a video, `z` and `x` show every subtitle track 0.1 s earlier or later, as VLC does, and `Shift+S` saves a picture of what the screen shows (into the pictures folder on desktop). `o`, `Shift+O`, and `u` open files, a folder, or a web address. On desktop, `a` switches audio tracks, and `Shift+PgUp` and `Shift+PgDn` move between chapters. On touch screens, the lock buttons at the sides keep taps from pausing or opening the panels.

The backtick key (`` ` ``) shows playback statistics: the container and its streams as FFplay lists them when it opens a file (the browser names no codecs, so the web app shows what the tags say), a status line with the time, dropped frames, and buffered audio and video, and the size and analysis window of each visual.

### Open Media from a Link

A web link can open remote playlists, media, subtitles, and playback settings for that visit. For example, this address opens Bizet's Habanera from *Carmen* (Jenny Lee Mitchell, voice, and Kevin MacLeod, CC BY 3.0), the first movement of Vivaldi's *Spring* (John Harrison, violin, CC BY-SA 4.0), and *Big Buck Bunny* (Blender Foundation, CC BY 3.0), all from <https://commons.wikimedia.org>:

```text
https://ffplayx.ciuzhienki.org/?url=upload.wikimedia.org/wikipedia/commons/e/e8/Habanera_(ISRC_USUAN1100656).mp3&url=upload.wikimedia.org/wikipedia/commons/f/ff/Vivaldi_-_Four_Seasons_1_Spring_mvt_1_Allegro_-_John_Harrison_violin.oga&url=upload.wikimedia.org/wikipedia/commons/transcoded/c/c0/Big_Buck_Bunny_4K.webm/Big_Buck_Bunny_4K.webm.480p.vp9.webm
```

The address accepts these query parameters:

| Parameter | Value |
| --- | --- |
| `playlist` | An M3U, M3U8, or PLS playlist at a web address, replacing the queue; relative entries resolve against its address, while local paths wait for their folder. |
| `url` | Media at a web address, appended after the playlist; repeat for multiple items. |
| `subtitle` | An SRT or WebVTT file at a web address, bound to the preceding `url`. |
| `t` | Start time for the first track that plays: `90`, `1:30`, or `1m30s`. |
| `shuffle` | `on` shuffles what the link opens; otherwise order is kept. |
| `repeat` | `off`, `all`, or `one`. |
| `visuals` | `spectrogram`, `bars`, `bars:log`, a comma-separated list, or `none`. |
| `speed` | From `0.1` to `16` (`1.5x` also works). |
| `volume` | From `0` to `100` percent; a link can lower playback volume, never raise it. |

Link settings apply only to that visit and never overwrite saved preferences. Percent-encode `&`, `#`, or `?` inside parameter values. Remote servers must send CORS headers for playlists, subtitles, and visuals in the browser.

### CLI

The native desktop binary accepts local files, folders, playlists, web links, and playback options together:

```sh
ffplayx -V spectrogram,bars:log -s 1.25 -t 1:30 album/ track.mkv -c track.srt
```

Run `ffplayx --help` for the full option list (`-p`, `-c`, `-t`, `-s`, `-v`, `-r`, `-V`, `-S`).

### Troubleshoot

- Browsers reject formats they cannot decode (such as WMA, APE, or some AIFF and MKA files) and do not expose subtitles embedded in MKV or MP4 containers. Use the native desktop build, or convert unsupported audio (`ffmpeg -i in.ape out.flac`) and extract subtitles (`ffmpeg -i movie.mkv -map 0:s:0 movie.srt`) before opening them in a browser. Struck-out entries remain in exported playlists so desktop players can still play them.
- Browsers hide disk paths from web pages, so imported playlist entries stay marked missing until you add the folder containing them, and exported playlists must sit in the folder named by the export notice.
- Remote links work only over `http://` and `https://` (HLS `.m3u8` streams depend on browser support on the web), and browser visuals stay blank unless the media server allows cross-origin requests (CORS).
- Browsers hold audio until you interact with the page; click the page or press a key if playback reports no sound yet.
- Lengths in the playlist come from tags that FFplayx reads in the background, a few files at a time, so a large folder fills them in gradually. In the browser, only audio files (MP3, FLAC, `Ogg`, Opus, M4A, WAV, AIFF, APE, and WavPack) give their length before they play; videos and other containers such as MKV, WebM, or AVI show it once they start. The desktop build measures every file FFmpeg can open.
- Entries that cannot play are struck out and skipped, so a playlist plays on past them; when none can play, playback stops even with repeat on. On desktop, a web address whose server sends nothing for 15 seconds counts as one that cannot play.
- If the desktop build ever closes by itself, it writes what went wrong to `~/.local/state/ffplayx/crash.txt` (under `$XDG_STATE_HOME` when set, or `%LOCALAPPDATA%\ffplayx\crash.txt` on Windows) and names that file at the next start. Attach it when you report the problem.
- The `,` and `.` keys step one frame at the frame rate of the video. Browsers do not report it, so the web app measures it while the video plays; before that, a step is 1/30 s, and the notice says so. On desktop, a video that does not state its frame rate steps 1/30 s too.

## Contributing

This is a personal project maintained during spare time. Please submit questions or feedback through the issue tracker of the repository, where available. See [CONTRIBUTING.md](CONTRIBUTING.md) for the architecture, setup, workflow, and deployment. When editing this README, keep the layout of [`docs/style/readme.template.md`](docs/style/readme.template.md), which builds on [`standard-readme`](https://github.com/RichardLitt/standard-readme) and which `mise run lint` checks.

## License

[MIT](LICENSE.txt) © 2026 Zoo
