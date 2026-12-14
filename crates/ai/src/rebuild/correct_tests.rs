//! Correcting a message after sending it (#2944): a note the builder hasn't read is replaced
//! where it waits, and one it has read gets a follow-up that says what changed. Both hand-over
//! paths (the tool hook and the after-turn message) must see the same corrected words.

use super::tests::bare_run;
use super::*;
use craft_anything_engine::feed::{Edit, EditDelivery, FeedItem, UserItem};

/// The run's worker, with the events it sends.
fn worker(ws: &Workspace, run: &RebuildRun) -> (Worker, Receiver<RunEvent>) {
    let (tx, rx) = std::sync::mpsc::channel();
    let w = Worker {
        wake: Default::default(),
        engine: Arc::new(Engine::new(craft_anything_engine::testing::session())),
        tx,
        stop: CancelToken::default(),
        preview: Arc::default(),
        seen: HashSet::new(),
        inbox: Inbox::new(ws.inbox_dir()),
        editor: None,
        notes: run.notes.clone(),
        feed: run.feed.clone(),
        keys: crate::KeyStore::file_only(ws.root.join("keys.toml")),
        kept_checks: Mutex::default(),
        long_step: Default::default(),
        spend: Default::default(),
        gate: None,
        assets: false,
        usage: None,
        self_check: None,
        reset_progress_after_notes: false,
        taken_in_turn: Vec::new(),
    };
    (w, rx)
}

fn project() -> (tempfile::TempDir, Workspace) {
    let d = tempfile::tempdir().unwrap();
    let ws = Workspace::create(d.path(), "x", "A notes app", TargetRef::None).unwrap();
    (d, ws)
}

/// The notes the feed got, with how each was corrected.
fn read_notes(rx: &Receiver<RunEvent>) -> Vec<(String, Option<Edit>)> {
    rx.try_iter().filter_map(|e| if let RunEvent::Note { shown, edit, .. } = e { Some((shown, edit)) } else { None }).collect()
}

fn replaced(original: &str) -> Option<Edit> {
    Some(Edit { original: original.into(), delivery: EditDelivery::Replaced })
}

#[test]
fn an_unread_note_is_replaced_and_the_hook_hands_over_only_the_correction() {
    let (_d, mut ws) = project();
    let run = bare_run(&ws);
    let id = run.add_note("Make the header bleu".into(), "Make the header bleu".into(), Vec::new());
    let fixed = run.correct(Some(id), None, "Make the header blue".into(), "Make the header blue".into(), Vec::new()).unwrap();
    assert_eq!(fixed, Corrected::Replaced { id }, "the builder hadn't read it, so it keeps its place and id");
    // Corrected again before it was read: the original stays the first words.
    run.correct(Some(id), Some("ignored while it waits"), "Make the header dark blue".into(), "Make the header dark blue".into(), Vec::new()).unwrap();
    assert_eq!(run.queued(), 1, "still one note, not a second one");

    let dir = notes::notes_dir(&ws.inbox_dir());
    assert_eq!(notes::claim(&dir), ["Make the header dark blue"], "the hook sees only the corrected words");
    let (mut w, rx) = worker(&ws, &run);
    w.relay_read_notes(&mut ws).unwrap();
    assert_eq!(read_notes(&rx), [("Make the header dark blue".to_string(), replaced("Make the header bleu"))]);
    let feed = run.feed.lock().unwrap().items().to_vec();
    let Some(FeedItem::User(item)) = feed.last() else { panic!("{feed:?}") };
    assert_eq!(item, &UserItem::edited("Make the header dark blue".into(), Vec::new(), replaced("Make the header bleu").unwrap()));
}

#[test]
fn an_unread_note_corrected_reaches_the_after_turn_message_the_same_way() {
    let (_d, mut ws) = project();
    let run = bare_run(&ws);
    let id = run.add_note("Add a contcat form".into(), "Add a contcat form".into(), Vec::new());
    assert_eq!(run.correct(Some(id), None, "Add a contact form".into(), "Add a contact form".into(), Vec::new()).unwrap(), Corrected::Replaced { id });
    let (w, rx) = worker(&ws, &run);
    let (prompt, _) = w.added(&mut ws, true, true).unwrap().expect("the note goes in after the turn");
    assert!(prompt.contains("Add a contact form") && !prompt.contains("contcat"), "{prompt}");
    assert_eq!(read_notes(&rx), [("Add a contact form".to_string(), replaced("Add a contcat form"))]);
    assert!(notes::claim(&notes::notes_dir(&ws.inbox_dir())).is_empty(), "no hook hands it over again");
}

