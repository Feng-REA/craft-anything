//! The standing part of a run's first prompt (#2185): what the app knows about where the build
//! stands, read from the project on disk each time a run starts, so a builder that starts fresh
//! doesn't have to rediscover the project. It holds the person's reference docs, the next step
//! the last handoff named (or, when it named none, the first plan step that isn't done), the plan's
//! progress, and where the builder may change files. A run after an earlier one always gets it,
//! saying so when there's no handoff or plan yet, or when the record of them can't be read. The
//! plan is the investigation's; without one, the builder's own checklist, kept in the feed.
//!
//! [`HANDOFF_NEXT`], the instruction to end with a handoff that names its next step, is not part
//! of it: every builder run's first prompt gets that, a new project's first run included.
//!
//! It is added after the brief or follow-up, not before it, so the long fixed brief stays the same
//! from run to run and the part that changes comes last.

use craft_anything_engine::feed::{self, FeedItem, PlanStatus};
use craft_anything_engine::tools::investigation_tools::{self, Investigation, PlanStep, StepStatus};
use craft_anything_engine::workspace::{ReferenceDoc, Workspace};

/// One reference doc, and whether it was there when the run started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DocNow {
    pub doc: ReferenceDoc,
    pub found: bool,
}

/// Where the next run starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum NextStep {
    /// The last handoff's `next`.
    FromHandoff(String),
    /// The last handoff named no next step (or there's no handoff): the first plan step not done.
    FirstOpenStep { title: String, handoff_without_next: bool },
    /// No next step and no plan step left to name, after a handoff (`handoff`) or a finished plan.
    Unknown { handoff: bool },
    /// No handoff and no plan yet: nothing to carry on from.
    Nothing,
}

/// What every builder run's first prompt ends with (#2185), with or without a preamble: the
/// instruction that makes the next run's preamble possible.
pub(super) const HANDOFF_NEXT: &str = "\n\nBefore you stop, call core_handoff_write with `next`: the plan step to do next and the file or function to start in (\"step 2, the HUD: start in app/src/hud.rs draw_hud\"). The next run starts from it; a handoff without it is kept but flagged as missing it.";

/// The prompt of the first builder turn in a run that began with only a check: `opening` is what
/// the run's first prompt would have told the builder, `then` what the check (or the person) asks.
pub(super) fn after_check(opening: &str, then: &str) -> String {
    format!(
        "{}\n\nThis run began by checking the build you had finished. Do what follows first, before any next step named above:\n\n{then}",
        opening.trim_start()
    )
}

/// What the preamble says, as typed facts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Preamble {
    /// The builder ran on this project before (a kept conversation, a check or a reply): the
    /// preamble is sent even when it has nothing else to say.
    pub earlier_run: bool,
    pub reference_docs: Vec<DocNow>,
    pub next: NextStep,
    /// The last handoff was a builder's with no `next` ([`Investigation::next_missing`]).
    pub handoff_missing_next: bool,
    pub plan_done: usize,
    pub plan_total: usize,
    /// The plan is the builder's own checklist, not the investigation's.
    pub plan_is_checklist: bool,
    /// There is an investigation record, but it couldn't be read: its handoff and plan aren't known.
    pub unreadable: bool,
    /// Where the builder changes files: "app/" or "the project folder".
    pub app_place: &'static str,
}

impl Preamble {
    /// The preamble for `ws` as its files are now. `kept_conversation`: the builder's earlier
    /// conversation is kept (in this mode or the other).
    pub(super) fn read(ws: &Workspace, kept_conversation: bool) -> Preamble {
        let earlier_run = kept_conversation || earlier_run(ws);
        let read = investigation_tools::load_project(&ws.investigation_dir());
        if let Err(e) = &read {
            log::warn!("the run starts without the last handoff and plan: {}", e.message);
        }
        let unreadable = read.is_err();
        let mut inv = read.unwrap_or_default();
        let plan_is_checklist = inv.plan.is_empty();
        if plan_is_checklist {
            inv.plan = checklist(ws);
        }
        Preamble { plan_is_checklist, unreadable, ..Self::from_parts(ws, &inv, earlier_run) }
    }

