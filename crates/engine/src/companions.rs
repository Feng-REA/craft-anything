//! The ArtCraft companion apps the person may let the builder use ("tools to use" on Make).
//! Each app ships an `<id>-cli` whose `mcp` subcommand is a tool server, so a ticked companion is
//! also registered in the builder's agent config by `setup`. Whether one is installed is probed
//! two ways: its program on PATH, or an MCP-server entry naming it in a known agent config (an
//! app that only registered its MCP server is still "installed" for our purposes); the app greys
//! out the ones that are neither and says where to get them.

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
    /// The checklist group it shows under, an id from [`GROUPS`]: `images`.
    pub group: &'static str,
    /// Where to get it when it isn't installed.
    pub get: &'static str,
}

/// The checklist groups, in the order they show: (id, label).
pub const GROUPS: &[(&str, &str)] = &[("images", "Images and 2D"), ("3d", "3D"), ("audio", "Audio"), ("video", "Video")];

/// Every companion app of the ArtCraft suite the builder may be allowed to call on (besides Craft
/// Anything itself), in suite order: the creative and asset-making apps. Document tools (PDFs,
/// word processing, spreadsheets, decks) aren't listed — a builder rarely needs them.
pub const COMPANIONS: &[Companion] = &[
    Companion {
        id: "photocraft",
        name: "PhotoCraft",
        blurb: "Raster image editing: photos, sprites, UI art and generated pictures touched up by hand.",
        group: "images",
        get: GET,
    },
    Companion {
        id: "vectorcraft",
        name: "VectorCraft",
        blurb: "Vector illustration: icons, logos and illustrations as SVG that scales cleanly.",
        group: "images",
        get: GET,
    },
    Companion { id: "figcraft", name: "FigCraft", blurb: "Interface design files the builder can read for layouts and components.", group: "images", get: GET },
    Companion { id: "lightcraft", name: "LightCraft", blurb: "Photo preparation: crop, colour, export sizes.", group: "images", get: GET },
    Companion { id: "anicraft", name: "AniCraft", blurb: "2D animation clips and sprite sheets.", group: "images", get: GET },
    Companion { id: "effectcraft", name: "EffectCraft", blurb: "Motion graphics and short animated clips.", group: "images", get: GET },
    Companion { id: "texturecraft", name: "TextureCraft", blurb: "3D texture painting for models.", group: "3d", get: GET },
    Companion { id: "materialcraft", name: "MaterialCraft", blurb: "Procedural materials for 3D models.", group: "3d", get: GET },
    Companion { id: "cadcraft", name: "CADCraft", blurb: "CAD models exported for the build to import.", group: "3d", get: GET },
    Companion { id: "soundcraft", name: "SoundCraft", blurb: "Audio editing: effects, mixing, exported as files the build uses.", group: "audio", get: GET },
    Companion { id: "loopcraft", name: "LoopCraft", blurb: "Music and loops for the build's soundtrack.", group: "audio", get: GET },
    Companion { id: "filmcraft", name: "FilmCraft", blurb: "Video editing: cut, titles, export.", group: "video", get: GET },
];

/// Where to get a companion app that isn't installed.
pub const GET: &str = "Get it with the ArtCraft Launcher (getartcraft.com/apps); it appears here once installed.";

/// The companion with this id, if it exists.
pub fn by_id(id: &str) -> Option<&'static Companion> {
    COMPANIONS.iter().find(|c| c.id == id)
}

/// The label of a group id from [`GROUPS`], if it is one.
pub fn group_label(id: &str) -> Option<&'static str> {
    GROUPS.iter().find(|(g, _)| *g == id).map(|(_, l)| *l)
}

/// Whether the companion's program is on this computer's search path: `<id>-cli` or `<id>`
/// (with `PATHEXT` on Windows, so `photocraft-cli.exe` counts).
pub fn is_on_path(c: &Companion) -> bool {
    on_path_in(c, craft_anything_platform::which::search_path())
}

/// [`is_on_path`] against an explicit search path (tests pass a temp dir's).
pub fn on_path_in(c: &Companion, path: Option<std::ffi::OsString>) -> bool {
    [format!("{}-cli", c.id), c.id.to_string()].iter().any(|p| !craft_anything_platform::which::which_in(p, path.clone()).is_empty())
}

/// The agent config files whose `mcp_servers` we write a companion's tool server into (the
/// clients in `crates/setup/src/clients.rs`), relative to the home folder. A companion whose
/// server is registered in one of them counts as installed even when no CLI is on PATH.
const MCP_CONFIGS: &[&str] =
    &[".vibe/config.toml", ".codex/config.toml", ".claude.json", ".claude/settings.json", ".config/hermes/config.yaml", ".grok/config.toml"];

