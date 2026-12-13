//! The ArtCraft companion apps the person may let the builder use ("tools to use" on Make).
//! Each app ships an `<id>-cli` whose `mcp` subcommand is a tool server, so a ticked companion is
//! also registered in the builder's agent config by `setup`. Whether one is installed is probed
//! on PATH; the app greys out the ones that aren't and says where to get them.

use schemars::JsonSchema;
use serde::Serialize;

/// One companion app. `id` is stored in the project manifest.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct Companion {
    /// Stable id, also the program base name: `photocraft`.
    pub id: &'static str,
    /// Display name.
    pub name: &'static str,
    /// What the builder may use it for.
    pub blurb: &'static str,
    /// Where to get it when it isn't installed.
    pub get: &'static str,
}

/// Every companion app of the ArtCraft suite the builder may be allowed to call on (besides Craft
/// Anything itself), in suite order: the creative and asset-making apps. Document tools (PDFs,
/// word processing, spreadsheets, decks) aren't listed — a builder rarely needs them.
pub const COMPANIONS: &[Companion] = &[
    Companion {
        id: "photocraft",
        name: "PhotoCraft",
        blurb: "Raster image editing: photos, sprites, UI art and generated pictures touched up by hand.",
        get: GET,
    },
    Companion { id: "vectorcraft", name: "VectorCraft", blurb: "Vector illustration: icons, logos and illustrations as SVG that scales cleanly.", get: GET },
    Companion { id: "figcraft", name: "FigCraft", blurb: "Interface design files the builder can read for layouts and components.", get: GET },
    Companion { id: "texturecraft", name: "TextureCraft", blurb: "3D texture painting for models.", get: GET },
    Companion { id: "materialcraft", name: "MaterialCraft", blurb: "Procedural materials for 3D models.", get: GET },
    Companion { id: "soundcraft", name: "SoundCraft", blurb: "Audio editing: effects, mixing, exported as files the build uses.", get: GET },
    Companion { id: "loopcraft", name: "LoopCraft", blurb: "Music and loops for the build's soundtrack.", get: GET },
    Companion { id: "lightcraft", name: "LightCraft", blurb: "Photo preparation: crop, colour, export sizes.", get: GET },
    Companion { id: "anicraft", name: "AniCraft", blurb: "2D animation clips and sprite sheets.", get: GET },
    Companion { id: "effectcraft", name: "EffectCraft", blurb: "Motion graphics and short animated clips.", get: GET },
    Companion { id: "filmcraft", name: "FilmCraft", blurb: "Video editing: cut, titles, export.", get: GET },
    Companion { id: "cadcraft", name: "CADCraft", blurb: "CAD models exported for the build to import.", get: GET },
];

/// Where to get a companion app that isn't installed.
pub const GET: &str = "Get it with the ArtCraft Launcher (getartcraft.com/apps); it appears here once installed.";

/// The companion with this id, if it exists.
pub fn by_id(id: &str) -> Option<&'static Companion> {
    COMPANIONS.iter().find(|c| c.id == id)
}

/// Whether the companion's program is on this computer's search path: `<id>-cli` or `<id>`.
pub fn is_installed(c: &Companion) -> bool {
    let path = craft_anything_platform::which::search_path();
    [format!("{}-cli", c.id), c.id.to_string()].iter().any(|p| !craft_anything_platform::which::which_in(p, path.clone()).is_empty())
}

/// The ids in `ids` that aren't known companions.
pub fn unknown_ids(ids: &[String]) -> Vec<&str> {
    ids.iter().map(String::as_str).filter(|id| by_id(id).is_none()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique_and_every_id_resolves() {
        let mut ids: Vec<_> = COMPANIONS.iter().map(|c| c.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), COMPANIONS.len(), "duplicate companion ids");
        for c in COMPANIONS {
            assert_eq!(by_id(c.id), Some(c));
            assert!(!c.name.is_empty() && !c.blurb.is_empty() && !c.get.is_empty());
        }
        assert_eq!(unknown_ids(&["photocraft".to_string(), "nope".to_string()]), ["nope"]);
    }
}