    pub(super) fn from_parts(ws: &Workspace, inv: &Investigation, earlier_run: bool) -> Preamble {
        let reference_docs = ws.manifest.reference_docs.iter().map(|d| DocNow { doc: d.clone(), found: ws.root.join(&d.path).is_file() }).collect();
        let open = inv.plan.iter().find(|s| s.status != StepStatus::Done).map(|s| s.title.trim().to_string()).filter(|t| !t.is_empty());
        let handoff = inv.handoff.as_deref().is_some_and(|h| !h.trim().is_empty());
        let next = match (inv.next.as_deref().map(str::trim).filter(|n| !n.is_empty()), open) {
            (Some(n), _) => NextStep::FromHandoff(n.to_string()),
            (None, Some(title)) => NextStep::FirstOpenStep { title, handoff_without_next: handoff },
            (None, None) if handoff || !inv.plan.is_empty() => NextStep::Unknown { handoff },
            (None, None) => NextStep::Nothing,
        };
        let plan_done = inv.plan.iter().filter(|s| s.status == StepStatus::Done).count();
        Preamble {
            earlier_run,
            reference_docs,
            next,
            handoff_missing_next: inv.next_missing,
            plan_done,
            plan_total: inv.plan.len(),
            plan_is_checklist: false,
            unreadable: false,
            app_place: ws.app_place(),
        }
    }

    /// Nothing to tell: no earlier run, no reference docs, no handoff and no plan (a new
    /// project's first run), and no record that couldn't be read.
    pub(super) fn is_empty(&self) -> bool {
        !self.earlier_run && !self.unreadable && self.reference_docs.is_empty() && self.next == NextStep::Nothing && self.plan_total == 0
    }

    /// The text added to the run's first prompt; `None` when there's nothing to tell.
    pub(super) fn text(&self) -> Option<String> {
        if self.is_empty() {
            return None;
        }
        let mut s = String::from("\n\nWhere this project stands (Craft Anything read this from the project when this run started):");
        if !self.reference_docs.is_empty() {
            s.push_str("\n- Read these first, before looking through the code; they're the person's notes on this project (paths from the project folder):");
            for d in &self.reference_docs {
                let about = if d.doc.about.is_empty() { String::new() } else { format!(": {}", d.doc.about) };
                let missing = if d.found { "" } else { " (not there when this run started)" };
                s.push_str(&format!("\n  - {}{about}{missing}", d.doc.path));
            }
        }
        if self.handoff_missing_next {
            s.push_str("\n- The last handoff was written without `next`, so it was kept but flagged: read it (core_investigation_show) before you start.");
        }
        if self.unreadable {
            s.push_str(&format!(
                "\n- The record of the last handoff and plan (investigation.cany/investigation/state.json) couldn't be read, which doesn't mean there was none: read handoff.md and plan.md beside it if they're there, and look at what's in {} before you change anything. Say in your reply that the record is damaged.",
                self.app_place
            ));
        }
        match &self.next {
            NextStep::FromHandoff(n) => s.push_str(&format!("\n- Next step, from the last handoff: {n}. Start there.")),
            NextStep::FirstOpenStep { title, handoff_without_next } => {
                let why = if *handoff_without_next { "The last handoff named no next step, so start" } else { "Start" };
                s.push_str(&format!("\n- {why} with the first plan step that isn't done: \"{title}\"."));
            }
            NextStep::Unknown { handoff: true } => {
                let plan = if self.plan_total > 0 { "every plan step is done" } else { "there's no plan" };
                s.push_str(&format!(
                    "\n- The last handoff named no next step and {plan}: read the handoff (core_investigation_show), decide the next step and update the plan (core_plan_update) first."
                ));
            }
            // Whether there was a handoff isn't known when the record couldn't be read.
            NextStep::Unknown { handoff: false } => {
                let why = if self.unreadable { "Every plan step is done" } else { "Every plan step is done and there's no handoff" };
                s.push_str(&format!("\n- {why}: look at what's in {}, decide the next step and update the plan (core_plan_update) first.", self.app_place));
            }
            NextStep::Nothing if self.earlier_run && !self.unreadable => s.push_str(&format!(
                "\n- An earlier run worked on this project, but there's no handoff and no plan yet: look at what's in {} first, then write the plan (core_plan_update) before you change anything.",
                self.app_place
            )),
            NextStep::Nothing => {}
        }
        if self.plan_total > 0 {
            let whose = if self.plan_is_checklist { "from the last run's checklist" } else { "core_investigation_show has it" };
            s.push_str(&format!("\n- The plan: {} of {} steps done ({whose}).", self.plan_done, self.plan_total));
        }
        s.push_str(&format!(
            "\n- Change files only in {}; everything else here is read-only. Read files in small ranges, and don't search a library's own source when the project already shows how it's used.",
            self.app_place
        ));
        Some(s)
    }
}

