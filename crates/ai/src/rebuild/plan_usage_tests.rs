//! #941: the plan's usage limits a coding agent reports during a builder turn are saved with the
//! turn in usage.json, so the app, the CLI and MCP (`project_show`) all see them.

use super::empty_turn::{project, say, stand_in};
use super::*;
use craft_anything_engine::workspace::LimitStatus;

/// A Claude Code turn with the `rate_limit_event` it sends when its plan's limits change, in the
/// shape of Claude Code 2.1.332's message schema.
const LIMITED_TURN: &str = concat!(
    r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed_warning","rateLimitType":"five_hour","utilization":0.82,"resetsAt":4102444800,"unifiedWindows":{"five_hour":{"utilization":0.8,"resetsAt":4102444800},"seven_day":{"utilization":0.4,"resetsAt":4102900000,"status":"allowed"}}},"session_id":"s1"}"#,
    "\n",
    r#"{"type":"assistant","session_id":"s1","message":{"content":[{"type":"text","text":"Built it."}]}}"#,
    "\n",
    r#"{"type":"result","subtype":"success","is_error":false,"num_turns":2,"result":"Built it.","session_id":"s1","usage":{"input_tokens":120,"output_tokens":30}}"#,
);

fn recorded_turn(ws: &mut Workspace, body: &str) -> ProjectUsage {
    let mut cli = stand_in(ws, body);
    let mut worker = check_worker(ws, false);
    worker.usage = Some(UsageClock { root: ws.root.clone(), since: Instant::now(), started: false, pending_turns: Vec::new() });
    let mut fingerprints = AppFingerprintCache::default();
    worker.builder_turn(ws, &mut cli, "Make the buttons blue", false, None, &mut fingerprints).unwrap();
    ProjectUsage::read(&ws.root).known().unwrap()
}

#[test]
fn a_builder_turn_saves_the_plan_limits_its_agent_reported() {
    let (_dir, mut ws) = project();
    let usage = recorded_turn(&mut ws, &say(LIMITED_TURN));
    let plan = usage.plan.expect("the turn's limits are saved");
    assert_eq!(plan.agent, "Scripted CLI");
    let five = plan.windows.iter().find(|w| w.window == "five_hour").unwrap();
    // The top level is the window the event is about: its status and figure win.
    assert_eq!((five.status, five.used, five.resets_at), (LimitStatus::Warning, Some(0.82), Some(4_102_444_800)));
    let week = plan.windows.iter().find(|w| w.window == "seven_day").unwrap();
    assert_eq!((week.status, week.used), (LimitStatus::Allowed, Some(0.4)));
    assert!(plan.reported_at.is_some());
    assert_eq!(usage.input_tokens, 120, "the turn's tokens are saved with it");
}

/// A conversation that polls with a closure.
struct Polled<F>(F);

impl<F: FnMut() -> Vec<AgentEvent> + Send> Conversation for Polled<F> {
    fn send(&mut self, _: &str) {}
    fn poll(&mut self) -> Vec<AgentEvent> {
        (self.0)()
    }
    fn answer_consent(&mut self, _: &str, _: bool) {}
    fn stop(&mut self) {}
    fn is_busy(&self) -> bool {
        true
    }
}

/// What a question saves between a turn's report and its end stays, though all of it is within a
/// second. A window it says nothing about is the turn's, and so are all when the question's plan is
/// another agent's.
#[test]
fn a_turn_keeps_what_its_plan_said_after_its_own_report() {
    let window = |name: &str, used| LimitWindow { window: name.into(), used: Some(used), ..Default::default() };
    let save = |root: &Path, agent: &str, windows: &[LimitWindow]| {
        let record = |u: &mut ProjectUsage| u.plan = Some(PlanUsage::record(u.plan.take(), agent, windows, crate::cli_agents::unix_now()));
        ProjectUsage::update(root, record).unwrap();
    };
    for (asked, reported, five_hour, seven_day) in [("Claude", "five_hour", 0.9, 0.4), ("Claude", "seven_day", 0.5, 0.9), ("Another", "five_hour", 0.5, 0.4)] {
        let (_dir, mut ws) = project();
        let root = ws.root.clone();
        save(&root, "Claude", &[window("five_hour", 0.1), window("seven_day", 0.1)]);
        let mut polls = 0;
        let mut agent = Polled(|| {
            polls += 1;
            if polls == 1 {
                return vec![AgentEvent::PlanUsage { windows: vec![window("five_hour", 0.5), window("seven_day", 0.4)] }];
            }
            save(&root, asked, &[window(reported, 0.9)]);
            let (backend, cost_usd) = ("Claude".into(), None);
            vec![AgentEvent::TurnDone { backend, input_tokens: 1, output_tokens: 1, tokens_unknown: false, cost_usd, cost_is_estimate: false }]
        });
        let mut worker = check_worker(&ws, false);
        worker.usage = Some(UsageClock { root: root.clone(), since: Instant::now(), started: false, pending_turns: Vec::new() });
        worker.converse(&mut ws, &mut agent, "Make the buttons blue").unwrap();
        let plan = ProjectUsage::read(&root).known().unwrap().plan.unwrap();
        assert_eq!(plan.agent, "Claude");
        let used = |name| plan.window(name).and_then(|w| w.used);
        assert_eq!((used("five_hour"), used("seven_day")), (Some(five_hour), Some(seven_day)), "{asked}'s {reported} meanwhile");
    }
}

