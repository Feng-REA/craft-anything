//! A project's git state, read through the `git` program (#1789): the branch, how many files
//! have changes nobody committed, and how far the branch is ahead of or behind its upstream.
//!
//! Read-only and offline: `git status` compares with the upstream as this computer last fetched
//! it and never fetches. It runs with `--no-optional-locks`, so it doesn't refresh the index
//! (a write), and with `core.fsmonitor` and the repository's own content filters off, so a
//! repository's config can't start another program. Submodules aren't looked inside, since git
//! would read each with that submodule's config. Every run goes through [`Process`]: stdin closed,
//! a deadline, no prompt.

use crate::workspace::{OWN_NAMES, Workspace, inside};
use craft_anything_evidence::{ErrorCode, ToolError};
use craft_anything_platform::cancel::CancelToken;
use craft_anything_platform::process::{self, Process};
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The tool that reads it.
pub const STATUS_TOOL: &str = "project_git_status";

/// How long one `git status` may take. A large working copy on a slow drive still answers well
/// within this; a hung network drive is stopped rather than waited for.
const TIMEOUT: Duration = Duration::from_secs(20);
/// Most bytes of `git status` output read. Past this the counts cover what was read, and the
/// result says so (`counts_capped`).
const OUTPUT_CAP: usize = 4 * 1024 * 1024;
/// Most folders walked up from a folder looking for a `.git` entry.
const MAX_DEPTH: usize = 256;
/// What a git hook sets for its own repository. Left out of what git is started with, so it finds
/// the repository from the folder it's asked about.
const INHERITED: [&str; 5] = ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR", "GIT_OBJECT_DIRECTORY"];

/// What `git status` says about a working copy.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitStatus {
    /// The working copy's top folder (it can hold the folder that was asked about).
    pub root: PathBuf,
    /// The branch checked out; `None` when no branch is (a detached HEAD).
    pub branch: Option<String>,
    /// The commit checked out; `None` before the first commit.
    pub commit: Option<String>,
    /// The branch it follows (`origin/main`), when one is set.
    pub upstream: Option<String>,
    /// Commits on the branch that its upstream doesn't have, as last fetched. `None` without an
    /// upstream, or when the upstream branch is gone.
    pub ahead: Option<u64>,
    /// Commits on the upstream, as last fetched, that the branch doesn't have.
    pub behind: Option<u64>,
    /// Files with changes added for the next commit. This and the other counts leave out Craft
    /// Anything's own files when the working copy is a project's ([`project_status`]).
    pub staged: usize,
    /// Files with changes not added yet.
    pub unstaged: usize,
    /// Files git doesn't track (ignored files aren't counted).
    pub untracked: usize,
    /// Files with an unfinished merge.
    pub conflicted: usize,
    /// Files that differ from the last commit in any way, each counted once (a file both staged
    /// and changed again is one), untracked and conflicted ones included.
    pub changed: usize,
    /// The output was longer than read, so the counts are a lower bound.
    pub counts_capped: bool,
    /// Craft Anything's own files in the project folder (`craft.json`, `feed.json`, `inbox/`…,
    /// [`OWN_NAMES`]) that differ from the last commit, untracked ones included. They are left
    /// out of every count above: they are the project's records, not the app's code.
    #[serde(default)]
    pub own_changed: usize,
    /// How many of [`GitStatus::own_changed`] git doesn't track.
    #[serde(default)]
    pub own_untracked: usize,
    /// The working copy has submodules. Uncommitted changes inside them aren't looked for, so a
    /// clean status says nothing about them.
    #[serde(default)]
    pub submodules_unchecked: bool,
    /// The repository's own config names content filters, which are programs: they weren't run, so
    /// a file they change can be counted as changed when it isn't.
    #[serde(default)]
    pub filters_skipped: bool,
}

impl GitStatus {
    /// Nothing to commit: no staged, unstaged, untracked or conflicted files. Changes inside
    /// submodules aren't known ([`GitStatus::submodules_unchecked`]).
    pub fn clean(&self) -> bool {
        self.changed == 0 && !self.counts_capped
    }
}

