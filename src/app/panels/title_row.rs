//! The bar at the top of the window, over its whole width: the F of the menus, the project and its
//! branch, the views by their icon (the files, Claude, Git, the pull requests, the search), then
//! the preferences and the window's buttons. Dragging its empty part moves the window.

use super::*;
use crate::document::View;

/// Height of the bar.
pub(in crate::app) const TITLE_ROW_H: f32 = 38.0;

/// A view of the bar: its icon, a count or a dot by it.
struct ViewItem {
    icon: icons::ViewIcon,
    /// None: the files (the editor, whatever tab of text is shown).
    view: Option<View>,
    cmd: Cmd,
    tip: String,
    count: Option<String>,
    dot: Option<Color32>,
    ext: Option<super::super::extensions::view::ViewEntry>,
}

enum TitleAct {
    /// Back to the text, from the view shown.
    Files,
    Cmd(Cmd),
    /// A screen of an extension (its index among the views).
    Ext(usize),
    Tree(TreeAction),
}

impl App {
    pub(in crate::app) fn title_row(&mut self, ui: &mut egui::Ui) {
        let tc = self.hl.tab_colors();
        let mut act = None;
        let items = self.title_views();
        let shown_view = self.docs.get(self.active).map(|d| d.view).filter(|v| self.is_icon_view(*v));
        let projects: Vec<(String, PathBuf)> = self.projects.iter().filter(|p| crate::stat_cache::is_dir(&p.path)).map(|p| (p.name.clone(), p.path.clone())).collect();
        egui::Panel::top("title_row").exact_size(TITLE_ROW_H).show_separator_line(false).frame(egui::Frame::NONE.fill(tc.bar)).show(ui, |ui| {
            let bar = ui.max_rect();
            ui.visuals_mut().panel_fill = tc.bar;
            let maximized = ui.ctx().input(|i| i.viewport().maximized.unwrap_or(false));
            let controls = self.own_title_bar().then(crate::os::window_controls).filter(|c| *c != crate::os::Controls::None);
            let mut row = bar;
            if let Some(c) = controls {
                // the empty part moves the window, as a title bar does
                let drag = ui.interact(bar, egui::Id::unique("title_row_drag"), Sense::click_and_drag());
                crate::app::title_bar::drag_window(ui.ctx(), &drag, maximized);
                crate::app::title_bar::strip_buttons(ui, bar, c, maximized);
                match c {
                    crate::os::Controls::Mac => row.min.x += crate::app::title_bar::MAC_BUTTONS_W,
                    _ => row.max.x -= crate::app::title_bar::WINDOW_BUTTONS_W,
                }
            }
            row.min.x += 8.0;
            row.max.x -= 6.0;
            ui.scope_builder(egui::UiBuilder::new().max_rect(row), |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    self.menu_logo(ui);
                    ui.add_space(4.0);
                    // the project (a click switches); no branch: a folder holds several repositories
                    if let Some(tree) = self.tree.as_mut() {
                        ui.scope(|ui| {
                            ui.set_max_width(220.0);
                            if let Some(a) = sidebar::header(ui, tree, &projects) {
                                act = Some(TitleAct::Tree(a));
                            }
                        });
                    }
                    // the views in the middle of the window (after the project when it is too narrow)
                    let widths = VIEW_W * items.len() as f32 + 2.0 * items.len().saturating_sub(1) as f32;
                    let start = bar.center().x - widths / 2.0;
                    ui.add_space((start - ui.cursor().min.x).max(24.0));
                    for (k, it) in items.iter().enumerate() {
                        let on = it.view == shown_view;
                        let r = view_button(ui, it, on, &tc).on_hover_text(&it.tip);
                        if r.clicked() {
                            act = Some(match (it.view, on) {
                                (None, _) => TitleAct::Files,
                                (Some(_), true) => TitleAct::Files,
                                (Some(_), false) if it.ext.is_some() => TitleAct::Ext(k),
                                (Some(_), false) => TitleAct::Cmd(it.cmd),
                            });
                        }
                    }
                    // at the right: the update when there is one, the preferences
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let on = shown_view == Some(View::Settings);
                        let (rect, r) = ui.allocate_exact_size(egui::vec2(30.0, 26.0), Sense::click());
                        paint_back(ui, rect, on, r.hovered(), &tc);
                        icons::paint_view(ui.painter(), rect.center(), icons::ViewIcon::Settings, if on { tc.text_active } else { tc.text_inactive });
                        let k = self.keymap.label(Cmd::OpenSettings);
                        let tip = if k.is_empty() { t!("Préférences", "Preferences").to_string() } else { format!("{} ({k})", t!("Préférences", "Preferences")) };
                        let r = r.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip);
                        if r.clicked() {
                            act = Some(if on { TitleAct::Files } else { TitleAct::Cmd(Cmd::OpenSettings) });
                        }
                        // its right click: straight to the languages and the extensions
                        r.context_menu(|ui| {
                            for (label, cmd) in [
                                (t!("Préférences", "Preferences"), Cmd::OpenSettings),
                                (t!("Langages : outils et tree-sitter…", "Languages: tools and tree-sitter…"), Cmd::ShowLanguages),
                                (t!("Extensions et catalogue…", "Extensions and catalogue…"), Cmd::ShowExtensions),
                            ] {
                                if ui.button(label).clicked() {
                                    act = Some(TitleAct::Cmd(cmd));
                                    ui.close();
                                }
                            }
                            // the version of Florm, here rather than always in sight
                            ui.separator();
                            let v = tf!("Florm {} · rechercher une mise à jour", "Florm {} · check for an update", crate::update::current());
                            if ui.button(v).clicked() {
                                act = Some(TitleAct::Cmd(Cmd::CheckUpdate));
                                ui.close();
                            }
                        });
                        // the search, by the preferences: a tool, not a place as the views
                        let on = shown_view == Some(View::Search);
                        let (rect, r) = ui.allocate_exact_size(egui::vec2(30.0, 26.0), Sense::click());
                        paint_back(ui, rect, on, r.hovered(), &tc);
                        icons::paint_view(ui.painter(), rect.center(), icons::ViewIcon::Search, if on || r.hovered() { tc.text_active } else { tc.text_inactive });
                        let k = self.keymap.label(Cmd::FindInFiles);
                        let label = t!("Rechercher dans les fichiers", "Find in files");
                        let tip = if k.is_empty() { label.to_string() } else { format!("{label} ({k})") };
                        if r.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip).clicked() {
                            act = Some(if on { TitleAct::Files } else { TitleAct::Cmd(Cmd::FindInFiles) });
                        }
                        if self.upd.found.is_some() {
                            self.update_badge(ui);
                        }
                    });
                });
            });
        });
        match act {
            Some(TitleAct::Files) => self.show_files(),
            Some(TitleAct::Cmd(c)) => self.pending.push(c),
            Some(TitleAct::Ext(k)) => {
                if let Some(e) = items.into_iter().nth(k).and_then(|it| it.ext) {
                    self.ext_view_open(&e);
                }
            }
            Some(TitleAct::Tree(a)) => self.tree_action(&ui.ctx().clone(), a),
            None => {}
        }
    }

    /// The views of the bar, those turned on, then the screens of the extensions put at the top.
    fn title_views(&self) -> Vec<ViewItem> {
        use crate::features::{on, Feature};
        let tip = |label: &str, cmd: Cmd| {
            let keys = self.keymap.label(cmd);
            if keys.is_empty() { label.to_string() } else { format!("{label} ({keys})") }
        };
        let mut v = vec![ViewItem {
            icon: icons::ViewIcon::Files,
            view: None,
            cmd: Cmd::NewFile,
            tip: t!("Les fichiers ouverts", "The open files").to_string(),
            count: None,
            dot: None,
            ext: None,
        }];
        if on(Feature::Claude) {
            // at work or done (not seen yet): a dot of its color
            let dot = self.docs.iter().find(|d| d.view == View::Claude).and_then(|d| self.claude_tab_tint(d.uid));
            let mut t = tip("Claude", Cmd::Claude);
            t.push_str(if self.settings.claude_sandbox { t!(" — bac à sable", " — sandbox") } else { t!(" — sans bac à sable", " — no sandbox") });
            v.push(ViewItem { icon: icons::ViewIcon::Claude, view: Some(View::Claude), cmd: Cmd::Claude, tip: t, count: None, dot, ext: None });
        }
        if on(Feature::Git) {
            let n = self.git.status.as_ref().map_or(0, |s| s.entries.len());
            let count = (n > 0).then(|| n.to_string());
            let mut t = tip("Git", Cmd::ShowGit);
            if n > 0 {
                t.push_str(&tf!(" — {n} fichiers changés", " — {n} changed files"));
            }
            v.push(ViewItem { icon: icons::ViewIcon::Git, view: Some(View::Git), cmd: Cmd::ShowGit, tip: t, count, dot: None, ext: None });
        }
        if on(Feature::GitHub) {
            v.push(ViewItem {
                icon: icons::ViewIcon::PullRequests,
                view: Some(View::PullRequests),
                cmd: Cmd::PullRequests,
                tip: tip(t!("Pull requests (GitHub)", "Pull requests (GitHub)"), Cmd::PullRequests),
                count: None,
                dot: None,
                ext: None,
            });
        }
        for e in self.ext_view_entries(super::super::extensions::Place::Top) {
            let view = View::Ext(e.key);
            v.push(ViewItem { icon: icons::ViewIcon::Glyph(e.glyph), view: Some(view), cmd: Cmd::OpenSettings, tip: e.title.clone(), count: None, dot: None, ext: Some(e) });
        }
        v
    }
}

