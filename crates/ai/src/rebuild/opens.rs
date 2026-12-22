//! What "Open the app" opens when a project's build has more than one result (#2815): a desktop
//! app built with a bundler can also leave a web page behind (Electron with Vite writes
//! `dist/index.html`), and the page was opened although the person asked for the desktop app.
//! The choice comes from what the project records: the stack the request names, the request's own
//! words, the stack it was built with and its target, in that order. When none of them decides,
//! the result says so, and the UI names what it opens and offers the other.

use super::*;
use craft_anything_engine::workspace::Manifest;
use serde::Serialize;

/// One way to see what was made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Built {
    /// The built website, opened in the browser.
    Site,
    /// The built program (a desktop app, game or console program), started on this computer.
    Program,
}

/// Why [`Opens::opens`] was chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    /// The build has only this result.
    OnlyOne,
    /// The request names a stack that builds this ("in Electron", "with Next.js").
    NamedStack,
    /// The request's words ask for it ("a desktop app", "a website").
    Request,
    /// The project was built with a stack that builds this.
    BuiltStack,
    /// The target is a website to recreate.
    Target,
    /// Nothing the project records decides it: the program is opened, and the other offered.
    Undecided,
}

/// What "Open the app" opens, and the other result the project has, if any.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Opens {
    pub opens: Built,
    /// The other result, offered beside it.
    pub other: Option<Built>,
    pub why: Why,
}

impl Opens {
    /// Whether what the project records chose it (not a default).
    pub fn decided(&self) -> bool {
        self.why != Why::Undecided
    }
}

/// Words in a request that ask for a program on the computer rather than a website.
const DESKTOP_WORDS: &[&str] = &[" desktop", " native app", " native program", " windowed app"];

/// What to open for a project whose build has a website (`site`) and/or a program (`program`);
/// none when it has neither.
pub fn opens(kinds: &KindRegistry, m: &Manifest, site: bool, program: bool) -> Option<Opens> {
    match (site, program) {
        (false, false) => None,
        (true, false) => Some(Opens { opens: Built::Site, other: None, why: Why::OnlyOne }),
        (false, true) => Some(Opens { opens: Built::Program, other: None, why: Why::OnlyOne }),
        (true, true) => {
            let (opens, why) = wanted(kinds, m).unwrap_or((Built::Program, Why::Undecided));
            let other = match opens {
                Built::Site => Built::Program,
                Built::Program => Built::Site,
            };
            Some(Opens { opens, other: Some(other), why })
        }
    }
}

/// What a stack's build is, when its table entry says.
fn stack_builds(name: &str) -> Option<Built> {
    let s = stacks::get(name)?;
    if s.desktop {
        Some(Built::Program)
    } else if s.site {
        Some(Built::Site)
    } else {
        None
    }
}

