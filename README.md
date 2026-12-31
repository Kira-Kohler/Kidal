<div align="center">

<a href="https://apps.microsoft.com/detail/9nqxm35jdm4g">
  <img src="docs/media/banner.svg" width="100%" alt="Kidal. Gameplay capture for Windows. Press F3 to save your last play.">
</a>

<br>
<br>

<a href="https://apps.microsoft.com/detail/9nqxm35jdm4g"><img src="https://img.shields.io/badge/Windows-10%20%7C%2011-A48BFF?style=for-the-badge&labelColor=151D30" alt="Windows 10 and 11"></a>
<a href="Cargo.toml"><img src="https://img.shields.io/badge/Rust-2024-A48BFF?style=for-the-badge&logo=rust&logoColor=white&labelColor=151D30" alt="Rust 2024 edition"></a>
<a href="native/"><img src="https://img.shields.io/badge/C%2B%2B-17-A48BFF?style=for-the-badge&logo=cplusplus&logoColor=white&labelColor=151D30" alt="C++17 capture engine"></a>
<a href="#how-it-works"><img src="https://img.shields.io/badge/FFmpeg-H.264-A48BFF?style=for-the-badge&logo=ffmpeg&logoColor=white&labelColor=151D30" alt="FFmpeg and H.264"></a>

### Hit <kbd>F3</kbd> after the play. Keep the last 30 seconds.

Kidal saves gameplay clips on Windows. Trim the start, turn down Discord, and send a Medal link to your friends without leaving the app.

<br>

<a href="https://apps.microsoft.com/detail/9nqxm35jdm4g">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://get.microsoft.com/images/en-us%20light.svg">
    <img src="https://get.microsoft.com/images/en-us%20dark.svg" width="230" alt="Get Kidal on Microsoft Store">
  </picture>
</a>

<sub><b><a href="https://apps.microsoft.com/detail/9nqxm35jdm4g">Get Kidal on Microsoft Store</a></b> &nbsp;·&nbsp; Free &nbsp;·&nbsp; Windows 10 (2004) or later, x64</sub>

