//! Claude beside the editor: a panel at the right of the window, its conversations as tabs, the
//! conversation under them. Showing a tab of Claude (the title bar, the palette, a click on a
//! state of the status bar…) opens this panel, the editor stays where it was.

use super::*;
use hub::ListAct;

/// What the strip of the panel asks for.
enum SideAct {
    List(ListAct),
    Hide,
    Wide(bool),
}

impl App {
    /// The tab of a conversation became the active one: shown in the panel instead, the tab
    /// shown before it comes back in the editor. The panel takes the whole screen, unless ⇲ put
    /// it at the right.
    pub(in crate::app) fn claude_side_funnel(&mut self) {
        let Some(d) = self.docs.get(self.active).filter(|d| d.view == document::View::Claude) else { return };
        self.claude_side = Some(d.uid);
        self.leave_tab(document::View::Claude);
        // nothing else open: the welcome page in the editor
        if self.docs.get(self.active).is_some_and(|d| d.view == document::View::Claude) {
            self.open_view_tab(document::View::Welcome, t!("Accueil", "Welcome").into());
        }
        if !self.claude_right {
            self.claude_wide = self.docs.get(self.active).map(|d| d.uid);
        }
    }

    /// The panel of Claude at the right of the editor, when it is open; or in the whole room of the
    /// editor (⇱): true then, nothing else to draw.
    pub(in crate::app) fn claude_side_panel(&mut self, ui: &mut egui::Ui) -> bool {
        let Some(hub) = self.claude_side else { return false };
        if !self.docs.iter().any(|d| d.uid == hub && d.view == document::View::Claude) {
            self.claude_side = None;
            return false;
        }
        // another tab shown since (a file opened from the conversation): back at the right
        let shown = self.docs.get(self.active).map(|d| d.uid);
        if self.claude_wide.is_some() && self.claude_wide != shown {
            self.claude_wide = None;
        }
        let wide = self.claude_wide.is_some();
        let mut tc = self.hl.tab_colors();
        tc.bar = self.hl.surfaces().surface;
        let bg = self.hl.colors.bg;
        let line = self.hl.edge();
        let mut act = None;
        let w = (ui.available_width() * 0.4).clamp(420.0, 640.0);
        let body = |this: &mut Self, ui: &mut egui::Ui, act: &mut Option<SideAct>| {
            let edge = ui.max_rect();
            ui.painter().vline(edge.left() + 0.5, edge.y_range(), egui::Stroke::new(1.0_f32, line));
            // its conversations as tabs, « + » for a new one, ⇱ / ⇲ the whole screen or the right, × hides it
            egui::Panel::top("claude_side_tabs").exact_size(TAB_STRIP_H).show_separator_line(false).frame(egui::Frame::NONE.fill(tc.bar)).show(ui, |ui| {
                let bar = ui.max_rect();
                ui.painter().hline(bar.x_range(), bar.bottom() - 0.5, egui::Stroke::new(1.0_f32, tc.border));
                ui.painter().vline(bar.left() + 0.5, bar.y_range(), egui::Stroke::new(1.0_f32, line));
                let convs: Vec<(u64, String, Option<Color32>)> = std::iter::once(&this.claude)
                    .chain(this.claude_others.iter())
                    .filter(|c| c.tab == Some(hub) || c.tab == Some(LISTED))
                    .map(|c| {
                        let t = conv_title(c);
                        let title = if t == "Claude" { t } else { format!("Claude · {t}") };
                        (c.id, title, c.tab.and_then(|u| this.claude_tab_tint(u)).filter(|_| c.tab == Some(hub)))
                    })
                    .collect();
                let current = this.claude.id;
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.add_space(1.0);
                    for (id, title, tint) in &convs {
                        let on = *id == current;
                        let (r, closed) = crate::app::tab_widget(ui, title, crate::app::TabIcon::View(icons::ViewIcon::Claude), false, on, *tint, None, None, 0, &tc);
                        if closed {
                            *act = Some(SideAct::List(ListAct::Close(*id)));
                        } else if r.clicked() && !on {
                            *act = Some(SideAct::List(ListAct::Show(*id)));
                        }
                    }
                    let plus = ui.add(egui::Button::new(RichText::new("+").size(16.0).color(tc.text_inactive)).frame(false).min_size(egui::vec2(34.0, TAB_STRIP_H)));
                    if plus.on_hover_text(t!("Nouvelle conversation", "New conversation")).clicked() {
                        *act = Some(SideAct::List(ListAct::New));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_space(6.0);
                        let hide = ui.add(egui::Button::new(RichText::new("×").color(tc.text_inactive)).frame(false).min_size(egui::vec2(28.0, TAB_STRIP_H)));
                        if hide.on_hover_text(t!("Masquer Claude (il continue de travailler)", "Hide Claude (it keeps working)")).clicked() {
                            *act = Some(SideAct::Hide);
                        }
                        // ⇱ the whole room of the editor, ⇲ back at the right of the files
                        let (glyph, tip) = if wide {
                            ("⇲", t!("Remettre Claude à droite, à côté des fichiers", "Put Claude back at the right, beside the files"))
                        } else {
                            ("⇱", t!("Claude sur tout l'écran", "Claude on the whole screen"))
                        };
                        let r = ui.add(egui::Button::new(RichText::new(glyph).color(tc.text_inactive)).frame(false).min_size(egui::vec2(28.0, TAB_STRIP_H)));
                        if r.on_hover_text(tip).clicked() {
                            *act = Some(SideAct::Wide(!wide));
                        }
                        // ⋯ : every conversation, the history, the quotas (the list of the Claude tab)
                        let more = egui::Button::new(RichText::new("⋯").color(tc.text_inactive)).frame(false).min_size(egui::vec2(28.0, TAB_STRIP_H));
                        let r = egui::containers::menu::MenuButton::from_button(more)
                            .ui(ui, |ui| {
                                ui.set_width(300.0);
                                egui::ScrollArea::vertical().max_height(560.0).show(ui, |ui| {
                                    if let Some(a) = this.claude_list_ui(ui, hub) {
                                        *act = Some(SideAct::List(a));
                                        ui.close();
                                    }
                                });
                            })
                            .0;
                        r.on_hover_text(t!("Les conversations, l'historique, l'utilisation", "The conversations, the history, the usage"));
                    });
                });
            });
            egui::CentralPanel::default().frame(egui::Frame::NONE.fill(bg)).show(ui, |ui| this.claude_show(ui, hub));
        };
        if wide {
            egui::CentralPanel::default().frame(egui::Frame::NONE.fill(bg)).show(ui, |ui| body(self, ui, &mut act));
        } else {
            egui::Panel::right("claude_side").resizable(true).default_size(w).size_range(320.0..=1400.0).show_separator_line(false).frame(egui::Frame::NONE.fill(bg)).show(ui, |ui| body(self, ui, &mut act));
        }
        match act {
            Some(SideAct::List(a)) => self.claude_list_act(a, hub),
            Some(SideAct::Hide) => self.claude_side = None,
            Some(SideAct::Wide(on)) => {
                self.claude_wide = if on { Some(shown.unwrap_or(0)) } else { None };
                self.claude_right = !on;
            }
            None => {}
        }
        wide
    }
}

