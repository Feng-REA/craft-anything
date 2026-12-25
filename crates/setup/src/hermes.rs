//! What Craft's Hermes AIs need from the Hermes profile that setup edits (#2840). The CLI and the
//! setup tools use this one decision, so `setup` and `doctor` agree in both.

use crate::clients::{Host, clients};
use crate::doctor::{Check, CheckStatus};
use crate::plan::Plan;
use serde::Deserialize;
use std::path::{Path, PathBuf};

/// A Hermes AI that runs on this computer and is enabled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HermesAi {
    pub name: String,
    /// The AI runs Hermes over ACP. Craft then gives it our server in each session.
    pub acp: bool,
    /// The arguments of the Hermes command. A `-p` or `--profile` argument picks the profile.
    pub args: Vec<String>,
}

/// The decision for the Hermes profile that setup edits.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HermesProfile {
    /// `["hermes"]` when only Hermes AIs over ACP use that profile: Craft gives them our server in
    /// each session, so the profile needs no static entry.
    pub session_server: Vec<String>,
    /// Set when that profile has a Hermes AI over ACP and a one-shot one: the one-shot AI needs the
    /// static entry, so setup keeps it and says why.
    pub conflict: Option<String>,
}

impl HermesProfile {
    /// The conflict note for `plan`, when the plan changes the Hermes profile.
    pub fn note(&self, plan: &Plan) -> Option<String> {
        self.conflict.clone().filter(|_| plan.actions.iter().any(|a| a.client == "hermes"))
    }

    /// The doctor check for the conflict, when there is one.
    pub fn check(&self) -> Option<Check> {
        self.conflict.as_ref().map(|why| {
            Check::new("ai:hermes-profile", CheckStatus::Warn, why.clone())
                .fix("Use one mode for the Hermes AIs of this profile, or give them different profiles with -p in their arguments.")
        })
    }
}

/// The enabled Hermes AIs that run on this computer, from the `[ai]` settings table. The `ai`
/// crate owns that table; this reads only the fields that pick a Hermes AI. As there, an AI runs
/// here when it has no SSH host or a blank one, and an agent CLI whose command runs `hermes` is
/// Hermes. A table that does not parse gives no AIs, as the `ai` crate reads it as empty.
pub fn local_hermes_ais(ai: &toml::Table) -> Vec<HermesAi> {
    #[derive(Deserialize)]
    struct Ai {
        #[serde(default)]
        backends: Vec<Backend>,
    }
    #[derive(Deserialize)]
    struct Backend {
        name: String,
        kind: String,
        model: String,
        #[serde(default)]
        command: Option<String>,
        #[serde(default)]
        ssh_host: Option<String>,
        #[serde(default = "enabled")]
        enabled: bool,
        #[serde(default)]
        acp: Option<bool>,
        #[serde(default)]
        args: Vec<String>,
    }
    fn enabled() -> bool {
        true
    }
    let Ok(cfg) = toml::Value::Table(ai.clone()).try_into::<Ai>() else { return Vec::new() };
    let runs_hermes = |b: &Backend| {
        let program = b.command.as_deref().and_then(|c| c.trim().rsplit(['/', '\\']).next()).map(|f| f.strip_suffix(".exe").unwrap_or(f));
        b.model.trim() == "hermes" || program.is_some_and(|p| p.eq_ignore_ascii_case("hermes"))
    };
    cfg.backends
        .into_iter()
        .filter(|b| b.enabled && b.kind == "agent_cli" && runs_hermes(b) && b.ssh_host.as_deref().is_none_or(|h| h.trim().is_empty()))
        .map(|b| HermesAi { name: b.name, acp: b.acp == Some(true), args: b.args })
        .collect()
}

/// [`HermesProfile`] for the Hermes profile folder that setup edits on `host`, from the local
/// enabled Hermes AIs `ais`.
pub fn hermes_profile(host: &Host, ais: &[HermesAi]) -> HermesProfile {
    let folder = |host: &Host| clients(host).into_iter().find(|c| c.id == "hermes").and_then(|c| c.config.parent().map(Path::to_path_buf));
    let mut no_override = host.clone();
    no_override.env.remove("HERMES_HOME");
    let (Some(here), Some(native)) = (folder(host), folder(&no_override)) else {
        return HermesProfile::default();
    };
    let root = hermes_root(&here, &native, host.env.contains_key("HERMES_HOME"));
    hermes_profile_in(ais, &here, &root)
}

