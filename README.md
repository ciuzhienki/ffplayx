<!-- region TEMPLATE MANAGED -->
<!-- endregion -->

# FFplayx

<!-- Optional. A banner and badges. -->

![FFplayx Playing a Song, with Its Statistics and Help Open over the Spectrogram](https://ffplayx.ciuzhienki.org/media/screenshot.jpg)

<!-- The project description. -->

A lightweight, slightly geeky music and video player drawing FFplay's live stereo spectrogram, on the web or desktop.

<!-- Optional when this is a supporting repository. The 2 to 5 ideas that the project rests on, each a plain sentence on what it does and by which means. -->

FFplayx rests on three ideas:

- It draws the live stereo spectrogram of `ffplay -showmode rdft`, alone by default, which frequency bars can join or replace, and shows the playback statistics of FFplay.
- Around the picture is a full player, with playlists, tags, subtitles, keyboard shortcuts, and picture-in-picture.
- One Rust code base runs offline in the browser and natively on the desktop with FFmpeg.

<!-- Optional. Major platform constraints. -->

The web app needs a browser with WebAssembly SIMD support for audio analysis. It keeps every file on your device. It works on phones and tablets too, but its layout and touch controls are not yet tuned for them. The desktop app runs on Linux and Windows, in the packages of [`ffplayx-packaging`](https://github.com/ciuzhienki/ffplayx-packaging).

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

Choose the web app when you want nothing to install, or to play on a phone or tablet. Choose the desktop app when you need formats browsers reject (such as WMA, APE, AIFF, or AVI), embedded subtitles, direct playlist paths, or a command-line interface. Choose `mpv` when you need custom video filters or scripting.

<!-- How this project works. The mental model that users need, with a small example or diagram, and the terms that Install and Usage rely on. Internal architecture belongs in `CONTRIBUTING.md`. -->

In the browser, your files never leave your device and no network requests happen unless you open a web link. On desktop, FFplayx decodes audio, video, tags, and embedded subtitles directly with FFmpeg.

The spectrogram plots low frequencies at the bottom, coloring the left channel red, the right channel green, and their blend blue, so centered sound looks gray to white. Dark specks in noise-like sound (reverb, breath, or hiss) appear where frequencies briefly cancel out, matching FFplay rather than smoothing them away.

The Visuals menu lets you combine one visual from **Over time** with one from **In place**, or use either on its own. Click the selected visual again to turn it off.

**Over time** draws from left to right and wraps at the edge. Red tracks the left channel, green the right, and equal levels appear gray to white.

- The reassigned spectrogram (`reassigned`) uses phase to locate each sound in time and frequency. At the live edge it analyzes a short window at the audio output rate. The frequency scale stays steady when you switch between files with different sample rates on the same output. A longer window then refines the bass in the preceding columns, with a gradual transition between the two analyses from 250 to 500 Hz.
- The stereo field (`stereo`) plots the balance of each frequency. Follow a line from the top through the middle to the bottom to see a sound move from left to right. Brighter points carry more energy. The middle means equal power in both channels, even if their phases differ. Two sounds at the same frequency can share a point.
- The chromagram (`chroma`) folds spectral peaks from 50 to 4,200 Hz into twelve rows, from C at the bottom to B at the top. For example, 220, 440, and 880 Hz all contribute to A. Each channel contributes separately. The rows show pitch classes present in the spectrum, including harmonics, so even a single instrument playing one note can light several rows.
- The stereo envelope (`envelope`) draws the left channel above the middle and the right channel below. The dark outline is the waveform at its measured peaks, and the bright band shows the root mean square (RMS) level. A sharp peak above a narrow band can reveal a brief hit.

**In place** shows what sounds now. Frequency bars (`bars`) spread pitches on a log scale. The persistence spectrum (`persistence`) leaves a phosphor glow in the channel colors of the spectrogram. The vectorscope (`vectorscope`) plots the left channel against the right as a glowing white X-Y trace.

The visuals show the sound before the volume, so a lower volume leaves no empty margin. In the oscilloscope, the vectorscope, and the stereo envelope, full scale reaches the edge of the picture. Louder peaks run off the picture. Turn the volume down to bring them in; the picture shrinks only as far as they need.

The oscilloscope (`waves`) traces 20 ms of sound from left to right. Both channels follow the same rising zero crossing, so a steady note holds still and a delay between the channels stays visible. The traces turn white where they meet and leave a short glow as the sound changes. Try `chroma,waves` to see the waveform over the melody.

<!-- Optional. Cite test results or other evidence under `docs/` to demonstrate the project's advantages. -->

## Install

<!-- Optional. What readers install by hand first. -->

<!-- The commands that lead to one visible result, with what confirms that they worked. Outline any security considerations, if applicable. -->

### Web App

Open <https://ffplayx.ciuzhienki.org> in a current browser. To use it offline, choose Install from the browser menu; on supported systems, the installed app also appears in Open With or Share menus.

To self-host, serve `ffplayx-<version>-web.tar.gz` from a [release](https://github.com/ciuzhienki/ffplayx/releases) at the root of any static web server. Verify downloads against `SHA256SUMS` and its `cosign` bundle (`SHA256SUMS.sigstore.json`) published alongside each release.

### Desktop App

Install a package of [`ffplayx-packaging`](https://github.com/ciuzhienki/ffplayx-packaging) as [its README](https://github.com/ciuzhienki/ffplayx-packaging#install) describes.

## Usage

<!-- The few common use cases in the order that readers meet them, each in a subsection if there are several. Link to `docs/` or the help output for the rest, without repeating examples or listing every option. Outline any security considerations, if applicable. -->

### Local Files and Playlists

Drop audio or video files, folders, subtitles (SRT or WebVTT), playlists (M3U, M3U8, or PLS), or a web link onto the window, or use the `+` button. Subtitles named after a track (such as `movie.en.srt` for `movie.mkv`) attach to that track automatically.

In the browser, imported playlists need their folder added once so the browser can read the files; unsupported formats are struck out and skipped, while staying intact when exported.

### Background Playback

When you minimize the player or switch tabs, playback and playlist changes continue. To save power, visuals stop drawing, and the desktop app stops decoding the picture of a video, after at most one track's duration, capped at five minutes. If the duration is unknown, the limit is three minutes. Changing tracks in the background keeps the original limit. Both resume at the current position when the player comes back into view, and the desktop app lets the screen turn off meanwhile. A visible picture-in-picture window keeps updating.

### Web Links

A link can open remote media, playlists, subtitles, and visit-only playback settings (parameters: `playlist`, `url`, `subtitle`, `t`, `shuffle`, `repeat`, `visuals`, `speed`, `volume`; a link can lower volume, never raise it). Remote servers must allow cross-origin requests (CORS) for playlists, subtitles, and visuals in the browser.

For example, this link opens Bizet's Habanera from *Carmen* (Jenny Lee Mitchell and Kevin MacLeod, CC BY 3.0), Vivaldi's *Spring* (John Harrison, CC BY-SA 4.0), and *Big Buck Bunny* (Blender Foundation, CC BY 3.0) from <https://commons.wikimedia.org>:

<https://ffplayx.ciuzhienki.org/?url=upload.wikimedia.org/wikipedia/commons/e/e8/Habanera_(ISRC_USUAN1100656).mp3&url=upload.wikimedia.org/wikipedia/commons/f/ff/Vivaldi_-_Four_Seasons_1_Spring_mvt_1_Allegro_-_John_Harrison_violin.oga&url=upload.wikimedia.org/wikipedia/commons/transcoded/c/c0/Big_Buck_Bunny_4K.webm/Big_Buck_Bunny_4K.webm.480p.vp9.webm>

### CLI

The desktop app accepts files, folders, playlists, web links, and playback options together:

```sh
ffplayx -V spectrogram,bars -s 1.25 -t 1:30 album/ track.mkv -c track.srt
```

Run `ffplayx --help` for the full option list.

On Windows, where no MSI installed it, such as from Scoop or as the bare executable, `ffplayx --register` offers the player in Open with and Default apps for the files it plays, for the current user, and `ffplayx --unregister` undoes it.

## Maintenance

<!-- Maintenance status. By default, write: "This is a personal project maintained during spare time." -->

This is a personal project maintained during spare time.

<!-- region TEMPLATE MANAGED -->
## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for contribution guidelines and engineering details.
<!-- endregion -->
