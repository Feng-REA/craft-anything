//! Notification Centre, under this app's own name and icon. A click on a notification brings the
//! app to the front, which macOS does by itself.

use block2::RcBlock;
use objc2::runtime::Bool;
use objc2_foundation::{NSBundle, NSError, NSString};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNMutableNotificationContent, UNNotificationRequest, UNNotificationSound, UNTimeIntervalNotificationTrigger,
    UNUserNotificationCenter,
};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::time::Duration;

/// Whether this program runs from an app bundle. macOS ends a program without one (`cargo run`,
/// the CLI, a test) that asks for the notification centre, so nothing here may ask before this.
pub(super) fn in_a_bundle() -> bool {
    let bundle = NSBundle::mainBundle();
    bundle.bundleIdentifier().is_some() && bundle.bundlePath().to_string().ends_with(".app")
}

/// Ask to be allowed (macOS asks the person only the first time), then hand `body` over. The
/// caller has checked [`in_a_bundle`].
pub(super) fn show(body: String, delay: Duration, tx: Sender<Result<(), String>>) {
    let asked = RcBlock::new(move |granted: Bool, error: *mut NSError| {
        if granted.as_bool() {
            add(&body, delay, tx.clone());
        } else {
            let why = if error.is_null() { "the person doesn't allow notifications" } else { "macOS doesn't allow this app notifications" };
            log::warn!("the notification couldn't be shown: {why}");
            let _ = tx.send(Err(why.into()));
        }
    });
    UNUserNotificationCenter::currentNotificationCenter()
        .requestAuthorizationWithOptions_completionHandler(UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound, &asked);
}

fn add(body: &str, delay: Duration, tx: Sender<Result<(), String>>) {
    /// One with the same identifier would replace the one before it.
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let id = format!("craft-anything-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
    let content = UNMutableNotificationContent::new();
    content.setTitle(&NSString::from_str("Craft Anything"));
    content.setBody(&NSString::from_str(body));
    content.setSound(Some(&UNNotificationSound::defaultSound()));
    // macOS refuses a wait of zero: no trigger means at once.
    let trigger = (!delay.is_zero()).then(|| UNTimeIntervalNotificationTrigger::triggerWithTimeInterval_repeats(delay.as_secs_f64(), false));
    let request = UNNotificationRequest::requestWithIdentifier_content_trigger(&NSString::from_str(&id), &content, trigger.as_deref().map(|t| &**t));
    let added = RcBlock::new(move |error: *mut NSError| {
        let said = if error.is_null() { Ok(()) } else { Err("macOS didn't take the notification".to_string()) };
        if let Err(why) = &said {
            log::warn!("the notification couldn't be shown: {why}");
        }
        let _ = tx.send(said);
    });
    UNUserNotificationCenter::currentNotificationCenter().addNotificationRequest_withCompletionHandler(&request, Some(&added));
}

#[cfg(test)]
mod tests {
    /// Asking macOS for the notification centre outside an app bundle ends the program, so a
    /// notification there is refused before that.
    #[test]
    fn a_program_outside_a_bundle_is_refused_and_not_ended() {
        assert!(!crate::notify::supported());
        assert!(crate::notify::show("hello".into(), std::time::Duration::ZERO).recv().is_ok_and(|said| said.is_err()));
    }
}