/// The `git` program on `path` (`None`: the search path [`which::search_path`] gives).
///
/// [`which::search_path`]: craft_anything_platform::which::search_path
pub fn find_git(path: Option<OsString>) -> Option<PathBuf> {
    let path = path.or_else(craft_anything_platform::which::search_path);
    craft_anything_platform::which::which_in("git", path).into_iter().next()
}

/// [`status_with`] using the `git` on this computer's search path.
pub fn status(dir: &Path, cancel: &CancelToken) -> Result<GitStatus, ToolError> {
    status_with(find_git(None).as_deref(), dir, cancel)
}

/// The git state of `dir` with the `git` program at `git` (`None`: git wasn't found).
pub fn status_with(git: Option<&Path>, dir: &Path, cancel: &CancelToken) -> Result<GitStatus, ToolError> {
    read(git, dir, None, cancel)
}

/// [`project_status_with`] using the `git` on this computer's search path.
pub fn project_status(ws: &Workspace, cancel: &CancelToken) -> Result<GitStatus, ToolError> {
    project_status_with(find_git(None).as_deref(), ws, cancel)
}

/// The git state of a project's app folder, with Craft Anything's own files in the project
/// folder ([`OWN_NAMES`]) left out of the counts and counted in `own_changed` instead. They are
/// in the working copy when the app is the project folder itself, or when the working copy's
/// top folder is the project's.
pub fn project_status_with(git: Option<&Path>, ws: &Workspace, cancel: &CancelToken) -> Result<GitStatus, ToolError> {
    read(git, &ws.app_dir(), Some(&ws.root), cancel)
}

/// Read `dir`'s git state; with `project`, paths under that folder's [`OWN_NAMES`] are its own.
fn read(git: Option<&Path>, dir: &Path, project: Option<&Path>, cancel: &CancelToken) -> Result<GitStatus, ToolError> {
    if !dir.is_dir() {
        return Err(ToolError::new(ErrorCode::NotFound, format!("{} doesn't exist yet.", dir.display()))
            .with_remediation("A project's app folder is made by its first build."));
    }
    let Some(git) = git else {
        return Err(ToolError::new(ErrorCode::EngineMissing, "git isn't installed or isn't on your PATH.")
            .with_remediation("Install git (git-scm.com), then open the project again."));
    };
    let command = |label: &str, args: &[String]| {
        let cancel = cancel.clone();
        INHERITED
            .into_iter()
            .fold(Process::new(git), Process::env_remove)
            .arg("-C")
            .arg(process::native_path(dir))
            .args(["--no-optional-locks", "-c", "core.fsmonitor=false", "-c", "core.quotePath=false"])
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("LC_ALL", "C")
            .timeout(TIMEOUT)
            .stdout_cap(OUTPUT_CAP)
            .cancel_when(move || cancel.is_cancelled())
            .label(label)
            .run()
    };
    let list = ["config", "--show-scope", "--name-only", "-z", "--get-regexp", r"^filter\..*\.(clean|process)$"];
    let found = command("git config", &list.map(String::from))?;
    // Exit code 1 without a word is "no such setting".
    if !found.success && !(found.stdout.is_empty() && found.stderr.is_empty()) {
        return Err(process::nonzero_error_with("git", &found, Some(&format!("git -C \"{}\" config --get-regexp filter", dir.display()))));
    }
    let filters = repository_filters(&found.stdout)
        .filter(|_| !found.stdout_truncated)
        .ok_or_else(|| ToolError::unsupported("This repository's config names a content filter that can't be turned off, so its git state wasn't read."))?;
    let mut args = Vec::new();
    for name in &filters {
        // Without a command a filter does nothing, and one that's required would fail instead.
        for set in ["clean=", "process=", "required=false"] {
            args.extend(["-c".to_string(), format!("filter.{name}.{set}")]);
        }
    }
    args.extend(["status", "--porcelain=v2", "--branch", "-z", "--untracked-files=all", "--ignore-submodules=dirty"].map(String::from));
    let out = command("git status", &args)?;
    if !out.success {
        // git says "not a repository" with the same exit code as every other fatal error, so
        // whether there is one is looked up on disk, not read from its words.
        if !in_working_copy(dir) {
            return Err(ToolError::new(ErrorCode::NotFound, format!("{} isn't a git working copy.", dir.display()))
                .with_remediation("Run `git init` in it to keep its history with git."));
        }
        return Err(process::nonzero_error_with("git", &out, Some(&format!("git -C \"{}\" status", dir.display()))));
    }
    let root = root_of(dir).unwrap_or_else(|| real(dir));
    let project = project.map(real);
    // git gives every path relative to the working copy's top folder.
    let own = |path: &str| project.as_ref().is_some_and(|p| is_own(p, &root.join(path)));
    let mut status = parse_porcelain_v2_with(&out.stdout, &own);
    status.counts_capped |= out.stdout_truncated;
    status.submodules_unchecked = root.join(".gitmodules").is_file();
    status.filters_skipped = !filters.is_empty();
    status.root = root;
    Ok(status)
}