/// A question through its tool saves the limits its agent reported, though this answer has no cost,
/// and also when it then fails. Another AI asked first (#3102) leaves nothing: its plan isn't the
/// one the builds use.
#[test]
fn a_question_saves_the_builders_plan_limits_but_not_another_ais() {
    let (dir, mut ws) = project();
    let program = dir.path().join("claude");
    let says = |lines: &str| {
        std::fs::write(&program, format!("#!/bin/sh\ncat >/dev/null\n{}", say(lines))).unwrap();
        std::fs::set_permissions(&program, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    };
    says(LIMITED_TURN);
    let mut session = craft_anything_engine::testing::session();
    let agent = |name: &str| format!("[[backends]]\nname = \"{name}\"\nkind = \"agent_cli\"\nmodel = \"claude-code\"\ncommand = \"{}\"\n", program.display());
    session.settings.ai = toml::from_str(&format!("{}\n{}", agent("Builder"), agent("Other"))).unwrap();
    let engine = Engine::shared(session, crate::rebuild::tools::specs());
    ws.set_person(|m| m.builder = Some("Builder".into())).unwrap();
    let ask = |backend: Option<&str>| {
        let params = serde_json::json!({"project": ws.root, "question": "where is it?", "backend": backend});
        engine.call(crate::rebuild::tools::QUESTION_TOOL, params, CallOptions::new(Caller::Cli)).map(|answer| answer.to_json())
    };
    let plan = || ProjectUsage::read(&ws.root).known().unwrap().plan;
    let used = |name: &str| plan().and_then(|p| p.windows.iter().find(|w| w.window == name).and_then(|w| w.used));
    ask(Some("Other")).unwrap();
    assert_eq!(plan(), None);
    let answer = ask(None).unwrap();
    assert!(answer["result"]["answered"]["cost_usd"].is_null(), "{answer}");
    assert_eq!(plan().expect("the builder's limits are saved").agent, "Builder");
    assert_eq!((used("five_hour"), used("seven_day")), (Some(0.82), Some(0.4)));

    says(concat!(
        r#"{"type":"rate_limit_event","rate_limit_info":{"status":"rejected","rateLimitType":"five_hour","utilization":1.0,"resetsAt":4102444800},"session_id":"s1"}"#,
        "\n",
        r#"{"type":"result","subtype":"success","is_error":true,"num_turns":1,"result":"You have hit your limit","session_id":"s1"}"#,
    ));
    ask(None).unwrap_err();
    assert_eq!((used("five_hour"), used("seven_day")), (Some(1.0), Some(0.4)), "reported before the question failed");
}

/// A turn whose agent says nothing about limits still records whose turn it was, so the app can
/// say that agent doesn't report them rather than showing nothing.
#[test]
fn a_turn_that_reports_no_limits_says_so() {
    let (_dir, mut ws) = project();
    let worked = concat!(
        r#"{"type":"assistant","session_id":"s1","message":{"content":[{"type":"text","text":"Built it."}]}}"#,
        "\n",
        r#"{"type":"result","subtype":"success","is_error":false,"num_turns":2,"result":"Built it.","session_id":"s1","usage":{"input_tokens":120,"output_tokens":30}}"#,
    );
    let plan = recorded_turn(&mut ws, &say(worked)).plan.expect("the turn is recorded");
    assert_eq!(plan.agent, "Scripted CLI");
    assert!(plan.windows.is_empty() && plan.reported_at.is_none());
}