**[Latest release](https://github.com/Kira-Kohler/Kidal/releases/latest)** &nbsp;·&nbsp; [Report a bug](https://github.com/Kira-Kohler/Kidal/issues/new?template=bug_report.yml) &nbsp;·&nbsp; [Suggest a feature](https://github.com/Kira-Kohler/Kidal/issues/new?template=feature_request.yml) &nbsp;·&nbsp; [Open a pull request](https://github.com/Kira-Kohler/Kidal/compare)

<br>

[Overview](#overview) &nbsp;·&nbsp; [Features](#features) &nbsp;·&nbsp; [Gallery](#gallery) &nbsp;·&nbsp; [Install](#install) &nbsp;·&nbsp; [Quick start](#quick-start) &nbsp;·&nbsp; [Build from source](#build-from-source) &nbsp;·&nbsp; [Configuration](#configuration) &nbsp;·&nbsp; [Privacy](#privacy-and-account-behavior) &nbsp;·&nbsp; [Disclaimer](#third-party-disclaimer)

</div>

<p align="center"><img src="docs/media/divider.svg" width="100%" alt=""></p>

## Overview

Kidal keeps a rolling recording of the display you choose. Press the clip shortcut and the last few seconds land in your library as an MP4. You can keep playing while Kidal finishes the file.

**You can record, watch and edit clips without installing Medal or signing in.** Connecting your Medal account adds albums, favorites, profiles, chat and sharing. If you already use Medal on this PC, Kidal can also pick up compatible recording settings and your clips folder.

<p align="center"><img src="docs/media/divider.svg" width="100%" alt=""></p>

## Features

| Feature | What you can do |
|---|---|
| **Instant replay** | Save the last 15, 30, 60 or 120 seconds with a global shortcut. The confirmation sound plays when you press the key. |
| **Video capture** | Choose a display, resolution, frame rate and bitrate. Record at 30 or 60 FPS. |
| **App audio** | Give Discord, a browser or another app its own track, or record one system mix. |
| **Microphone** | Keep the mic off, leave it open or hold a push-to-talk key. |
| **Editor** | Trim a clip, mute tracks and adjust their levels. Export the result as a new MP4 with <kbd>Ctrl</kbd> + <kbd>S</kbd>. |
| **Library** | Manage several local clips at once and revisit clips in your Medal albums. |
| **Sharing** | Select a game and title, make an unlisted link or publish publicly. Send clips directly in Medal chat. |
| **Community** | Find friends, follow profiles, check followers, watch stories and browse community clips. |
| **System tray** | Close the window and keep clipping. Choose **Exit Kidal** from the tray menu to stop the app. |

<p align="center"><img src="docs/media/divider.svg" width="100%" alt=""></p>

## Gallery

<p align="center">
  <img src="docs/media/sign-in.png" width="100%" alt="Kidal’s Profile page with Medal sign-in options and the camera mascot above a sunset">
  <br>
  <sub>Connect a Medal account from Profile whenever you want to share a clip.</sub>
</p>

<p align="center">
  <a href="docs/media/video-and-audio.png"><img src="docs/media/video-and-audio.png" width="49%" alt="Capture settings with a 30-second buffer, 1080p at 60 FPS, 25 Mbps and separate audio tracks"></a>
  <a href="docs/media/settings.png"><img src="docs/media/settings.png" width="49%" alt="General settings showing the global shortcut, recording folder, startup switch and accent colors"></a>
  <br>
  <sub>Video and audio tracks &nbsp;·&nbsp; Shortcuts, startup and appearance</sub>
</p>

<p align="center"><img src="docs/media/divider.svg" width="100%" alt=""></p>

## Install

### Microsoft Store (recommended)

Open [Kidal on Microsoft Store](https://apps.microsoft.com/detail/9nqxm35jdm4g) and select **Get**. The free Windows app includes the capture engine and media tools. You can start recording without installing Medal.

You can also download the [Microsoft Store web installer](https://github.com/Kira-Kohler/Kidal/releases/latest/download/Kidal.Installer.exe) from [GitHub Releases](https://github.com/Kira-Kohler/Kidal/releases/latest). Run it while connected to the internet to install the latest Store version.

### From source

To run Kidal or compile the optional native recorder, follow [Build from source](#build-from-source).

<p align="center"><img src="docs/media/divider.svg" width="100%" alt=""></p>

## Quick start

1. Launch **Kidal**. Choose **Continue without Medal** for local capture, or sign in to connect your account.
2. Check the display and clip length, then select **Finish setup**. With no imported settings, Kidal starts at **720p, 30 FPS, 25 Mbps** with a **30-second** buffer.
3. Wait for the recording indicator, play a round and press <kbd>F3</kbd>. Open **Library** to watch the clip.
4. To keep just the highlight, open the editor, set the start and end points, then choose **Save a copy**.
5. To share it, choose **Share on Medal**, enter a title, select the game and choose **Unlisted → Create link**. Anyone with the link can watch.

> [!TIP]
> Want to turn down voice chat after a match? Before you play, go to **Capture → Video & audio → Separate apps** and select **Discord**. After recording, open **Audio mixer** and lower the Discord track. A single system mix cannot be separated afterwards.

### Manage several clips

In **Library → On this PC**, choose **Select** or Ctrl-click a clip. Shift-click selects a range. <kbd>Ctrl</kbd> + <kbd>A</kbd> selects all clips that match the current filters.

Choose **Favorite**, **Unfavorite** or **Copy paths** to act on the selection. **Delete…** lets you review the files before moving them to the Windows Recycle Bin. These actions leave your online Medal clips unchanged. Press <kbd>Esc</kbd> to exit selection mode.

<p align="center"><img src="docs/media/divider.svg" width="100%" alt=""></p>

## Build from source

### Requirements

| Component | What you need |
|---|---|
| **Windows** | Windows 10 version 2004 (build 19041) or later, x64. For separate app audio, use Windows 11 or a build supporting [process loopback capture](https://learn.microsoft.com/en-us/samples/microsoft/windows-classic-samples/applicationloopbackaudio-sample/) (20348 or later). Older builds can use **System mix**. |
| **Rust** | The current stable [Rust MSVC toolchain](https://rustup.rs/) for `x86_64-pc-windows-msvc`. |
| **C++** | [Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) with **Desktop development with C++**, the x64 MSVC toolset and a Windows SDK. |
| **Media tools** | [FFmpeg and FFprobe](https://www.gyan.dev/ffmpeg/builds/) on your `PATH`. Use a full Windows build with `libx264`. |
| **Web sign-in** | The [Microsoft Edge WebView2 Runtime](https://developer.microsoft.com/en-us/microsoft-edge/webview2/) for embedded provider sign-in. |

### Clone and run

In PowerShell, clone the repository with [Git for Windows](https://git-scm.com/download/win).

```powershell
git clone https://github.com/Kira-Kohler/Kidal.git
cd Kidal
```

From the folder containing [Cargo.toml](Cargo.toml), check the tools and start Kidal.

```powershell
rustc --version
ffmpeg -version
ffprobe -version
cargo run --release --locked
```

You can also set `MEDAL_FFMPEG` and `MEDAL_FFPROBE` to the full executable paths. This build can capture using the command-line tools.

### Build the native recorder (optional)

For in-process capture on supported NVIDIA systems, download the [FFmpeg 8.1 LGPL shared build](licenses/FFmpeg-NOTICE.txt). The notice lists the download URL and SHA-256 checksum. Extract the archive and point [the build script](native/build.ps1) at the folder containing `bin`, `include`, `lib` and `LICENSE.txt`.

Close Kidal and run these commands from the repository root, replacing the SDK path with your own.

```powershell
cargo build --release --locked
.\native\build.ps1 `
  -Sdk 'C:\SDKs\ffmpeg-sdk-8.1' `
  -OutputDirectory (Join-Path $PWD 'target\release\capture')

.\target\release\kidal.exe
```

Keep the `capture` folder next to `kidal.exe`. Kidal still uses FFmpeg and FFprobe for editing, media inspection and fallback recording.

<p align="center"><img src="docs/media/divider.svg" width="100%" alt=""></p>

## Configuration

| To change | Open |
|---|---|
| Recording length, display, resolution, FPS and bitrate | **Capture → Video & audio** |
| Microphone, push-to-talk key and app tracks | **Capture → Video & audio** |
| Clip shortcut | **Settings → General → Clip shortcut** and press the new key |
| Startup behavior | **Settings → General → Start with Windows** |
| Clip location | **Settings → General → Save new clips to** |
| Local Medal registration | **Settings → Library & Medal → Add new clips to Medal** |

Opening **Video & audio** pauses active capture. Leaving that page resumes it. To change the recording folder, stop capture first. **Start with Windows** is on by default and launches Kidal quietly in the tray.

<p align="center"><img src="docs/media/divider.svg" width="100%" alt=""></p>

## How it works

1. **Capture.** The Rust app manages a rolling buffer of temporary video segments. On supported NVIDIA systems, the C++ engine uses Desktop Duplication and NVENC. Kidal can fall back to external FFmpeg and software encoding.
2. **Save.** The shortcut marks the end of the clip. Kidal selects the relevant segments and writes an MP4 to your recording folder while capture continues.
3. **Mix.** The editor can remember track levels for playback in Kidal. **Save copy** writes the adjusted audio into a new video.
4. **Share.** Local recording and Medal uploads are separate actions. Creating a Medal link uploads the selected clip with its title, game and visibility.

<p align="center"><img src="docs/media/divider.svg" width="100%" alt=""></p>

## Privacy and account behavior

- Kidal captures the selected display, including other windows and notifications that appear on it. Check your audio sources before recording.
- Settings live in `%LOCALAPPDATA%\MedalRust\settings.json`. Windows protects the saved session with DPAPI. Clips go to the configured recording folder, which can be Medal’s detected clips folder or `Videos\Kidal`.
- **Add new clips to Medal** can write clip entries to Medal’s local library database when both apps share the recording folder. You may need to reopen Medal to see them.
- Online features use Medal’s API. A new sign-in can follow **@kira_kohler** again after an unfollow. Restoring a saved session skips this action.

<p align="center"><img src="docs/media/divider.svg" width="100%" alt=""></p>

## Credits and licenses

Copyright © 2026 Kira Kohler. Kidal’s source code is licensed under the [GNU General Public License v3.0](LICENSE). Third-party libraries, fonts, sounds and artwork retain their own licenses.

| Component | Attribution |
|---|---|
| Native recorder | [FFmpeg shared libraries and LGPL build details](licenses/FFmpeg-NOTICE.txt) |
| Media tools | [FFmpeg and FFprobe distribution notice](licenses/FFmpeg-CLI-NOTICE.txt) · [GNU GPL v3](licenses/COPYING.GPLv3.txt) |
| Interface | [egui and eframe](https://github.com/emilk/egui) · [Rust dependencies](Cargo.toml) |

<p align="center"><img src="docs/media/divider.svg" width="100%" alt=""></p>

## Third-party disclaimer

Kidal is an independent application that uses Medal’s API for integration. It is not affiliated with, endorsed by or sponsored by Medal or Blizzard Entertainment. All product names and logos belong to their respective owners.

- **Display font.** [BigNoodleTooOblique](assets/Display.ttf) is © 2014 James Arboghast / Sentinel Type.
- **Clip sound.** The [clip confirmation sound](assets/ClipSaved.wav) comes from Medal. Rights to this recording remain with the respective rights holders.

<p align="center"><img src="docs/media/divider.svg" width="100%" alt=""></p>

<div align="center">

<img src="docs/media/mark.svg" width="64" alt="Kidal emblem">

**Designed and developed by [Kira Kohler](https://kirakohler.com/)**

<sub>[Contributing](.github/CONTRIBUTING.md) &nbsp;·&nbsp; [GPL-3.0](LICENSE) &nbsp;·&nbsp; [Release notes](https://github.com/Kira-Kohler/Kidal/releases/latest)</sub>

<sub>[GitHub](https://github.com/Kira-Kohler) &nbsp;·&nbsp; [Kidal on Microsoft Store](https://apps.microsoft.com/detail/9nqxm35jdm4g)</sub>

</div>
