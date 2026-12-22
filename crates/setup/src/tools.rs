//! Connecting Craft Anything to coding-agent apps, as tools (registered next to the engine's own
//! through `Engine::shared`), so it can be done without the app: what would change, applying it,
//! the health checks, and removing our entries again. Ids follow docs/tool-ids.md.

use crate::hermes::local_hermes_ais;
use crate::{DoctorRequest, Host, PlanRequest};
use craft_anything_engine::Settings;
use craft_anything_engine::tool::{Ctx, Effects, Requires, ToolOutput, ToolSpec, Toolset, parse_params, schema_of};
use craft_anything_evidence::ToolError;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

pub fn specs() -> Vec<ToolSpec> {
    let spec = |id, title, summary, beginner, effects, input_schema, run| ToolSpec {
        id,
        title,
        summary,
        beginner,
        toolset: Toolset::Setup,
        effects,
        requires: Requires::Nothing,
        input_schema,
        run,
    };
    // Applying and removing change other apps' config files on this computer: they ask first.
    let changes_apps = Effects::WRITES_FILESYSTEM.union(Effects::EXECUTES_FOREIGN_CODE);
    vec![
        spec(
            "setup_plan",
            "Plan connecting agent apps",
            "What connecting Craft Anything to coding-agent apps (Claude Code, Codex, Cursor…) would change: each config file, the lines that change, and the skill files. Writes nothing.",
            "Shows what connecting your agent apps would change.",
            Effects::READ_ONLY,
            schema_of::<SetupParams>,
            setup_plan,
        ),
        spec(
            "setup_apply",
            "Connect agent apps",
            "Connect Craft Anything to coding-agent apps: register its MCP server in their config files (backing each up first) and install the skill. Changes other apps' files, so it asks first.",
            "Connects your agent apps to Craft Anything.",
            changes_apps,
            schema_of::<SetupParams>,
            setup_apply,
        ),
        spec(
            "setup_doctor",
            "Check the setup",
            "Check the install, each agent app's registration, engines, and that the MCP server answers.",
            "Checks that everything is set up right.",
            Effects::LAUNCHES_PROCESS,
            schema_of::<DoctorParams>,
            setup_doctor,
        ),
        spec(
            "setup_uninstall",
            "Disconnect agent apps",
            "Remove Craft Anything's entries and skill from every agent app's config. Changes other apps' files, so it asks first.",
            "Disconnects your agent apps.",
            changes_apps.union(Effects::MAY_DISCARD_DATA),
            schema_of::<NoParams>,
            setup_uninstall,
        ),
    ]
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetupParams {
    /// Client ids to set up (claude_code, codex, cursor…); empty refreshes the ones already set up.
    #[serde(default)]
    pub clients: Vec<String>,
    /// Every agent app found on this computer.
    #[serde(default)]
    pub all_detected: bool,
    /// Also install the skill (default true).
    #[serde(default = "yes")]
    pub skill: bool,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DoctorParams {
    /// Only these clients; empty checks every detected one.
    #[serde(default)]
    pub clients: Vec<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NoParams {}

/// The plan for `p` on `host`. The Hermes AIs in `settings` decide the Hermes profile as in the CLI
/// (#2840): no static entry for a profile that only ACP AIs use, and a note when ACP and one-shot
/// AIs share it.
fn the_plan(host: &Host, settings: &Settings, p: &SetupParams) -> Result<crate::Plan, ToolError> {
    let hermes = crate::hermes_profile(host, &local_hermes_ais(&settings.ai));
    let req = PlanRequest {
        clients: p.clients.clone(),
        all_detected: p.all_detected,
        command: crate::default_command()?,
        include_skill: p.skill,
        session_server: hermes.session_server.clone(),
    };
    let mut plan = crate::plan(host, &req)?;
    plan.notes.extend(hermes.note(&plan));
    Ok(plan)
}

fn setup_plan(ctx: &mut Ctx<'_>, params: Value) -> Result<ToolOutput, ToolError> {
    let p: SetupParams = parse_params(params)?;
    let plan = the_plan(&Host::current(), &ctx.session.settings, &p)?;
    Ok(ToolOutput::Value(json!({"changes": plan.change_count(), "blocked": plan.blocked, "plan": plan})))
}

fn setup_apply(ctx: &mut Ctx<'_>, params: Value) -> Result<ToolOutput, ToolError> {
    let p: SetupParams = parse_params(params)?;
    apply_on(&Host::current(), &ctx.session.settings, &p).map(ToolOutput::Value)
}

/// `setup_apply` on `host`. The plan's notes go with the report, so the caller sees why setup kept
/// a Hermes entry.
fn apply_on(host: &Host, settings: &Settings, p: &SetupParams) -> Result<Value, ToolError> {
    let plan = the_plan(host, settings, p)?;
    if plan.blocked {
        return Ok(json!({"status": "blocked", "plan": plan}));
    }
    let mut report = serde_json::to_value(crate::apply(&plan)).unwrap_or(Value::Null);
    if let (Some(fields), false) = (report.as_object_mut(), plan.notes.is_empty()) {
        fields.insert("notes".into(), json!(plan.notes));
    }
    Ok(report)
}

fn setup_doctor(ctx: &mut Ctx<'_>, params: Value) -> Result<ToolOutput, ToolError> {
    let p: DoctorParams = parse_params(params)?;
    let report = doctor_on(&Host::current(), &ctx.session.settings, DoctorRequest { clients: p.clients, ..DoctorRequest::default() });
    Ok(ToolOutput::Value(serde_json::to_value(report).unwrap_or(Value::Null)))
}

/// `setup_doctor` on `host`: the Hermes AIs in `settings` decide the Hermes checks as in the CLI.
fn doctor_on(host: &Host, settings: &Settings, mut req: DoctorRequest) -> crate::DoctorReport {
    let hermes = crate::hermes_profile(host, &local_hermes_ais(&settings.ai));
    req.extra.extend(hermes.check());
    req.session_server = hermes.session_server;
    crate::doctor(host, &req)
}

fn setup_uninstall(_ctx: &mut Ctx<'_>, _params: Value) -> Result<ToolOutput, ToolError> {
    Ok(ToolOutput::Value(serde_json::to_value(crate::uninstall(&Host::current())).unwrap_or(Value::Null)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_anything_engine::{CallOptions, Caller, Engine};

    // These tools read and change real agent apps' configs, so tests never call them for real
    // (docs/pitfalls.md): only registration, consent and input checks.
    #[test]
    fn setup_tools_are_registered_and_changes_ask_first() {
        let e = Engine::shared(craft_anything_engine::testing::session(), specs());
        for id in ["setup_plan", "setup_apply", "setup_doctor", "setup_uninstall"] {
            assert!(e.registry().get(id).is_some(), "{id}");
        }
        for id in ["setup_apply", "setup_uninstall"] {
            let err = e.call(id, json!({}), CallOptions::new(Caller::Mcp)).unwrap_err();
            assert_eq!(err.code, craft_anything_evidence::ErrorCode::ConsentRequired, "{id}");
        }
        assert!(e.call("setup_plan", json!({"nope": 1}), CallOptions::new(Caller::Mcp)).is_err(), "unknown fields refused");
    }

    /// A home with a Hermes profile that holds an entry an older setup wrote, beside another server.
    fn hermes_home() -> (tempfile::TempDir, Host) {
        let dir = tempfile::tempdir().unwrap();
        let mut host = Host::with_home(dir.path());
        host.os = crate::Os::Linux;
        let cfg = dir.path().join(".hermes/config.yaml");
        std::fs::create_dir_all(cfg.parent().unwrap()).unwrap();
        let ours = "  craft-anything:\n    command: /opt/bin/craft-anything-cli\n    args: [mcp]\n";
        std::fs::write(&cfg, format!("mcp_servers:\n  other:\n    command: other-server\n{ours}")).unwrap();
        (dir, host)
    }

    /// Settings with Hermes AIs given as (name, ACP on).
    fn settings(ais: &[(&str, bool)]) -> Settings {
        let backends: String =
            ais.iter().map(|(name, acp)| format!("[[backends]]\nname = \"{name}\"\nkind = \"agent_cli\"\nmodel = \"hermes\"\nacp = {acp}\n")).collect();
        Settings { ai: backends.parse().unwrap(), ..Settings::default() }
    }

    fn hermes_entry(host: &Host) -> bool {
        std::fs::read_to_string(host.home.join(".hermes/config.yaml")).unwrap().contains("craft-anything:")
    }

    /// `setup_apply` decides the Hermes profile from the session's AIs, as the CLI does (#2862
    /// review): it removes the static entry for a profile that only ACP AIs use, and keeps it with a
    /// note when a one-shot AI shares the profile.
    #[test]
    fn setup_apply_leaves_no_entry_for_an_acp_only_hermes_profile() {
        let only_hermes = SetupParams { clients: vec!["hermes".into()], all_detected: false, skill: false };
        let (_dir, host) = hermes_home();
        let report = apply_on(&host, &settings(&[("Live", false)]), &only_hermes).unwrap();
        assert!(hermes_entry(&host), "a one-shot AI keeps the entry: {report}");

        let report = apply_on(&host, &settings(&[("Live", true)]), &only_hermes).unwrap();
        assert_eq!(report["status"], "configured", "{report}");
        assert!(!hermes_entry(&host), "ACP sessions get the server from Craft: {report}");
        let cfg = std::fs::read_to_string(host.home.join(".hermes/config.yaml")).unwrap();
        assert!(cfg.contains("other-server"), "{cfg}");

        let (_dir, host) = hermes_home();
        let report = apply_on(&host, &settings(&[("Live", true), ("Batch", false)]), &only_hermes).unwrap();
        assert!(hermes_entry(&host), "{report}");
        let note = report["notes"].as_array().and_then(|n| n.first()).and_then(Value::as_str).unwrap_or_default();
        assert!(note.contains("\"Live\"") && note.contains("\"Batch\""), "{report}");
    }

    /// `setup_doctor` asks for no entry for an ACP-only Hermes profile and warns about a clash, as
    /// the CLI's `doctor` does.
    #[test]
    fn setup_doctor_follows_the_hermes_ais_of_the_session() {
        let (_dir, host) = hermes_home();
        std::fs::write(host.home.join(".hermes/config.yaml"), "mcp_servers: {}\n").unwrap();
        let check = |ais: &[(&str, bool)], name: &str| {
            let req = DoctorRequest { clients: vec!["hermes".into()], self_test: false, engines: false, ..DoctorRequest::default() };
            doctor_on(&host, &settings(ais), req).checks.into_iter().find(|c| c.name == name).map(|c| c.status)
        };
        use crate::CheckStatus;
        assert_eq!(check(&[("Batch", false)], "registration:hermes"), Some(CheckStatus::Fail), "a one-shot AI needs the entry");
        assert_eq!(check(&[("Live", true)], "registration:hermes"), Some(CheckStatus::Ok));
        assert_eq!(check(&[("Live", true), ("Batch", false)], "ai:hermes-profile"), Some(CheckStatus::Warn));
    }
}