/// [`hermes_profile`] for given folders. `here` is the profile folder that setup edits and `root`
/// the default profile's folder. Each AI counts only for the folder that its arguments pick
/// ([`hermes_home_of`]); both modes pass those arguments.
fn hermes_profile_in(ais: &[HermesAi], here: &Path, root: &Path) -> HermesProfile {
    let users: Vec<&HermesAi> = ais.iter().filter(|ai| same_folder(&hermes_home_of(&ai.args, here, root), here)).collect();
    let acp = users.iter().find(|u| u.acp).map(|u| u.name.as_str());
    let one_shot = users.iter().find(|u| !u.acp).map(|u| u.name.as_str());
    match (acp, one_shot) {
        (Some(acp), Some(one_shot)) => {
            let conflict = format!(
                "The Hermes AIs \"{acp}\" (ACP) and \"{one_shot}\" (one-shot) use the Hermes profile at {}. The one-shot AI needs the static \"craft-anything\" server, and the ACP sessions clash with it, so setup keeps it.",
                here.display()
            );
            HermesProfile { session_server: Vec::new(), conflict: Some(conflict) }
        }
        (Some(_), None) => HermesProfile { session_server: vec!["hermes".into()], conflict: None },
        _ => HermesProfile::default(),
    }
}

/// The Hermes profile folder that an AI's arguments pick, as Hermes resolves it: `-p NAME`,
/// `--profile NAME` or `--profile=NAME` is `root/profiles/NAME` (`default` is `root`), and no
/// profile argument is the folder that the process inherits (`here`). Hermes trims the name and
/// makes it lowercase first (`hermes_cli.profiles.normalize_profile_name`), so `-p DEFAULT` is `root`.
fn hermes_home_of(args: &[String], here: &Path, root: &Path) -> PathBuf {
    let mut it = args.iter();
    let picked = loop {
        let Some(a) = it.next() else { break None };
        if a == "-p" || a == "--profile" {
            break it.next().map(String::as_str);
        }
        if let Some(v) = a.strip_prefix("--profile=") {
            break Some(v);
        }
    };
    let Some(name) = picked.map(|n| n.trim().to_lowercase()) else { return here.to_path_buf() };
    if name == "default" { root.to_path_buf() } else { root.join("profiles").join(name) }
}

/// The Hermes root that holds the default profile and `profiles/`, as Hermes finds it (v0.23 and
/// v1.0, `hermes_constants.get_default_hermes_root`): the platform folder (`native`) unless
/// `HERMES_HOME` is set outside it. Then it is the folder above a `profiles` parent, or
/// `HERMES_HOME` itself.
fn hermes_root(here: &Path, native: &Path, home_set: bool) -> PathBuf {
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    if !home_set || real(here).starts_with(real(native)) {
        return native.to_path_buf();
    }
    match here.parent() {
        Some(parent) if parent.file_name().is_some_and(|n| n == "profiles") => parent.parent().unwrap_or(parent).to_path_buf(),
        _ => here.to_path_buf(),
    }
}

