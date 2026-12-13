//! The Board screen: every project in columns by where it stands — a kanban of what needs the
//! person, what is waiting or in progress, and what is ready or paused. It's a view over the same
//! projects as the sidebar's list (`project_list` already reports each one's status, waiting count
//! and last activity, so headless sees the same board); opening a card opens the project.

use crate::i18n::tr;
use crate::make::{ago, project_icon, status_shown};
use crate::theme::{self, Tokens};
use crate::{CraftApp, icons, widgets};
use craft_anything_engine::workspace::Workspace;
use egui::{RichText, Sense, Ui, Vec2};

/// Columns left to right, in the order work flows through them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Column {
    NeedsYou,
    Waiting,
    InProgress,
    Ready,
    Paused,
}

pub const COLUMNS: [Column; 5] = [Column::NeedsYou, Column::Waiting, Column::InProgress, Column::Ready, Column::Paused];

impl Column {
    /// The English key the column's header is translated with.
    pub fn label(self) -> &'static str {
        match self {
            Column::NeedsYou => "Needs you",
            Column::Waiting => "Waiting",
            Column::InProgress => "In progress",
            Column::Ready => "Ready",
            Column::Paused => "Paused",
        }
    }
}

/// Which column a status label (as [`status_shown`] words it) belongs to.
pub fn column_of(label: &str) -> Column {
    match label {
        "Needs you" | "Interrupted" => Column::NeedsYou,
        "Waiting" => Column::Waiting,
        "Ready" => Column::Ready,
        "Paused" => Column::Paused,
        _ => Column::InProgress,
    }
}

/// The projects grouped into their columns; every column is present, empty ones included, so the
/// board's shape doesn't jump as projects move.
pub fn group<'a>(app: &CraftApp, t: &Tokens, projects: &[&'a Workspace]) -> Vec<(Column, Vec<&'a Workspace>)> {
    let mut out: Vec<(Column, Vec<&Workspace>)> = COLUMNS.iter().map(|c| (*c, Vec::new())).collect();
    for ws in projects {
        let (label, _, _) = status_shown(app, ws, t);
        out[column_index(column_of(label))].1.push(ws);
    }
    out
}

fn column_index(c: Column) -> usize {
    COLUMNS.iter().position(|x| *x == c).unwrap_or(0)
}

/// A column's width on the board.
const COLUMN_W: f32 = 264.0;
/// A project card's height: name, request and last-activity line.
const CARD_H: f32 = 76.0;

pub fn show(app: &mut CraftApp, ui: &mut Ui) {
    let t = Tokens::get(ui.ctx());
    ui.add_space(theme::space::XL);
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.label(theme::heading(tr("Board"), theme::TITLE));
            widgets::caption(ui, "Every project, grouped by where it stands.");
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if icons::button(ui, "refresh-cw", theme::ControlSize::Small, false, "Look for projects again").clicked() {
                app.refresh_projects();
            }
        });
    });
    ui.add_space(theme::space::LG);
    if app.projects.is_empty() {
        widgets::empty_state(ui, "sparkles", "Nothing made yet.", "What you make shows up here, grouped by where it stands.");
        return;
    }
    // A clone, so the cards can open projects (a `&mut app`) while the columns hold their rows.
    let projects: Vec<Workspace> = app.projects.clone();
    let refs: Vec<&Workspace> = projects.iter().collect();
    let columns = group(app, &t, &refs);
    egui::ScrollArea::horizontal().auto_shrink([false, false]).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = theme::space::MD;
            for (col, items) in &columns {
                column(ui, app, &t, *col, items);
            }
        });
    });
}