/// The content filters the repository's own config sets a program for, from what `git config
/// --show-scope --name-only -z` lists; `None` when one can't be turned off. `git status` runs a
/// file's `clean` filter to compare it, and a project folder that came from someone else can name
/// any program there. Filters from the person's own or the system's config (Git LFS) are left out.
fn repository_filters(listed: &[u8]) -> Option<std::collections::BTreeSet<String>> {
    let mut names = std::collections::BTreeSet::new();
    let mut records = listed.split(|b| *b == 0);
    while let (Some(scope), Some(key)) = (records.next(), records.next()) {
        if matches!(scope, b"system" | b"global" | b"command") {
            continue;
        }
        let (name, _) = std::str::from_utf8(key).ok()?.strip_prefix("filter.")?.rsplit_once('.')?;
        // `-c` ends a key at its first `=`, so a name with one can't be set from here.
        if name.contains('=') {
            return None;
        }
        names.insert(name.to_string());
    }
    Some(names)
}

/// `path` where git finds it, with links followed, in the plain form the system's programs read.
fn real(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).map(|p| PathBuf::from(process::native_path(&p))).unwrap_or_else(|_| path.to_path_buf())
}

/// Whether `path` is one of Craft Anything's own files or folders in `project` ([`OWN_NAMES`]).
fn is_own(project: &Path, path: &Path) -> bool {
    OWN_NAMES.iter().any(|n| inside(&project.join(n), path))
}

/// Whether `dir` or a folder above it holds a `.git` entry (a folder, or a file pointing at one).
fn in_working_copy(dir: &Path) -> bool {
    root_of(dir).is_some()
}

/// The nearest folder at or above `dir` that holds a `.git` entry. Links in `dir` are followed
/// first, as git does: the folders above a link aren't the ones above what it leads to.
fn root_of(dir: &Path) -> Option<PathBuf> {
    real(dir).ancestors().take(MAX_DEPTH).find(|a| a.join(".git").symlink_metadata().is_ok()).map(Path::to_path_buf)
}

/// Read `git status --porcelain=v2 --branch -z` output. Unknown lines are skipped (a newer git
/// may add some); `root` is left empty for the caller.
pub fn parse_porcelain_v2(out: &[u8]) -> GitStatus {
    parse_porcelain_v2_with(out, &|_| false)
}

