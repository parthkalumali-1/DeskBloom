# Contributing

Thanks for helping improve DeskBloom. The project currently targets Windows x64 and Rust 2024.

Before opening a pull request:

1. DeskBloom offers its original built-in shaders to each library once: `Tidal Memory`, `Orbit Garden`, and `Velvet Aurora`, plus the interactive `Quiet Valley`, `Resonance`, `Emberfield`, `Polar Veil`, `Neon Current`, `Block Grid`, and `Pulse Orb`. Do not add unapproved wallpaper samples or shader presets.
2. Keep playback and the tray in the daemon. Studio stays a separate process and sends changes over the shared named pipe.
3. Validate imported media and shaders before replacing the active wallpaper.
4. Keep generated branding reproducible from `assets/brand/deskbloom_mark.svg`.
5. Avoid resource-use claims unless they come from measured playback through the built executables.

Build and formatting commands are in the [README](README.md). Record Windows version, GPU, display resolution, and sampling method when reporting runtime or performance results. Current measured numbers are in the README's Performance section.
