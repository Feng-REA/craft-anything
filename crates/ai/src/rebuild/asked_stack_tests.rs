//! A stack the person asked to move the build to, when the turn that makes the move is cut off or
//! the request came in a note.

use super::*;
use crate::agent::tests::turn as said;
use crate::agent::{ApiConversation, EngineHost, LoopConfig, ModelSlot};
use crate::model::{Block, ChatModel, Delta, Stop, StopReason, TurnRequest, TurnResult};
use craft_anything_engine::workspace::progress::BUILD_PROGRESS_FILE;
use std::collections::VecDeque;
use std::time::SystemTime;

/// What happens in one of the builder's turns: the files it writes in app/, and the note that
/// arrives, with whether the builder's hook takes it there (else it goes in after the turn) and
/// how many seconds ago it was written.
type Turn = (&'static [&'static str], Option<(&'static str, bool, u64)>);

const NOTHING: &[&str] = &[];
const MOVED: &[&str] = &["main.py"];

/// A builder that works through `turns`, the last of which is cut off or finishes.
struct Builder {
    turns: VecDeque<Turn>,
    cut_off: bool,
    app: PathBuf,
    progress: PathBuf,
    notes: Arc<Mutex<Vec<Note>>>,
    notes_dir: PathBuf,
}

impl ChatModel for Builder {
    fn turn(&mut self, _: &TurnRequest<'_>, _: &mut dyn FnMut(Delta), _: &Stop) -> Result<TurnResult, ToolError> {
        let (files, note) = self.turns.pop_front().expect("no turn beyond the script");
        for name in files {
            write_at(&self.app.join(name), SystemTime::now() + Duration::from_secs(60));
        }
        if let Some((words, hook, ago)) = note {
            let added = SystemTime::now() - Duration::from_secs(ago);
            self.notes.lock().unwrap().push(Note { id: 91, text: words.into(), shown: words.into(), pictures: Vec::new(), questions: Vec::new(), added });
            if hook {
                notes::hand_over(&self.notes_dir, 91, words, None).unwrap();
                assert_eq!(notes::claim(&self.notes_dir), [words]);
            }
        }
        if self.turns.is_empty() {
            if self.cut_off {
                return Err(ToolError::new(ErrorCode::NoPermission, "fixture sign-in required"));
            }
            // The finished turn is recorded, then this ends the run before a check runs a program.
            std::fs::write(&self.progress, "{ broken progress").unwrap();
        }
        said(vec![Block::Text { text: "Done".into() }], StopReason::EndTurn)
    }

    fn model(&self) -> String {
        "scripted".into()
    }
}

fn write_at(path: &Path, time: SystemTime) {
    std::fs::write(path, "print(1)\n").unwrap();
    std::fs::File::options().write(true).open(path).unwrap().set_modified(time).unwrap();
}

/// A Rust build that is there already.
fn rust_build(dir: &Path) -> Workspace {
    let mut ws = Workspace::create(dir, "Notes", "Build an app", TargetRef::None).unwrap();
    std::fs::create_dir_all(ws.app_dir()).unwrap();
    std::fs::write(ws.app_dir().join("Cargo.toml"), "[package]\nname = \"notes\"\n").unwrap();
    ws.manifest.stack = "Rust (console)".into();
    ws.save().unwrap();
    ws
}

fn run(root: &Path, message: Option<&str>, turns: &[Turn], cut_off: bool) -> Workspace {
    run_with(root, &RunOptions { message: message.map(str::to_string), ..RunOptions::default() }, turns, cut_off)
}

/// One run that ends without being told to the project, as when the app is killed; the project as
/// it was left on disk.
fn run_with(root: &Path, opts: &RunOptions, turns: &[Turn], cut_off: bool) -> Workspace {
    let mut ws = Workspace::open(root).unwrap();
    let progress = root.join(BUILD_PROGRESS_FILE);
    let _ = std::fs::remove_file(&progress);
    let mut worker = check_worker(&ws, false);
    let model = Builder {
        turns: turns.iter().copied().collect(),
        cut_off,
        app: ws.app_dir(),
        progress,
        notes: worker.notes.clone(),
        notes_dir: notes::notes_dir(&ws.inbox_dir()),
    };
    let slot =
        ModelSlot { name: "Scripted".into(), model: Box::new(model), local: true, effort: None, max_turns: 10, context_tokens: 0, tools: Default::default() };
    let api = ApiConversation::start(Arc::new(EngineHost(worker.engine.clone())), vec![slot], LoopConfig::default()).unwrap();
    let entry = crate::BackendEntry {
        config: crate::BackendConfig {
            name: "Scripted".into(),
            kind: BackendKind::OpenaiCompatible,
            model: "scripted".into(),
            base_url: None,
            ssh_host: None,
            enabled: true,
        },
        options: Default::default(),
    };
    let error = worker.run(&mut ws, entry, Some(api), None, super::super::KeptHistory::default(), opts).unwrap_err();
    let expected = if cut_off { "fixture sign-in" } else { "build-progress.json" };
    assert!(error.message.contains(expected), "the run ended another way: {error:?}");
    Workspace::open(root).unwrap()
}

/// Review of #2099: a turn that was making the move is cut off, and the next one finishes, whether
/// or not a message comes with it. The build is then recorded, and so checked, in Python.
#[test]
fn a_move_outlives_the_turn_that_was_cut_off() {
    for (first, message, second) in [
        (MOVED, None, NOTHING),
        (NOTHING, None, MOVED),
        (NOTHING, Some("Go on"), MOVED),
        // Asked again: what the first turn wrote still counts.
        (MOVED, Some("Please rewrite it in Python"), NOTHING),
    ] {
        let d = tempfile::tempdir().unwrap();
        let ws = rust_build(d.path());
        run(&ws.root, Some("Rewrite it in Python"), &[(first, None)], true);
        let m = run(&ws.root, message, &[(second, None)], false).manifest;
        assert_eq!((m.stack.as_str(), m.toolchain.as_deref()), ("Python", Some("Python")), "{first:?}, then {message:?} {second:?}");
        assert_eq!(m.asked_stack, None, "done with");
    }
}

/// A request that was never carried out isn't a move: not for a file that was there before it, and
/// not once the person asks for another stack.
#[test]
fn a_cut_off_request_does_not_move_a_build_it_did_not_change() {
    let hour = Duration::from_secs(3600);
    let old = [Some(SystemTime::now() - hour), Some(SystemTime::UNIX_EPOCH - hour)].map(|time| (time, Some("Go on"), NOTHING));
    for (old, message, second) in old.into_iter().chain([(None, Some("Keep it in Rust"), MOVED)]) {
        let d = tempfile::tempdir().unwrap();
        let ws = rust_build(d.path());
        if let Some(time) = old {
            write_at(&ws.app_dir().join("main.py"), time);
        }
        run(&ws.root, Some("Rewrite it in Python"), &[(NOTHING, None)], true);
        let m = run(&ws.root, message, &[(second, None)], false).manifest;
        assert_eq!(m.stack, "Rust (console)", "file of {old:?}, then {message:?}");
    }
}

/// A file from a computer whose clock is ahead isn't the move that is only being asked for now.
#[test]
fn a_new_request_is_not_met_by_a_file_with_a_later_time() {
    let d = tempfile::tempdir().unwrap();
    let ws = rust_build(d.path());
    write_at(&ws.app_dir().join("main.py"), SystemTime::now() + Duration::from_secs(3600));
    let m = run(&ws.root, Some("Rewrite it in Python"), &[(NOTHING, None)], false).manifest;
    assert_eq!(m.stack, "Rust (console)");
}

/// A stack asked for in a note counts as one in a message, whether the builder's hook took the
/// note during its turn or it went in after the turn.
#[test]
fn a_stack_asked_for_in_a_note_moves_the_build() {
    let words = "Rewrite it in Python";
    let after: &[Turn] = &[(NOTHING, Some((words, false, 0))), (MOVED, None)];
    let hook: &[Turn] = &[(MOVED, Some((words, true, 0)))];
    for turns in [after, hook] {
        let d = tempfile::tempdir().unwrap();
        let ws = rust_build(d.path());
        let m = run(&ws.root, Some("Make the header blue"), turns, false).manifest;
        assert_eq!(m.stack, "Python", "{turns:?}");
    }
}

/// A note left waiting by an earlier run doesn't undo what the person has asked for since, also
/// when they had asked for the same before that note.
#[test]
fn an_older_note_does_not_replace_a_newer_request() {
    for before_the_note in [false, true] {
        let d = tempfile::tempdir().unwrap();
        let mut ws = rust_build(d.path());
        if before_the_note {
            ws.manifest.asked_stack = Some(AskedStack { stack: "Python".into(), at_ms: 1, last_ms: 1 });
            ws.save().unwrap();
        }
        let turns: &[Turn] = &[(MOVED, Some(("Rewrite it in Go", true, 3600)))];
        let m = run(&ws.root, Some("Rewrite it in Python"), turns, false).manifest;
        assert_eq!(m.stack, "Python", "asked for before the note: {before_the_note}");
    }
}

/// Notes a stopped run left are sent as one message. Each counts from when it was written: the
/// newest that names a stack wins, unless the person has asked for another one since. One that asks
/// for the same again doesn't make the first one newer.
#[test]
fn notes_sent_as_one_message_keep_their_times() {
    let ago = |minutes: u64| SystemTime::now() - Duration::from_secs(minutes * 60);
    let ms = |time: SystemTime| time.duration_since(SystemTime::UNIX_EPOCH).unwrap().as_millis() as u64;
    let python = AskedStack { stack: "Python".into(), at_ms: ms(ago(30)), last_ms: ms(ago(30)) };
    const GO: &[&str] = &["go.mod"];
    let cases =
        [(None, vec![("Rewrite it in Python", 60), ("No, rewrite it in Go", 50)], GO, "Go"), (Some(python), vec![("Rewrite it in Go", 60)], MOVED, "Python")];
    for (pending, notes, files, stack) in cases {
        let d = tempfile::tempdir().unwrap();
        let mut ws = rust_build(d.path());
        ws.manifest.asked_stack = pending;
        ws.save().unwrap();
        let left = |words: &str, minutes| notes::Left { text: words.into(), shown: words.into(), pictures: Vec::new(), added: Some(ago(minutes)) };
        let opts = RunOptions {
            message: Some(notes.iter().map(|(words, _)| *words).collect::<Vec<_>>().join("\n\n")),
            carried_notes: notes.iter().map(|(words, minutes)| notes::Carried { id: 91, note: left(words, *minutes) }).collect(),
            ..RunOptions::default()
        };
        assert_eq!(run_with(&ws.root, &opts, &[(files, None)], false).manifest.stack, stack, "{notes:?}");
    }
    // When each language was asked for, as the build keeps it.
    for (notes, first) in [(&["Python", "Python"][..], 0), (&["Python", "Go", "Python"][..], 2)] {
        let d = tempfile::tempdir().unwrap();
        let ws = rust_build(d.path());
        let at: Vec<_> = (0..notes.len() as u64).map(|n| ago(60 - n)).collect();
        let note = |n: usize| notes::Left { text: notes[n].into(), shown: format!("Rewrite it in {}", notes[n]), pictures: Vec::new(), added: Some(at[n]) };
        let opts = RunOptions {
            message: Some("notes".into()),
            carried_notes: (0..notes.len()).map(|n| notes::Carried { id: 91, note: note(n) }).collect(),
            ..RunOptions::default()
        };
        let asked = run_with(&ws.root, &opts, &[(NOTHING, None)], true).manifest.asked_stack.unwrap();
        assert_eq!((asked.stack.as_str(), asked.at_ms, asked.last_ms), ("Python", ms(at[first]), ms(at[notes.len() - 1])), "{notes:?}");
    }
}

/// A request that waited in the queue since a version that kept no time isn't met by files that
/// were there before it.
#[test]
fn a_request_without_a_time_is_not_met_by_a_file_that_was_there() {
    let d = tempfile::tempdir().unwrap();
    let ws = rust_build(d.path());
    write_at(&ws.app_dir().join("main.py"), SystemTime::now() - Duration::from_secs(3600));
    let opts = RunOptions { message: Some("Rewrite it in Python".into()), asked: SystemTime::UNIX_EPOCH, ..RunOptions::default() };
    run_with(&ws.root, &opts, &[(NOTHING, None)], true);
    assert_eq!(run(&ws.root, Some("Go on"), &[(NOTHING, None)], false).manifest.stack, "Rust (console)");
    assert_eq!(run(&ws.root, Some("Go on"), &[(MOVED, None)], false).manifest.stack, "Python");
}