/// The builder's last checklist (its own plan tool or `build_checklist`), as the feed keeps it,
/// also once the person folded it. A step a run stopped in the middle of is still to do.
fn checklist(ws: &Workspace) -> Vec<PlanStep> {
    let items = feed::load(ws);
    let steps = items.iter().rev().find_map(|i| if let FeedItem::Plan(steps) = i { Some(steps.as_slice()) } else { None }).unwrap_or_default();
    steps
        .iter()
        .map(|s| {
            let status = match s.status {
                PlanStatus::Done => StepStatus::Done,
                PlanStatus::Doing => StepStatus::Doing,
                PlanStatus::Todo | PlanStatus::Stopped => StepStatus::Todo,
            };
            PlanStep { title: s.text.clone(), status, why: None }
        })
        .collect()
}

/// Whether the builder ran on this project before, from what a run leaves in craft.json: a saved
/// agent session, a check, or the builder's last reply.
fn earlier_run(ws: &Workspace) -> bool {
    let m = &ws.manifest;
    m.agent_session.is_some() || !m.checks.is_empty() || !m.last_reply.trim().is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace(dir: &std::path::Path) -> Workspace {
        Workspace::create(dir, "Flint", "rebuild the game", craft_anything_engine::workspace::TargetRef::None).unwrap()
    }

    fn step(title: &str, status: StepStatus) -> PlanStep {
        PlanStep { title: title.into(), status, why: None }
    }

    #[test]
    fn a_new_project_gets_no_preamble() {
        let dir = tempfile::tempdir().unwrap();
        let ws = workspace(dir.path());
        let p = Preamble::read(&ws, false);
        assert_eq!(p.next, NextStep::Nothing);
        assert_eq!(p.text(), None);
    }

    /// The case from the review of #2822: a builder ran but wrote no handoff and no plan. The next
    /// run still gets the preamble, which says there's nothing to start from.
    #[test]
    fn a_later_run_with_no_handoff_or_plan_still_gets_a_preamble() {
        let dir = tempfile::tempdir().unwrap();
        let mut ws = workspace(dir.path());
        ws.manifest.last_reply = "Built the window.".into();
        let p = Preamble::read(&ws, false);
        assert_eq!((p.earlier_run, &p.next), (true, &NextStep::Nothing));
        let text = p.text().expect("a later run gets the preamble");
        assert!(text.contains("there's no handoff and no plan yet") && text.contains("Change files only in app/"), "{text}");
        // A kept conversation counts as an earlier run too.
        ws.manifest.last_reply.clear();
        assert!(Preamble::read(&ws, true).text().is_some_and(|t| t.contains("no handoff and no plan yet")));
        assert_eq!(Preamble::read(&ws, false).text(), None);
    }

    #[test]
    fn a_handoff_flagged_without_a_next_step_is_said() {
        let dir = tempfile::tempdir().unwrap();
        let ws = workspace(dir.path());
        let inv = Investigation { handoff: Some("Half the HUD.".into()), next_missing: true, ..Default::default() };
        let p = Preamble::from_parts(&ws, &inv, true);
        assert!(p.handoff_missing_next);
        let text = p.text().unwrap();
        assert!(text.contains("written without `next`, so it was kept but flagged"), "{text}");
        let p = Preamble::from_parts(&ws, &Investigation { handoff: Some("x".into()), next: Some("step 2".into()), ..Default::default() }, true);
        assert!(!p.text().unwrap().contains("flagged"));
    }

    #[test]
    fn a_handoff_without_a_next_step_falls_back_to_the_first_open_plan_step() {
        let dir = tempfile::tempdir().unwrap();
        let ws = workspace(dir.path());
        let plan = vec![step("Load the map", StepStatus::Done), step("Draw the HUD", StepStatus::Todo), step("Sound", StepStatus::Todo)];
        let inv = Investigation { plan: plan.clone(), handoff: Some("Did some things.".into()), next: None, ..Default::default() };
        let p = Preamble::from_parts(&ws, &inv, true);
        assert_eq!(p.next, NextStep::FirstOpenStep { title: "Draw the HUD".into(), handoff_without_next: true });
        assert!(p.text().unwrap().contains("The last handoff named no next step, so start with the first plan step that isn't done: \"Draw the HUD\"."));
        // No handoff yet: the plan still names where to start, without blaming a handoff.
        let p = Preamble::from_parts(&ws, &Investigation { plan, ..Default::default() }, true);
        assert_eq!(p.next, NextStep::FirstOpenStep { title: "Draw the HUD".into(), handoff_without_next: false });
        // Every step done and no next step: the builder is told to decide one first.
        let done = Investigation { plan: vec![step("Load the map", StepStatus::Done)], handoff: Some("x".into()), ..Default::default() };
        let p = Preamble::from_parts(&ws, &done, true);
        assert_eq!(p.next, NextStep::Unknown { handoff: true });
        assert!(p.text().unwrap().contains("named no next step and every plan step is done"));
        // The same with no plan at all isn't called a finished one.
        let p = Preamble::from_parts(&ws, &Investigation { handoff: Some("x".into()), ..Default::default() }, true);
        assert!(p.text().unwrap().contains("named no next step and there's no plan"));
    }

    #[test]
    fn a_finished_plan_without_a_handoff_is_not_called_no_plan() {
        let dir = tempfile::tempdir().unwrap();
        let ws = workspace(dir.path());
        let done = Investigation { plan: vec![step("Load the map", StepStatus::Done)], ..Default::default() };
        let p = Preamble::from_parts(&ws, &done, true);
        assert_eq!(p.next, NextStep::Unknown { handoff: false });
        let text = p.text().unwrap();
        assert!(text.contains("Every plan step is done and there's no handoff") && text.contains("1 of 1 steps done"), "{text}");
        assert!(!text.contains("no plan yet"), "{text}");
    }

    /// A builder told to use its own checklist tool leaves the investigation's plan empty: the
    /// checklist the feed kept is the plan then, and only then.
    #[test]
    fn the_builders_own_checklist_is_the_plan_when_the_investigation_has_none() {
        use craft_anything_engine::feed::PlanStep as FeedStep;
        let dir = tempfile::tempdir().unwrap();
        let ws = workspace(dir.path());
        let listed = |text: &str, status| FeedStep { text: text.into(), doing: text.into(), status };
        let steps = vec![listed("Load the map", PlanStatus::Done), listed("Draw the HUD", PlanStatus::Stopped), listed("Sound", PlanStatus::Todo)];
        let mut kept = feed::load_for_write(&ws);
        kept.extend([FeedItem::Plan(steps), FeedItem::PlanDismissed]);
        feed::save(&ws.root, &mut kept).unwrap();
        let p = Preamble::read(&ws, true);
        assert_eq!((p.plan_done, p.plan_total, p.plan_is_checklist), (1, 3, true));
        assert_eq!(p.next, NextStep::FirstOpenStep { title: "Draw the HUD".into(), handoff_without_next: false });
        let text = p.text().unwrap();
        assert!(text.contains("1 of 3 steps done (from the last run's checklist)") && !text.contains("no plan yet"), "{text}");
        let state = ws.investigation_dir().join("investigation");
        std::fs::create_dir_all(&state).unwrap();
        let inv = Investigation { plan: vec![step("Add the menu", StepStatus::Todo)], ..Default::default() };
        std::fs::write(state.join("state.json"), serde_json::to_vec(&inv).unwrap()).unwrap();
        let p = Preamble::read(&ws, true);
        assert_eq!((p.plan_total, p.plan_is_checklist), (1, false), "the investigation's plan comes first");
    }

    #[test]
    fn a_damaged_investigation_is_said_not_taken_for_no_handoff() {
        let dir = tempfile::tempdir().unwrap();
        let ws = workspace(dir.path());
        let state = ws.investigation_dir().join("investigation");
        std::fs::create_dir_all(&state).unwrap();
        std::fs::write(state.join("state.json"), "{ \"revision\": 3, \"hand").unwrap();
        assert!(state.join("state.json").ends_with("investigation.cany/investigation/state.json"), "the path the text names");
        for kept_conversation in [true, false] {
            let text = Preamble::read(&ws, kept_conversation).text().expect("said even with nothing else to say");
            assert!(text.contains("couldn't be read, which doesn't mean there was none"), "{text}");
            assert!(!text.contains("no handoff"), "{text}");
        }
    }

    /// Every tool the standing text can name is one a lean builder is offered too.
    #[test]
    fn a_lean_builder_is_offered_every_tool_the_first_prompt_names() {
        let dir = tempfile::tempdir().unwrap();
        let ws = workspace(dir.path());
        let plan = |status| vec![step("Load the map", status)];
        let handoff = Some("x".to_string());
        let cases = [
            Investigation::default(),
            Investigation { plan: plan(StepStatus::Todo), ..Default::default() },
            Investigation { plan: plan(StepStatus::Done), ..Default::default() },
            Investigation { plan: plan(StepStatus::Done), handoff: handoff.clone(), next_missing: true, ..Default::default() },
            Investigation { handoff, next: Some("step 2".into()), ..Default::default() },
        ];
        let mut said = HANDOFF_NEXT.to_string();
        for inv in &cases {
            said.push_str(&Preamble::from_parts(&ws, inv, true).text().unwrap());
        }
        let named: std::collections::BTreeSet<&str> = said.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').filter(|w| w.starts_with("core_")).collect();
        assert_eq!(named.len(), 3, "{named:?}");
        for tool in named {
            assert!(crate::agent::LOCAL_BUILDER_CORE.contains(&tool), "{tool} isn't offered to a lean builder");
        }
    }
}
