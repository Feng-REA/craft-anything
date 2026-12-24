//! A turn of an agent that prints nothing until it is done (Hermes's one-shot `-z`, #1692).
//!
//! Its silence alone says nothing: a turn that is thinking, waiting on its model or building
//! looks the same on stdout as one that has stalled. So the turn is judged on what can be seen
//! from outside while its process is alive: its own output (anything on stdout or stderr) and the
//! files in its working folder changing. When neither shows for [`SILENT_TURN_LIMIT`], the turn is
//! ended with [`crate::FailureKind::NoProgress`] instead of waiting for the process's idle
//! deadline (hours, for a builder). A quiet turn that keeps writing files is never ended by this:
//! the limit is up only once a look begun after it finds nothing changed, so a file written since
//! the look before, or while a slow one runs, still counts.
//!
//! That promise holds only while the whole folder is seen. A look is bounded ([`MAX_ENTRIES`],
//! [`MAX_DEPTH`]); folders that hold tools' stores and caches rather than the agent's work
//! ([`UNWATCHED_FOLDERS`]) get a small glance of their own instead of a full walk, so a big
//! `node_modules` or `.git` doesn't use up the bound. When a look still misses something (cut
//! short, or a folder that can't be read, [`Cut`]), the folder can't be judged: from then on only
//! output is listened for, and the turn is ended by the idle deadline it would have had without
//! this watch ([`Ended::Idle`]), never as `NoProgress`. That deadline runs from the last sign of
//! work seen, a file change included: a turn seen writing files a minute before its folder grew
//! past the bound was working, however long ago it last printed.
//!
//! CPU time and child processes are not read: the platform layer doesn't report them, and a turn
//! waiting on a remote model uses neither, so they wouldn't tell a slow answer from a stall.

use std::collections::VecDeque;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// How long a turn of an agent that reports nothing until it is done may show no sign of work
/// (no output, no file changed in its folder) before it is ended. The one place this is set:
/// adapters that need the watch return it from
/// [`AgentAdapter::silent_turn`](super::adapters::AgentAdapter::silent_turn).
pub const SILENT_TURN_LIMIT: Duration = Duration::from_secs(20 * 60);

/// At most this many folder entries are looked at per look, glances included. A look that would
/// need more is [`Cut::Entries`]: the folder can't be judged, and the turn isn't ended on it.
pub const MAX_ENTRIES: usize = 20_000;
/// Folders deeper than this under the working folder aren't looked into; a look that meets one
/// is [`Cut::Depth`].
const MAX_DEPTH: usize = 32;

/// A folder, at any depth, that holds a tool's store or cache rather than the agent's own work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unwatched {
    /// The folder's exact name.
    pub name: &'static str,
    /// What fills it.
    pub holds: &'static str,
}

/// Folders a look glances into ([`GLANCE_DEPTH`], [`GLANCE_ENTRIES`]) instead of walking whole.
/// Each can hold far more entries than a project's own files, and a full walk of one would use up
/// [`MAX_ENTRIES`] before the agent's work is reached. A glance still sees an install, a commit or
/// a build adding entries near the top, so those count as signs of work. Its own bounds never make a
/// look partial; something within them that can't be read does.
pub const UNWATCHED_FOLDERS: &[Unwatched] = &[
    Unwatched { name: ".git", holds: "git's object store" },
    Unwatched { name: ".hg", holds: "Mercurial's store" },
    Unwatched { name: ".svn", holds: "Subversion's store" },
    Unwatched { name: "node_modules", holds: "npm packages" },
    Unwatched { name: "target", holds: "Cargo's build output" },
    Unwatched { name: ".venv", holds: "a Python virtual environment" },
    Unwatched { name: "__pycache__", holds: "Python bytecode" },
    Unwatched { name: ".gradle", holds: "Gradle's caches" },
    Unwatched { name: ".next", holds: "Next.js build output" },
    Unwatched { name: ".godot", holds: "Godot's import cache" },
];
/// The top-level names in a project that aren't watched: the records Craft Anything writes itself
/// beside app/, all but checks/, where a builder keeps its own notes and captures.
pub fn not_the_agents() -> Vec<&'static str> {
    craft_anything_engine::workspace::OWN_NAMES.iter().copied().filter(|name| *name != "checks").collect()
}