/// Whether two paths name one folder (through links where both exist).
fn same_folder(a: &Path, b: &Path) -> bool {
    a == b || matches!((std::fs::canonicalize(a), std::fs::canonicalize(b)), (Ok(x), Ok(y)) if x == y)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: &str = "/h/.hermes";

    /// Hermes AIs given as (name, ACP on, arguments).
    fn ais(list: &[(&str, bool, &[&str])]) -> Vec<HermesAi> {
        list.iter().map(|(name, acp, args)| HermesAi { name: name.to_string(), acp: *acp, args: args.iter().map(|a| a.to_string()).collect() }).collect()
    }

    /// The decision for the default profile.
    fn at_default(ais: &[HermesAi]) -> HermesProfile {
        hermes_profile_in(ais, Path::new(ROOT), Path::new(ROOT))
    }

    /// The Hermes AIs of an `[ai]` table written as TOML.
    fn read(toml: &str) -> Vec<HermesAi> {
        local_hermes_ais(&toml.parse::<toml::Table>().unwrap())
    }

    /// Only enabled local Hermes agent CLIs count: a blank SSH host is local, a named one is another
    /// computer's profile, and a command that runs Hermes names Hermes.
    #[test]
    fn only_enabled_hermes_ais_on_this_computer_count() {
        let one = |extra: &str| read(&format!("[[backends]]\nname = \"H\"\nkind = \"agent_cli\"\nmodel = \"hermes\"\nacp = true\n{extra}"));
        assert_eq!(one("").len(), 1);
        assert_eq!(one("ssh_host = \"  \"").len(), 1);
        assert!(one("ssh_host = \"studio\"").is_empty(), "a remote Hermes uses another computer's profile");
        assert!(one("enabled = false").is_empty());
        let by_command = read("[[backends]]\nname = \"C\"\nkind = \"agent_cli\"\nmodel = \"some/model\"\ncommand = \"/usr/local/bin/hermes\"\n");
        assert_eq!(by_command.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["C"]);
        assert!(read("[[backends]]\nname = \"X\"\nkind = \"agent_cli\"\nmodel = \"codex\"\n").is_empty());
    }

    /// A one-shot Hermes needs the static entry that clashes with an ACP Hermes on the same
    /// profile: setup keeps it and names both AIs.
    #[test]
    fn hermes_over_acp_and_one_shot_on_one_profile_keep_the_entry() {
        let same = at_default(&ais(&[("Live", true, &[]), ("Batch", false, &["-p", "default"])]));
        assert!(same.session_server.is_empty());
        let why = same.conflict.unwrap();
        assert!(why.contains("\"Live\"") && why.contains("\"Batch\"") && why.contains(ROOT), "{why}");
        let work = Path::new(ROOT).join("profiles").join("work");
        let named = hermes_profile_in(&ais(&[("Live", true, &["--profile=work"]), ("Batch", false, &["-p", "work"])]), &work, Path::new(ROOT));
        assert!(named.conflict.is_some_and(|w| w.contains("work")));
    }

    /// With `HERMES_HOME` outside the platform folder, Hermes's root and so `-p default` is that
    /// folder (or the one above its `profiles` parent): a one-shot AI there keeps the entry.
    #[test]
    fn an_explicit_default_profile_follows_a_custom_hermes_home() {
        let native = Path::new(ROOT);
        let custom = Path::new("/opt/data");
        assert_eq!(hermes_root(custom, native, true), custom);
        assert_eq!(hermes_root(&custom.join("profiles").join("work"), native, true), custom);
        assert_eq!(hermes_root(&native.join("profiles").join("work"), native, true), native);
        assert_eq!(hermes_root(custom, native, false), native);
        let ai = ais(&[("Live", true, &[]), ("Batch", false, &["-p", "default"])]);
        let at_custom = hermes_profile_in(&ai, custom, &hermes_root(custom, native, true));
        assert!(at_custom.session_server.is_empty() && at_custom.conflict.is_some(), "the one-shot AI uses this profile too");
    }

    /// Hermes trims the profile name and makes it lowercase (#2862 review): `-p DEFAULT` is the
    /// root, and `--profile=" Work "` is `profiles/work`.
    #[test]
    fn a_profile_name_is_trimmed_and_made_lowercase() {
        let custom = Path::new("/opt/data");
        let root = hermes_root(custom, Path::new(ROOT), true);
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(hermes_home_of(&args(&["-p", "DEFAULT"]), custom, &root), custom);
        assert_eq!(hermes_home_of(&args(&["--profile= Work "]), custom, &root), custom.join("profiles").join("work"));
        assert_eq!(hermes_home_of(&args(&["-p", "work"]), custom, &root), custom.join("profiles").join("work"));
        let ai = ais(&[("Live", true, &[]), ("Batch", false, &["-p", "DEFAULT"])]);
        let at_custom = hermes_profile_in(&ai, custom, &root);
        assert!(at_custom.session_server.is_empty() && at_custom.conflict.is_some(), "the one-shot AI uses this profile too");
    }

    /// Each profile is decided by the AIs that use it (#2862 review): an ACP AI on another profile
    /// takes no entry from a one-shot AI here, and a clash there keeps no entry here.
    #[test]
    fn each_hermes_profile_is_decided_by_its_own_ais() {
        let acp_on_work = at_default(&ais(&[("Live", true, &["-p", "work"]), ("Batch", false, &[])]));
        assert_eq!((acp_on_work.session_server.len(), acp_on_work.conflict), (0, None), "the default profile keeps its entry");
        let clash_on_work = at_default(&ais(&[("Live", true, &["-p", "work"]), ("Batch", false, &["-p", "work"]), ("Here", true, &[])]));
        assert_eq!((clash_on_work.session_server, clash_on_work.conflict), (vec!["hermes".to_string()], None), "the default profile loses its entry");
        assert!(at_default(&ais(&[("Batch", false, &[])])).session_server.is_empty());
        assert!(at_default(&ais(&[])).session_server.is_empty());
    }
}
