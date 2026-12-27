# DeskBloom

DeskBloom is a Windows live wallpaper studio written in Rust. It plays your videos and custom shaders on the desktop, with a separate background engine so wallpaper playback can continue when the Studio window is closed to the system tray.

**Current version:** 0.1.25 · **Platform:** Windows 10 (1809+) and Windows 11, x64

[Download the latest release](https://github.com/parthkalumali-1/DeskBloom/releases/latest) · [Report a bug](https://forms.gle/YtotobozQ67vHZWc7) · [Source](https://github.com/parthkalumali-1/DeskBloom)

## Features

- Play local MP4, WebM, and MKV videos as desktop wallpapers.
- Import HLSL and WGSL shaders, with validation before applying them.
- Start with seven original interactive wallpapers that react to the mouse: Quiet Valley, Resonance, Emberfield, Polar Veil, Neon Current, Block Grid, and Glass Circle. Resonance, Emberfield, Polar Veil, and Neon Current can also move with the audio your PC is playing. Audio reactions are off until you turn them on, and never use the microphone.
- Set wallpapers per display or span one scene across monitors.
- Adjust playback, frame rate, scaling, audio response, and automatic pausing.
- Keep playback running in the background engine with system tray controls.
- Check for and install releases from GitHub in Settings.
- Enjoy falling snow and snow-topped panels in Studio, or turn them off under **Settings → Appearance**.

## Install

Download `DeskBloom-Setup.exe` from the [latest release](https://github.com/parthkalumali-1/DeskBloom/releases/latest) and run it. DeskBloom installs for the current Windows user and does not require administrator access. The installer is not code-signed, so Windows may show a SmartScreen prompt.

After installation, open DeskBloom, choose a built-in shader or import a video, and apply it. Closing the Studio window sends it to the tray; use the tray menu to stop playback or exit the background engine.

Release installers include `SHA256SUMS.txt`. To check the downloaded installer in PowerShell, run `Get-FileHash .\DeskBloom-Setup.exe -Algorithm SHA256` and compare the result with the matching entry in that file.

## Requirements

- Windows 10 version 1809 or newer, or Windows 11, 64-bit.
- A graphics driver with Direct3D 12, Vulkan, or OpenGL support for shaders.
- Windows Media Foundation support for the codecs used by imported videos.

## Build from source

Install Rust, Visual Studio C++ Build Tools, and a Windows SDK. In an x64 Developer PowerShell:

```powershell
rustup target add x86_64-pc-windows-msvc
cargo fmt --all -- --check
cargo check --workspace --locked --target x86_64-pc-windows-msvc
cargo build --workspace --release --locked --target x86_64-pc-windows-msvc
```

The executable files are created under `target\x86_64-pc-windows-msvc\release`. To create the per-user installer, install Inno Setup and run:

```powershell
.\installer\build.ps1
```

The project includes Windows CI for formatting, compilation, tests, and installer packaging. Third-party software and dependency licenses are listed in [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt); the bundled DirectX Shader Compiler keeps its own license files in `tools/dxc` when included in a local installer build.

## Bug reports

Use **Settings → Found Bugs? → Report a bug** to submit a report, or open the [DeskBloom bug report form](https://forms.gle/YtotobozQ67vHZWc7). Please include your Windows version and a description of what happened. Do not include private wallpaper files.

## License and acknowledgements

DeskBloom is distributed under the MIT License. The project is an independently branded adaptation of [M7Wallpaper (M7Wall)](https://github.com/aamir-dev7/M7Wall); the upstream copyright and MIT notice are retained in [LICENSE](LICENSE). Third-party dependencies and bundled tools remain under their respective licenses.

Made by [Parth](https://github.com/parthkalumali-1) · [Instagram](https://instagram.com/pxrth.bat) · [Buy me a coffee](https://buymeacoffee.com/parthkalumali)
