//! The Raw tab of the Advanced console (#547): each agent's raw stream (what it was sent, what
//! it sent back, its tool calls and their results) as it happens, one tab per agent. The record
//! is `craft_anything_ai::raw`; this screen only reads it from memory.

use crate::i18n::{tr, trf};
use crate::theme::{self, Tokens};
use crate::{CraftApp, icons, widgets};
use craft_anything_ai::AgentEvent;
use craft_anything_ai::raw::{RawEntry, RawFilter, RawKind, RawStreamOrigin, RawStreams};
use craft_anything_ai::rebuild::RunEvent;
use egui::{RichText, Ui};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Newest entries drawn at once; older ones stay in the record (the CLI prints them all).
pub const SHOWN_ENTRIES: usize = 300;
/// Longest text drawn for one entry (bytes); Copy takes the whole entry.
pub const SHOWN_BYTES: usize = 8 * 1024;

/// The filters, in the order they're drawn.
const FILTERS: [RawFilter; 3] = [RawFilter::Messages, RawFilter::ToolCalls, RawFilter::Results];

/// A filter's name, in the app's language.
fn filter_label(filter: RawFilter) -> String {
    match filter {
        RawFilter::Messages => tr("Messages"),
        RawFilter::ToolCalls => tr("Tool calls"),
        RawFilter::Results => tr("Results"),
    }
}

/// An entry kind's label, in the app's language.
fn kind_label(kind: RawKind) -> String {
    match kind {
        RawKind::Sent => tr("Sent"),
        RawKind::Received => tr("Received"),
        RawKind::ToolCall => tr("Tool call"),
        RawKind::ToolResult => tr("Tool result"),
        RawKind::Summary => tr("Summary"),
        RawKind::Note => tr("Note"),
        RawKind::Error => tr("Error"),
    }
}

/// The raw stream's name for the console's AI.
pub fn console_agent(backend: Option<&str>) -> String {
    backend.unwrap_or("AI").to_string()
}

/// The raw stream's name for a project's build. The whole root is part of the name so two
/// projects with the same folder name keep separate records.
pub fn build_agent(root: &Path) -> String {
    format!("Build: {}", root.display())
}

/// The stream's name as shown in the picker: only a project build's fixed `Build:` prefix is
/// translated, and a build shows its folder name rather than its whole root. A console backend
/// may be named anything, including text starting with `Build: `, so its origin decides, not the
/// key's spelling.
fn agent_label(agent: &str, origin: RawStreamOrigin) -> String {
    if origin != RawStreamOrigin::Build {
        return agent.to_string();
    }
    agent.strip_prefix("Build: ").map_or_else(
        || agent.to_string(),
        |path| {
            let name = Path::new(path).file_name().and_then(|n| n.to_str()).unwrap_or(path);
            trf("Build: {name}", &[("name", name)])
        },
    )
}

/// A project build's label with its whole root, used when two builds' folder names collide.
fn full_agent_label(agent: &str, origin: RawStreamOrigin) -> String {
    if origin != RawStreamOrigin::Build {
        return agent.to_string();
    }
    agent.strip_prefix("Build: ").map_or_else(|| agent.to_string(), |path| trf("Build: {name}", &[("name", path)]))
}

/// A stable picker key for one stream, keeping a console AI and a project build with the same
/// name apart.
fn stream_key(agent: &str, origin: RawStreamOrigin) -> String {
    match origin {
        RawStreamOrigin::Agent => format!("agent:{agent}"),
        RawStreamOrigin::Build => format!("build:{agent}"),
    }
}

/// Display labels for the raw-stream picker. A label shared by streams is suffixed with the
/// producer (`project build` or `console AI`), so origins stay distinguishable and the choice
/// does not depend on which stream wrote first. Two builds whose folder names collide show their
/// full project root instead. Numbered suffixes keep any candidate from colliding with another
/// base or assigned label.
fn unique_labels(labels: &[String], full_labels: &[String], origins: &[RawStreamOrigin]) -> Vec<String> {
    let reserved: HashSet<&str> = labels.iter().map(String::as_str).collect();
    let mut taken: HashSet<String> = HashSet::new();
    let mut out = Vec::with_capacity(labels.len());
    for (i, label) in labels.iter().enumerate() {
        let repeated = labels.iter().filter(|other| *other == label).count() > 1;
        if !repeated && !taken.contains(label) {
            taken.insert(label.clone());
            out.push(label.clone());
            continue;
        }
        let origin = origins.get(i).copied().unwrap_or_default();
        let same_origin = labels.iter().enumerate().any(|(j, other)| j != i && other == label && origins.get(j) == Some(&origin));
        let base = if same_origin && full_labels.get(i).is_some_and(|full| full != label) {
            full_labels[i].clone()
        } else {
            let producer = tr(if origin == RawStreamOrigin::Build { "project build" } else { "console AI" });
            format!("{label} ({producer})")
        };
        let mut n = 1;
        let candidate = loop {
            let candidate = if n == 1 { base.clone() } else { format!("{base} {n}") };
            if !reserved.contains(candidate.as_str()) && !taken.contains(&candidate) {
                break candidate;
            }
            n += 1;
        };
        taken.insert(candidate.clone());
        out.push(candidate);
    }
    out
}

