//! Original DeskBloom shader wallpapers compiled into the executables.
//!
//! Library entries refer to them by `id` and carry no file path, so app
//! updates that move or replace the install folder cannot break them.

use crate::{Kind, Wallpaper};

pub struct Builtin {
    pub id: &'static str,
    pub title: &'static str,
    pub inputs: Inputs,
    /// WGSL from `assets/shaders/reactive`, joined with its shared code.
    source: &'static str,
}

/// What a wallpaper can react to, and so which controls make sense for it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Inputs {
    pub mouse: bool,
    pub audio: bool,
    pub particles: bool,
    /// Uses the reactive uniform block and its strength, speed, and quality settings.
    pub reactive: bool,
}

/// Shaders in earlier versions that the app no longer contains.
pub(crate) const RETIRED: [&str; 4] = [
    "deskbloom-tidal-memory",
    "deskbloom-orbit-garden",
    "deskbloom-velvet-aurora",
    "deskbloom-pulse-orb",
];
/// Files in which releases before 0.1.22 kept the first three of them.
pub(crate) const RETIRED_FILES: [&str; 3] = [
    "tidal_memory.hlsl",
    "orbit_garden.hlsl",
    "velvet_aurora.hlsl",
];

macro_rules! reactive {
    ($file:literal) => {
        concat!(
            include_str!("../../../assets/shaders/reactive/common.wgsl"),
            "\n",
            include_str!(concat!("../../../assets/shaders/reactive/", $file))
        )
    };
}

const MOUSE_AND_AUDIO: Inputs = Inputs {
    mouse: true,
    audio: true,
    particles: false,
    reactive: true,
};

pub const BUILTINS: [Builtin; 7] = [
    Builtin {
        id: "deskbloom-quiet-valley",
        title: "Quiet Valley",
        inputs: Inputs {
            mouse: true,
            audio: false,
            particles: true,
            reactive: true,
        },
        source: reactive!("quiet_valley.wgsl"),
    },
    Builtin {
        id: "deskbloom-resonance",
        title: "Resonance",
        inputs: MOUSE_AND_AUDIO,
        source: reactive!("resonance.wgsl"),
    },
    Builtin {
        id: "deskbloom-emberfield",
        title: "Emberfield",
        inputs: Inputs {
            particles: true,
            ..MOUSE_AND_AUDIO
        },
        source: reactive!("emberfield.wgsl"),
    },
    Builtin {
        id: "deskbloom-polar-veil",
        title: "Polar Veil",
        inputs: MOUSE_AND_AUDIO,
        source: reactive!("polar_veil.wgsl"),
    },
    Builtin {
        id: "deskbloom-neon-current",
        title: "Neon Current",
        inputs: MOUSE_AND_AUDIO,
        source: reactive!("neon_current.wgsl"),
    },
    Builtin {
        id: "deskbloom-block-grid",
        title: "Block Grid",
        inputs: Inputs {
            audio: false,
            ..MOUSE_AND_AUDIO
        },
        source: reactive!("block_grid.wgsl"),
    },
    Builtin {
        id: "deskbloom-glass-circle",
        title: "Glass Circle",
        inputs: Inputs {
            audio: false,
            ..MOUSE_AND_AUDIO
        },
        source: reactive!("glass_circle.wgsl"),
    },
];

impl Builtin {
    pub fn find(id: &str) -> Option<&'static Self> {
        BUILTINS.iter().find(|builtin| builtin.id == id)
    }

    pub fn code(&self) -> &'static str {
        self.source
    }

    pub fn wallpaper(&self) -> Wallpaper {
        Wallpaper {
            id: self.id.into(),
            title: self.title.into(),
            kind: Kind::Builtin,
            path: None,
            favorite: false,
            width: 3840,
            height: 2160,
            fps: None,
            thumbnail: None,
            effects: None,
        }
    }
}
