//! Notes the person adds while the builder works, handed over at the builder's next step instead
//! of after its whole turn. The run writes each one to `inbox/notes/<id>.json`; a coding agent
//! that runs a command after every tool call (Claude Code's PostToolUse hook, running
//! `craft-anything-cli builder-notes <dir>`) claims what's there by renaming it to
//! `<id>.read.json` and gives the text to the model; the run sees the rename and shows the note as
//! read. The claim goes through `<id>.taking.json`: that first rename is the one moment a note
//! changes hands, so the words the builder gets are the ones in the file it took, and "take back"
//! and a correction ([`hold`]) work until then.
//! Notes nobody claimed still go in after the turn, as before. A note's file also keeps the
//! person's own words ([`Left`]), so a note still waiting when the app closes isn't lost: the
//! next run takes it as its own waiting note ([`take_left`]).

use craft_anything_evidence::ToolError;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Where a project's notes wait for the builder.
pub fn notes_dir(inbox: &Path) -> PathBuf {
    inbox.join("notes")
}

fn pending(dir: &Path, id: u64) -> PathBuf {
    dir.join(format!("{id}.json"))
}

fn read(dir: &Path, id: u64) -> PathBuf {
    dir.join(format!("{id}.read.json"))
}

/// A note the builder's hook has taken and is still reading: no longer the person's to change, not
/// yet shown as read.
fn taking(dir: &Path, id: u64) -> PathBuf {
    dir.join(format!("{id}.taking.json"))
}

/// A note held while its corrected words are written, so the hook can't take the old ones.
fn held(dir: &Path, id: u64) -> PathBuf {
    dir.join(format!("{id}.held.json"))
}

/// The id of a note the builder hasn't been given yet, from its file's name: waiting, or held or
/// being taken when whoever did that stopped half-way.
fn ungiven_id(name: &str) -> Option<u64> {
    let stem = name.strip_suffix(".json")?;
    stem.strip_suffix(".taking").or_else(|| stem.strip_suffix(".held")).unwrap_or(stem).parse().ok()
}

/// Who has a note's file, found by trying to take it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Taken {
    /// It was still waiting, and it's ours now.
    Ours,
    /// The builder's hook has it.
    ByBuilder,
    /// There's no file: handing it over failed, so the note waits only in the run.
    NoFile,
}

/// Take a waiting note's file with `take`. An error means it couldn't be taken and is still where
/// it was, so the builder may yet read it: never the same as "no file".
fn take_with(dir: &Path, id: u64, take: impl Fn(&Path) -> std::io::Result<()>) -> Result<Taken, ToolError> {
    let at = pending(dir, id);
    // Twice: a hook that couldn't read the note puts it back, maybe between the two looks.
    for _ in 0..2 {
        match take(&at) {
            Ok(()) => return Ok(Taken::Ours),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(ToolError::io(at.display(), e)),
        }
        // In the order the hook moves it, so a note on its way from one to the other is seen.
        for claimed in [taking(dir, id), read(dir, id)] {
            if claimed.try_exists().map_err(|e| ToolError::io(claimed.display(), e))? {
                return Ok(Taken::ByBuilder);
            }
        }
    }
    Ok(Taken::NoFile)
}

/// A note as the person sent it: what a later run sends if this one ends before handing it over.
/// `text` is without the Just-ask answers the hand-over text may add, so a run in the other mode
/// adds only the ones it may show.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Left {
    pub text: String,
    pub shown: String,
    #[serde(default)]
    pub pictures: Vec<PathBuf>,
    /// When the person added it, so a later run doesn't take it for a request made after a stop
    /// ([`craft_anything_engine::tools::deep::resume_for`]). An older version's note has none.
    #[serde(default)]
    pub added: Option<std::time::SystemTime>,
    /// The person corrected it before the builder read it (#2944): the original stays beside it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edit: Option<craft_anything_engine::feed::Edit>,
}

/// A saved waiting note already included in a following request. Both its id and its original
/// contents must match: a later note reusing an old id still belongs to the next run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Carried {
    pub id: u64,
    pub note: Left,
}

