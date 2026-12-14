//! Settings keeps its columns where they are when the language changes (#2857): the dialog, the
//! page and the column the controls start in are sized by the layout, not by translated text.
//! The catalog is global, so the languages are visited in one test of its own.

use craft_anything_engine::Mode;
use craft_anything_ui_egui::{CraftApp, demo, i18n, settings_ui, theme};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

/// Points a rect may move between languages before it counts as a change of width.
const TOLERANCE: f32 = 0.5;

fn harness(size: egui::Vec2, lang: &str) -> Harness<'static, CraftApp> {
    let mut app = demo::app(demo::engine(Mode::Beginner, true));
    app.settings.language = lang.into();
    app.state.settings_open = true;
    i18n::set_language(lang);
    let mut first = true;
    let mut h = Harness::builder().with_size(size).with_max_steps(64).build_ui_state(
        move |ui, app| {
            if first {
                CraftApp::setup_context(ui.ctx());
                first = false;
                // Font definitions bind at the start of the next pass.
                return;
            }
            theme::apply(ui.ctx(), app.theme_kind());
            settings_ui::show(app, ui.ctx());
        },
        app,
    );
    h.run_steps(6);
    h
}

/// The dialog, and the drop-downs of the General page (Language among them), in page order.
fn layout(h: &Harness<'_, CraftApp>) -> (egui::Rect, Vec<egui::Rect>) {
    let modal = h.ctx.memory(|m| m.area_rect(egui::Id::unique("settings-window"))).expect("Settings area");
    let combos = h.query_all_by_role(egui::accesskit::Role::ComboBox).map(|n| n.rect()).collect();
    (modal, combos)
}

fn moved(a: egui::Rect, b: egui::Rect) -> bool {
    (a.left() - b.left()).abs() > TOLERANCE || (a.width() - b.width()).abs() > TOLERANCE
}

#[test]
fn settings_columns_keep_their_width_in_every_language() {
    let mut failures = Vec::new();
    // English, German, Russian, Japanese and Thai named in the report, then every other catalog.
    let mut langs = vec!["en", "de", "ru", "ja", "th"];
    langs.extend(i18n::LANGUAGES.iter().map(|l| l.code).filter(|c| !["en", "de", "ru", "ja", "th"].contains(c)));
    for (name, size) in [("desktop", egui::vec2(1440.0, 900.0)), ("normal", egui::vec2(900.0, 600.0))] {
        let (modal_en, combos_en) = layout(&harness(size, "en"));
        assert!(combos_en.len() >= 2, "{name}: expected the General page's drop-downs, found {combos_en:?}");
        for lang in &langs {
            let (modal, combos) = layout(&harness(size, lang));
            if moved(modal, modal_en) {
                failures.push(format!("{name}/{lang}: dialog {modal:?}, English {modal_en:?}"));
            }
            if combos.len() != combos_en.len() {
                failures.push(format!("{name}/{lang}: {} drop-downs, English has {}", combos.len(), combos_en.len()));
            }
            for (i, (rect, english)) in combos.iter().zip(&combos_en).enumerate() {
                if moved(*rect, *english) {
                    failures.push(format!("{name}/{lang}: drop-down {i} at {rect:?}, English {english:?}"));
                }
            }
        }
    }
    i18n::set_language("en");
    assert!(failures.is_empty(), "Settings' columns follow the language:\n{}", failures.join("\n"));
}
