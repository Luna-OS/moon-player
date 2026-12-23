<p align="center"><img src="packaging/moon-player.png" width="112" alt=""></p>
<h1 align="center">Moon Player</h1>
<p align="center">A fast video, music and picture player for Windows, calmly under the moon.</p>

![Home in the Moon night theme](docs/screenshots/home.jpg)

Moon Player is [Vivi](https://github.com/Loafer19/vivi) in the Moon look, made for Windows only.
It is written in Rust: a [Slint](https://slint.dev) interface over [mpv](https://mpv.io), which plays
practically every format.

## What it does

- Video and music library with covers, series, playlists, mixes and history
- Subtitles, chapters, equalizer, A-B loop, playback speed, mini player
- Pictures: gallery, viewer and an editor with crop, colours, filters, drawing and hiding
- Web radio, streams and web links; plugins from [Vivi's catalog](https://plugins.viviplayer.app)
- **Moon night** and **Moon day** themes, OLED, Moon accent colours
- Moon backgrounds: Moon night, Crescent, Horizon, Starry sky, or none

Everything in detail: [docs/features.md](docs/features.md). The interface is in English.

| Gallery | Picture editor |
|---|---|
| ![Gallery](docs/screenshots/pictures.jpg) | ![Picture editor](docs/screenshots/picture-editor.jpg) |

| Settings | Crescent background |
|---|---|
| ![Interface settings](docs/screenshots/settings.jpg) | ![Crescent background](docs/screenshots/crescent.jpg) |

## Install

Windows 10 or 11. Get the installer from the [releases](https://github.com/Luna-OS/moon-player/releases):
`x64` for nearly every PC, `arm64` for Windows on Arm. The `.zip` runs without installing, but
needs the Microsoft Visual C++ runtime.

The files are not signed, so Windows may show "Windows protected your PC". *More info → Run anyway* starts
the installer; `SHA256SUMS` in the release lets you check the download first.

**As the default player or picture viewer:** tick the boxes at the end of the installer or go to *Settings →
General → Default apps*. Windows opens its own settings page; choose *Set default* there. Apps cannot set
this themselves.

Settings and library live in Moon Player's own folders. Vivi can stay installed next to it.

## Build

On Windows, with Rust, the Visual Studio C++ Build Tools, 7-Zip and the GitHub CLI (`gh`):

```powershell
packaging\windows\fetch-libmpv.ps1 -Arch x64
$env:RUSTFLAGS = "-L native=$PWD\mpv"
cargo build --release
Copy-Item mpv\libmpv-2.dll target\release\
```

The free music sources Jamendo and AcoustID need an API key at build time: `VIVI_JAMENDO_CLIENT_ID` and
`VIVI_ACOUSTID_KEY`, as environment variables or as repository variables for the workflows. Without them
those two are off.

Working on the code, taking a newer Vivi and releasing: [CLAUDE.md](CLAUDE.md).

## Credits and license

MIT, see [LICENSE](LICENSE). Based on [Vivi](https://github.com/Loafer19/vivi) by Ruslan Popelyshyn (MIT);
its design follows Juxtopposed's VLC redesign. The Moon pictures and colours come from
[Moon-Cord](https://github.com/Luna-OS/Moon-Cord). More in [docs/features.md](docs/features.md#credits).
