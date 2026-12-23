//! Original DeskBloom shader wallpapers compiled into the executables.
//!
//! Library entries refer to them by `id` and carry no file path, so app
//! updates that move or replace the install folder cannot break them.

use crate::{Kind, Wallpaper, shaders::parse_spirv_bytes};

pub struct Builtin {
    pub id: &'static str,
    pub title: &'static str,
    /// File name used by releases before 0.1.22, which stored these as files.
    pub(crate) legacy_file: &'static str,
    /// SPIR-V built from `assets/shaders/<name>.hlsl`; CI checks it is current.
    spirv: &'static [u8],
}

pub const BUILTINS: [Builtin; 3] = [
    Builtin {
        id: "deskbloom-tidal-memory",
        title: "Tidal Memory",
        legacy_file: "tidal_memory.hlsl",
        spirv: include_bytes!("../../../assets/shaders/tidal_memory.spv"),
    },
    Builtin {
        id: "deskbloom-orbit-garden",
        title: "Orbit Garden",
        legacy_file: "orbit_garden.hlsl",
        spirv: include_bytes!("../../../assets/shaders/orbit_garden.spv"),
    },
    Builtin {
        id: "deskbloom-velvet-aurora",
        title: "Velvet Aurora",
        legacy_file: "velvet_aurora.hlsl",
        spirv: include_bytes!("../../../assets/shaders/velvet_aurora.spv"),
    },
];

impl Builtin {
    pub fn find(id: &str) -> Option<&'static Self> {
        BUILTINS.iter().find(|builtin| builtin.id == id)
    }

    pub fn spirv(&self) -> Option<Vec<u32>> {
        parse_spirv_bytes(self.spirv)
    }

    pub(crate) fn wallpaper(&self) -> Wallpaper {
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
        }
    }
}