#[test]
fn a_read_note_gets_a_follow_up_and_its_original_stays_as_the_builder_read_it() {
    let (_d, mut ws) = project();
    let run = bare_run(&ws);
    let id = run.add_note("Make it bleu".into(), "Make it bleu".into(), Vec::new());
    let dir = notes::notes_dir(&ws.inbox_dir());
    assert_eq!(notes::claim(&dir), ["Make it bleu"], "the builder read it at a step");
    // The caller's copy of the words doesn't matter: the builder read the note's own.
    let Corrected::FollowUp { id: follow } = run.correct(Some(id), Some("stale copy"), "Make it blue".into(), "Make it blue".into(), Vec::new()).unwrap()
    else {
        panic!("a read note can't be replaced")
    };
    assert_ne!(follow, id);
    let claimed = notes::claim(&dir);
    assert_eq!(claimed.len(), 1, "{claimed:?}");
    assert!(claimed[0].starts_with("Correction") && claimed[0].contains("> Make it bleu") && claimed[0].contains("> Make it blue"), "{}", claimed[0]);
    let (mut w, rx) = worker(&ws, &run);
    w.relay_read_notes(&mut ws).unwrap();
    let follow_up = Some(Edit { original: "Make it bleu".into(), delivery: EditDelivery::FollowUp });
    assert_eq!(read_notes(&rx), [("Make it bleu".to_string(), None), ("Make it blue".to_string(), follow_up)], "history first, then the correction");
}

#[test]
fn a_message_already_in_the_feed_is_corrected_with_a_follow_up_after_the_turn() {
    let (_d, mut ws) = project();
    let run = bare_run(&ws);
    assert_eq!(
        run.correct(None, None, "Use dark mode".into(), "Use dark mode".into(), Vec::new()).unwrap_err().code,
        ErrorCode::BadInput,
        "without the original's words there's nothing to say what changed"
    );
    assert_eq!(run.correct(Some(99), Some("  "), "Use dark mode".into(), "Use dark mode".into(), Vec::new()).unwrap_err().code, ErrorCode::BadInput);
    assert_eq!(run.queued(), 0, "a refused correction adds nothing");
    let fixed = run.correct(None, Some("Use drak mode"), "Use dark mode".into(), "Use dark mode".into(), Vec::new()).unwrap();
    assert!(matches!(fixed, Corrected::FollowUp { .. }), "{fixed:?}");
    let (w, rx) = worker(&ws, &run);
    let (prompt, _) = w.added(&mut ws, true, true).unwrap().unwrap();
    assert!(prompt.contains("> Use drak mode") && prompt.contains("> Use dark mode"), "{prompt}");
    let follow_up = Some(Edit { original: "Use drak mode".into(), delivery: EditDelivery::FollowUp });
    assert_eq!(read_notes(&rx), [("Use dark mode".to_string(), follow_up)]);
}

#[test]
fn a_corrected_note_left_when_the_run_ends_keeps_its_original() {
    let (_d, mut ws) = project();
    let run = bare_run(&ws);
    let id = run.add_note("Add serch".into(), "Add serch".into(), Vec::new());
    run.correct(Some(id), None, "Add search".into(), "Add search".into(), Vec::new()).unwrap();
    drop(run);
    let left = notes::take_left(&notes::notes_dir(&ws.inbox_dir()), true);
    assert_eq!(left.len(), 1);
    assert_eq!((left[0].text.as_str(), left[0].edit.clone()), ("Add search", replaced("Add serch")));
    let next = bare_run(&ws);
    next.restore_left(left);
    let (w, rx) = worker(&ws, &next);
    w.added(&mut ws, true, true).unwrap().unwrap();
    assert_eq!(read_notes(&rx), [("Add search".to_string(), replaced("Add serch"))]);
}

