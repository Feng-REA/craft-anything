//! "Tell me when it needs me" (R2.14): what the app tells the person about while they're away from
//! it, and how. Five things can be told, each its own way (Settings › General, `tell.*` in
//! config.toml): off, a flash of the app's taskbar button, or a flash and a system notification.
//! Nothing is told while the window has the keyboard: the person is looking at the app, and the
//! sidebar already shows a project that needs them.
//!
//! A notification leaves the app for the system's notification centre and lock screen, so its
//! words are only the app's own, translated, and a project's name, held short: never what a
//! builder wrote, a prompt, a path or anything else the person typed.

use crate::i18n::{tr, trf};
use craft_anything_engine::settings::{TellBy, TellSettings};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

/// One of the things the app can tell the person about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Event {
    /// A build's question or approval is waiting.
    NeedsAnswer,
    /// A build finished: it's ready.
    Finished,
    /// A build stopped with a problem or at a limit.
    Failed,
    /// Nothing has been heard from a build's builder for a while.
    Stuck,
    /// An answer on the Ask screen is ready, or ended with an error.
    Answer,
}

impl Event {
    /// Every event, in the order Settings lists them.
    pub const ALL: [Event; 5] = [Event::NeedsAnswer, Event::Finished, Event::Failed, Event::Stuck, Event::Answer];

    /// Its name in Settings, in plain words, translated.
    pub fn title(self) -> String {
        match self {
            Event::NeedsAnswer => tr("It needs an answer or an approval"),
            Event::Finished => tr("A build finishes"),
            Event::Failed => tr("A build stops with a problem"),
            Event::Stuck => tr("A build seems stuck"),
            Event::Answer => tr("An answer is ready"),
        }
    }

    /// Its key under `tell` in config.toml and `settings_set`.
    pub fn key(self) -> &'static str {
        match self {
            Event::NeedsAnswer => "needs_answer",
            Event::Finished => "finished",
            Event::Failed => "failed",
            Event::Stuck => "stuck",
            Event::Answer => "answer",
        }
    }

    /// How the person chose to be told about it.
    pub fn choice(self, s: &TellSettings) -> TellBy {
        let mut s = *s;
        *self.slot(&mut s)
    }

    /// Where its choice is kept, to change it.
    pub fn slot(self, s: &mut TellSettings) -> &mut TellBy {
        match self {
            Event::NeedsAnswer => &mut s.needs_answer,
            Event::Finished => &mut s.finished,
            Event::Failed => &mut s.failed,
            Event::Stuck => &mut s.stuck,
            Event::Answer => &mut s.answer,
        }
    }
}

/// Something to tell, as it happened: which event, and its words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Told {
    pub event: Event,
    pub text: String,
}

impl Told {
    /// `event` in a project (its folder name), in the app's own words.
    pub fn project(event: Event, root: &Path) -> Told {
        Told { event, text: words(event, &project_name(root)) }
    }

    /// An answer on the Ask screen that is ready, or ended with an error (`failed`).
    pub fn answer(failed: bool) -> Told {
        Told { event: Event::Answer, text: if failed { tr("The answer ended with an error.") } else { tr("The answer is ready.") } }
    }
}

/// What to do about one thing to tell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Telling {
    pub flash: bool,
    pub notify: bool,
}

/// Whether and how to tell the person about something: `by` is their choice for its event,
/// `focused` whether the window has the keyboard, `can_notify` whether this app can show system
/// notifications at all (else a notification is a flash). Nothing is told while the window has
/// the keyboard, whichever project is on screen: the one shown says it in its feed, and any other
/// that needs the person says so in the sidebar.
pub fn decide(by: TellBy, focused: bool, can_notify: bool) -> Telling {
    if focused {
        return Telling::default();
    }
    match by {
        TellBy::Off => Telling::default(),
        TellBy::Flash => Telling { flash: true, notify: false },
        TellBy::Notify => Telling { flash: true, notify: can_notify },
    }
}

/// The most characters of a project's name a notification carries.
pub const NAME_CAP: usize = 40;
/// The most characters one notification carries, several things together.
pub const BODY_CAP: usize = 240;