/// Whether an MCP-server entry naming the companion's CLI is registered in any known agent
/// config under `home`: the file mentions `<id>-cli`, `<id>.exe`, `"<id>"` (a JSON server name)
/// or `/<id>`.
pub fn registered_as_mcp(c: &Companion) -> bool {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(std::path::PathBuf::from);
    home.is_some_and(|home| mcp_registered_in(&home, c))
}

/// [`registered_as_mcp`] against an explicit home folder (tests pass a temp dir's).
fn mcp_registered_in(home: &std::path::Path, c: &Companion) -> bool {
    let needles = [format!("{}-cli", c.id), format!("{}.exe", c.id), format!("\"{}\"", c.id), format!("/{}", c.id)];
    MCP_CONFIGS.iter().any(|rel| std::fs::read_to_string(home.join(rel)).map(|text| needles.iter().any(|n| text.contains(n.as_str()))).unwrap_or(false))
}

/// Whether the companion counts as installed on this computer: its program on PATH, or its tool
/// server registered in a known agent config.
pub fn is_installed(c: &Companion) -> bool {
    is_on_path(c) || registered_as_mcp(c)
}

/// The ids in `ids` that aren't known companions.
pub fn unknown_ids(ids: &[String]) -> Vec<&str> {
    ids.iter().map(String::as_str).filter(|id| by_id(id).is_none()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique_every_id_resolves_and_groups_are_known() {
        let mut ids: Vec<_> = COMPANIONS.iter().map(|c| c.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), COMPANIONS.len(), "duplicate companion ids");
        for c in COMPANIONS {
            assert_eq!(by_id(c.id), Some(c));
            assert!(!c.name.is_empty() && !c.blurb.is_empty() && !c.get.is_empty());
            assert!(group_label(c.group).is_some(), "{} has no group", c.id);
        }
        assert_eq!(unknown_ids(&["photocraft".to_string(), "nope".to_string()]), ["nope"]);
    }

    /// A file with the program's name in `dir`, made executable on unix where that's what
    /// `which` checks.
    fn put_program(dir: &std::path::Path, name: &str) {
        let p = dir.join(name);
        std::fs::write(&p, b"").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    #[test]
    fn the_path_probe_finds_the_cli_with_pathext_and_the_plain_name() {
        let dir = tempfile::tempdir().unwrap();
        let path = || Some(std::env::join_paths([dir.path()]).unwrap());
        let exe = if cfg!(windows) { "photocraft-cli.exe" } else { "photocraft-cli" };
        put_program(dir.path(), exe);
        let c = by_id("photocraft").unwrap();
        assert!(on_path_in(c, path()), "the -cli program is found");
        std::fs::remove_file(dir.path().join(exe)).unwrap();
        assert!(!on_path_in(c, path()), "nothing there, not found");
        let plain = if cfg!(windows) { "soundcraft.exe" } else { "soundcraft" };
        put_program(dir.path(), plain);
        assert!(on_path_in(by_id("soundcraft").unwrap(), path()), "the plain program name counts too");
    }

    #[test]
    fn the_mcp_probe_matches_a_server_entry_in_a_known_config() {
        let dir = tempfile::tempdir().unwrap();
        let vibe = dir.path().join(".vibe");
        std::fs::create_dir(&vibe).unwrap();
        std::fs::write(vibe.join("config.toml"), "[[mcp_servers]]\nname = \"photocraft\"\ncommand = \"photocraft-cli\"\nargs = [\"mcp\"]\n").unwrap();
        assert!(mcp_registered_in(dir.path(), by_id("photocraft").unwrap()), "a toml entry naming the cli counts");
        assert!(!mcp_registered_in(dir.path(), by_id("soundcraft").unwrap()));
        std::fs::write(dir.path().join(".claude.json"), r#"{"mcpServers": {"vectorcraft": {"command": "vectorcraft-cli"}}}"#).unwrap();
        assert!(mcp_registered_in(dir.path(), by_id("vectorcraft").unwrap()), "a JSON server name counts");
        std::fs::write(dir.path().join(".claude.json"), r#"{"mcpServers": {"unrelated": {"command": "x"}}}"#).unwrap();
        assert!(!mcp_registered_in(dir.path(), by_id("vectorcraft").unwrap()), "no match, not registered");
    }
}