/// One column: a caption with the status's name and a count, then its cards.
fn column(ui: &mut Ui, app: &mut CraftApp, t: &Tokens, col: Column, items: &[&Workspace]) {
    ui.vertical(|ui| {
        ui.set_width(COLUMN_W);
        egui::Frame::new()
            .fill(theme::mix(egui::Color32::TRANSPARENT, t.raised, 0.45))
            .corner_radius(t.r_lg())
            .inner_margin(theme::pad::PANEL)
            .stroke(egui::Stroke::new(1.0, t.card_border))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    // The one new key sits as a literal here so the i18n audit sees it; the rest
                    // come from Column::label (already looked up where their statuses are shown).
                    widgets::caption(ui, if col == Column::InProgress { "In progress" } else { col.label() });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let g = ui.painter().layout_no_wrap(items.len().to_string(), theme::semibold(theme::CAPTION), t.text_faint);
                        let (r, _) = ui.allocate_exact_size(egui::vec2(g.size().x + 12.0, 20.0), Sense::hover());
                        ui.painter().rect_filled(r, r.height() / 2.0, t.field);
                        ui.painter().galley(r.center() - g.size() / 2.0, g, t.text_faint);
                    });
                });
                ui.add_space(theme::space::SM);
                if items.is_empty() {
                    ui.label(RichText::new(tr("Nothing here.")).size(theme::SMALL).color(t.text_faint));
                }
                let mut open = None;
                for ws in items {
                    if card(ui, app, t, ws) {
                        open = Some((*ws).clone());
                    }
                    ui.add_space(theme::space::XS);
                }
                if let Some(ws) = open {
                    app.open_workspace(ws);
                }
            });
    });
}