/// A project's name as a notification says it: its folder's name, on one line, held short.
fn project_name(root: &Path) -> String {
    let name = root.file_name().map_or_else(|| "Craft Anything".into(), |n| n.to_string_lossy().into_owned());
    capped(&name, NAME_CAP)
}

/// `text` on one line (control characters become spaces), at most `cap` characters, an ellipsis
/// ending one that was cut.
fn capped(text: &str, cap: usize) -> String {
    let line: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let line = line.trim();
    if line.chars().count() <= cap {
        return line.to_string();
    }
    let mut cut: String = line.chars().take(cap.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

/// The app's own words for `event` in the project named `name`.
fn words(event: Event, name: &str) -> String {
    match event {
        Event::NeedsAnswer => trf("{name}: the builder needs your answer or approval.", &[("name", name)]),
        Event::Finished => trf("{name}: the work is done.", &[("name", name)]),
        Event::Failed => trf("{name}: the build stopped and needs you.", &[("name", name)]),
        Event::Stuck => trf("{name}: nothing heard from the builder for a while. It may be stuck.", &[("name", name)]),
        // Not a project's: an answer has its own words (`Told::answer`).
        Event::Answer => trf("{name}: the work is done.", &[("name", name)]),
    }
}

/// One notification's words for several things told at once: each said once, a line each, held
/// to [`BODY_CAP`] characters.
pub fn body(lines: &[String]) -> String {
    let mut said: Vec<&str> = Vec::new();
    for l in lines {
        if !said.contains(&l.as_str()) {
            said.push(l);
        }
    }
    let joined = said.join("\n");
    if joined.chars().count() <= BODY_CAP {
        return joined;
    }
    let mut cut: String = joined.chars().take(BODY_CAP - 1).collect();
    cut.push('…');
    cut
}

/// Which running builds were told as stuck: each stall is told once, and again only after the
/// builder was heard from and went quiet again.
#[derive(Debug, Default)]
pub struct Stalls(HashSet<PathBuf>);

impl Stalls {
    /// `root`'s build seems stuck now (`stalled`) or not: whether to tell it now.
    pub fn update(&mut self, root: &Path, stalled: bool) -> bool {
        if stalled {
            return self.0.insert(root.to_path_buf());
        }
        self.0.remove(root);
        false
    }

    /// Forget builds that aren't running any more.
    pub fn retain(&mut self, running: &[PathBuf]) {
        self.0.retain(|r| running.contains(r));
    }
}

/// How long a notification's outcome is waited for. macOS asks the person to allow the first one,
/// and says nothing for as long as they leave its question alone.
const OUTCOME_WAIT: Duration = Duration::from_secs(60);

/// How this app shows system notifications, and what came of the last ones.
pub struct Notifier {
    way: Way,
    /// Notifications on their way.
    pending: Vec<Pending>,
    /// What was handed to a stand-in, for tests (the system's are not kept).
    pub sent: Vec<String>,
    /// How often the taskbar button was asked to flash, for tests.
    pub flashes: usize,
    /// The last notification couldn't be shown.
    pub last_failed: bool,
    /// What came of Settings' last test, until the person closes its notice.
    pub test_outcome: Option<bool>,
}

/// A notification on its way.
struct Pending {
    /// Whether it was Settings' test.
    test: bool,
    sent: Instant,
    outcome: Receiver<Result<(), String>>,
}

enum Way {
    /// This app shows none: tests, and a system it can't show them on.
    Unavailable,
    /// The system's own (`craft_anything_platform::notify`).
    System,
    /// A stand-in for tests: keeps what it was given, and fails with these words when set.
    StandIn(Option<String>),
}

impl Default for Notifier {
    fn default() -> Self {
        Notifier::with(Way::Unavailable)
    }
}

impl Notifier {
    fn with(way: Way) -> Notifier {
        Notifier { way, pending: Vec::new(), sent: Vec::new(), flashes: 0, last_failed: false, test_outcome: None }
    }

    /// The system's notifications, where this system has them; none where it hasn't.
    pub fn system() -> Notifier {
        if craft_anything_platform::notify::supported() { Notifier::with(Way::System) } else { Notifier::default() }
    }

    /// A stand-in that shows nothing and keeps what it was given in [`Notifier::sent`]; each one
    /// fails with `fails` when that is set.
    pub fn stand_in(fails: Option<&str>) -> Notifier {
        Notifier::with(Way::StandIn(fails.map(str::to_string)))
    }

    /// Whether this app can show system notifications here.
    pub fn available(&self) -> bool {
        !matches!(self.way, Way::Unavailable)
    }

    /// Show `body`; its outcome is taken in by [`Notifier::poll`]. `test`: Settings' test, whose
    /// outcome is said there.
    pub fn send(&mut self, body: String, test: bool) {
        let rx = match &self.way {
            Way::Unavailable => {
                let (tx, rx) = std::sync::mpsc::channel();
                let _ = tx.send(Err("notifications aren't available here".into()));
                rx
            }
            Way::System => {
                use craft_anything_platform::notify;
                notify::show(body, if test { notify::TEST_DELAY } else { Duration::ZERO })
            }
            Way::StandIn(fails) => {
                let (tx, rx) = std::sync::mpsc::channel();
                self.sent.push(body);
                let _ = tx.send(fails.clone().map_or(Ok(()), Err));
                rx
            }
        };
        self.pending.push(Pending { test, sent: Instant::now(), outcome: rx });
    }

    /// Take in what came of notifications sent; one with no outcome after [`OUTCOME_WAIT`] counts
    /// as not shown. Returns whether some are still on their way.
    pub fn poll(&mut self) -> bool {
        let mut outcomes = Vec::new();
        self.pending.retain(|p| match p.outcome.try_recv() {
            Ok(outcome) => {
                outcomes.push((p.test, outcome.is_ok()));
                false
            }
            Err(TryRecvError::Empty) if p.sent.elapsed() < OUTCOME_WAIT => true,
            Err(TryRecvError::Empty | TryRecvError::Disconnected) => {
                outcomes.push((p.test, false));
                false
            }
        });
        for (test, ok) in outcomes {
            self.last_failed = !ok;
            if test {
                self.test_outcome = Some(ok);
            }
        }
        !self.pending.is_empty()
    }
}

impl crate::CraftApp {
    /// Tell what happened since the last frame, each thing the way its setting says: `focused`,
    /// whether the window has the keyboard. Every notification due goes in one, so one occurrence
    /// is never shown twice. Returns whether the taskbar button should flash.
    pub(crate) fn tell(&mut self, focused: bool) -> bool {
        let told = std::mem::take(&mut self.notices);
        let can_notify = self.notifier.available();
        let (mut flash, mut lines) = (false, Vec::new());
        for t in told {
            let telling = decide(t.event.choice(&self.settings.tell), focused, can_notify);
            flash |= telling.flash;
            if telling.notify {
                lines.push(t.text);
            }
        }
        if !lines.is_empty() {
            self.notifier.send(body(&lines), false);
        }
        if flash {
            self.notifier.flashes += 1;
        }
        flash
    }

    /// A running build that has said nothing for a while seems stuck (the side panel's own
    /// measure, which the sidebar shows too): told once per quiet spell.
    pub(crate) fn watch_stalls(&mut self) {
        let running: Vec<PathBuf> = self.runs.busy().into_iter().filter(|r| self.runs.is_running(r)).collect();
        for root in &running {
            let stalled = crate::make::stuck(self, root);
            if self.stalls.update(root, stalled) {
                self.notices.push(Told::project(Event::Stuck, root));
            }
        }
        self.stalls.retain(&running);
    }

    /// Settings' test: one notification with the app's own words; what came of it is said there.
    pub(crate) fn send_test_notification(&mut self) {
        self.notifier.test_outcome = None;
        self.notifier.send(tr("This is how Craft Anything tells you something while you're away."), true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each event is told the way its own setting says, and no other's.
    #[test]
    fn each_event_honours_its_own_setting() {
        for event in Event::ALL {
            for by in TellBy::ALL {
                let mut s = TellSettings { needs_answer: TellBy::Off, finished: TellBy::Off, failed: TellBy::Off, stuck: TellBy::Off, answer: TellBy::Off };
                *event.slot(&mut s) = by;
                for other in Event::ALL.into_iter().filter(|o| *o != event) {
                    assert_eq!(decide(other.choice(&s), false, true), Telling::default(), "{other:?} is off while {event:?} is {by:?}");
                }
                let told = decide(event.choice(&s), false, true);
                assert_eq!(told.flash, by != TellBy::Off, "{event:?} {by:?}");
                assert_eq!(told.notify, by == TellBy::Notify, "{event:?} {by:?}");
            }
        }
    }

    /// Nothing is told while the window has the keyboard, whatever was chosen.
    #[test]
    fn nothing_is_told_while_the_window_has_the_keyboard() {
        for by in TellBy::ALL {
            for can in [true, false] {
                assert_eq!(decide(by, true, can), Telling::default(), "{by:?}");
            }
        }
    }

    /// Where the app can't show notifications, one chosen is a flash: as before these settings,
    /// when the app without notifications only flashed.
    #[test]
    fn a_notification_the_app_cant_show_is_a_flash() {
        assert_eq!(decide(TellBy::Notify, false, false), Telling { flash: true, notify: false });
        let defaults = TellSettings::default();
        for event in [Event::NeedsAnswer, Event::Finished, Event::Failed, Event::Answer] {
            assert!(decide(event.choice(&defaults), false, true).notify, "{event:?} notifies by default, as it always did");
            assert_eq!(decide(event.choice(&defaults), false, false), Telling { flash: true, notify: false }, "{event:?} without notifications");
        }
        assert_eq!(decide(Event::Stuck.choice(&defaults), false, true), Telling { flash: true, notify: false }, "a stall flashes by default");
    }

    /// A stall is told once; again only after the builder was heard from and went quiet again.
    #[test]
    fn a_stall_is_told_once_per_quiet_spell() {
        let (a, b) = (PathBuf::from("a"), PathBuf::from("b"));
        let mut s = Stalls::default();
        assert!(!s.update(&a, false));
        assert!(s.update(&a, true), "the stall is told");
        assert!(!s.update(&a, true) && !s.update(&a, true), "not again while it lasts");
        assert!(s.update(&b, true), "another build's stall is its own");
        assert!(!s.update(&a, false), "heard from: nothing to tell");
        assert!(s.update(&a, true), "a new quiet spell is told");
        s.retain(std::slice::from_ref(&a));
        assert!(s.update(&b, true), "a build that stopped and started again is told afresh");
    }

    /// A notification says only the app's words and the project's folder name, held short and on
    /// one line, whatever the name.
    #[test]
    fn a_notification_carries_only_the_apps_words_and_a_short_name() {
        let long = format!("{}\nsecond line", "x".repeat(300));
        let root = std::env::temp_dir().join(&long);
        for event in Event::ALL {
            let told = Told::project(event, &root);
            assert!(!told.text.contains('\n'), "{told:?}");
            assert!(told.text.chars().count() < long.chars().count(), "the name is held short: {told:?}");
            assert!(!told.text.contains(&*std::env::temp_dir().to_string_lossy()), "no path: {told:?}");
        }
        let many: Vec<String> = Event::ALL.iter().map(|e| Told::project(*e, &root).text).collect();
        assert!(body(&many).chars().count() <= BODY_CAP);
        let twice = vec![many[0].clone(), many[0].clone()];
        assert_eq!(body(&twice), many[0], "the same thing is said once");
    }

    fn app() -> crate::CraftApp {
        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        app.notifier = Notifier::stand_in(None);
        app
    }

    /// Away from the window, what is due is told in one notification, each thing only when its
    /// own setting says so; at the window, nothing is told at all.
    #[test]
    fn the_app_tells_each_thing_its_own_way_and_only_while_the_person_is_away() {
        let root = PathBuf::from("Alpha");
        let mut a = app();
        a.settings.tell.finished = TellBy::Off;
        a.settings.tell.stuck = TellBy::Flash;
        a.notices = vec![Told::project(Event::NeedsAnswer, &root), Told::project(Event::Finished, &root), Told::project(Event::Failed, &root)];
        assert!(a.tell(false), "the taskbar flashes");
        assert_eq!(a.notifier.sent.len(), 1, "one notification for everything due: {:?}", a.notifier.sent);
        let sent = &a.notifier.sent[0];
        assert!(sent.contains(&Told::project(Event::NeedsAnswer, &root).text) && sent.contains(&Told::project(Event::Failed, &root).text), "{sent}");
        assert!(!sent.contains(&Told::project(Event::Finished, &root).text), "a finished build is off: {sent}");
        assert!(a.notices.is_empty(), "told once");
        assert!(!a.tell(false), "nothing more to tell");
        a.notices = vec![Told::project(Event::Stuck, &root)];
        assert!(a.tell(false));
        assert_eq!(a.notifier.sent.len(), 1, "a stall set to flash shows no notification");
        a.notices = vec![Told::project(Event::Finished, &root)];
        assert!(!a.tell(false), "a finished build is off, so not even a flash");
        a.notices = vec![Told::project(Event::NeedsAnswer, &root), Told::project(Event::Failed, &root)];
        assert!(!a.tell(true), "at the window: no flash");
        assert_eq!(a.notifier.sent.len(), 1, "and no notification");
    }

    /// An answer on the Ask screen and a finished build are told apart: turning one off keeps the
    /// other, ready or failed alike.
    #[test]
    fn an_answer_and_a_finished_build_each_keep_their_own_setting() {
        let root = PathBuf::from("Alpha");
        for (finished, answer) in [(TellBy::Off, TellBy::Notify), (TellBy::Notify, TellBy::Off)] {
            let mut a = app();
            a.settings.tell.finished = finished;
            a.settings.tell.failed = finished;
            a.settings.tell.answer = answer;
            let build = [Told::project(Event::Finished, &root), Told::project(Event::Failed, &root)];
            let answers = [Told::answer(false), Told::answer(true)];
            a.notices = build.iter().chain(&answers).cloned().collect();
            a.tell(false);
            let sent = a.notifier.sent.concat();
            for t in &build {
                assert_eq!(sent.contains(&t.text), finished == TellBy::Notify, "builds {finished:?}, answers {answer:?}: {sent}");
            }
            for t in &answers {
                assert_eq!(sent.contains(&t.text), answer == TellBy::Notify, "builds {finished:?}, answers {answer:?}: {sent}");
            }
        }
    }

    /// A stand-in's failure is taken in as the last outcome, and a test's as its own.
    #[test]
    fn a_failed_notification_is_remembered() {
        let mut n = Notifier::stand_in(Some("no"));
        n.send("a".into(), false);
        assert!(!n.poll());
        assert!(n.last_failed && n.test_outcome.is_none());
        n.send("b".into(), true);
        n.poll();
        assert_eq!(n.test_outcome, Some(false));
        let mut ok = Notifier::stand_in(None);
        ok.send("c".into(), true);
        ok.poll();
        assert!(!ok.last_failed && ok.test_outcome == Some(true));
        assert!(!Notifier::default().available(), "tests show no notifications");
    }

    /// A notification whose outcome never comes (macOS' question left unanswered) is given up as
    /// not shown, so the window doesn't keep repainting to look for it.
    #[test]
    fn a_notification_without_an_outcome_is_given_up() {
        let mut n = Notifier::stand_in(None);
        let (_tx, rx) = std::sync::mpsc::channel();
        let now = Instant::now();
        n.pending.push(Pending { test: true, sent: now, outcome: rx });
        assert!(n.poll() && n.test_outcome.is_none(), "still waited for");
        n.pending[0].sent = now.checked_sub(OUTCOME_WAIT).expect("the clock has run for a minute");
        assert!(!n.poll(), "no longer waited for");
        assert!(n.last_failed && n.test_outcome == Some(false));
    }
}