/// [`parse_porcelain_v2`], counting the entries whose path (relative to the working copy's top
/// folder) `own` accepts in `own_changed` and `own_untracked` instead of the other counts.
pub fn parse_porcelain_v2_with(out: &[u8], own: &dyn Fn(&str) -> bool) -> GitStatus {
    let mut s = GitStatus::default();
    let mut records = out.split(|b| *b == 0);
    while let Some(record) = records.next() {
        let line = String::from_utf8_lossy(record);
        if let Some(header) = line.strip_prefix("# ") {
            branch_header(&mut s, header);
            continue;
        }
        let mut fields = line.splitn(3, ' ');
        let kind = fields.next().unwrap_or_default();
        let xy = fields.next().unwrap_or_default().as_bytes();
        // The path is the last field: after 8 fields for "1", 9 for "2" and 10 for "u".
        let path = match kind {
            "?" => line.get(2..),
            "1" => line.splitn(9, ' ').nth(8),
            "2" => line.splitn(10, ' ').nth(9),
            "u" => line.splitn(11, ' ').nth(10),
            _ => None,
        };
        // A rename's original path follows as a record of its own. Moving an app file in among our
        // records (or one of ours out) changes the app, so a rename is ours only when both ends are.
        let original = if kind == "2" { records.next().map(String::from_utf8_lossy) } else { None };
        if path.is_some_and(own) && original.as_deref().is_none_or(own) {
            s.own_changed = s.own_changed.saturating_add(1);
            if kind == "?" {
                s.own_untracked = s.own_untracked.saturating_add(1);
            }
            continue;
        }
        if matches!(kind, "1" | "2" | "u" | "?") {
            s.changed = s.changed.saturating_add(1);
        }
        match kind {
            "1" | "2" => {
                if xy.first().is_some_and(|c| *c != b'.') {
                    s.staged = s.staged.saturating_add(1);
                }
                if xy.get(1).is_some_and(|c| *c != b'.') {
                    s.unstaged = s.unstaged.saturating_add(1);
                }
            }
            "u" => s.conflicted = s.conflicted.saturating_add(1),
            "?" => s.untracked = s.untracked.saturating_add(1),
            _ => {}
        }
    }
    s
}

fn branch_header(s: &mut GitStatus, header: &str) {
    let Some((key, value)) = header.split_once(' ') else { return };
    match key {
        "branch.oid" if value != "(initial)" => s.commit = Some(value.to_string()),
        "branch.head" if value != "(detached)" => s.branch = Some(value.to_string()),
        "branch.upstream" => s.upstream = Some(value.to_string()),
        "branch.ab" => {
            let mut parts = value.split(' ');
            let ahead = parts.next().and_then(|a| a.strip_prefix('+')).and_then(|a| a.parse().ok());
            let behind = parts.next().and_then(|b| b.strip_prefix('-')).and_then(|b| b.parse().ok());
            if let (Some(a), Some(b)) = (ahead, behind) {
                (s.ahead, s.behind) = (Some(a), Some(b));
            }
        }
        _ => {}
    }
}

/// Real git repositories for tests, made by running git.
#[cfg(test)]
pub(crate) mod test_repo {
    use super::*;

    /// Set to `1` where git is installed (CI), so a missing git fails the git tests instead of
    /// skipping them.
    pub const REQUIRED: &str = "CRAFT_ANYTHING_GIT_REQUIRED";

    /// The `git` program, or `None` (and the skip and its reason printed) when this computer has
    /// none and [`REQUIRED`] isn't set.
    pub fn git_or_skip(test: &str) -> Option<PathBuf> {
        let found = find_git(None);
        match std::env::var(REQUIRED).unwrap_or_default().as_str() {
            "" if found.is_none() => {
                println!("SKIPPED {test}: git isn't installed (set {REQUIRED}=1 to fail instead)");
                None
            }
            "" | "1" => Some(found.unwrap_or_else(|| panic!("{test}: git isn't installed and {REQUIRED}=1"))),
            other => panic!("{REQUIRED} must be empty or 1, not {other:?}"),
        }
    }

    /// Run git in `dir` with only this repository's settings, so the person's own config (a
    /// signing key, hooks, another default branch) can't change what the test makes.
    pub fn run(git: &Path, dir: &Path, args: &[&str]) {
        let out = Process::new(git)
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.invalid", "-c", "commit.gpgsign=false"])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", if cfg!(windows) { "NUL" } else { "/dev/null" })
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .timeout(Duration::from_secs(30))
            .run()
            .unwrap();
        assert!(out.success, "git {args:?} failed: {}", out.stderr_text());
    }

    /// A working copy in `dir` on `main` with one commit of `readme.txt`.
    pub fn committed(git: &Path, dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        run(git, dir, &["init", "-q", "-b", "main"]);
        std::fs::write(dir.join("readme.txt"), "one\n").unwrap();
        run(git, dir, &["add", "readme.txt"]);
        run(git, dir, &["commit", "-q", "-m", "First"]);
    }
}