impl From<&super::Note> for Carried {
    fn from(note: &super::Note) -> Self {
        Self {
            id: note.id,
            note: Left {
                text: note.text.clone(),
                shown: note.shown.clone(),
                pictures: note.pictures.clone(),
                added: Some(note.added),
                edit: note.edit.clone(),
            },
        }
    }
}

/// Leave a note for the builder's next step: `text` is what the agent's hook hands over.
pub fn hand_over(dir: &Path, id: u64, text: &str, left: Option<&Left>) -> Result<(), ToolError> {
    std::fs::create_dir_all(dir).map_err(|e| ToolError::io(dir.display(), e))?;
    let bytes = serde_json::to_vec(&serde_json::json!({"id": id, "text": text, "left": left})).map_err(|e| ToolError::internal(e.to_string()))?;
    craft_anything_engine::project::write_atomic(&pending(dir, id), &bytes)
}

/// The notes an earlier run left waiting (the app closed before the builder took them, #1620),
/// oldest first. A file without the person's words (from before they were kept) can't be sent
/// safely and is left out, as is one that isn't a note; read notes were handed over already. A
/// folder or file that can't be read is an error, not "no notes". One that was being taken or
/// corrected when everything stopped wasn't handed over, so it's here too.
fn left(dir: &Path, carried: &[Carried]) -> std::io::Result<Vec<Left>> {
    let entries = match std::fs::read_dir(dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        r => r?,
    };
    let mut ids = Vec::new();
    for entry in entries {
        if let Some(id) = entry?.file_name().to_str().and_then(ungiven_id) {
            ids.push(id);
        }
    }
    ids.sort_unstable();
    ids.dedup();
    let mut notes = Vec::new();
    for id in ids {
        // Beside a held copy, the waiting file has the corrected words.
        let at = [pending(dir, id), held(dir, id), taking(dir, id)].into_iter().find(|p| p.exists()).unwrap_or_else(|| pending(dir, id));
        let bytes = std::fs::read(at)?;
        let note = serde_json::from_slice::<serde_json::Value>(&bytes).ok().and_then(|file| serde_json::from_value::<Left>(file.get("left")?.clone()).ok());
        notes.extend(note.filter(|l| !l.text.trim().is_empty() && !carried.iter().any(|c| c.id == id && c.note == *l)));
    }
    Ok(notes)
}

/// Start a run's notes: an empty folder, and the notes an earlier run left waiting. `wanted`
/// may be false only when the caller already owns every note; a following message should use
/// [`take_uncarried`] to identify the ones it carries. Ids restart with the process, so the old
/// files can't stay. When they can't be read, the folder is moved aside, not deleted.
pub fn take_left(dir: &Path, wanted: bool) -> Vec<Left> {
    take_left_with(dir, wanted, &[])
}

/// Recover waiting notes except those whose exact saved identity the new message carries.
pub fn take_uncarried(dir: &Path, carried: &[Carried]) -> Vec<Left> {
    take_left_with(dir, true, carried)
}