/// What the words « changé par Claude » above a file ask for.
pub(in crate::app) enum FileAct {
    Open(PathBuf),
    Undo(PathBuf),
}

impl App {
    /// The files the conversations changed (each once), the oldest first.
    pub(in crate::app) fn claude_changed_files(&self) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = Vec::new();
        for c in std::iter::once(&self.claude).chain(self.claude_others.iter()) {
            for p in &c.changed {
                if !v.contains(p) {
                    v.push(p.clone());
                }
            }
        }
        v
    }

    /// At the right of the tab strip, when the file shown was changed by Claude:
    /// « changé par Claude · ‹ 2 / 3 › · ↺ annuler ». Takes its room from `row`.
    pub(in crate::app) fn claude_file_bar(&self, ui: &mut egui::Ui, row: &mut egui::Rect, tc: &crate::highlight::TabColors) -> Option<FileAct> {
        let path = self.docs.get(self.active).filter(|d| d.view == document::View::Text)?.path.clone()?;
        let files = self.claude_changed_files();
        let k = files.iter().position(|p| *p == path)?;
        let n = files.len();
        let font = egui::FontId::proportional(12.0);
        let color = tc.text_inactive;
        let mut act = None;
        let w = 290.0_f32.min(row.width() * 0.5);
        let r = egui::Rect::from_min_max(egui::pos2(row.max.x - w, row.min.y), row.max);
        row.max.x -= w;
        ui.scope_builder(egui::UiBuilder::new().max_rect(r), |ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.add_space(10.0);
                let link = |ui: &mut egui::Ui, text: &str| ui.add(egui::Label::new(RichText::new(text).font(font.clone()).color(color)).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand);
                let undo = link(ui, t!("↺ annuler", "↺ undo"));
                if undo.on_hover_text(t!("Remettre ce fichier comme au dernier commit (demande d'abord)", "Put this file back as in the last commit (asks first)")).clicked() {
                    act = Some(FileAct::Undo(path.clone()));
                }
                ui.label(RichText::new("·").font(font.clone()).color(color));
                if n > 1 && link(ui, "›").on_hover_text(t!("Le fichier suivant changé par Claude", "The next file changed by Claude")).clicked() {
                    act = Some(FileAct::Open(files[(k + 1) % n].clone()));
                }
                ui.label(RichText::new(format!("{} / {n}", k + 1)).font(font.clone()).color(color));
                if n > 1 && link(ui, "‹").on_hover_text(t!("Le fichier précédent changé par Claude", "The previous file changed by Claude")).clicked() {
                    act = Some(FileAct::Open(files[(k + n - 1) % n].clone()));
                }
                ui.label(RichText::new(t!("changé par Claude ·", "changed by Claude ·")).font(font.clone()).color(color));
            });
        });
        act
    }

    pub(in crate::app) fn claude_file_act(&mut self, a: FileAct) {
        match a {
            FileAct::Open(p) => {
                self.open_path(p);
            }
            FileAct::Undo(p) => {
                let Some(repo) = self.repo_for(&p) else {
                    self.set_error(t!("Ce fichier n'est pas dans un dépôt Git : rien à quoi revenir", "This file is not in a Git repository: nothing to go back to"));
                    return;
                };
                let rel = p.strip_prefix(&repo).unwrap_or(&p).to_string_lossy().into_owned();
                let new = self.git.map.get(&p) == Some(&'?');
                let (msg, cmd) = if new {
                    (tf!("Supprimer « {rel} », que Claude a créé ?", "Delete “{rel}”, which Claude made?"), vec!["clean".to_string(), "-f".into(), "--".into(), rel.clone()])
                } else {
                    (
                        tf!("Remettre « {rel} » comme au dernier commit ?\n\nToutes ses modifications non commitées sont perdues, celles de Claude comme les tiennes.", "Put “{rel}” back as in the last commit?\n\nAll its uncommitted changes are lost, Claude's as well as yours."),
                        vec!["restore".to_string(), "--source=HEAD".into(), "--staged".into(), "--worktree".into(), "--".into(), rel.clone()],
                    )
                };
                self.confirm = Some(Confirm::Git { title: t!("Annuler les changements", "Undo the changes").into(), msg, yes: t!("Oui, annuler", "Yes, undo").into(), label: "restore".into(), cmds: vec![cmd], alt: None, at: Some(repo) });
            }
        }
    }
}