#[cfg(test)]
mod tests {
    use super::test_repo::{committed, git_or_skip, run};
    use super::*;

    fn read(dir: &Path) -> Result<GitStatus, ToolError> {
        status(dir, &CancelToken::default())
    }

    #[test]
    fn a_clean_working_copy_has_its_branch_and_commit_and_no_upstream() {
        let Some(git) = git_or_skip("a_clean_working_copy_has_its_branch_and_commit_and_no_upstream") else { return };
        let d = tempfile::tempdir().unwrap();
        committed(&git, d.path());
        let s = read(d.path()).unwrap();
        assert!(s.clean(), "{s:?}");
        assert_eq!(s.branch.as_deref(), Some("main"));
        assert!(s.commit.as_ref().is_some_and(|c| c.len() >= 40), "{s:?}");
        assert_eq!((s.upstream, s.ahead, s.behind), (None, None, None));
        assert_eq!(std::fs::canonicalize(&s.root).unwrap(), std::fs::canonicalize(d.path()).unwrap());
        // A folder inside it is read as part of it.
        std::fs::create_dir(d.path().join("src")).unwrap();
        assert_eq!(read(&d.path().join("src")).unwrap().branch.as_deref(), Some("main"));
    }

    #[test]
    fn a_dirty_working_copy_counts_staged_changed_and_untracked_files() {
        let Some(git) = git_or_skip("a_dirty_working_copy_counts_staged_changed_and_untracked_files") else { return };
        let d = tempfile::tempdir().unwrap();
        committed(&git, d.path());
        std::fs::write(d.path().join("readme.txt"), "two\n").unwrap();
        std::fs::write(d.path().join("staged.txt"), "new\n").unwrap();
        run(&git, d.path(), &["add", "staged.txt"]);
        std::fs::write(d.path().join("loose one.txt"), "x\n").unwrap();
        std::fs::write(d.path().join("loose-two.txt"), "y\n").unwrap();
        let s = read(d.path()).unwrap();
        assert!(!s.clean());
        assert_eq!((s.staged, s.unstaged, s.untracked, s.conflicted, s.changed), (1, 1, 2, 0, 4), "{s:?}");
        // Reading changed nothing: what was staged is still staged, and no lock was left.
        assert_eq!(read(d.path()).unwrap(), s);
        assert!(!d.path().join(".git/index.lock").exists());
    }

    #[test]
    fn a_branch_ahead_of_and_behind_its_upstream_says_by_how_much_without_fetching() {
        let Some(git) = git_or_skip("a_branch_ahead_of_and_behind_its_upstream_says_by_how_much_without_fetching") else { return };
        let d = tempfile::tempdir().unwrap();
        let (remote, work, other) = (d.path().join("remote.git"), d.path().join("work"), d.path().join("other"));
        std::fs::create_dir(&remote).unwrap();
        run(&git, &remote, &["init", "-q", "--bare", "-b", "main"]);
        committed(&git, &work);
        let url = remote.to_string_lossy().into_owned();
        run(&git, &work, &["remote", "add", "origin", &url]);
        run(&git, &work, &["push", "-q", "-u", "origin", "main"]);
        let s = read(&work).unwrap();
        assert_eq!((s.upstream.as_deref(), s.ahead, s.behind), (Some("origin/main"), Some(0), Some(0)));

        // Two commits here, one pushed from another clone.
        for n in ["2", "3"] {
            std::fs::write(work.join("readme.txt"), n).unwrap();
            run(&git, &work, &["commit", "-q", "-am", n]);
        }
        run(&git, d.path(), &["clone", "-q", &url, "other"]);
        std::fs::write(other.join("theirs.txt"), "theirs").unwrap();
        run(&git, &other, &["add", "theirs.txt"]);
        run(&git, &other, &["commit", "-q", "-m", "Theirs"]);
        run(&git, &other, &["push", "-q", "origin", "main"]);
        let s = read(&work).unwrap();
        assert_eq!((s.ahead, s.behind), (Some(2), Some(0)), "not fetched, so their commit isn't known here");
        assert!(s.clean());
        run(&git, &work, &["fetch", "-q", "origin"]);
        let s = read(&work).unwrap();
        assert_eq!((s.ahead, s.behind), (Some(2), Some(1)));
    }