/// How many levels below an unwatched folder a glance lists (`target/debug/deps`: 2).
const GLANCE_DEPTH: usize = 2;
/// At most this many entries per unwatched folder; a glance stops there without making the look
/// partial, since what's inside isn't taken for the agent's work.
const GLANCE_ENTRIES: usize = 2_000;

/// What an adapter says about a turn that prints nothing until it's done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SilentTurn {
    /// How long the turn may show no sign of work.
    pub limit: Duration,
    /// What to suggest when a turn is ended for it.
    pub fix: &'static str,
}

/// Why the watch ended a turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// No output and no change in a folder seen in full, for the silent limit: `NoProgress`.
    Silent,
    /// The folder couldn't be judged (a look missed something, or the watcher never started or
    /// stopped looking), and no sign of work was seen for the idle deadline: the same end as the
    /// process's idle deadline.
    Idle,
}

const NOT_ENDED: u8 = 0;
const ENDED_SILENT: u8 = 1;
const ENDED_IDLE: u8 = 2;

/// The time of the turn's last sign of work, shared by the output readers, the folder watcher
/// and the process's cancel check.
#[derive(Debug)]
pub struct Liveness {
    start: Instant,
    /// Milliseconds after `start` of the last sign of work.
    last: AtomicU64,
    /// Whether a folder is watched, so the silent limit waits for its looks.
    watching: AtomicBool,
    /// Milliseconds after `start` at which the latest full look began: what it found was so then.
    looked: AtomicU64,
    /// The silent limit, applied while the folder is judged in full (or there's none to watch).
    limit: Duration,
    /// The idle deadline, applied while it isn't.
    fallback: Duration,
    /// Whether the silent limit applies: true with no folder to watch, false from
    /// [`watch_folder`] until its first full look, and false for good after a partial one.
    judged: AtomicBool,
    /// How the watch ended the turn, if it did.
    ended: AtomicU8,
    /// Set once the run is over, so the watcher stops.
    done: AtomicBool,
}

impl Liveness {
    /// A watch that ends a turn after `limit` without a sign of work, or after `fallback` (the
    /// idle deadline, never shorter than `limit`) while its folder can't be judged.
    pub fn new(limit: Duration, fallback: Duration) -> Arc<Self> {
        Arc::new(Self {
            start: Instant::now(),
            last: AtomicU64::new(0),
            watching: AtomicBool::new(false),
            looked: AtomicU64::new(0),
            limit,
            fallback: fallback.max(limit),
            judged: AtomicBool::new(true),
            ended: AtomicU8::new(NOT_ENDED),
            done: AtomicBool::new(false),
        })
    }

