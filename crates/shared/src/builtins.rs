//! Original DeskBloom shader wallpapers compiled into the executables.
//!
//! Library entries refer to them by `id` and carry no file path, so app
//! updates that move or replace the install folder cannot break them.

use crate::{Kind, Wallpaper, shaders::parse_spirv_bytes};

pub struct Builtin {
    pub id: &'static str,
    pub title: &'static str,
    pub inputs: Inputs,
    /// File name used by releases before 0.1.22, which stored these as files.
    pub(crate) legacy_file: Option<&'static str>,
    source: Source,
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

enum Source {
    /// SPIR-V built from `assets/shaders/<name>.hlsl`; CI checks it is current.
    Spirv(&'static [u8]),
    /// A scene from `assets/shaders/reactive`, joined with its shared code.
    Wgsl(&'static str),
}

pub enum BuiltinCode {
    Spirv(Vec<u32>),
    Wgsl(&'static str),
}

macro_rules! reactive {
    ($file:literal) => {
        Source::Wgsl(concat!(
            include_str!("../../../assets/shaders/reactive/common.wgsl"),
            "\n",
            include_str!(concat!("../../../assets/shaders/reactive/", $file))
        ))
    };
}

const STILL: Inputs = Inputs {
    mouse: false,
    audio: false,
    particles: false,
    reactive: false,
};
const MOUSE_AND_AUDIO: Inputs = Inputs {
    mouse: true,
    audio: true,
    particles: false,
    reactive: true,
};

pub const BUILTINS: [Builtin; 10] = [
    Builtin {
        id: "deskbloom-tidal-memory",
        title: "Tidal Memory",
        inputs: STILL,
        legacy_file: Some("tidal_memory.hlsl"),
        source: Source::Spirv(include_bytes!("../../../assets/shaders/tidal_memory.spv")),
    },
    Builtin {
        id: "deskbloom-orbit-garden",
        title: "Orbit Garden",
        inputs: STILL,
        legacy_file: Some("orbit_garden.hlsl"),
        source: Source::Spirv(include_bytes!("../../../assets/shaders/orbit_garden.spv")),
    },
    Builtin {
        id: "deskbloom-velvet-aurora",
        title: "Velvet Aurora",
        inputs: STILL,
        legacy_file: Some("velvet_aurora.hlsl"),
        source: Source::Spirv(include_bytes!("../../../assets/shaders/velvet_aurora.spv")),
    },
    Builtin {
        id: "deskbloom-quiet-valley",
        title: "Quiet Valley",
        inputs: Inputs {
            mouse: true,
            audio: false,
            particles: true,
            reactive: true,
        },
        legacy_file: None,
        source: reactive!("quiet_valley.wgsl"),
    },
    Builtin {
        id: "deskbloom-resonance",
        title: "Resonance",
        inputs: MOUSE_AND_AUDIO,
        legacy_file: None,
        source: reactive!("resonance.wgsl"),
    },
    Builtin {
        id: "deskbloom-emberfield",
        title: "Emberfield",
        inputs: Inputs {
            particles: true,
            ..MOUSE_AND_AUDIO
        },
        legacy_file: None,
        source: reactive!("emberfield.wgsl"),
    },
    Builtin {
        id: "deskbloom-polar-veil",
        title: "Polar Veil",
        inputs: MOUSE_AND_AUDIO,
        legacy_file: None,
        source: reactive!("polar_veil.wgsl"),
    },
    Builtin {
        id: "deskbloom-neon-current",
        title: "Neon Current",
        inputs: MOUSE_AND_AUDIO,
        legacy_file: None,
        source: reactive!("neon_current.wgsl"),
    },
    Builtin {
        id: "deskbloom-block-grid",
        title: "Block Grid",
        inputs: Inputs {
            audio: false,
            ..MOUSE_AND_AUDIO
        },
        legacy_file: None,
        source: reactive!("block_grid.wgsl"),
    },
    Builtin {
        id: "deskbloom-pulse-orb",
        title: "Pulse Orb",
        inputs: MOUSE_AND_AUDIO,
        legacy_file: None,
        source: reactive!("pulse_orb.wgsl"),
    },
];

impl Builtin {
    pub fn find(id: &str) -> Option<&'static Self> {
        BUILTINS.iter().find(|builtin| builtin.id == id)
    }

    pub fn code(&self) -> Option<BuiltinCode> {
        match self.source {
            Source::Spirv(bytes) => parse_spirv_bytes(bytes).map(BuiltinCode::Spirv),
            Source::Wgsl(source) => Some(BuiltinCode::Wgsl(source)),
        }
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