fn take_left_with(dir: &Path, wanted: bool, carried: &[Carried]) -> Vec<Left> {
    match left(dir, carried) {
        Ok(notes) => {
            clear(dir);
            if wanted { notes } else { Vec::new() }
        }
        Err(e) => {
            let aside = dir
                .with_file_name(format!("notes-unread-{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis()));
            match std::fs::rename(dir, &aside) {
                Ok(()) => log::warn!("Couldn't read the notes waiting in {} ({e}); they're kept in {}", dir.display(), aside.display()),
                Err(moved) => log::warn!("Couldn't read the notes waiting in {} ({e}), or move them aside ({moved})", dir.display()),
            }
            Vec::new()
        }
    }
}

/// Take a note back before the builder read it.
pub fn take_back(dir: &Path, id: u64) -> Result<Taken, ToolError> {
    take_with(dir, id, |at| std::fs::remove_file(at))
}

/// Hold a waiting note while its corrected words are written, without deleting the old ones: end
/// with [`replace_held`]. Meanwhile the builder's hook can't take it.
pub fn hold(dir: &Path, id: u64) -> Result<Taken, ToolError> {
    take_with(dir, id, |at| std::fs::rename(at, held(dir, id)))
}

/// Put the corrected words where a note [`hold`] took was waiting. When they can't be written, the
/// note waits again as it was.
pub fn replace_held(dir: &Path, id: u64, text: &str, left: &Left) -> Result<(), ToolError> {
    if let Err(e) = hand_over(dir, id, text, Some(left)) {
        if let Err(back) = std::fs::rename(held(dir, id), pending(dir, id)) {
            log::warn!("A note waits for the builder's turn to end; it's kept in {} ({back})", held(dir, id).display());
        }
        return Err(e);
    }
    if let Err(e) = std::fs::remove_file(held(dir, id)) {
        log::warn!("Couldn't remove a corrected note's earlier copy: {e}");
    }
    Ok(())
}

/// The builder has read the note (it was claimed).
pub fn was_read(dir: &Path, id: u64) -> bool {
    read(dir, id).is_file()
}

/// Done with a note: its files go.
pub fn forget(dir: &Path, id: u64) {
    for file in [pending(dir, id), held(dir, id), taking(dir, id), read(dir, id)] {
        let _ = std::fs::remove_file(file);
    }
}

/// Start a run with no notes left over from an earlier one (ids restart with the process).
pub fn clear(dir: &Path) {
    let _ = std::fs::remove_dir_all(dir);
}

/// For the agent's hook: claim every waiting note, oldest first, and return their texts. A note
/// another claimer (or "take back") got first is skipped. It's read only once it's taken, so the
/// words are never ones a correction has just replaced; one that can't be read goes back to wait.
pub fn claim(dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut ids: Vec<u64> =
        entries.flatten().filter_map(|e| e.file_name().to_str().and_then(|n| n.strip_suffix(".json")).and_then(|n| n.parse::<u64>().ok())).collect();
    ids.sort_unstable();
    ids.into_iter().filter_map(|id| claim_one(dir, id, |at| std::fs::read(at))).collect()
}

/// Claim one note: take its file, and only then read it.
fn claim_one(dir: &Path, id: u64, read_file: impl FnOnce(&Path) -> std::io::Result<Vec<u8>>) -> Option<String> {
    let ours = taking(dir, id);
    std::fs::rename(pending(dir, id), &ours).ok()?;
    let file = read_file(&ours).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok());
    let text = file.as_ref().and_then(|f| f.get("text")).and_then(serde_json::Value::as_str).map(String::from);
    // Given only if it's also marked read: otherwise it would go again after the turn.
    let given = text.filter(|_| std::fs::rename(&ours, read(dir, id)).is_ok());
    if given.is_none() {
        let _ = std::fs::rename(&ours, pending(dir, id));
    }
    given
}

/// What the builder is sent when the person corrects a message it has already read (#2944): a
/// short follow-up that says what changed, so the history it acted on stays as it was.
pub fn correction(original: &str, corrected: &str) -> String {
    let quote = |t: &str| t.trim().lines().map(|l| format!("> {l}")).collect::<Vec<_>>().join("\n");
    format!(
        "Correction to an earlier message (the person fixed what they wrote). It said:\n{}\nIt should say:\n{}\nFollow the corrected version from here on, and change anything you did because of the original wording.",
        quote(original),
        quote(corrected)
    )
}

/// The notes as context for the builder's next step, or nothing: what a coding agent's hook
/// prints, and what the API-backend loop adds after a step's tool results.
pub fn context(texts: &[String]) -> Option<String> {
    if texts.is_empty() {
        return None;
    }
    let list = texts.iter().map(|t| format!("- {t}")).collect::<Vec<_>>().join("\n");
    // Stated as facts: the agent reads it as context, not as an order from the tool.
    Some(format!(
        "The person added this while you were working:\n{list}\nIt applies to the work from here on, and your reply can say how you took it into account."
    ))
}

/// What the hook prints for the agent: the notes as context for its next step, or nothing.
pub fn hook_output(texts: &[String]) -> Option<String> {
    let context = context(texts)?;
    Some(serde_json::json!({"hookSpecificOutput": {"hookEventName": "PostToolUse", "additionalContext": context}}).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_changes_hands_once_and_can_be_taken_back_until_then() {
        let d = tempfile::tempdir().unwrap();
        let dir = notes_dir(d.path());
        assert!(claim(&dir).is_empty(), "no folder, nothing to claim");
        hand_over(&dir, 2, "make the header blue", None).unwrap();
        hand_over(&dir, 10, "add a contact form", None).unwrap();
        hand_over(&dir, 3, "never mind the footer", None).unwrap();
        assert_eq!(take_back(&dir, 3).unwrap(), Taken::Ours, "still waiting: it can be taken back");
        assert_eq!(claim(&dir), ["make the header blue", "add a contact form"], "oldest first, by number");
        assert!(was_read(&dir, 2) && was_read(&dir, 10) && !was_read(&dir, 3));
        assert_eq!(take_back(&dir, 2).unwrap(), Taken::ByBuilder, "read notes can't be taken back");
        assert!(claim(&dir).is_empty(), "each note is handed over once");
        forget(&dir, 2);
        assert!(!was_read(&dir, 2));
        clear(&dir);
        assert!(!dir.exists());
    }

    #[test]
    fn notes_nobody_took_are_left_for_the_next_run() {
        let d = tempfile::tempdir().unwrap();
        let dir = notes_dir(d.path());
        assert!(left(&dir, &[]).unwrap().is_empty(), "no folder, nothing left");
        let note =
            |text: &str| Left { text: text.into(), shown: format!("{text} (shown)"), pictures: vec![PathBuf::from("pictures/a.png")], added: None, edit: None };
        hand_over(&dir, 10, "add a form, with what was asked in Just ask", Some(&note("add a form"))).unwrap();
        hand_over(&dir, 2, "make it blue", Some(&note("make it blue"))).unwrap();
        hand_over(&dir, 3, "taken by the hook", Some(&note("taken by the hook"))).unwrap();
        hand_over(&dir, 4, "from an older version", None).unwrap();
        hand_over(&dir, 5, " ", Some(&note(" "))).unwrap();
        std::fs::write(dir.join("6.json"), b"{not json").unwrap();
        std::fs::rename(dir.join("3.json"), dir.join("3.read.json")).unwrap();
        assert_eq!(left(&dir, &[]).unwrap(), [note("make it blue"), note("add a form")], "oldest first, the person's words without the answers");
        assert_eq!(claim(&dir)[0], "make it blue", "the hook still reads the hand-over text");
    }

    /// A hook or a correction that stopped half-way leaves the note in its in-between file: it was
    /// never handed over, so the next run gets it, once, with the corrected words if they were in.
    #[test]
    fn a_note_caught_half_way_is_left_for_the_next_run() {
        let d = tempfile::tempdir().unwrap();
        let dir = notes_dir(d.path());
        let note = |text: &str| Left { text: text.into(), shown: text.into(), ..Left::default() };
        for (id, text) in [(1, "being taken"), (2, "being corrected"), (3, "old words")] {
            hand_over(&dir, id, text, Some(&note(text))).unwrap();
        }
        std::fs::rename(pending(&dir, 1), taking(&dir, 1)).unwrap();
        assert_eq!(hold(&dir, 1).unwrap(), Taken::ByBuilder, "the hook has it, though it isn't marked read yet");
        assert_eq!(hold(&dir, 2).unwrap(), Taken::Ours);
        assert_eq!(hold(&dir, 3).unwrap(), Taken::Ours);
        assert!(claim(&dir).is_empty(), "a held note can't be taken");
        hand_over(&dir, 3, "new words", Some(&note("new words"))).unwrap();
        assert_eq!(left(&dir, &[]).unwrap(), [note("being taken"), note("being corrected"), note("new words")]);
    }

    /// A correction made while the hook reads the note can't replace it any more: the builder is
    /// getting the old words, so it must be told what changed (#2969 review).
    #[test]
    fn a_correction_cant_replace_a_note_while_the_hook_reads_it() {
        let d = tempfile::tempdir().unwrap();
        let dir = notes_dir(d.path());
        hand_over(&dir, 1, "Make it bleu", None).unwrap();
        let given = claim_one(&dir, 1, |at| {
            assert_eq!(hold(&dir, 1).unwrap(), Taken::ByBuilder);
            std::fs::read(at)
        });
        assert_eq!(given.as_deref(), Some("Make it bleu"));
        assert!(was_read(&dir, 1));
    }

    #[test]
    fn a_note_the_hook_cant_read_goes_back_to_wait() {
        let d = tempfile::tempdir().unwrap();
        let dir = notes_dir(d.path());
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(pending(&dir, 1), b"{not json").unwrap();
        assert!(claim(&dir).is_empty());
        assert!(pending(&dir, 1).is_file() && !was_read(&dir, 1), "it still goes in after the turn");
    }

    #[test]
    fn a_run_takes_the_left_notes_and_starts_with_an_empty_folder() {
        let d = tempfile::tempdir().unwrap();
        let dir = notes_dir(d.path());
        // When it was added goes with it, so a run after a restart doesn't take it for a request
        // made after a stop of Ghidra (#1903 review).
        let added = std::time::UNIX_EPOCH + std::time::Duration::from_nanos(1_794_000_000_123_456_789);
        let note = Left { text: "make it blue".into(), shown: "make it blue".into(), pictures: Vec::new(), added: Some(added), edit: None };
        assert!(take_left(&dir, true).is_empty(), "no folder, nothing left");
        hand_over(&dir, 1, "make it blue", Some(&note)).unwrap();
        assert!(take_left(&dir, false).is_empty() && !dir.exists(), "a run with its own message clears them");
        hand_over(&dir, 1, "make it blue", Some(&note)).unwrap();
        assert_eq!(take_left(&dir, true), std::slice::from_ref(&note));
        assert!(!dir.exists(), "their old ids can't clash with this run's");

        // One that can't be read: nothing is deleted, the folder is kept aside.
        hand_over(&dir, 1, "make it blue", Some(&note)).unwrap();
        std::fs::create_dir_all(dir.join("2.json")).unwrap();
        assert!(left(&dir, &[]).is_err());
        assert!(take_left(&dir, true).is_empty() && !dir.exists());
        let aside: Vec<_> = std::fs::read_dir(d.path()).unwrap().flatten().map(|e| e.path()).collect();
        assert_eq!(aside.len(), 1, "{aside:?}");
        assert!(aside[0].file_name().unwrap().to_string_lossy().starts_with("notes-unread-") && aside[0].join("1.json").is_file());
    }

    #[test]
    fn only_the_exact_waiting_note_carried_by_a_request_is_omitted() {
        let d = tempfile::tempdir().unwrap();
        let dir = notes_dir(d.path());
        let added = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1);
        let note = Left { text: "make it blue".into(), shown: "Blue".into(), pictures: vec![PathBuf::from("blue.png")], added: Some(added), edit: None };
        let carried = Carried::from(&super::super::Note {
            id: 7,
            text: note.text.clone(),
            shown: note.shown.clone(),
            pictures: note.pictures.clone(),
            questions: Vec::new(),
            added,
            edit: None,
        });
        hand_over(&dir, 7, &note.text, Some(&note)).unwrap();
        hand_over(&dir, 8, &note.text, Some(&note)).unwrap();
        assert_eq!(take_uncarried(&dir, std::slice::from_ref(&carried)), std::slice::from_ref(&note), "another note with the same words is still waiting");
        let changed = Left { pictures: vec![PathBuf::from("another-blue.png")], ..note };
        hand_over(&dir, 7, &changed.text, Some(&changed)).unwrap();
        assert_eq!(take_uncarried(&dir, &[carried]), [changed], "reusing an id must not discard different content");
    }

    #[test]
    fn a_correction_quotes_both_versions_line_by_line() {
        let text = correction("Make the header bleu\nand the footer", "Make the header blue\nand the footer");
        assert!(text.starts_with("Correction to an earlier message"), "{text}");
        assert!(text.contains("It said:\n> Make the header bleu\n> and the footer\nIt should say:\n> Make the header blue\n> and the footer\n"), "{text}");
    }

    #[test]
    fn the_hook_hands_the_notes_to_the_model_as_context() {
        assert!(hook_output(&[]).is_none(), "nothing printed when nothing waits");
        let out: serde_json::Value = serde_json::from_str(&hook_output(&["make it blue".into()]).unwrap()).unwrap();
        assert_eq!(out["hookSpecificOutput"]["hookEventName"], "PostToolUse");
        let context = out["hookSpecificOutput"]["additionalContext"].as_str().unwrap();
        assert!(context.contains("- make it blue") && context.contains("applies to the work from here on"), "{context}");
    }
}
