# Contributing

Thanks for helping improve DeskBloom. The project currently targets Windows x64 and Rust 2024.

Before opening a pull request:

1. DeskBloom offers its original built-in shaders to each library once: `Quiet Valley`, `Resonance`, `Emberfield`, `Polar Veil`, `Neon Current`, `Block Grid`, and `Glass Circle`. Do not add unapproved wallpaper samples or shader presets.
2. Keep playback and the tray in the daemon. Studio stays a separate process and sends changes over the shared named pipe.
3. Validate imported media and shaders before replacing the active wallpaper.
4. Do not redraw, crop or recolour the logo. `assets/brand/deskbloom_original_1254.png` is the original, and `assets/brand/icons` and `packaging/msix/Assets` hold its supplied icon exports. The build packs the icons into `deskbloom_app.ico`.
5. Avoid resource-use claims unless they come from measured playback through the built executables.

Build and formatting commands are in the [README](README.md). Record Windows version, GPU, display resolution, and sampling method when reporting runtime or performance results. Current measured numbers are in the README's Performance section.