    fn now_ms(&self) -> u64 {
        u64::try_from(self.start.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// Something showed the turn is working.
    pub fn saw_sign(&self) {
        self.saw_sign_at(self.now_ms());
    }

    fn saw_sign_at(&self, ms: u64) {
        self.last.fetch_max(ms, Ordering::SeqCst);
    }

    /// True once the turn has shown no sign of work for the limit that applies (and from then on).
    pub fn check(&self) -> bool {
        self.check_at(self.now_ms())
    }

    fn check_at(&self, ms: u64) -> bool {
        if self.ended.load(Ordering::SeqCst) != NOT_ENDED {
            return true;
        }
        // Read before `last`: a look that finds a change moves `last` first.
        let looked = self.looked.load(Ordering::SeqCst);
        let last = self.last.load(Ordering::SeqCst);
        let quiet_at = |at: u64| Duration::from_millis(at.saturating_sub(last));
        let (up, why) = match (self.judged.load(Ordering::SeqCst), self.watching.load(Ordering::SeqCst)) {
            // Nothing but output to go by.
            (true, false) => (quiet_at(ms) >= self.limit, ENDED_SILENT),
            // Quiet is known only up to when the latest look began.
            (true, true) if quiet_at(looked) >= self.limit() => (true, ENDED_SILENT),
            // The watcher stopped looking (its thread died, or a drive doesn't answer): the idle
            // deadline still ends the turn. `limit` leaves room for a look that works to be first.
            (true, true) => (quiet_at(ms) >= self.fallback, ENDED_IDLE),
            (false, _) => (quiet_at(ms) >= self.fallback, ENDED_IDLE),
        };
        if up {
            // The first reason recorded stays.
            let _ = self.ended.compare_exchange(NOT_ENDED, why, Ordering::SeqCst, Ordering::SeqCst);
            return true;
        }
        false
    }

    /// How the watch ended the turn, if it did.
    pub fn ended(&self) -> Option<Ended> {
        match self.ended.load(Ordering::SeqCst) {
            ENDED_SILENT => Some(Ended::Silent),
            ENDED_IDLE => Some(Ended::Idle),
            _ => None,
        }
    }

    /// The silent limit that applies.
    pub fn limit(&self) -> Duration {
        // On a watched folder it ends the turn only through a look begun after it, so it stops two
        // look intervals short of the idle deadline: a chat's two limits are otherwise equal, and
        // the deadline would end the turn before that look, on a file written just before.
        if self.watching.load(Ordering::SeqCst) { self.limit.min(self.fallback.saturating_sub(self.look_every().saturating_mul(2))) } else { self.limit }
    }

    /// How long the watcher waits between looks: a few looks within the limit, but not so many
    /// that a big folder costs much.
    fn look_every(&self) -> Duration {
        (self.limit / 8).clamp(Duration::from_millis(100), Duration::from_secs(30))
    }

    /// The idle deadline that applies while the folder can't be judged.
    pub fn fallback(&self) -> Duration {
        self.fallback
    }

    /// The run is over: the watcher stops at its next step.
    pub fn finish(&self) {
        self.done.store(true, Ordering::SeqCst);
    }

    fn finished(&self) -> bool {
        self.done.load(Ordering::SeqCst)
    }

    /// Take in one look at the folder, begun at `began`, `seen` being the last full one. A changed
    /// full look is a sign of work; the first full look starts the silent limit's judging. A
    /// partial look stops it for the rest of the turn and returns why: the watcher has nothing
    /// more to tell.
    fn take_look(&self, look: Look, began: u64, seen: &mut Option<u64>) -> Option<Cut> {
        match look {
            Look::Full(now) => {
                match seen {
                    Some(before) if *before != now => self.saw_sign(),
                    Some(_) => {}
                    // Judged from here on; a turn that was quiet while the first look ran isn't
                    // held to the silent limit for that time.
                    None => {
                        self.saw_sign();
                        self.judged.store(true, Ordering::SeqCst);
                    }
                }
                self.looked.fetch_max(began, Ordering::SeqCst);
                *seen = Some(now);
                None
            }
            Look::Partial(cut) => {
                self.judged.store(false, Ordering::SeqCst);
                Some(cut)
            }
        }
    }
}

/// Watch `folder` on a thread of its own, counting any change in it as a sign of work, until
/// [`Liveness::finish`]. Top-level entries named in `skip` ([`not_the_agents`]) aren't looked at. Until the first full look, and for good after a
/// partial one (`on_partial` is called then, once), the turn is judged by the idle deadline
/// instead. Returns false when the thread couldn't start; the idle deadline then applies.
pub fn watch_folder(folder: PathBuf, skip: Vec<&'static str>, live: Arc<Liveness>, on_partial: impl FnOnce(Cut) + Send + 'static) -> bool {
    watch_folder_on(|watch| std::thread::Builder::new().name("silent-turn-watch".into()).spawn(watch).map(drop), folder, skip, live, on_partial)
}

/// [`watch_folder`] on the thread `spawn` starts.
fn watch_folder_on(
    spawn: impl FnOnce(Box<dyn FnOnce() + Send>) -> std::io::Result<()>,
    folder: PathBuf,
    skip: Vec<&'static str>,
    live: Arc<Liveness>,
    on_partial: impl FnOnce(Cut) + Send + 'static,
) -> bool {
    live.judged.store(false, Ordering::SeqCst);
    live.watching.store(true, Ordering::SeqCst);
    let every = live.look_every();
    spawn(Box::new(move || {
        let mut seen = None;
        loop {
            let began = live.now_ms();
            if let Some(cut) = live.take_look(fingerprint(&folder, &skip), began, &mut seen) {
                on_partial(cut);
                return;
            }
            // Short steps, so the thread ends soon after the run does.
            let until = Instant::now() + every;
            while Instant::now() < until {
                if live.finished() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50).min(every));
            }
        }
    }))
    .is_ok()
}