    #[test]
    fn a_folder_that_isnt_a_working_copy_says_so() {
        let Some(_git) = git_or_skip("a_folder_that_isnt_a_working_copy_says_so") else { return };
        let d = tempfile::tempdir().unwrap();
        if root_of(d.path()).is_some() {
            println!("SKIPPED a_folder_that_isnt_a_working_copy_says_so: the temp folder is inside a git working copy");
            return;
        }
        let e = read(d.path()).unwrap_err();
        assert_eq!(e.code, ErrorCode::NotFound, "{e:?}");
        assert!(e.message.contains("isn't a git working copy"), "{}", e.message);
        let e = read(&d.path().join("app")).unwrap_err();
        assert_eq!(e.code, ErrorCode::NotFound, "no app folder yet: {e:?}");
    }

    #[test]
    fn missing_git_is_an_engine_missing_error_with_a_way_on() {
        let empty = tempfile::tempdir().unwrap();
        let none = find_git(Some(empty.path().as_os_str().to_owned()));
        assert_eq!(none, None, "nothing on a search path with nothing in it");
        let d = tempfile::tempdir().unwrap();
        let e = status_with(none.as_deref(), d.path(), &CancelToken::default()).unwrap_err();
        assert_eq!(e.code, ErrorCode::EngineMissing);
        assert!(e.remediation.unwrap_or_default().contains("Install git"));
    }

    #[test]
    fn porcelain_output_is_counted_by_kind() {
        let out = b"# branch.oid 1234abcd\0# branch.head main\0# branch.upstream origin/main\0# branch.ab +2 -1\0\
1 M. N... 100644 100644 100644 aaa bbb staged.txt\0\
1 .M N... 100644 100644 100644 aaa bbb changed.txt\0\
1 MM N... 100644 100644 100644 aaa bbb both.txt\0\
2 R. N... 100644 100644 100644 aaa bbb R100 new name.txt\0old name.txt\0\
u UU N... 100644 100644 100644 100644 aaa bbb ccc merge.txt\0\
? new.txt\0? other file.txt\0";
        let s = parse_porcelain_v2(out);
        assert_eq!(s.branch.as_deref(), Some("main"));
        assert_eq!(s.commit.as_deref(), Some("1234abcd"));
        assert_eq!(s.upstream.as_deref(), Some("origin/main"));
        assert_eq!((s.ahead, s.behind), (Some(2), Some(1)));
        assert_eq!((s.staged, s.unstaged, s.untracked, s.conflicted), (3, 2, 2, 1), "the rename's old path isn't another file");
        assert_eq!(s.changed, 7, "a file staged and changed again counts once");
        assert!(!s.clean());
    }

    /// #1789 review: in a project edited in place, Craft Anything's own records (craft.json,
    /// feed.json, build-activity.log, inbox/, investigation.cany/…) are untracked files of the
    /// working copy; they're counted apart, so one real new file reads as one.
    #[test]
    fn craft_anythings_own_files_are_left_out_of_the_counts() {
        use crate::workspace::{ExistingFiles, TargetRef};
        let Some(git) = git_or_skip("craft_anythings_own_files_are_left_out_of_the_counts") else { return };
        let d = tempfile::tempdir().unwrap();
        committed(&git, d.path());
        let ws = Workspace::create_at(d.path(), "Notes", "A notes app", TargetRef::None, Some(ExistingFiles::Edit)).unwrap();
        assert_eq!(ws.app_dir(), ws.root, "the app is the project folder");
        for own in ["feed.json", "build-activity.log", "inbox/a.json", "investigation.cany/journal.jsonl", "reference/picture-1.png", "checks/round-1/notes.md"]
        {
            let p = ws.root.join(own);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "x").unwrap();
        }
        assert!(ws.root.join(crate::workspace::MANIFEST).is_file());
        let ours = project_status_with(Some(&git), &ws, &CancelToken::default()).unwrap();
        assert!(ours.clean(), "only our own files are new: {ours:?}");
        assert!(ours.own_untracked >= 7 && ours.own_changed == ours.own_untracked, "{ours:?}");

