<!-- region TEMPLATE MANAGED -->
<!-- endregion -->

# FFplayx

<!-- Optional. A banner and badges. -->

<!-- The project description. -->

A private media player that draws the FFplay spectrogram for music and video in the browser or on desktop.

<!-- Optional when this is a supporting repository. The 2 to 5 ideas that the project rests on, each a plain sentence on what it does and by which means. -->

FFplayx rests on three ideas:

- It works like a familiar local media player, with playlists, tags, subtitles, keyboard shortcuts, and picture-in-picture.
- Its visuals and playback statistics match FFplay, including the stereo spectrogram of `ffplay -showmode rdft`.
- One Rust code base runs offline in the browser and natively on desktop with FFmpeg.

<!-- Optional. Major platform constraints. -->

The web app runs in any current desktop or mobile browser and keeps every file on your device. The desktop app is packaged for Linux (RPM and Flatpak) and Windows (MSI) in [`ffplayx-packaging`](https://github.com/ciuzhienki/ffplayx-packaging).

## Table of Contents

<!-- Update based on the headings, and add anchors for easy reference. -->

- [FFplayx](#ffplayx)
  - [Table of Contents](#table-of-contents)
  - [Background](#background)
  - [Install](#install)
    - [Web App](#web-app)
    - [Desktop App](#desktop-app)
  - [Usage](#usage)
    - [Local Files and Playlists](#local-files-and-playlists)
    - [Web Links](#web-links)
    - [CLI](#cli)
  - [Maintenance](#maintenance)
  - [Contributing](#contributing)

## Background

<!-- Optional when this is a supporting repository. Why the project exists, and when to choose the closest alternatives instead. -->

`ffplay -showmode rdft` draws a clear stereo spectrogram, but running it from a terminal offers no playlists, tag details, or subtitle controls. FFplayx brings that same view into a lightweight player that works in a browser or on desktop.

Choose the web app when you want zero installation on desktop or mobile. Choose the desktop app when you need formats browsers reject (such as WMA, APE, AIFF, or AVI), embedded subtitles, direct playlist paths, or a command-line interface. Choose `mpv` when you need custom video filters or scripting.

<!-- How this project works. The mental model that users need, with a small example or diagram, and the terms that Install and Usage rely on. Internal architecture belongs in `CONTRIBUTING.md`. -->

In the browser, your files never leave your device and no network requests happen unless you open a web link. On desktop, FFplayx decodes audio, video, tags, and embedded subtitles directly with FFmpeg.

The spectrogram plots low frequencies at the bottom, coloring the left channel red, the right channel green, and their blend blue, so centered sound looks gray to white. Dark specks in noise-like sound (reverb, breath, or hiss) appear where frequencies briefly cancel out, matching FFplay rather than smoothing them away.

<!-- Optional. Cite test results or other evidence under `docs/` to demonstrate the project's advantages. -->

## Install

<!-- Optional. What readers install by hand first. -->

On Windows, the desktop app uses a shared build of FFmpeg installed separately with Scoop or WinGet:

```powershell
scoop install ffmpeg-shared
# or
winget install BtbN.FFmpeg.LGPL.Shared.9.0
```

<!-- The commands that lead to one visible result, with what confirms that they worked. Outline any security considerations, if applicable. -->

### Web App

Open <https://ffplayx.ciuzhienki.org> in a current browser. To use it offline, choose Install from the browser menu; on supported systems, the installed app also appears in Open With or Share menus.

To self-host, serve `ffplayx-<version>-web.tar.gz` from a [release](https://github.com/ciuzhienki/ffplayx/releases) at the root of any static web server. Verify downloads against `SHA256SUMS` and its `cosign` bundle (`SHA256SUMS.sigstore.json`) published alongside each release.

### Desktop App

Download the Fedora RPM, Flatpak, or Windows MSI from [`ffplayx-packaging`](https://github.com/ciuzhienki/ffplayx-packaging):

```sh
# Fedora
sudo dnf install ./ffplayx-<version>.x86_64.rpm

# Other Linux distributions
flatpak install --user ffplayx-<version>-x86_64.flatpak
```

On Windows, run the MSI installer (`msiexec /i ffplayx-<version>-x64.msi`), which adds `ffplayx` to the Start menu and `PATH`.

## Usage

<!-- The few common use cases in the order that readers meet them, each in a subsection if there are several. Link to `docs/` or the help output for the rest, without repeating examples or listing every option. Outline any security considerations, if applicable. -->

### Local Files and Playlists

Drop audio or video files, folders, subtitles (SRT or WebVTT), playlists (M3U, M3U8, or PLS), or a web link onto the window, or use the `+` button. Subtitles named after a track (such as `movie.en.srt` for `movie.mkv`) attach to that track automatically.

In the browser, imported playlists need their folder added once so the browser can read the files; unsupported formats are struck out and skipped, while staying intact when exported.

### Web Links

A link can open remote media, playlists, subtitles, and visit-only playback settings (parameters: `playlist`, `url`, `subtitle`, `t`, `shuffle`, `repeat`, `visuals`, `speed`, `volume`; a link can lower volume, never raise it). Remote servers must allow cross-origin requests (CORS) for playlists, subtitles, and visuals in the browser.

For example, this link opens Bizet's Habanera from *Carmen* (Jenny Lee Mitchell and Kevin MacLeod, CC BY 3.0), Vivaldi's *Spring* (John Harrison, CC BY-SA 4.0), and *Big Buck Bunny* (Blender Foundation, CC BY 3.0) from <https://commons.wikimedia.org>:

<https://ffplayx.ciuzhienki.org/?url=upload.wikimedia.org/wikipedia/commons/e/e8/Habanera_(ISRC_USUAN1100656).mp3&url=upload.wikimedia.org/wikipedia/commons/f/ff/Vivaldi_-_Four_Seasons_1_Spring_mvt_1_Allegro_-_John_Harrison_violin.oga&url=upload.wikimedia.org/wikipedia/commons/transcoded/c/c0/Big_Buck_Bunny_4K.webm/Big_Buck_Bunny_4K.webm.480p.vp9.webm>

### CLI

The desktop app accepts files, folders, playlists, web links, and playback options together:

```sh
ffplayx -V spectrogram,bars:log -s 1.25 -t 1:30 album/ track.mkv -c track.srt
```

Run `ffplayx --help` for the full option list.

## Maintenance

<!-- Maintenance status. By default, write: "This is a personal project maintained during spare time." -->

This is a personal project maintained during spare time.

<!-- region TEMPLATE MANAGED -->
## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for contribution guidelines and engineering details.
<!-- endregion -->