/// Why a look didn't see everything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cut {
    /// More than [`MAX_ENTRIES`] entries.
    Entries,
    /// A folder deeper than [`MAX_DEPTH`].
    Depth,
    /// This folder or file is there but can't be read.
    Unreadable(PathBuf),
}

impl Cut {
    /// The reason as the person reads it, after "The project folder".
    pub fn reason(&self) -> String {
        match self {
            Cut::Entries => format!("has more than {MAX_ENTRIES} files and folders to look at outside build and dependency folders"),
            Cut::Depth => format!("has folders more than {MAX_DEPTH} levels deep, too deep to look into"),
            Cut::Unreadable(path) => format!("can't be seen in full ({} can't be read)", path.display()),
        }
    }
}

/// One look at a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Look {
    /// Every entry (outside skipped names, and with unwatched folders glanced at) was seen: a hash
    /// of their paths, kinds, sizes and modification times.
    Full(u64),
    /// The look missed something: entries it didn't see may have changed, so it says nothing about
    /// whether the folder did.
    Partial(Cut),
}

/// Look at every entry under `root`, breadth first, within [`MAX_ENTRIES`] and [`MAX_DEPTH`].
/// Links aren't followed. An entry that's gone by the time it's read is a change like any other;
/// one that's there but can't be read makes the look partial.
pub fn fingerprint(root: &Path, skip: &[&str]) -> Look {
    fingerprint_within(root, skip, MAX_ENTRIES)
}

fn fingerprint_within(root: &Path, skip: &[&str], max_entries: usize) -> Look {
    fingerprint_listing(root, skip, max_entries, |dir| std::fs::read_dir(dir))
}

/// [`fingerprint_within`], each folder listed by `list`.
fn fingerprint_listing(root: &Path, skip: &[&str], max_entries: usize, list: impl Fn(&Path) -> std::io::Result<std::fs::ReadDir>) -> Look {
    let mut h = DefaultHasher::new();
    let mut queue: VecDeque<(PathBuf, usize)> = VecDeque::new();
    queue.push_back((root.to_path_buf(), 0));
    let mut examined = 0usize;
    while let Some((dir, depth)) = queue.pop_front() {
        let entries = match list(&dir) {
            Ok(entries) => entries,
            Err(e) if !gone(&e) => return Look::Partial(Cut::Unreadable(dir)),
            Err(e) => {
                (dir.as_os_str(), e.kind()).hash(&mut h);
                continue;
            }
        };
        for entry in entries {
            examined += 1;
            if examined > max_entries {
                return Look::Partial(Cut::Entries);
            }
            let Ok(entry) = entry else { return Look::Partial(Cut::Unreadable(dir)) };
            let name = entry.file_name();
            if depth == 0 && skip.iter().any(|s| name.as_os_str() == *s) {
                continue;
            }
            let path = entry.path();
            let is_dir = match hash_entry(&path, &mut h) {
                Ok(is_dir) => is_dir,
                Err(e) if gone(&e) => continue,
                Err(_) => return Look::Partial(Cut::Unreadable(path)),
            };
            if !is_dir {
                continue;
            }
            if UNWATCHED_FOLDERS.iter().any(|u| name.as_os_str() == u.name) {
                // Its entries are hashed in a glance of their own, which can't use up the bound
                // the agent's own files need.
                let glanced = match glance(&path, &mut h, &list) {
                    Ok(n) => n,
                    Err(cut) => return Look::Partial(cut),
                };
                match examined.checked_add(glanced) {
                    Some(n) if n <= max_entries => examined = n,
                    _ => return Look::Partial(Cut::Entries),
                }
            } else if depth < MAX_DEPTH {
                queue.push_back((path, depth + 1));
            } else {
                return Look::Partial(Cut::Depth);
            }
        }
    }
    Look::Full(h.finish())
}