/// The background of an item of the bar: the editor's when it is shown, a shade on hover.
fn paint_back(ui: &egui::Ui, rect: egui::Rect, on: bool, hovered: bool, tc: &crate::highlight::TabColors) {
    let fill = if on {
        tc.active
    } else if hovered {
        tc.close_hover
    } else {
        return;
    };
    ui.painter().rect_filled(rect, 6.0, fill);
}

/// The width of `view_button`: its icon alone (its name is in its tooltip), as in Zed.
const VIEW_W: f32 = 34.0;

/// A view: its icon, a count or a dot at its top right; the one shown in the text's color, a line
/// of the accent under it.
fn view_button(ui: &mut egui::Ui, it: &ViewItem, on: bool, tc: &crate::highlight::TabColors) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(VIEW_W, 28.0), Sense::click());
    let color = if on || resp.hovered() { tc.text_active } else { tc.text_inactive };
    let p = ui.painter();
    if resp.hovered() && !on {
        p.rect_filled(rect, 6.0, tc.close_hover);
    }
    let c = rect.center();
    match it.icon {
        // Claude in its color when shown, grey as the others when not
        icons::ViewIcon::Claude if !on => icons::paint_claude(p, c, color),
        icon => icons::paint_view(p, c, icon, color),
    }
    if on {
        let y = c.y + TITLE_ROW_H / 2.0 - 1.0;
        p.line_segment([egui::pos2(c.x - 9.0, y), egui::pos2(c.x + 9.0, y)], egui::Stroke::new(2.0_f32, tc.accent));
    }
    let corner = egui::pos2(c.x + 8.0, c.y - 6.0);
    if let Some(n) = &it.count {
        p.text(corner, egui::Align2::LEFT_CENTER, n, egui::FontId::proportional(10.0), tc.text_inactive);
    } else if let Some(d) = it.dot {
        p.circle_filled(corner + egui::vec2(1.0, 0.0), 3.0, d);
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}