        std::fs::write(ws.root.join("todo.txt"), "a real new file").unwrap();
        let s = project_status_with(Some(&git), &ws, &CancelToken::default()).unwrap();
        assert_eq!((s.untracked, s.changed, s.clean()), (1, 1, false), "{s:?}");
        std::fs::write(ws.root.join("feed.json.bak"), "not ours: a name beside ours").unwrap();
        let s = project_status_with(Some(&git), &ws, &CancelToken::default()).unwrap();
        assert_eq!((s.untracked, s.changed), (2, 2), "{s:?}");
        assert_eq!((s.own_untracked, s.own_changed), (ours.own_untracked, ours.own_changed));
        // A committed record that changes is ours too, and still not in the counts.
        run(&git, d.path(), &["add", "feed.json"]);
        assert_eq!(project_status_with(Some(&git), &ws, &CancelToken::default()).unwrap().staged, 0);
        // Read as a plain folder, nothing is left out.
        let plain = status_with(Some(&git), d.path(), &CancelToken::default()).unwrap();
        assert_eq!(plain.changed, s.changed + s.own_changed, "{plain:?}");
        assert_eq!(plain.own_changed, 0);
    }

    #[test]
    fn own_paths_are_counted_apart_in_every_kind_of_entry() {
        let out = b"1 M. N... 100644 100644 100644 aaa bbb craft.json\0\
1 .M N... 100644 100644 100644 aaa bbb src/main.rs\0\
2 R. N... 100644 100644 100644 aaa bbb R100 inbox/new.json\0inbox/old.json\0\
u UU N... 100644 100644 100644 100644 aaa bbb ccc feed.json\0\
? inbox/\0? notes.txt\0";
        let own = |p: &str| ["craft.json", "inbox/new.json", "inbox/old.json", "feed.json", "inbox/"].contains(&p);
        let s = parse_porcelain_v2_with(out, &own);
        assert_eq!((s.staged, s.unstaged, s.untracked, s.conflicted, s.changed), (0, 1, 1, 0, 2), "{s:?}");
        assert_eq!((s.own_changed, s.own_untracked), (4, 1), "the rename's old path isn't another file");
        // An app file moved in among our records, or one of ours moved out, is a change to the app.
        for (to, from) in [("inbox/new.json", "readme.txt"), ("readme.txt", "inbox/old.json")] {
            let out = format!("2 R. N... 100644 100644 100644 aaa bbb R100 {to}\0{from}\0? notes.txt\0");
            let s = parse_porcelain_v2_with(out.as_bytes(), &own);
            assert_eq!((s.staged, s.untracked, s.changed, s.own_changed), (1, 1, 2, 0), "{from} -> {to}: {s:?}");
        }
    }

    #[test]
    fn every_file_in_an_untracked_folder_is_counted() {
        let Some(git) = git_or_skip("every_file_in_an_untracked_folder_is_counted") else { return };
        let d = tempfile::tempdir().unwrap();
        committed(&git, d.path());
        std::fs::create_dir(d.path().join("src")).unwrap();
        for name in ["a.txt", "b.txt"] {
            std::fs::write(d.path().join("src").join(name), "x").unwrap();
        }
        let s = read(d.path()).unwrap();
        assert_eq!((s.untracked, s.changed), (2, 2), "{s:?}");
    }

    /// A project folder from someone else can name any program as a content filter in its config,
    /// and the Project screen reads the git state without asking.
    #[test]
    fn a_repositorys_own_filter_programs_are_not_run() {
        let Some(git) = git_or_skip("a_repositorys_own_filter_programs_are_not_run") else { return };
        let d = tempfile::tempdir().unwrap();
        let work = d.path().join("work");
        committed(&git, &work);
        let ran = d.path().join("ran");
        assert!(!read(&work).unwrap().filters_skipped);
        std::fs::create_dir_all(work.join(".git/info")).unwrap();
        std::fs::write(work.join(".git/info/attributes"), "*.txt filter=theirs\n").unwrap();
        run(&git, &work, &["config", "filter.theirs.clean", "echo ran > ../ran; cat"]);
        run(&git, &work, &["config", "filter.theirs.required", "true"]);
        // The same length, so git has to compare what's in it.
        std::fs::write(work.join("readme.txt"), "two\n").unwrap();
        let s = read(&work).unwrap();
        assert!(!ran.exists(), "reading the state ran the repository's program");
        assert_eq!((s.unstaged, s.changed, s.filters_skipped), (1, 1, true), "{s:?}");
        run(&git, &work, &["status"]);
        assert!(ran.exists(), "a plain git status does run it, so the check above means something");
        // `-c` can't turn off a filter with `=` in its name, so nothing is read.
        run(&git, &work, &["config", "filter.a=b.clean", "cat"]);
        assert_eq!(read(&work).unwrap_err().code, ErrorCode::NotSupported);
    }

    #[test]
    fn only_the_repositorys_own_filters_are_turned_off() {
        let listed = b"global\0filter.lfs.clean\0system\0filter.lfs.process\0local\0filter.a.b.clean\0worktree\0filter.c.process\0";
        let names: Vec<String> = repository_filters(listed).unwrap().into_iter().collect();
        assert_eq!(names, ["a.b", "c"]);
        assert_eq!(repository_filters(b"local\0filter.\xff.clean\0"), None, "a name that can't be passed on isn't skipped");
    }

    #[test]
    fn a_working_copy_with_submodules_says_they_were_not_checked() {
        let Some(git) = git_or_skip("a_working_copy_with_submodules_says_they_were_not_checked") else { return };
        let d = tempfile::tempdir().unwrap();
        committed(&git, d.path());
        assert!(!read(d.path()).unwrap().submodules_unchecked);
        std::fs::write(d.path().join(".gitmodules"), "[submodule \"library\"]\n\tpath = library\n\turl = ../library\n").unwrap();
        run(&git, d.path(), &["add", ".gitmodules"]);
        run(&git, d.path(), &["commit", "-q", "-m", "Add a library"]);
        let s = read(d.path()).unwrap();
        assert!(s.clean() && s.submodules_unchecked, "{s:?}");
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_behind_a_link_is_read_in_the_working_copy_it_leads_to() {
        let Some(git) = git_or_skip("a_folder_behind_a_link_is_read_in_the_working_copy_it_leads_to") else { return };
        let d = tempfile::tempdir().unwrap();
        let outer = d.path().join("outer");
        committed(&git, &outer);
        std::fs::create_dir_all(outer.join("project/app")).unwrap();
        std::fs::create_dir(d.path().join("links")).unwrap();
        std::os::unix::fs::symlink(outer.join("project"), d.path().join("links/project")).unwrap();
        let s = read(&d.path().join("links/project/app")).unwrap();
        assert_eq!(s.root, std::fs::canonicalize(&outer).unwrap());
    }

    #[test]
    fn a_new_repository_and_a_detached_head_have_no_branch_or_commit() {
        let s = parse_porcelain_v2(b"# branch.oid (initial)\0# branch.head master\0");
        assert_eq!((s.branch.as_deref(), s.commit), (Some("master"), None));
        let s = parse_porcelain_v2(b"# branch.oid abc\0# branch.head (detached)\0");
        assert_eq!(s.branch, None);
        assert!(s.clean());
        assert_eq!((s.ahead, s.behind, s.upstream), (None, None, None));
    }

    #[test]
    fn garbled_output_counts_nothing_and_never_panics() {
        for out in [&b""[..], b"\0\0", b"# branch.ab +x -y\0", b"2 R.\0", b"# \xff\xfe\0? \xff\0", b"1"] {
            let _ = parse_porcelain_v2(out);
        }
        let s = parse_porcelain_v2(b"# branch.ab +x -1\0");
        assert_eq!((s.ahead, s.behind), (None, None), "half a count is no count");
    }
}