/// The entry was removed (or a folder replaced by a file) since it was listed: a change to see,
/// not something hidden from the look.
fn gone(e: &std::io::Error) -> bool {
    matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory)
}

/// Hash one entry's path, size, modification time and kind. Returns whether it's a real folder
/// (a link isn't), or why its details can't be read (that they can't is hashed too).
fn hash_entry(path: &Path, h: &mut DefaultHasher) -> std::io::Result<bool> {
    path.as_os_str().hash(h);
    let meta = std::fs::symlink_metadata(path).inspect_err(|_| 0xffu8.hash(h))?;
    meta.len().hash(h);
    if let Ok(modified) = meta.modified()
        && let Ok(since) = modified.duration_since(std::time::UNIX_EPOCH)
    {
        since.as_nanos().hash(h);
    }
    let kind = meta.file_type();
    (kind.is_dir(), kind.is_symlink()).hash(h);
    Ok(kind.is_dir())
}

/// Hash the first [`GLANCE_ENTRIES`] entries of an unwatched folder, [`GLANCE_DEPTH`] levels
/// down, breadth first. Returns how many it looked at, or what within those bounds is there but
/// can't be read.
fn glance(folder: &Path, h: &mut DefaultHasher, list: impl Fn(&Path) -> std::io::Result<std::fs::ReadDir>) -> Result<usize, Cut> {
    let mut queue: VecDeque<(PathBuf, usize)> = VecDeque::new();
    queue.push_back((folder.to_path_buf(), 0));
    let mut examined = 0usize;
    while let Some((dir, depth)) = queue.pop_front() {
        let entries = match list(&dir) {
            Ok(entries) => entries,
            Err(e) if gone(&e) => continue,
            Err(_) => return Err(Cut::Unreadable(dir)),
        };
        for entry in entries {
            if examined >= GLANCE_ENTRIES {
                return Ok(examined);
            }
            examined += 1;
            let Ok(entry) = entry else { return Err(Cut::Unreadable(dir)) };
            let path = entry.path();
            match hash_entry(&path, h) {
                Ok(true) if depth < GLANCE_DEPTH => queue.push_back((path, depth + 1)),
                Ok(_) => {}
                Err(e) if gone(&e) => {}
                Err(_) => return Err(Cut::Unreadable(path)),
            }
        }
    }
    Ok(examined)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn full(look: Look) -> u64 {
        match look {
            Look::Full(h) => h,
            Look::Partial(cut) => panic!("a partial look: {cut:?}"),
        }
    }

    #[test]
    fn a_turn_is_stalled_only_after_the_whole_limit_without_a_sign() {
        // The clock is driven by hand: milliseconds after the turn started.
        let live = Liveness::new(Duration::from_millis(300), Duration::from_secs(60));
        assert!(!live.check_at(299));
        live.saw_sign_at(200);
        assert!(!live.check_at(400), "a sign 200 ms ago restarts the limit");
        live.saw_sign_at(100);
        assert!(!live.check_at(499), "an older sign doesn't move the last one back");
        assert!(live.check_at(500), "the whole limit since the last sign");
        live.saw_sign_at(600);
        assert!(live.check_at(601) && live.ended() == Some(Ended::Silent), "once ended, a late sign doesn't revive it");
    }

    #[test]
    fn the_fingerprint_changes_with_files_and_skips_our_own() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("app/src")).unwrap();
        std::fs::write(d.path().join("feed.json"), b"[]").unwrap();
        let skip: &[&str] = &["feed.json"];
        let first = full(fingerprint(d.path(), skip));
        assert_eq!(first, full(fingerprint(d.path(), skip)), "nothing changed");
        std::fs::write(d.path().join("feed.json"), b"[1, 2, 3]").unwrap();
        assert_eq!(first, full(fingerprint(d.path(), skip)), "our own file is not the agent's work");
        std::fs::write(d.path().join("app/src/main.rs"), b"fn main() {}").unwrap();
        let second = full(fingerprint(d.path(), skip));
        assert_ne!(first, second, "a new file deep in app/");
        std::fs::write(d.path().join("app/src/main.rs"), b"fn main() { println!(); }").unwrap();
        assert_ne!(second, full(fingerprint(d.path(), skip)), "a file that grew");
    }

    #[test]
    fn a_missing_folder_has_a_steady_fingerprint() {
        let d = tempfile::tempdir().unwrap();
        let gone = d.path().join("nope");
        assert_eq!(fingerprint(&gone, &[]), fingerprint(&gone, &[]));
        assert!(matches!(fingerprint(&gone, &[]), Look::Full(_)));
    }

    /// A folder too big for one look can't be judged: the look says so rather than hashing the
    /// entries it met first, which would read as "nothing changed" while the rest changes.
    #[test]
    fn a_look_cut_short_is_partial() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("assets")).unwrap();
        for i in 0..50 {
            std::fs::write(d.path().join("assets").join(format!("{i}.png")), b"").unwrap();
        }
        assert_eq!(fingerprint_within(d.path(), &[], 20), Look::Partial(Cut::Entries));
        assert!(matches!(fingerprint_within(d.path(), &[], 60), Look::Full(_)), "within the bound it's whole");
    }

    /// #1692 review: a huge `node_modules` met before the agent's files used up the bound, and
    /// changes to those files were never hashed. Unwatched folders are glanced at on their own.
    #[test]
    fn an_unwatched_folder_does_not_use_up_the_look() {
        let d = tempfile::tempdir().unwrap();
        for pkg in 0..30 {
            let dir = d.path().join("node_modules").join(format!("pkg-{pkg}"));
            std::fs::create_dir_all(&dir).unwrap();
            for f in 0..100 {
                std::fs::write(dir.join(format!("{f}.js")), b"").unwrap();
            }
        }
        std::fs::create_dir_all(d.path().join("app/src")).unwrap();
        std::fs::write(d.path().join("app/src/main.rs"), b"a").unwrap();
        // Fewer than node_modules holds (3,030 entries): a walk into it would be cut short. The
        // glance (at most GLANCE_ENTRIES) and the project's own entries fit.
        const BOUND: usize = GLANCE_ENTRIES + 100;
        let first = full(fingerprint_within(d.path(), &[], BOUND));
        std::fs::write(d.path().join("app/src/main.rs"), b"ab").unwrap();
        assert_ne!(first, full(fingerprint_within(d.path(), &[], BOUND)), "the agent's file is seen");
        // An install near its top still shows.
        let second = full(fingerprint_within(d.path(), &[], BOUND));
        std::fs::create_dir_all(d.path().join("node_modules/pkg-new")).unwrap();
        assert_ne!(second, full(fingerprint_within(d.path(), &[], BOUND)), "a new package is a sign of work");
    }

    /// A partial look never lets the turn end as `NoProgress`: the silent limit stops applying and
    /// only the idle deadline (on output) can end it, as an idle end.
    #[test]
    fn a_partial_look_never_yields_no_progress() {
        let live = Liveness::new(Duration::from_millis(300), Duration::from_millis(5_000));
        watch_by_hand(&live);
        let mut seen = None;
        assert_eq!(live.take_look(Look::Full(1), 0, &mut seen), None, "a full look keeps watching");
        assert!(live.judged.load(Ordering::SeqCst));
        assert_eq!(live.take_look(Look::Partial(Cut::Entries), 0, &mut seen), Some(Cut::Entries), "a partial look stops the watcher");
        assert!(!live.check_at(301) && !live.check_at(4_999), "the silent limit no longer applies");
        assert!(live.check_at(60_000));
        assert_eq!(live.ended(), Some(Ended::Idle), "ended by the idle deadline, not as NoProgress");
    }

    /// Before the first full look the folder isn't judged yet, so a slow first look can't end a
    /// turn as silent either; a full look starts the silent limit from then.
    #[test]
    fn the_silent_limit_applies_only_once_a_full_look_was_made() {
        let live = Liveness::new(Duration::from_millis(300), Duration::from_secs(60));
        watch_by_hand(&live);
        assert!(!live.check_at(1_000), "no full look yet");
        let mut seen = None;
        assert_eq!(live.take_look(Look::Full(7), 1_000, &mut seen), None);
        live.saw_sign_at(1_000);
        assert_eq!(live.take_look(Look::Full(7), 1_300, &mut seen), None);
        assert!(live.check_at(1_300), "judged by the silent limit once seen in full");
        assert_eq!(live.ended(), Some(Ended::Silent));
    }

    /// The looks are the test's own: `live` is as [`watch_folder`] leaves it before the first.
    fn watch_by_hand(live: &Liveness) {
        live.judged.store(false, Ordering::SeqCst);
        live.watching.store(true, Ordering::SeqCst);
    }

    /// The silent limit passing between two looks, or during a slow one, says nothing about the
    /// files written since the look before: only a look begun after the limit can end the turn.
    #[test]
    fn a_file_written_since_the_last_look_counts_before_the_turn_is_ended() {
        let live = Liveness::new(Duration::from_millis(1_000), Duration::from_secs(60));
        watch_by_hand(&live);
        let mut seen = None;
        live.take_look(Look::Full(1), 0, &mut seen);
        let first = live.last.load(Ordering::SeqCst);
        live.take_look(Look::Full(1), first + 900, &mut seen);
        assert!(!live.check_at(first + 1_050), "the limit is up, but a write since the last look isn't known yet");
        live.take_look(Look::Full(1), first + 1_100, &mut seen);
        assert!(live.check_at(first + 1_150), "a look begun after the limit found nothing");
        assert_eq!(live.ended(), Some(Ended::Silent));
    }

    /// A watcher that stops looking after a full look (its thread died, a drive doesn't answer)
    /// can't leave a silent turn with no deadline, nor end it as `NoProgress`.
    #[test]
    fn a_watcher_that_stops_looking_leaves_the_idle_deadline() {
        let live = Liveness::new(Duration::from_millis(1_000), Duration::from_millis(5_000));
        watch_by_hand(&live);
        live.take_look(Look::Full(1), 0, &mut None);
        let first = live.last.load(Ordering::SeqCst);
        assert!(!live.check_at(first + 4_999));
        assert!(live.check_at(first + 5_000), "the idle deadline alone, not that and the silent limit");
        assert_eq!(live.ended(), Some(Ended::Idle));
    }

    /// A chat's silent limit is as long as its idle deadline. The look that confirms the limit
    /// still comes first: the turn isn't ended on a file written since the last look, and a stall
    /// is `NoProgress`.
    #[test]
    fn a_look_after_the_limit_comes_before_an_equal_idle_deadline() {
        let both = Duration::from_secs(900);
        let live = Liveness::new(both, both);
        watch_by_hand(&live);
        let mut seen = None;
        live.take_look(Look::Full(1), 0, &mut seen);
        let first = live.last.load(Ordering::SeqCst);
        let every = u64::try_from(live.look_every().as_millis()).unwrap();
        // The watcher's looks, each as late as it can be, checked just before the next.
        let mut at = first;
        while !live.check_at(at) {
            assert!(at < first + 2 * 900_000, "it ends");
            live.take_look(Look::Full(1), at, &mut seen);
            at += every;
        }
        assert_eq!(live.ended(), Some(Ended::Silent));
    }

    /// #2828 review: with no watcher thread the turn keeps the idle deadline, on its output.
    #[test]
    fn a_watcher_that_cant_start_leaves_the_idle_deadline() {
        let live = Liveness::new(Duration::from_millis(300), Duration::from_millis(5_000));
        let refuse = |_: Box<dyn FnOnce() + Send>| Err(std::io::Error::from(std::io::ErrorKind::WouldBlock));
        assert!(!watch_folder_on(refuse, PathBuf::from("."), Vec::new(), live.clone(), |_| {}));
        assert!(!live.check_at(4_999), "the silent limit doesn't apply to a folder nobody looks at");
        live.saw_sign_at(4_000);
        assert!(!live.check_at(8_999), "output restarts the idle deadline");
        assert!(live.check_at(9_000));
        assert_eq!(live.ended(), Some(Ended::Idle));
    }

    /// The idle deadline that takes over after a partial look runs from the last sign of work, a
    /// file change included. Counted from the last output instead, a turn that prints nothing until
    /// it's done and had written files for longer than that would be ended the moment its folder
    /// grew past the bound, while working.
    #[test]
    fn a_partial_look_does_not_end_a_turn_that_was_just_writing_files() {
        let live = Liveness::new(Duration::from_millis(300), Duration::from_millis(5_000));
        watch_by_hand(&live);
        let mut seen = None;
        live.take_look(Look::Full(1), 0, &mut seen);
        live.saw_sign_at(20_000); // A change seen at 20 s; nothing was ever printed.
        live.take_look(Look::Partial(Cut::Entries), 20_100, &mut seen);
        assert!(!live.check_at(20_100) && !live.check_at(24_999), "it was working a moment ago");
        assert!(live.check_at(25_000), "and still ends once nothing shows for the idle deadline");
        assert_eq!(live.ended(), Some(Ended::Idle));
    }

    /// #2828 review: a folder that's there but can't be read hides what changes in it, so the look
    /// is partial and names it. One that was removed since it was listed is only a change.
    #[test]
    fn an_unreadable_folder_makes_the_look_partial() {
        let d = tempfile::tempdir().unwrap();
        let locked = d.path().join("app/locked");
        std::fs::create_dir_all(&locked).unwrap();
        // The listing fails by hand: root, as CI containers run, reads a folder without permissions.
        let look =
            |kind: std::io::ErrorKind| fingerprint_listing(d.path(), &[], 100, |dir| if dir == locked { Err(kind.into()) } else { std::fs::read_dir(dir) });
        assert_eq!(look(std::io::ErrorKind::PermissionDenied), Look::Partial(Cut::Unreadable(locked.clone())));
        assert!(matches!(look(std::io::ErrorKind::NotFound), Look::Full(_)));
        assert!(Cut::Unreadable(locked.clone()).reason().contains(&locked.display().to_string()));
    }

    /// The same inside a folder that only gets a glance: at its top or a level down.
    #[test]
    fn an_unreadable_folder_in_a_glance_makes_the_look_partial() {
        let d = tempfile::tempdir().unwrap();
        let top = d.path().join("target");
        let inner = top.join("debug");
        std::fs::create_dir_all(&inner).unwrap();
        for locked in [top, inner] {
            let look =
                |kind: std::io::ErrorKind| fingerprint_listing(d.path(), &[], 100, |dir| if dir == locked { Err(kind.into()) } else { std::fs::read_dir(dir) });
            assert_eq!(look(std::io::ErrorKind::PermissionDenied), Look::Partial(Cut::Unreadable(locked.clone())));
            assert!(matches!(look(std::io::ErrorKind::NotFound), Look::Full(_)), "removed since it was listed");
        }
    }

    /// #2828 review: each cut has its own cause; a few folders nested too deep aren't "too many".
    #[test]
    fn a_look_stopped_by_depth_says_so() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all((0..=MAX_DEPTH + 1).fold(d.path().to_path_buf(), |dir, _| dir.join("d"))).unwrap();
        assert_eq!(fingerprint(d.path(), &[]), Look::Partial(Cut::Depth));
        assert!(!Cut::Depth.reason().contains(&MAX_ENTRIES.to_string()) && Cut::Entries.reason().contains(&MAX_ENTRIES.to_string()));
    }

    /// checks/ is the builder's to write in; our own records stay out of the look.
    #[test]
    fn checks_is_watched_and_our_records_are_not() {
        let skip = not_the_agents();
        assert!(!skip.contains(&"checks") && skip.contains(&"feed.json") && skip.contains(&"inbox"), "{skip:?}");
    }
}