/// Which result the project asked for, when what it records says.
fn wanted(kinds: &KindRegistry, m: &Manifest) -> Option<(Built, Why)> {
    if let Some(b) = kinds.named(&m.request, &m.target).and_then(stack_builds) {
        return Some((b, Why::NamedStack));
    }
    let cx = DetectCx::new(&m.request, &m.target, "");
    if cx.says(DESKTOP_WORDS) {
        return Some((Built::Program, Why::Request));
    }
    // The request's own words, without the target or stack. The website kind is asked directly:
    // in "a website for my game" the game kind scores higher, and what's asked for is a website.
    if WebsiteKind.detect(&DetectCx::new(&m.request, &TargetRef::None, "")).is_some() {
        return Some((Built::Site, Why::Request));
    }
    if let Some(b) = stack_builds(&m.stack) {
        return Some((b, Why::BuiltStack));
    }
    if matches!(m.target, TargetRef::Website { .. }) {
        return Some((Built::Site, Why::Target));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A project folder whose app/ holds both a built web page and a built program.
    fn both(request: &str, stack: &str, target: TargetRef) -> (tempfile::TempDir, Workspace) {
        let d = tempfile::tempdir().unwrap();
        let mut ws = Workspace::create(d.path(), "both", request, target).unwrap();
        ws.manifest.stack = stack.to_string();
        ws.save().unwrap();
        let app = ws.app_dir();
        std::fs::create_dir_all(app.join("dist")).unwrap();
        std::fs::write(app.join("dist/index.html"), "<h1>notes</h1>").unwrap();
        // A packaged program in Build/, as a game engine leaves it: found on every system.
        std::fs::create_dir_all(app.join("Build")).unwrap();
        let program = app.join("Build").join(if cfg!(windows) { "notes.exe" } else { "notes" });
        std::fs::write(&program, b"\x7fELF").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        (d, ws)
    }

    /// What the project's files hold, read as the app and `rebuild_status` read them.
    fn opened(ws: &Workspace) -> Option<Opens> {
        let app = ws.app_dir();
        let site = site_dir(&app).is_some();
        let program = craft_anything_engine::outputs::launch(&app, None).is_some();
        opens(&KindRegistry::built_in(), &ws.manifest, site, program)
    }

    #[test]
    fn a_desktop_request_opens_the_desktop_build_not_the_page() {
        let (_d, ws) = both("Make a desktop notes app", "Electron", TargetRef::None);
        let o = opened(&ws).unwrap();
        assert_eq!(o, Opens { opens: Built::Program, other: Some(Built::Site), why: Why::Request });
        assert!(o.decided());
        // The request names a desktop stack.
        let (_d, ws) = both("Make a notes app in Electron", "Electron", TargetRef::None);
        assert_eq!(opened(&ws).unwrap(), Opens { opens: Built::Program, other: Some(Built::Site), why: Why::NamedStack });
        // Built with a desktop stack, with a request that names neither.
        let (_d, ws) = both("Make a notes app", "Rust + egui (eframe)", TargetRef::None);
        assert_eq!(opened(&ws).unwrap(), Opens { opens: Built::Program, other: Some(Built::Site), why: Why::BuiltStack });
        // The person's words win over a web stack the build ended up with.
        let (_d, ws) = both("A desktop app for my notes", "React + TypeScript (Vite)", TargetRef::None);
        assert_eq!(opened(&ws).unwrap(), Opens { opens: Built::Program, other: Some(Built::Site), why: Why::Request });
    }

    #[test]
    fn a_website_request_opens_the_page() {
        let (_d, ws) = both("Make a website for my bakery", "Builder's choice", TargetRef::None);
        assert_eq!(opened(&ws).unwrap(), Opens { opens: Built::Site, other: Some(Built::Program), why: Why::Request });
        // Another kind's word beside it doesn't hide it, whatever the build ended up with.
        let (_d, ws) = both("Make a website for my game", "Unity", TargetRef::None);
        assert_eq!(opened(&ws).unwrap(), Opens { opens: Built::Site, other: Some(Built::Program), why: Why::Request });
        let (_d, ws) = both("Make it in Next.js", "Next.js + TypeScript", TargetRef::None);
        assert_eq!(opened(&ws).unwrap(), Opens { opens: Built::Site, other: Some(Built::Program), why: Why::NamedStack });
        let (_d, ws) = both("Clone this", "Builder's choice", TargetRef::Website { url: "https://example.com".into() });
        assert_eq!(opened(&ws).unwrap(), Opens { opens: Built::Site, other: Some(Built::Program), why: Why::Target });
    }

    #[test]
    fn an_undecided_project_says_which_it_opens_and_offers_the_other() {
        let (_d, ws) = both("Add a search box", "Builder's choice", TargetRef::None);
        let o = opened(&ws).unwrap();
        assert_eq!(o, Opens { opens: Built::Program, other: Some(Built::Site), why: Why::Undecided });
        assert!(!o.decided());
        let v = serde_json::to_value(o).unwrap();
        assert_eq!(v, serde_json::json!({"opens": "program", "other": "site", "why": "undecided"}));
    }
}
