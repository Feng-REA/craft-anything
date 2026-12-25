//! A banner from the system when work ends while the person is in another program. Windows, and
//! macOS when the app runs from its bundle: elsewhere the taskbar or dock flash is all there is,
//! and [`supported`] says so, so the app can tell the person instead of offering a notification
//! that never comes.

#[cfg(target_os = "macos")]
mod mac;

#[cfg(not(target_os = "macos"))]
use crate::Process;
#[cfg(not(target_os = "macos"))]
use std::sync::mpsc::Sender;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

/// How long a test notification waits before it shows. macOS shows no banner for the app in
/// front, and the person has just pressed a button in it, so they get time to switch away.
pub const TEST_DELAY: Duration = if cfg!(target_os = "macos") { Duration::from_secs(5) } else { Duration::ZERO };

/// Windows' own toast, shown by Windows PowerShell, which needs nothing installed. The words are
/// passed in the environment, never put into the script.
#[cfg(not(target_os = "macos"))]
const SCRIPT: &str = "\
[void][Windows.UI.Notifications.ToastNotificationManager,Windows.UI.Notifications,ContentType=WindowsRuntime]
$x=[Windows.UI.Notifications.ToastNotificationManager]::GetTemplateContent([Windows.UI.Notifications.ToastTemplateType]::ToastText02)
$t=$x.GetElementsByTagName('text')
[void]$t.Item(0).AppendChild($x.CreateTextNode('Craft Anything'))
[void]$t.Item(1).AppendChild($x.CreateTextNode($env:CRAFT_NOTICE))
$app='{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\\WindowsPowerShell\\v1.0\\powershell.exe'
[Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier($app).Show([Windows.UI.Notifications.ToastNotification]::new($x))";

/// Whether [`show`] can show anything on this system at all.
pub fn supported() -> bool {
    #[cfg(target_os = "macos")]
    return mac::in_a_bundle();
    #[cfg(not(target_os = "macos"))]
    cfg!(windows)
}

/// Show `body` as a system notification after `delay`, without holding up the caller. What came of
/// it arrives on the returned channel once: `Ok` when the system took it, or why not (for the log,
/// not for people: it can carry PowerShell's own words). On macOS the first one asks the person to
/// allow notifications, and the outcome waits for their answer. Where notifications aren't
/// [`supported`], the outcome is already there.
pub fn show(body: String, delay: Duration) -> Receiver<Result<(), String>> {
    let (tx, rx) = channel();
    if !supported() {
        let _ = tx.send(Err("this system's notifications aren't supported".into()));
        return rx;
    }
    #[cfg(target_os = "macos")]
    mac::show(body, delay, tx);
    #[cfg(not(target_os = "macos"))]
    toast(body, delay, tx);
    rx
}

/// [`show`] through Windows PowerShell, on a thread of its own.
#[cfg(not(target_os = "macos"))]
fn toast(body: String, delay: Duration, tx: Sender<Result<(), String>>) {
    let failed = tx.clone();
    let shown = std::thread::Builder::new().name("notify".into()).spawn(move || {
        std::thread::sleep(delay);
        let run = Process::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
            .env("CRAFT_NOTICE", body)
            .timeout(Duration::from_secs(30))
            .stdout_cap(4096)
            .run_checked();
        let said = run.map(|_| ()).map_err(|e| e.to_string());
        if let Err(e) = &said {
            log::warn!("the notification couldn't be shown: {e}");
        }
        let _ = tx.send(said);
    });
    if let Err(e) = shown {
        log::warn!("the notification couldn't be shown: {e}");
        let _ = failed.send(Err(e.to_string()));
    }
}
