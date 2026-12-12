//! Build practices the person can tick for a project, kept in the manifest (`craft.json`) and
//! told to the builder in its brief. Kind ids match the rebuild target kinds in
//! `crates/ai/src/rebuild/kinds` (`website`, `app`, `game`; `own` is the person's own project
//! edited in place): a practice lists the kinds it fits, and [`ANY`] fits every kind — SOLID or
//! DDD, for example, fit apps and websites, not games.

use schemars::JsonSchema;
use serde::Serialize;

/// The kind marker that fits every target kind.
pub const ANY: &str = "any";

/// One build practice: what the app shows, and what the builder is told when it's on. Static
/// catalogue, so it serializes (for tool output and schemas) but is never deserialized.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct Practice {
    /// Stable id stored in the manifest: `solid`.
    pub id: &'static str,
    /// Shown in the app: "SOLID principles".
    pub label: &'static str,
    /// What the builder is told when the practice is on.
    pub guidance: &'static str,
    /// The kind ids this fits (`website`, `app`, `game`, `own`), or [`ANY`] for every kind.
    pub kinds: &'static [&'static str],
}

/// Every practice the app offers, in the order it shows them.
pub const PRACTICES: &[Practice] = &[
    Practice {
        id: "tests-first",
        label: "Tests first (red–green)",
        guidance: "Write a failing test before each change and make it pass (red–green); keep the tests in the project, runnable, and run them before finishing.",
        kinds: &[ANY],
    },
    Practice {
        id: "vertical-slice",
        label: "Vertical slices",
        guidance: "Organise by feature, not by technical layer: everything one feature needs (interface, logic, storage, tests) lives together, so each slice can be built, tested and shown on its own.",
        kinds: &[ANY],
    },
    Practice {
        id: "data-driven",
        label: "Data-driven design",
        guidance: "Keep tuning values (speeds, costs, sizes, texts) in data files or tables the code reads, not hard-coded; changing a value never requires changing logic.",
        kinds: &[ANY],
    },
    Practice {
        id: "dry",
        label: "Don't repeat yourself",
        guidance: "Name every repeated idea once and reuse the name; copy-paste only when the two copies will genuinely never change together.",
        kinds: &[ANY],
    },
    Practice {
        id: "small-readable",
        label: "Small, readable functions",
        guidance: "Keep functions short and named for what they do; when a comment would be needed to explain a block, extract it into a function with that name instead.",
        kinds: &[ANY],
    },
    Practice {
        id: "no-giant-switch",
        label: "No giant switch or if–else chains",
        guidance: "Never let one switch or if–else chain grow past a handful of cases. Replace it with one small handler per case — a trait method per type, a strategy object, or a lookup table mapping the key to its handler — so the dispatch itself is trivial and each case's logic lives in its own named function. Adding a case then never means editing a big block. If the switch dispatches on a state variable, that's a state machine written in the worst way: make it explicit instead (see \"Explicit state machine for flow\").",
        kinds: &[ANY],
    },
    Practice {
        id: "state-machine",
        label: "Explicit state machine for flow",
        guidance: "When the program's flow is a set of states (menu, playing, paused, game over; idle, loading, error), model it as an explicit state machine: named states, a transition table or per-state handler that owns its transitions and its enter/exit/update behaviour. No scattered `if state == …` conditionals and no flags that quietly imply a state; the current state is one variable, and changing state goes through one place.",
        kinds: &[ANY],
    },
    Practice {
        id: "document-why",
        label: "Document the why",
        guidance: "Write short comments and a README section for why a decision was made and what the non-obvious parts do; don't comment what the code already says.",
        kinds: &[ANY],
    },
    Practice {
        id: "solid",
        label: "SOLID principles",
        guidance: "Keep each module to one responsibility; depend on abstractions, not concrete classes; extend behaviour by adding code rather than changing what works (open–closed); prefer composition over inheritance; keep interfaces small and specific.",
        kinds: &["app", "website", "own"],
    },
    Practice {
        id: "ddd",
        label: "Domain-driven design",
        guidance: "Model the problem's own words as the code's types (entities, value objects, aggregates); keep that model free of framework, storage and UI details, with one repository or service per aggregate.",
        kinds: &["app", "own"],
    },
    Practice {
        id: "clean-architecture",
        label: "Layered (clean) architecture",
        guidance: "Split the code into layers — interface, application, domain, infrastructure — with dependencies pointing inward only; the domain layer knows nothing about frameworks, databases or the UI.",
        kinds: &["app", "website", "own"],
    },
    Practice {
        id: "mvvm",
        label: "MVVM",
        guidance: "Separate each view from its logic behind a view model that exposes state and commands; the view binds to the view model and holds no business logic.",
        kinds: &["app", "own"],
    },
    Practice {
        id: "component-based",
        label: "Component-based UI",
        guidance: "Build the interface from small reusable components with clear inputs and no hidden global state; each component renders the same output for the same inputs.",
        kinds: &["website", "app", "game"],
    },
    Practice {
        id: "ecs",
        label: "Entity–component–system",
        guidance: "Structure the game as entities (ids) carrying components (pure data) processed by systems (pure logic): no behaviour inside components, and each system runs over the components it needs.",
        kinds: &["game"],
    },
    Practice {
        id: "error-handling",
        label: "Handle errors in the open",
        guidance: "Never ignore a failure: return it, log it with context, or show it to the person. Don't panic or silently swallow errors, and don't leave failure paths as TODOs.",
        kinds: &["app", "website", "own"],
    },
];

/// The practice with this id, if it exists.
pub fn by_id(id: &str) -> Option<&'static Practice> {
    PRACTICES.iter().find(|p| p.id == id)
}

/// The practices that fit `kind` (one of `website`, `app`, `game`, `own`); [`ANY`] in a
/// practice's list fits every kind.
pub fn for_kind(kind: &str) -> Vec<&'static Practice> {
    PRACTICES.iter().filter(|p| p.kinds.contains(&ANY) || p.kinds.contains(&kind)).collect()
}

/// Whether `ids` are all known practices; the unknown ones, if any.
pub fn unknown_ids(ids: &[String]) -> Vec<&str> {
    ids.iter().map(String::as_str).filter(|id| by_id(id).is_none()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique_and_every_id_resolves() {
        let mut ids: Vec<_> = PRACTICES.iter().map(|p| p.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), PRACTICES.len(), "duplicate practice ids");
        for p in PRACTICES {
            assert_eq!(by_id(p.id), Some(p));
            assert!(!p.label.is_empty() && !p.guidance.is_empty() && !p.kinds.is_empty());
        }
    }

    #[test]
    fn kinds_filter_as_the_labels_say() {
        // Architecture-heavy practices stay off games.
        for id in ["solid", "ddd", "mvvm", "clean-architecture"] {
            assert!(!for_kind("game").iter().any(|p| p.id == id), "{id} is offered for games");
        }
        assert!(for_kind("game").iter().any(|p| p.id == "ecs"), "ECS is a game practice");
        assert!(for_kind("app").iter().any(|p| p.id == "solid"));
        // The practices meant for everything fit every kind — including the anti-giant-switch one,
        // which is what keeps a working build maintainable.
        for kind in ["website", "app", "game", "own"] {
            assert!(for_kind(kind).iter().any(|p| p.id == "tests-first"), "{kind}");
            assert!(for_kind(kind).iter().any(|p| p.id == "no-giant-switch"), "{kind}");
            assert!(for_kind(kind).iter().any(|p| p.id == "state-machine"), "{kind}");
        }
        assert_eq!(unknown_ids(&["solid".to_string(), "nope".to_string()]), ["nope"]);
    }
}