/// The builder's hook claims the note on another thread while it's being corrected. Whichever
/// wins, the builder gets one consistent version: either only the correction, or the original
/// followed by a follow-up that says what changed. Never the original alone after a "Replaced".
#[test]
fn the_builder_reading_a_note_while_it_is_corrected_never_gets_a_mix() {
    let (mut replaced_seen, mut follow_up_seen) = (0, 0);
    for round in 0..300 {
        let (_d, mut ws) = project();
        let run = bare_run(&ws);
        let id = run.add_note("Make it bleu".into(), "Make it bleu".into(), Vec::new());
        let dir = notes::notes_dir(&ws.inbox_dir());
        let go = Arc::new(std::sync::Barrier::new(2));
        let hook = {
            let (dir, go) = (dir.clone(), go.clone());
            std::thread::spawn(move || {
                go.wait();
                let mut got = Vec::new();
                for _ in 0..(round % 7) {
                    std::thread::yield_now();
                }
                got.extend(notes::claim(&dir));
                got
            })
        };
        go.wait();
        let fixed = run.correct(Some(id), None, "Make it blue".into(), "Make it blue".into(), Vec::new()).unwrap();
        let mut builder_got = hook.join().unwrap();
        builder_got.extend(notes::claim(&dir));
        let (mut w, rx) = worker(&ws, &run);
        w.relay_read_notes(&mut ws).unwrap();
        let after_turn = w.added(&mut ws, true, true).unwrap().map(|(p, _)| p);
        let feed = read_notes(&rx);
        match fixed {
            Corrected::Replaced { .. } => {
                replaced_seen += 1;
                assert!(builder_got.iter().chain(&after_turn).all(|t| !t.contains("bleu")), "round {round}: {builder_got:?} {after_turn:?}");
                assert_eq!(builder_got.len() + usize::from(after_turn.is_some()), 1, "round {round}: delivered once");
                assert_eq!(feed, [("Make it blue".to_string(), replaced("Make it bleu"))], "round {round}");
            }
            Corrected::FollowUp { .. } => {
                follow_up_seen += 1;
                assert_eq!(builder_got.first().map(String::as_str), Some("Make it bleu"), "round {round}: the hook had it first");
                let correction = builder_got.get(1).or(after_turn.as_ref()).expect("the follow-up is delivered");
                assert!(correction.contains("> Make it blue"), "round {round}: {correction}");
                assert_eq!(feed.len(), 2, "round {round}: {feed:?}");
                assert_eq!(feed[1].1.as_ref().map(|e| e.delivery), Some(EditDelivery::FollowUp));
            }
        }
    }
    // Measured here: both outcomes happen in a run of 300 (about 280 replaced, 20 followed up).
    assert!(replaced_seen > 0 && follow_up_seen + replaced_seen == 300, "{replaced_seen} {follow_up_seen}");
}

/// A follow-up made because the builder read the original can itself be corrected before the
/// builder reads it: it stays a follow-up about the words the builder read, now quoting the
/// newest words, and still tells the builder to undo what it did for the earlier wording.
#[test]
fn an_unread_follow_up_corrected_again_keeps_its_correction_framing() {
    let (_d, mut ws) = project();
    let run = bare_run(&ws);
    let id = run.add_note("Make it bleu".into(), "Make it bleu".into(), Vec::new());
    let dir = notes::notes_dir(&ws.inbox_dir());
    assert_eq!(notes::claim(&dir), ["Make it bleu"], "the builder read it at a step");
    let Corrected::FollowUp { id: follow } = run.correct(Some(id), None, "Make it blu".into(), "Make it blu".into(), Vec::new()).unwrap() else {
        panic!("a read note can't be replaced")
    };
    // The follow-up waits unread; correcting it replaces it where it waits, as a follow-up.
    assert_eq!(run.correct(Some(follow), None, "Make it blue".into(), "Make it blue".into(), Vec::new()).unwrap(), Corrected::Replaced { id: follow });
    // The read original is listed until its read is relayed; there's still one follow-up.
    assert_eq!(run.queued(), 2, "the read original and one follow-up, not a second one");
    let follow_up = Some(Edit { original: "Make it bleu".into(), delivery: EditDelivery::FollowUp });
    let waiting = run.waiting();
    assert_eq!(waiting.iter().find(|n| n.id == follow).map(|n| n.edit.clone()), Some(follow_up.clone()), "its original is still what the builder read");

    let claimed = notes::claim(&dir);
    assert_eq!(claimed.len(), 1, "{claimed:?}");
    let text = &claimed[0];
    assert!(text.starts_with("Correction") && text.contains("change anything you did because of the original wording"), "{text}");
    assert!(text.contains("> Make it bleu") && text.contains("> Make it blue") && !text.contains("> Make it blu\n"), "{text}");
    let (mut w, rx) = worker(&ws, &run);
    w.relay_read_notes(&mut ws).unwrap();
    assert_eq!(read_notes(&rx), [("Make it bleu".to_string(), None), ("Make it blue".to_string(), follow_up)]);
}

/// The same when the builder takes the follow-up after its turn instead of at a step.
#[test]
fn an_unread_follow_up_corrected_again_reaches_the_after_turn_message_as_a_correction() {
    let (_d, mut ws) = project();
    let run = bare_run(&ws);
    let Corrected::FollowUp { id } = run.correct(None, Some("Use drak mode"), "Use drk mode".into(), "Use drk mode".into(), Vec::new()).unwrap() else {
        panic!("not a waiting note")
    };
    assert_eq!(run.correct(Some(id), None, "Use dark mode".into(), "Use dark mode".into(), Vec::new()).unwrap(), Corrected::Replaced { id });
    let (w, rx) = worker(&ws, &run);
    let (prompt, _) = w.added(&mut ws, true, true).unwrap().unwrap();
    assert!(prompt.contains("Correction") && prompt.contains("> Use drak mode") && prompt.contains("> Use dark mode") && !prompt.contains("drk"), "{prompt}");
    let follow_up = Some(Edit { original: "Use drak mode".into(), delivery: EditDelivery::FollowUp });
    assert_eq!(read_notes(&rx), [("Use dark mode".to_string(), follow_up)]);
}