impl App {
    /// The conversations as rows of the projects of the tree (their folder): a row each, and the
    /// word on the folder when closed (it waits for you, works, finished). (folder, row, urgency)
    pub(in crate::app) fn tree_conversations(&self) -> Vec<(PathBuf, crate::sidebar::ProjectRow, u8, (String, Option<Color32>))> {
        use hub::{conv_state, ConvState};
        let accent = self.hl.colors.accent;
        let mut v = Vec::new();
        for c in std::iter::once(&self.claude).chain(self.claude_others.iter()) {
            let Some(dir) = c.dir.clone() else { continue };
            if c.term.is_none() && c.is_empty() {
                continue;
            }
            let (right, color, rank) = match conv_state(c) {
                ConvState::Waiting => (t!("attend", "waiting"), Some(accent), 3),
                ConvState::Working => (t!("écrit…", "writing…"), None, 2),
                ConvState::Done => (t!("✓ fini", "✓ done"), None, 1),
                ConvState::Idle => ("", None, 0),
            };
            let t = conv_title(c);
            let title = if t == "Claude" { t } else { format!("Claude · {t}") };
            let label = (if rank == 2 { format!("✳ {right}") } else { right.to_string() }, color);
            let row = crate::sidebar::ProjectRow { icon: icons::ViewIcon::Claude, title, right: right.to_string(), right_color: color, link: crate::sidebar::ProjectLink::Conversation(c.id) };
            v.push((dir, row, rank, label));
        }
        v
    }
}
