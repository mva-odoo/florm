//! The strip of tabs of the editor (or of one pane): tabs, groups, too many tabs, their menu.

use super::*;

impl App {
    /// Tab strip drawn above the editor area only (not above the sidebar).
    /// Tab strip: every tab (`pane == None`, with the history / split / settings tabs) or those of one panel.
    /// Returns the rectangle of the tab shown, where the editor's card leaves its top border open.
    pub(in crate::app) fn tabs_strip(&mut self, ui: &mut egui::Ui, pane: Option<u8>) -> Option<egui::Rect> {
        // on the bars' color: the tab shown, on the editor's white, stands out of it
        let mut tc = self.hl.tab_colors();
        tc.bar = self.hl.surfaces().bar;
        let (mut activate, mut close) = (None, None);
        let (mut drag_start, mut menu_act) = (None, None);
        // a new text tab (a double click on the empty part of the strip)
        let mut new_text = false;
        let is_split = self.is_split();
        let mut counts = [0usize; 2];
        for d in &self.docs {
            counts[(d.pane as usize).min(1)] += 1;
        }
        let mut scrolled = None;
        let mut claude_act = None;
        let mut merge = false;
        let mut shown_rect = None;
        let mut strip = (egui::Rect::NOTHING, Vec::new());
        let panel_id = egui::Id::unique("tabs").with(pane);
        // on the window's background, above the editor's card (its border runs under the tabs)
        egui::Panel::top(panel_id).exact_size(TAB_STRIP_H).show_separator_line(false).frame(egui::Frame::NONE.fill(tc.bar)).show(ui, |ui| {
            let bar = ui.max_rect();
            strip.0 = bar;
            // as in Zed: a line under the strip but not under the active tab, which opens onto
            // the path and the text (the other tabs draw it again over their fill)
            ui.painter().hline(bar.x_range(), bar.bottom() - 0.5, egui::Stroke::new(1.0_f32, tc.border));
            // its empty part, under everything put on the strip after it (⇲, ‹ ›, the tabs: it took
            // their clicks when made after them)
            let empty = ui.interact(bar, panel_id.with("empty"), egui::Sense::click());
            let mut scroll = bar;
            // a file Claude changed: said at the right, ‹ › to the others, ↺ to undo
            if pane.is_none_or(|p| p == 0) {
                if let Some(a) = self.claude_file_bar(ui, &mut scroll, &tc) {
                    claude_act = Some(a);
                }
            }
            // the second panel: ⇲ at the right merges the panels again (else only in the menu of a tab)
            if pane == Some(1) {
                let r = egui::Rect::from_min_max(egui::pos2(scroll.max.x - 32.0, bar.min.y), egui::pos2(scroll.max.x, bar.max.y));
                scroll.max.x -= 32.0;
                let b = egui::Button::new(RichText::new("⇲").color(ui.visuals().weak_text_color())).frame(false);
                merge = ui.put(r, b).on_hover_text(t!("Fusionner les panneaux : tous les onglets reviennent dans un seul", "Merge the panes: all the tabs come back into one")).clicked();
            }
            // too many tabs for the strip: ‹ › at the left, and the list of all of them in the ▾ menu
            let (over_id, offset_id) = (panel_id.with("over"), panel_id.with("offset"));
            let over = ui.ctx().data(|d| d.get_temp::<bool>(over_id)).unwrap_or(false);
            let (offset, width) = ui.ctx().data(|d| d.get_temp::<(f32, f32)>(offset_id)).unwrap_or((0.0, 0.0));
            // a double click on its empty part: a new text tab (Ctrl+N); not on ‹ › (two quick
            // clicks to go through the tabs opened an empty file)
            let on_arrows = over && empty.interact_pointer_pos().is_some_and(|p| p.x < scroll.min.x + ARROWS_W);
            if empty.double_clicked() && !on_arrows && empty.interact_pointer_pos().is_some_and(|p| p.x < scroll.max.x) {
                new_text = true;
            }
            const ARROWS_W: f32 = 50.0;
            let arrows = over.then(|| {
                let r = egui::Rect::from_min_max(egui::pos2(scroll.min.x, bar.min.y), egui::pos2(scroll.min.x + ARROWS_W, bar.max.y));
                scroll.min.x += ARROWS_W;
                r
            });
            // a line between ‹ › and the first tab, as between two tabs
            if over {
                ui.painter().vline(scroll.min.x - 0.5, bar.y_range(), egui::Stroke::new(1.0_f32, tc.border));
            }
            let mut goto: Option<f32> = None;
            // the wheel moves the strip sideways
            if over && ui.rect_contains_pointer(scroll) {
                let d = ui.input(|i| i.smooth_scroll_delta);
                if d.y != 0.0 && d.x == 0.0 {
                    goto = Some(offset - d.y);
                }
            }
            if let Some(r) = arrows {
                ui.scope_builder(egui::UiBuilder::new().max_rect(r), |ui| {
                    ui.horizontal_centered(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        let page = (width * 0.75).max(120.0);
                        if crate::icons::icon_button(ui, crate::icons::Glyph::Left, t!("Onglets à gauche", "Tabs on the left")).clicked() {
                            goto = Some(offset - page);
                        }
                        if crate::icons::icon_button(ui, crate::icons::Glyph::Right, t!("Onglets à droite", "Tabs on the right")).clicked() {
                            goto = Some(offset + page);
                        }
                    });
                });
            }
            ui.scope_builder(egui::UiBuilder::new().max_rect(scroll), |ui| {
            let mut area = egui::ScrollArea::horizontal()
                .id_salt(panel_id.with("scroll"))
                .scroll_source(egui::scroll_area::ScrollSource { drag: egui::scroll_area::DragScroll::Never, ..Default::default() })
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
            if let Some(x) = goto {
                area = area.horizontal_scroll_offset(x.max(0.0));
            }
            let out = area
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        // a small gap between the tabs; the first one starts after the card's rounded corner
                        // side by side, as in Zed
                        ui.spacing_mut().item_spacing.x = 0.0;
                        for (i, d) in self.docs.iter().enumerate() {
                            if pane.is_some_and(|p| p != d.pane) || self.is_icon_view(d.view) {
                                continue;
                            }
                            let shown = match pane {
                                Some(p) if p != self.panes.focused => self.panes.active[p as usize] == Some(d.uid),
                                _ => i == self.active,
                            };
                            let active = shown;
                            let error = d.diagnostics.iter().any(|g| g.severity == Severity::Error);
                            // a Claude conversation: working, or finished and not seen yet
                            let tint = if error { Some(err()) } else { self.claude_tab_tint(d.uid) };
                            let (icon, title) = doc_tab(d);
                            let flash = if error { None } else { self.claude_tab_flash(d.uid) };
                            let errors = d.diagnostics.iter().filter(|g| g.severity == Severity::Error).count();
                            // two open files of the same name: their folder after the title
                            let hint = d.path.as_deref().filter(|p| same_name(&self.docs, p)).and_then(|p| p.parent()?.file_name()).map(|f| format!("…/{}", f.to_string_lossy()));
                            let (body, closed) = tab_widget(ui, &title, icon, d.is_dirty(), active, tint, flash, hint.as_deref(), errors, &tc);
                            if tint.is_some() && !error {
                                let tip = if self.claude_tab_tint(d.uid) == Some(ok()) { t!("Claude a fini", "Claude is done") } else { t!("Claude travaille…", "Claude is working…") };
                                let _ = body.clone().on_hover_text(tip);
                            }
                            strip.1.push((body.rect, i));
                            if active {
                                shown_rect = Some(body.rect);
                            }
                            if body.drag_started() {
                                drag_start = Some(i);
                            }
                            if closed || body.middle_clicked() {
                                close = Some(i);
                            } else if body.clicked() {
                                activate = Some(i);
                            }
                            if i == self.active && self.panes.tab_scrolled != Some(i) {
                                body.scroll_to_me(None);
                                scrolled = Some(i);
                            }
                            let alone = counts[(d.pane as usize).min(1)] == 1;
                            body.context_menu(|ui| tab_menu(ui, i, d, is_split, alone, &mut menu_act));
                            if let Some(p) = &d.path {
                                body.on_hover_text(p.display().to_string());
                            } else if title.len() > 24 {
                                // its title may be cut: whole on hover
                                body.on_hover_text(title);
                            }
                        }
                    });
                });
            let width = out.inner_rect.width();
            // with the arrows shown, the strip is narrower: they stay until the tabs fit without them
            let needs = out.content_size.x > width + if over { ARROWS_W } else { 1.0 };
            ui.ctx().data_mut(|d| {
                d.insert_temp(over_id, needs);
                d.insert_temp(offset_id, (out.state.clamped_offset().x, width));
            });
            if needs != over {
                ui.ctx().request_repaint();
            }
            });
        });
        self.panes.drop_zones.strips.push((pane.unwrap_or(0), strip.0, strip.1));
        if scrolled.is_some() {
            self.panes.tab_scrolled = scrolled;
        }
        if let Some(i) = drag_start {
            self.panes.tab_drag = Some(i);
        }
        if let Some(i) = activate {
            self.activate_tab(i);
        }
        if let Some(i) = close {
            self.close_tab(i, false);
        }
        if let Some(a) = claude_act {
            self.claude_file_act(a);
        }
        if new_text {
            self.pending.push(Cmd::NewFile);
        }
        if merge {
            self.unsplit();
        }
        match menu_act {
            Some(TabAct::Split(i, dir)) => self.split_tab(i, Some(dir)),
            Some(TabAct::MoveOther(i)) => self.split_tab(i, None),
            Some(TabAct::Unsplit) => self.unsplit(),
            Some(TabAct::Flip) => {
                self.panes.split_dir = if self.panes.split_dir == SplitDir::Right { SplitDir::Down } else { SplitDir::Right };
            }
            Some(TabAct::Close(i)) => self.close_tab(i, false),
            Some(TabAct::CloseOthers(i)) => {
                let (uid, p) = (self.docs[i].uid, self.docs[i].pane);
                let before = self.docs.len();
                for j in (0..self.docs.len()).rev() {
                    let d = &self.docs[j];
                    if d.uid != uid && d.pane == p && !d.is_dirty() {
                        self.close_tab(j, true);
                    }
                }
                self.active = self.docs.iter().position(|d| d.uid == uid).unwrap_or(0);
                self.panes.tab_scrolled = None;
                let kept = self.docs.iter().filter(|d| d.pane == p && d.uid != uid).count();
                let closed = before - self.docs.len();
                self.set_status(if kept > 0 {
                    tf!("{closed} onglet(s) fermé(s), {kept} non enregistré(s) gardé(s)", "{closed} tab(s) closed, {kept} unsaved kept")
                } else {
                    tf!("{closed} onglet(s) fermé(s)", "{closed} tab(s) closed")
                });
            }
            Some(TabAct::CopyPath(t)) => {
                ui.ctx().copy_text(t.clone());
                self.set_status(tf!("Copié : {t}", "Copied: {t}"));
            }
            Some(TabAct::Reveal(p)) => self.reveal(&p),
            Some(TabAct::Cmd(i, cmd)) => {
                self.activate_tab(i);
                self.pending.push(cmd);
            }
            Some(TabAct::Locate(i)) => {
                self.activate_tab(i);
                if let Some(p) = self.docs.get(i).and_then(|d| d.path.clone()) {
                    self.reveal_in_tree(&p);
                }
            }
            None => {}
        }
        shown_rect
    }
}

/// Another open tab shows a file of the same name as `path`.
fn same_name(docs: &[Document], path: &Path) -> bool {
    let name = path.file_name();
    docs.iter().filter_map(|d| d.path.as_deref()).any(|p| p != path && p.file_name() == name)
}
