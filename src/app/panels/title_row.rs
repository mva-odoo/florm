//! The bar at the top of the window, over its whole width: the F of the menus and the project, the
//! search in the files, the views by their icon (the files, Claude, Git, the pull requests), the tabs
//! of the files or what the view works with, what waits for a look, the preferences and the window's buttons. Dragging its empty part
//! moves the window.

use crate::menu::RightMenu;
use super::*;
use crate::document::View;

/// Height of the bar.
pub(in crate::app) const TITLE_ROW_H: f32 = 40.0;

/// A view of the bar: its icon, its name and what it holds on hover, a mark when it waits.
struct ViewItem {
    icon: icons::ViewIcon,
    /// None: the files (the editor, whatever tab of text is shown).
    view: Option<View>,
    cmd: Cmd,
    tip: String,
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
    /// The tabs of the files are in the bar at the top (split, each pane has its own strip).
    pub(in crate::app) fn tabs_in_title(&self) -> bool {
        !self.zen && self.files_shown() && !self.is_split()
    }

    pub(in crate::app) fn title_row(&mut self, ui: &mut egui::Ui) {
        self.review_refresh();
        let mut tc = self.hl.tab_colors();
        tc.bar = self.hl.surfaces().bar;
        let edge = self.hl.edge();
        let mut act = None;
        let items = self.title_views();
        let shown = self.docs.get(self.active).map(|d| d.view);
        let shown_view = shown.filter(|v| self.is_icon_view(*v));
        let projects: Vec<(String, PathBuf)> = self.projects.iter().filter(|p| crate::stat_cache::is_dir(&p.path)).map(|p| (p.name.clone(), p.path.clone())).collect();
        // the project takes the width of the tree under it
        let side_w = ui.ctx().data(|d| d.get_temp::<f32>(egui::Id::unique("sidebar_w"))).unwrap_or(SIDE_W).clamp(180.0, 560.0);
        egui::Panel::top("title_row").exact_size(TITLE_ROW_H).show_separator_line(false).frame(egui::Frame::NONE.fill(tc.bar)).show(ui, |ui| {
            let bar = ui.max_rect();
            let line = egui::Stroke::new(1.0_f32, edge);
            ui.painter().hline(bar.x_range(), bar.bottom() - 0.5, line);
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
            let part = |ui: &mut egui::Ui, x0: f32, x1: f32, layout: egui::Layout| {
                let r = egui::Rect::from_min_max(egui::pos2(x0, row.top()), egui::pos2(x1.max(x0), row.bottom() - 1.0));
                ui.new_child(egui::UiBuilder::new().max_rect(r).layout(layout))
            };
            let ltr = egui::Layout::left_to_right(egui::Align::Center);
            // the F of the menus, the project (a click switches)
            let left_end = (bar.left() + side_w).max(row.left() + 130.0);
            let mut left = part(ui, row.left() + 8.0, left_end - 42.0, ltr);
            left.set_clip_rect(left.max_rect());
            left.spacing_mut().item_spacing.x = 6.0;
            self.menu_logo(&mut left);
            if let Some(tree) = self.tree.as_mut() {
                if let Some(a) = sidebar::header(&mut left, tree, &projects) {
                    act = Some(TitleAct::Tree(a));
                }
            }
            // the search, above the column it takes
            let on = self.search_side && self.show_sidebar && self.files_shown();
            let rect = egui::Rect::from_center_size(egui::pos2(left_end - 24.0, row.center().y), egui::vec2(32.0, 28.0));
            let r = ui.interact(rect, egui::Id::unique("title_search"), Sense::click());
            paint_back(ui, rect, on, r.hovered(), &tc);
            icons::paint_line(ui.painter(), rect.center(), "search", 16.0, if on { tc.text_active } else { tc.text_inactive });
            let tip = format!("{} ({})", t!("Rechercher dans les fichiers", "Find in files"), self.key_hint(Cmd::FindInFiles));
            r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &tip));
            if r.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip).clicked() {
                if on {
                    self.search_side = false;
                } else {
                    self.pending.push(Cmd::FindInFiles);
                }
            }
            ui.painter().vline(left_end - 0.5, row.y_range(), line);
            // the views, by their icon
            let mut views = part(ui, left_end + 8.0, row.right(), ltr);
            views.spacing_mut().item_spacing.x = 2.0;
            for (k, it) in items.iter().enumerate() {
                let on = it.view == shown_view;
                let r = view_button(&mut views, it, on, &tc).on_hover_text(&it.tip);
                if r.clicked() {
                    act = Some(match (it.view, on) {
                        (None, _) | (Some(_), true) => TitleAct::Files,
                        (Some(_), false) if it.ext.is_some() => TitleAct::Ext(k),
                        (Some(_), false) => TitleAct::Cmd(it.cmd),
                    });
                }
            }
            let views_end = views.min_rect().right() + 8.0;
            ui.painter().vline(views_end - 0.5, row.y_range(), line);
            // at the right: what waits for a look, the update when there is one, the preferences
            let mut right = part(ui, views_end, row.right() - 8.0, egui::Layout::right_to_left(egui::Align::Center));
            right.spacing_mut().item_spacing.x = 6.0;
            {
                let ui = &mut right;
                let on = shown_view == Some(View::Settings);
                let (rect, r) = ui.allocate_exact_size(egui::vec2(32.0, 28.0), Sense::click());
                paint_back(ui, rect, on, r.hovered(), &tc);
                icons::paint_view(ui.painter(), rect.center(), icons::ViewIcon::Settings, if on { tc.text_active } else { tc.text_inactive });
                let k = self.keymap.label(Cmd::OpenSettings);
                let tip = if k.is_empty() { t!("Préférences", "Preferences").to_string() } else { format!("{} ({k})", t!("Préférences", "Preferences")) };
                let r = r.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip);
                if r.clicked() {
                    act = Some(if on { TitleAct::Files } else { TitleAct::Cmd(Cmd::OpenSettings) });
                }
                // its right click: straight to the languages and the extensions
                r.right_menu(|ui| {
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
                    ui.separator();
                    if ui.button(tf!("Florm {} · rechercher une mise à jour", "Florm {} · check for an update", crate::update::current())).clicked() {
                        act = Some(TitleAct::Cmd(Cmd::CheckUpdate));
                        ui.close();
                    }
                });
                if self.upd.found.is_some() {
                    self.update_badge(ui);
                }
                self.review_pill(ui);
            }
            let right_start = right.min_rect().left() - 8.0;
            // between them: the tabs of the files, or what the view works with
            let mut mid = part(ui, views_end, right_start, ltr);
            mid.set_clip_rect(mid.max_rect().expand2(egui::vec2(0.0, 1.0)));
            if self.tabs_in_title() {
                self.panes.drop_zones = DropZones::default();
                self.tabs_in(&mut mid, None, controls.is_some());
            } else if matches!(shown, Some(View::Git | View::Claude | View::PullRequests)) {
                let r = mid.max_rect();
                let r = egui::Rect::from_center_size(r.center(), egui::vec2(r.width() - 28.0, 28.0));
                let mut bar = mid.new_child(egui::UiBuilder::new().max_rect(r).layout(ltr));
                crate::view_bar::style(&mut bar);
                match shown {
                    Some(View::Git) => self.git_bar(&mut bar),
                    Some(View::Claude) => self.claude_bar(&mut bar),
                    _ => self.pulls_bar(&mut bar),
                }
            }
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
            tip: t!("Fichiers", "Files").to_string(),
            dot: None,
            ext: None,
        }];
        if on(Feature::Claude) {
            // it waits for an answer, or finished and not seen yet; at work: the same, neutral
            let (busy, waiting, done) = self.claude_states();
            let dot = if !waiting.is_empty() || done.is_some() { Some(self.hl.colors.accent) } else { (busy > 0).then(|| self.hl.tab_colors().text_inactive) };
            let mut t = tip("Claude", Cmd::Claude);
            t.push_str(if self.settings.claude_sandbox { t!(" — bac à sable", " — sandbox") } else { t!(" — sans bac à sable", " — no sandbox") });
            v.push(ViewItem { icon: icons::ViewIcon::Claude, view: Some(View::Claude), cmd: Cmd::Claude, tip: t, dot, ext: None });
        }
        if on(Feature::Git) {
            let n = self.git.status.as_ref().map_or(0, |s| s.entries.len());
            let mut t = tip("Git", Cmd::ShowGit);
            if n > 0 {
                t.push_str(&tf!(" — {n} fichiers changés", " — {n} changed files"));
            }
            v.push(ViewItem { icon: icons::ViewIcon::Git, view: Some(View::Git), cmd: Cmd::ShowGit, tip: t, dot: None, ext: None });
        }
        if on(Feature::GitHub) {
            v.push(ViewItem {
                icon: icons::ViewIcon::PullRequests,
                view: Some(View::PullRequests),
                cmd: Cmd::PullRequests,
                tip: tip(t!("Pull requests (GitHub)", "Pull requests (GitHub)"), Cmd::PullRequests),
                dot: None,
                ext: None,
            });
        }
        for e in self.ext_view_entries(super::super::extensions::Place::Top) {
            let view = View::Ext(e.key);
            v.push(ViewItem { icon: icons::ViewIcon::Glyph(e.glyph), view: Some(view), cmd: Cmd::OpenSettings, tip: e.title.clone(), dot: None, ext: Some(e) });
        }
        v
    }
}

/// The background of an item of the bar, shown or under the pointer.
fn paint_back(ui: &egui::Ui, rect: egui::Rect, on: bool, hovered: bool, tc: &crate::highlight::TabColors) {
    if on || hovered {
        ui.painter().rect_filled(rect, 4.0, tc.close_hover);
    }
}

/// A view: its icon, a mark in its corner when it waits.
fn view_button(ui: &mut egui::Ui, it: &ViewItem, on: bool, tc: &crate::highlight::TabColors) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(32.0, 28.0), Sense::click());
    paint_back(ui, rect, on, resp.hovered(), tc);
    icons::paint_view(ui.painter(), rect.center(), it.icon, if on { tc.text_active } else { tc.text_inactive });
    if let Some(d) = it.dot {
        icons::paint_mark(ui.painter(), egui::pos2(rect.right() - 6.0, rect.top() + 7.0), d);
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &it.tip));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}