/// One project card: icon, name, status pill, the request and when it was last touched. True when
/// clicked. A 24 px-minimum target with a focus ring and its state in the accessibility tree —
/// the status is always in words too, never only the dot or colour.
fn card(ui: &mut Ui, app: &mut CraftApp, t: &Tokens, ws: &Workspace) -> bool {
    let m = &ws.manifest;
    let (label, fg, bg) = status_shown(app, ws, t);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), CARD_H), Sense::click());
    let h = widgets::hover_t(ui, &resp);
    let fill = if resp.is_pointer_button_down_on() { t.pressed } else { theme::mix(t.card, t.hover, h) };
    let stroke = if h > 0.0 { egui::Stroke::new(1.0, t.field_border) } else { egui::Stroke::new(1.0, t.card_border) };
    ui.painter().rect(rect, t.radius, fill, stroke, egui::StrokeKind::Inside);
    icons::paint(
        ui,
        egui::Rect::from_center_size(egui::pos2(rect.left() + 24.0, rect.top() + 26.0), Vec2::splat(18.0)),
        project_icon(m),
        theme::icon::LG,
        t.icon,
    );
    // The status pill on the right; the name gives way to it.
    let pill_g = ui.painter().layout_no_wrap(tr(label), theme::semibold(theme::CAPTION), fg);
    let pill_w = pill_g.size().x + 16.0;
    let pill_r = egui::Rect::from_min_size(egui::pos2(rect.right() - 10.0 - pill_w, rect.top() + 10.0), egui::vec2(pill_w, 20.0));
    ui.painter().rect_filled(pill_r, pill_r.height() / 2.0, bg);
    ui.painter().galley(pill_r.center() - pill_g.size() / 2.0, pill_g, fg);
    let text_x = rect.left() + 44.0;
    let max_w = (rect.right() - 10.0 - pill_w - text_x).max(20.0);
    let name = m.name.clone();
    let mut job = egui::text::LayoutJob::simple_singleline(name.clone(), egui::FontId::proportional(theme::BODY), t.text);
    job.wrap = egui::text::TextWrapping::truncate_at_width(max_w);
    let g = ui.painter().layout_job(job);
    ui.painter().galley(egui::pos2(text_x, rect.top() + 10.0), g, t.text);
    let req = m.request.clone();
    let mut job = egui::text::LayoutJob::simple_singleline(req, egui::FontId::proportional(theme::SMALL), t.text_dim);
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.right() - 10.0 - text_x);
    let g = ui.painter().layout_job(job);
    ui.painter().galley(egui::pos2(text_x, rect.top() + 32.0), g, t.text_dim);
    let meta = format!("{} · {}", ago(m.updated_ms), m.target.label());
    ui.painter().text(egui::pos2(text_x, rect.top() + 52.0), egui::Align2::LEFT_TOP, meta, egui::FontId::proportional(theme::CAPTION), t.text_faint);
    widgets::focus_ring(ui, &resp, rect);
    let name = format!("{name}, {}", tr(label));
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, false, &name));
    let hover = format!("{} · {}", m.request, ago(m.updated_ms));
    let r = resp.on_hover_text(hover).on_hover_cursor(egui::CursorIcon::PointingHand);
    // Right-click: rename, duplicate or delete it, as in the sidebar's list.
    r.context_menu(|ui| crate::manage::menu(app, ui, ws));
    r.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_anything_engine::workspace::{Status, TargetRef};

    /// A project with `status`, in a temp dir that stays alive for the test's duration.
    fn project(status: Status, keep: &mut Vec<tempfile::TempDir>) -> Workspace {
        let d = tempfile::tempdir().unwrap();
        let mut ws = Workspace::create(d.path(), "Snake", "A snake game", TargetRef::None).unwrap();
        ws.set_status(status, "").unwrap();
        keep.push(d);
        ws
    }

    #[test]
    fn status_labels_land_in_their_columns_in_order() {
        assert_eq!(column_of("Needs you"), Column::NeedsYou);
        assert_eq!(column_of("Interrupted"), Column::NeedsYou);
        assert_eq!(column_of("Waiting"), Column::Waiting);
        assert_eq!(column_of("New"), Column::InProgress);
        assert_eq!(column_of("Building"), Column::InProgress);
        assert_eq!(column_of("Ready"), Column::Ready);
        assert_eq!(column_of("Paused"), Column::Paused);
        assert_eq!(COLUMNS[0], Column::NeedsYou, "the person's attention comes first");
    }

    #[test]
    fn projects_group_into_columns_and_empty_columns_stay() {
        let app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        let t = Tokens::get(&egui::Context::default());
        let mut keep = Vec::new();
        // A not-running Building project shows as "Interrupted" (needs you), so New stands
        // in for the in-progress column here.
        let projects =
            [project(Status::New, &mut keep), project(Status::Ready, &mut keep), project(Status::Stopped, &mut keep), project(Status::NeedsYou, &mut keep)];
        let refs: Vec<&Workspace> = projects.iter().collect();
        let cols = group(&app, &t, &refs);
        assert_eq!(cols.len(), COLUMNS.len(), "every column is present");
        let count = |c: Column| cols.iter().find(|(col, _)| *col == c).unwrap().1.len();
        assert_eq!(count(Column::NeedsYou), 1);
        assert_eq!(count(Column::InProgress), 1);
        assert_eq!(count(Column::Ready), 1);
        assert_eq!(count(Column::Paused), 1);
        assert_eq!(count(Column::Waiting), 0, "empty column still listed");
    }

    /// The board's cards are real buttons in the accessibility tree, named with the project and
    /// its status, and clicking one opens the project.
    #[test]
    fn board_cards_are_accessible_and_open_their_project() {
        use crate::state::Screen;
        use egui_kittest::kittest::Queryable;
        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        crate::demo::fill_projects(&mut app);
        app.state.screen = Screen::Board;
        // Wide enough that every column is in view (the columns scroll horizontally).
        let mut initialized = false;
        let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(1600.0, 700.0)).build_ui_state(
            |ui, app: &mut CraftApp| {
                if !initialized {
                    // Fonts and image loaders before the first frame that draws an icon.
                    CraftApp::setup_context(ui.ctx());
                    ui.ctx().request_repaint();
                    initialized = true;
                }
                show(app, ui);
            },
            app,
        );
        h.run();
        // Every demo project's card is there, named with its status in words (a not-running
        // build shows as Interrupted, like the sidebar).
        for label in ["example.com, Interrupted", "Snake, Ready", "Notes, Needs you"] {
            h.get_by_role_and_label(egui::Role::Button, label);
        }
        // Clicking a card opens that project.
        h.get_by_role_and_label(egui::Role::Button, "Snake, Ready").click();
        h.run();
        let app = h.into_state();
        assert_eq!(app.state.screen, Screen::Project);
        assert_eq!(app.workspace.as_ref().map(|w| w.manifest.name.as_str()), Some("Snake"));
    }
}
