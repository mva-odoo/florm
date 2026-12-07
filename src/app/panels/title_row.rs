//! The bar at the top of the window, over its whole width: the F of the menus, the project and its
//! branch, the views by their name (the files, Claude, Git, the pull requests, the search), then
//! the preferences and the window's buttons. Dragging its empty part moves the window.

use super::*;
use crate::document::View;

/// Height of the bar.
pub(in crate::app) const TITLE_ROW_H: f32 = 38.0;

/// A view of the bar: its icon, its name, a count or a dot after it.
struct ViewItem {
    icon: icons::ViewIcon,
    label: &'static str,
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
        let edge = self.hl.edge();
        let mut act = None;
        let items = self.title_views();
        let shown_view = self.docs.get(self.active).map(|d| d.view).filter(|v| self.is_icon_view(*v));
        let projects: Vec<(String, PathBuf)> = self.projects.iter().filter(|p| crate::stat_cache::is_dir(&p.path)).map(|p| (p.name.clone(), p.path.clone())).collect();
        egui::Panel::top("title_row").exact_size(TITLE_ROW_H).show_separator_line(false).frame(egui::Frame::NONE.fill(tc.bar)).show(ui, |ui| {
            let bar = ui.max_rect();
            ui.painter().hline(bar.x_range(), bar.bottom() - 0.5, egui::Stroke::new(1.0_f32, edge));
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
                    let widths: f32 = items.iter().map(|it| view_width(ui, it)).sum::<f32>() + 2.0 * items.len().saturating_sub(1) as f32;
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
                        });
                        // the version of Florm, at the left of the preferences: a click looks for an update
                        ui.add_space(4.0);
                        let v = ui.add(egui::Label::new(RichText::new(crate::update::current()).size(12.0).color(tc.text_inactive)).selectable(false).sense(Sense::click()));
                        if v.hovered() {
                            ui.painter().rect_filled(v.rect.expand2(egui::vec2(4.0, 2.0)), 4.0, ui.visuals().widgets.hovered.weak_bg_fill);
                            ui.painter().text(v.rect.left_center(), egui::Align2::LEFT_CENTER, crate::update::current(), egui::FontId::proportional(12.0), ui.visuals().text_color());
                        }
                        if v.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(t!("Rechercher une mise à jour", "Check for an update")).clicked() {
                            act = Some(TitleAct::Cmd(Cmd::CheckUpdate));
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
            label: t!("Fichiers", "Files"),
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
            v.push(ViewItem { icon: icons::ViewIcon::Claude, label: "Claude", view: Some(View::Claude), cmd: Cmd::Claude, tip: t, count: None, dot, ext: None });
        }
        if on(Feature::Git) {
            let n = self.git.status.as_ref().map_or(0, |s| s.entries.len());
            let count = (n > 0).then(|| n.to_string());
            let mut t = tip("Git", Cmd::ShowGit);
            if n > 0 {
                t.push_str(&tf!(" — {n} fichiers changés", " — {n} changed files"));
            }
            v.push(ViewItem { icon: icons::ViewIcon::Git, label: "Git", view: Some(View::Git), cmd: Cmd::ShowGit, tip: t, count, dot: None, ext: None });
        }
        if on(Feature::GitHub) {
            v.push(ViewItem {
                icon: icons::ViewIcon::PullRequests,
                label: t!("Pull requests", "Pull requests"),
                view: Some(View::PullRequests),
                cmd: Cmd::PullRequests,
                tip: tip(t!("Pull requests (GitHub)", "Pull requests (GitHub)"), Cmd::PullRequests),
                count: None,
                dot: None,
                ext: None,
            });
        }
        v.push(ViewItem {
            icon: icons::ViewIcon::Search,
            label: t!("Recherche", "Search"),
            view: Some(View::Search),
            cmd: Cmd::FindInFiles,
            tip: tip(t!("Rechercher dans les fichiers", "Find in files"), Cmd::FindInFiles),
            count: None,
            dot: None,
            ext: None,
        });
        for e in self.ext_view_entries(super::super::extensions::Place::Top) {
            let view = View::Ext(e.key);
            v.push(ViewItem { icon: icons::ViewIcon::Glyph(e.glyph), label: "", view: Some(view), cmd: Cmd::OpenSettings, tip: e.title.clone(), count: None, dot: None, ext: Some(e) });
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

/// The width of `view_button` for `it`.
fn view_width(ui: &egui::Ui, it: &ViewItem) -> f32 {
    let label = ui.fonts_mut(|f| f.layout_no_wrap(it.label.to_string(), egui::FontId::proportional(13.0), Color32::WHITE)).size().x;
    let mut w = 10.0 + 16.0 + if it.label.is_empty() { 0.0 } else { 6.0 } + label + 10.0;
    if let Some(c) = &it.count {
        w += ui.fonts_mut(|f| f.layout_no_wrap(c.clone(), egui::FontId::proportional(11.0), Color32::WHITE)).size().x + 5.0;
    }
    if it.dot.is_some() {
        w += 12.0;
    }
    w.round()
}

/// A view: its icon and its name, its count or its dot; on the editor's background when shown.
fn view_button(ui: &mut egui::Ui, it: &ViewItem, on: bool, tc: &crate::highlight::TabColors) -> egui::Response {
    let color = if on { tc.text_active } else { tc.text_inactive };
    let font = egui::FontId::proportional(13.0);
    let small = egui::FontId::proportional(11.0);
    let label = ui.fonts_mut(|f| f.layout_no_wrap(it.label.to_string(), font.clone(), color));
    let count = it.count.as_ref().map(|c| ui.fonts_mut(|f| f.layout_no_wrap(c.clone(), small.clone(), tc.text_inactive)));
    let (pad, icon_w, gap) = (10.0, 16.0, if it.label.is_empty() { 0.0 } else { 6.0 });
    let mut w = pad + icon_w + gap + label.size().x + pad;
    if let Some(c) = &count {
        w += c.size().x + 5.0;
    }
    if it.dot.is_some() {
        w += 12.0;
    }
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w.round(), 26.0), Sense::click());
    paint_back(ui, rect, on, resp.hovered(), tc);
    let p = ui.painter();
    let mut x = rect.left() + pad;
    icons::paint_view(p, egui::pos2(x + icon_w / 2.0, rect.center().y), it.icon, color);
    x += icon_w + gap;
    let ty = (rect.center().y - label.size().y / 2.0).round();
    let lw = label.size().x;
    p.galley(egui::pos2(x.round(), ty), label, color);
    x += lw;
    if let Some(c) = count {
        x += 5.0;
        let cy = (rect.center().y - c.size().y / 2.0 + 1.0).round();
        let cw = c.size().x;
        p.galley(egui::pos2(x.round(), cy), c, tc.text_inactive);
        x += cw;
    }
    if let Some(d) = it.dot {
        p.circle_filled(egui::pos2(x + 7.0, rect.center().y), 3.5, d);
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}