/// Record what builds polled this frame, each project's agent events together, in order.
pub fn record_runs(raw: &mut RawStreams, events: &[(PathBuf, RunEvent)]) {
    let mut batch: Vec<AgentEvent> = Vec::new();
    let mut batch_root: Option<&Path> = None;
    let flush = |raw: &mut RawStreams, root: Option<&Path>, batch: &mut Vec<AgentEvent>| {
        if let Some(root) = root
            && !batch.is_empty()
        {
            raw.record_as(&build_agent(root), RawStreamOrigin::Build, batch);
        }
        batch.clear();
    };
    for (root, e) in events {
        if batch_root != Some(root.as_path()) {
            flush(raw, batch_root, &mut batch);
            batch_root = Some(root.as_path());
        }
        match e {
            RunEvent::Agent(a) => batch.push(a.clone()),
            RunEvent::Note { shown, .. } => {
                flush(raw, batch_root, &mut batch);
                raw.record_sent_as(&build_agent(root), RawStreamOrigin::Build, shown);
            }
            _ => {}
        }
    }
    flush(raw, batch_root, &mut batch);
}

fn short(text: &str, max: usize) -> (&str, bool) {
    if text.len() <= max {
        return (text, false);
    }
    let mut end = max;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    (text.get(..end).unwrap_or_default(), true)
}

pub fn show(app: &mut CraftApp, ui: &mut Ui) {
    let t = Tokens::get(ui.ctx());
    if app.raw.is_empty() {
        widgets::empty_state(
            ui,
            "braces",
            "Nothing recorded yet",
            "What an AI is sent and sends back shows here as it happens: messages, tool calls with their JSON, tool results and summaries. Secrets are hidden. It stays on this computer.",
        );
        return;
    }
    let streams: Vec<(String, RawStreamOrigin)> = app.raw.streams().map(|(a, origin)| (a.to_string(), origin)).collect();
    let current = app.state.raw_agent.clone().filter(|key| streams.contains(key)).or_else(|| streams.last().cloned()).unwrap_or_default();
    ui.horizontal_wrapped(|ui| {
        if streams.len() > 1 {
            let translated: Vec<String> = streams.iter().map(|(a, origin)| agent_label(a, *origin)).collect();
            let full: Vec<String> = streams.iter().map(|(a, origin)| full_agent_label(a, *origin)).collect();
            let origins: Vec<RawStreamOrigin> = streams.iter().map(|(_, origin)| *origin).collect();
            let labels = unique_labels(&translated, &full, &origins);
            let keys: Vec<String> = streams.iter().map(|(a, origin)| stream_key(a, *origin)).collect();
            let options: Vec<(&str, &str)> = keys.iter().map(String::as_str).zip(labels.iter().map(String::as_str)).collect();
            let sel = streams.iter().position(|key| *key == current).unwrap_or(0);
            egui::ScrollArea::horizontal().id_salt(("raw-picker", &current)).max_width(ui.available_width()).show(ui, |ui| {
                if let Some(i) = widgets::segmented_keyed(ui, &options, sel, theme::ControlSize::Small) {
                    app.state.raw_agent = streams.get(i).cloned();
                }
            });
            ui.add_space(theme::space::SM);
        }
        for filter in FILTERS {
            let mut on = !app.state.raw_hidden.contains(&filter);
            if ui.checkbox(&mut on, filter_label(filter)).changed() {
                if on {
                    app.state.raw_hidden.remove(&filter);
                } else {
                    app.state.raw_hidden.insert(filter);
                }
            }
        }
    });
    let Some(log) = app.raw.get_as(&current.0, current.1) else { return };
    let hidden = &app.state.raw_hidden;
    let shown: Vec<&RawEntry> = log.entries().filter(|e| !hidden.contains(&e.kind.filter())).collect();
    let skip = shown.len().saturating_sub(SHOWN_ENTRIES);
    let mut about = trf("{n} entries, {kb} KB kept", &[("n", &log.entries().len().to_string()), ("kb", &(log.bytes() / 1024).to_string())]);
    if log.dropped() > 0 {
        about.push_str(" · ");
        about.push_str(&trf("{n} older ones let go", &[("n", &log.dropped().to_string())]));
    }
    if skip > 0 {
        about.push_str(" · ");
        about.push_str(&trf("showing the newest {n}", &[("n", &SHOWN_ENTRIES.to_string())]));
    }
    ui.label(RichText::new(about).color(t.text_faint).size(theme::CAPTION));
    ui.add_space(theme::space::XS);
    egui::ScrollArea::vertical().id_salt(("raw", &current)).auto_shrink([false, false]).stick_to_bottom(true).show(ui, |ui| {
        if shown.is_empty() {
            ui.label(RichText::new(tr("Nothing here with these filters.")).color(t.text_faint));
        }
        for e in shown.iter().skip(skip) {
            entry(ui, &t, e, log.open() == Some(e.seq));
        }
    });
}

fn entry(ui: &mut Ui, t: &Tokens, e: &RawEntry, open: bool) {
    let colour = match e.kind {
        RawKind::Sent => t.accent,
        RawKind::Received => t.success,
        RawKind::ToolCall | RawKind::ToolResult => t.text,
        RawKind::Summary => t.warning,
        RawKind::Note => t.text_dim,
        RawKind::Error => t.danger,
    };
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("{:>8.2}", e.at_ms as f64 / 1000.0)).font(theme::mono(theme::TINY)).color(t.text_faint));
        ui.label(RichText::new(kind_label(e.kind)).font(theme::medium(theme::CAPTION)).color(colour));
        if let Some(tool) = &e.tool {
            ui.label(RichText::new(tool).font(theme::mono(theme::TINY)).color(t.text_dim));
        }
        match e.ok {
            // In words, not an icon alone, so a screen reader says it too.
            Some(true) => {
                icons::show(ui, "check", theme::icon::SM, t.success);
                ui.label(RichText::new(tr("succeeded")).color(t.success).size(theme::TINY));
            }
            Some(false) => {
                icons::show(ui, "triangle-alert", theme::icon::SM, t.danger);
                ui.label(RichText::new(tr("failed")).color(t.danger).size(theme::TINY));
            }
            None => {}
        }
        if open {
            ui.label(RichText::new(tr("streaming")).color(t.text_faint).size(theme::TINY));
        }
        if e.cut {
            ui.label(RichText::new(tr("cut to fit")).color(t.text_faint).size(theme::TINY));
        }
        if icons::button(ui, "copy", theme::ControlSize::Small, false, "Copy this entry").clicked() {
            ui.ctx().copy_text(e.text.clone());
        }
    });
    let (text, more) = short(&e.text, SHOWN_BYTES);
    if !text.is_empty() {
        ui.add(egui::Label::new(RichText::new(text).font(theme::mono(theme::TINY)).color(t.text_dim)).wrap());
    }
    if more {
        ui.label(RichText::new(tr("Longer than shown here: Copy takes all of it.")).color(t.text_faint).size(theme::TINY));
    }
    ui.add_space(theme::space::XS);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_running_at_once_each_get_their_own_stream() {
        let mut raw = RawStreams::default();
        let (a, b) = (PathBuf::from("/p/snake"), PathBuf::from("/p/notes"));
        let delta = |t: &str| RunEvent::Agent(AgentEvent::TextDelta { text: t.into() });
        record_runs(
            &mut raw,
            &[
                (a.clone(), RunEvent::Note { shown: "make it faster".into(), pictures: Vec::new() }),
                (a.clone(), delta("Snake ")),
                (b.clone(), delta("Notes ")),
                (a.clone(), delta("game.")),
                (b.clone(), delta("app.")),
            ],
        );
        let texts = |root: &Path| {
            raw.get_as(&build_agent(root), RawStreamOrigin::Build)
                .map(|l| l.entries().map(|e| (e.kind, e.text.clone())).collect::<Vec<_>>())
                .unwrap_or_default()
        };
        assert_eq!(texts(&a), vec![(RawKind::Sent, "make it faster".into()), (RawKind::Received, "Snake game.".into())]);
        assert_eq!(texts(&b), vec![(RawKind::Received, "Notes app.".into())]);
    }

    #[test]
    fn builds_with_the_same_folder_name_in_different_roots_keep_their_own_streams() {
        let mut raw = RawStreams::default();
        let (a, b) = (PathBuf::from("/p/one/snake"), PathBuf::from("/p/two/snake"));
        record_runs(
            &mut raw,
            &[
                (a.clone(), RunEvent::Agent(AgentEvent::TextDelta { text: "first".into() })),
                (b.clone(), RunEvent::Agent(AgentEvent::TextDelta { text: "second".into() })),
            ],
        );
        assert_ne!(build_agent(&a), build_agent(&b));
        assert_eq!(raw.streams().count(), 2);
        let texts = |root: &Path| {
            raw.get_as(&build_agent(root), RawStreamOrigin::Build).map(|l| l.entries().map(|e| e.text.clone()).collect::<Vec<_>>()).unwrap_or_default()
        };
        assert_eq!(texts(&a), vec!["first".to_string()]);
        assert_eq!(texts(&b), vec!["second".to_string()]);
        assert_eq!(agent_label(&build_agent(&a), RawStreamOrigin::Build), "Build: snake");
        assert_eq!(full_agent_label(&build_agent(&a), RawStreamOrigin::Build), "Build: /p/one/snake");
    }

    #[test]
    fn duplicate_translated_stream_labels_keep_their_keys_apart() {
        assert_ne!(stream_key("Build: snake", RawStreamOrigin::Build), stream_key("Build: snake", RawStreamOrigin::Agent));
        let labels = vec!["Ehitus: snake".to_string(), "Ehitus: snake".to_string()];
        let origins = vec![RawStreamOrigin::Build, RawStreamOrigin::Agent];
        let full = vec!["Ehitus: /a/snake".to_string(), "Ehitus: snake".to_string()];
        assert_eq!(unique_labels(&labels, &full, &origins), vec!["Ehitus: snake (project build)".to_string(), "Ehitus: snake (console AI)".to_string()]);
        assert_eq!(
            unique_labels(&["Ehitus: snake".to_string()], &["Ehitus: /a/snake".to_string()], &[RawStreamOrigin::Build]),
            vec!["Ehitus: snake".to_string()]
        );
        let three_labels = vec!["Ehitus: snake".to_string(), "Ehitus: snake".to_string(), "Ehitus: snake (Build: snake)".to_string()];
        let three_origins = vec![RawStreamOrigin::Build, RawStreamOrigin::Agent, RawStreamOrigin::Agent];
        let three_full = vec!["Ehitus: /a/snake".to_string(), "Ehitus: snake".to_string(), "Ehitus: snake (Build: snake)".to_string()];
        assert_eq!(
            unique_labels(&three_labels, &three_full, &three_origins),
            vec!["Ehitus: snake (project build)".to_string(), "Ehitus: snake (console AI)".to_string(), "Ehitus: snake (Build: snake)".to_string()]
        );
        // A generated candidate that is already a base label takes the numbered fallback.
        let fallback_labels = vec!["Ehitus: snake".to_string(), "Ehitus: snake".to_string(), "Ehitus: snake (project build)".to_string()];
        let fallback_origins = vec![RawStreamOrigin::Build, RawStreamOrigin::Agent, RawStreamOrigin::Agent];
        let fallback_full = vec!["Ehitus: /a/snake".to_string(), "Ehitus: snake".to_string(), "Ehitus: snake (project build)".to_string()];
        assert_eq!(
            unique_labels(&fallback_labels, &fallback_full, &fallback_origins),
            vec!["Ehitus: snake (project build) 2".to_string(), "Ehitus: snake (console AI)".to_string(), "Ehitus: snake (project build)".to_string()]
        );
        // Two builds with the same folder name show their roots instead of colliding.
        let same_folder_labels = vec!["Ehitus: snake".to_string(), "Ehitus: snake".to_string(), "Ehitus: snake".to_string()];
        let same_folder_full = vec!["Ehitus: /a/snake".to_string(), "Ehitus: /b/snake".to_string(), "Ehitus: /c/snake".to_string()];
        let same_folder_origins = vec![RawStreamOrigin::Build, RawStreamOrigin::Build, RawStreamOrigin::Build];
        assert_eq!(unique_labels(&same_folder_labels, &same_folder_full, &same_folder_origins), same_folder_full);
    }

    #[test]
    fn a_long_entry_is_drawn_short_at_a_character_boundary() {
        let text = "é".repeat(SHOWN_BYTES);
        let (s, more) = short(&text, SHOWN_BYTES);
        assert!(more && s.len() <= SHOWN_BYTES && !s.is_empty());
        assert_eq!(short("abc", 10), ("abc", false));
    }
}
