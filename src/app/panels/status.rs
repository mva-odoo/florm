//! The status bar (the bottom panel's button, position, message; then what is going on: branch,
//! Claude, problems; update) and the find bar of the editor.

use super::*;

impl App {
    /// At the left of the icon of the preferences: the update when there is one, a light icon in the
    /// accent color: its card says what is new and installs it. Once installed, Florm restarts by
    /// itself (see `update`). The version itself is at the end of the F's menu.
    pub(in crate::app) fn update_badge(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let accent = self.hl.colors.accent;
        // its icon alone, in thin lines as the views beside it, in the accent color (green once installed)
        let badge = || egui::Button::new("").frame(false).min_size(egui::vec2(26.0, 26.0));
        let paint = |ui: &egui::Ui, r: &egui::Response, ready: bool| {
            if r.hovered() {
                ui.painter().rect_filled(r.rect, 4.0, ui.visuals().widgets.hovered.weak_bg_fill);
            }
            let color = if ready { ok() } else { accent };
            icons::paint_upgrade(ui.painter(), egui::Rect::from_center_size(r.rect.center(), egui::vec2(16.0, 16.0)), ready, color);
            if r.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
        };
        if let (Some(u), true) = (&self.upd.found, self.upd.installing) {
            crate::app::spinner_sized(ui, 14.0).on_hover_text(tf!("Mise à jour vers Florm {}…", "Updating to Florm {}…", u.version));
        } else if let (Some(u), true) = (&self.upd.found, self.upd.ready.is_some()) {
            let tip = tf!("Florm {} est installée : clic pour redémarrer (fichiers non enregistrés : la question habituelle)", "Florm {} is installed: click to restart (unsaved files: the usual question)", u.version);
            let r = ui.add(badge());
            paint(ui, &r, true);
            if r.on_hover_text(tip).clicked() {
                self.restart_for_update(&ctx);
            }
        } else if let Some(u) = self.upd.found.clone() {
            ui.scope(|ui| {
                ui.spacing_mut().button_padding = egui::vec2(0.0, 0.0);
                let tip = tf!("Florm {} est disponible : clic pour voir ce qui change et l'installer", "Florm {} is available: click to see what changes and install it", u.version);
                let r = egui::containers::menu::MenuButton::from_button(badge()).ui(ui, |ui| self.update_card(ui, &u, accent)).0;
                paint(ui, &r, false);
                r.on_hover_text(tip);
            });
        }
    }

    /// The card of an update: what it is, the button to install it, what is new, the other ways.
    fn update_card(&mut self, ui: &mut egui::Ui, u: &crate::update::Update, accent: Color32) {
        ui.visuals_mut().override_text_color = None;
        ui.set_width(400.0);
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.add_space(2.0);
        ui.label(RichText::new(tf!("Florm {} est disponible", "Florm {} is available", u.version)).size(16.0).strong());
        ui.label(RichText::new(tf!("Vous avez la {}. Vos préférences et vos fichiers sont gardés.", "You have {}. Your preferences and files are kept.", crate::update::current())).weak());
        ui.add_space(4.0);
        let install = filled_button(t!("Installer et redémarrer", "Install and restart"), accent).min_size(egui::vec2(0.0, 28.0));
        if ui.add(install).on_hover_text(t!("Florm télécharge la nouvelle version, la vérifie et remplace celle-ci. Sous Linux, un paquet système demande le mot de passe.", "Florm downloads the new version, checks it and replaces this one. On Linux, a system package asks for the password.")).clicked() {
            self.install_update();
            ui.close();
        }
        if !u.news.is_empty() {
            ui.add_space(6.0);
            ui.label(RichText::new(t!("Nouveautés", "What's new")).strong());
            egui::ScrollArea::vertical().max_height(240.0).auto_shrink([false, true]).show(ui, |ui| {
                for line in &u.news {
                    let (tag, text) = news_tag(line);
                    ui.horizontal_top(|ui| {
                        // a column of its own for the badges: the texts start at the same place
                        ui.allocate_ui_with_layout(egui::vec2(74.0, 18.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.set_width(74.0);
                            if let Some((label, color)) = tag {
                                egui::Frame::NONE.fill(color.gamma_multiply(0.18)).corner_radius(4.0).inner_margin(egui::Margin::symmetric(5, 1)).show(ui, |ui| {
                                    ui.label(RichText::new(label).size(11.0).color(color).strong());
                                });
                            }
                        });
                        ui.add(egui::Label::new(text).wrap());
                    });
                }
            });
        }
        ui.add_space(4.0);
        ui.separator();
        // the other ways, quieter: in the browser, or later
        ui.horizontal_wrapped(|ui| {
            let link = |ui: &mut egui::Ui, text: &str| ui.add(egui::Button::new(RichText::new(text).small()).frame(false));
            if link(ui, t!("Notes et fichiers ↗", "Notes and files ↗")).on_hover_text(t!("La page de la version sur GitHub", "The page of the version on GitHub")).clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(&u.page));
                ui.close();
            }
            if let Some((name, url)) = &u.file {
                let tip = tf!("{name}, dans le navigateur ; installez-le comme la première fois : il remplace l'ancienne version, les préférences sont gardées.", "{name}, in the browser; install it like the first time: it replaces the old version, the preferences are kept.");
                if link(ui, t!("Télécharger le fichier ↗", "Download the file ↗")).on_hover_text(tip).clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                    ui.close();
                }
            }
            if link(ui, t!("Plus tard", "Later")).on_hover_text(t!("Masquée jusqu'au prochain démarrage", "Hidden until the next start")).clicked() {
                self.upd.found = None;
                ui.close();
            }
        });
    }

    pub(in crate::app) fn status_bar(&mut self, ui: &mut egui::Ui) {
        let ctx = &ui.ctx().clone();
        let (mut toggle_spaces, mut convert_utf8) = (false, false);
        // as in Zed: the bars a step beyond the panels, a line above
        let s = self.hl.surfaces();
        egui::Panel::bottom("status")
            .exact_size(26.0)
            .show_separator_line(false)
            .frame(egui::Frame::NONE.fill(s.bar).inner_margin(egui::Margin::symmetric(8, 0)))
            .show(ui, |ui| {
            let edge = ui.max_rect();
            ui.painter().hline(edge.x_range(), edge.top() + 0.5, egui::Stroke::new(1.0_f32, self.hl.edge()));
            ui.style_mut().text_styles.insert(egui::TextStyle::Body, egui::FontId::proportional(12.0));
            ui.style_mut().text_styles.insert(egui::TextStyle::Button, egui::FontId::proportional(12.5));
            // Zed's muted text: readable, a step below the text of the editor
            let muted = crate::icons::mix(ui.visuals().text_color(), s.bar, 0.22);
            ui.visuals_mut().override_text_color = Some(muted);
            ui.horizontal_centered(|ui| {
                let text_doc = self.docs.get(self.active).filter(|d| d.view == crate::document::View::Text).is_some();
                if self.settings.vim_mode && text_doc {
                    let v = &self.vim;
                    ui.label(RichText::new(format!("-- {} --", v.mode.label())).strong().color(self.hl.colors.accent));
                    if let Some(r) = v.recording() {
                        ui.label(RichText::new(tf!("enregistre @{r}", "recording @{r}")).color(highlight::red()));
                    }
                    if !v.pending.is_empty() {
                        ui.label(RichText::new(&v.pending).monospace());
                    }
                }
                // where you are: the project and its branch, what changed (a click: the Git view)
                let mut go_git = false;
                if let Some(st) = self.git.status.clone() {
                    // the repository shown (one of those of `~/src`), else the open folder
                    let project = self.repo.as_ref().or(self.root.as_ref()).and_then(|r| r.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    let mut here = if project.is_empty() { st.branch.clone() } else { format!("{project} · {}", st.branch) };
                    if let Some((_, ahead, behind)) = st.upstream() {
                        here.push_str(&format!("   ↑{ahead} ↓{behind}"));
                    }
                    let flat = |ui: &mut egui::Ui, t: RichText| ui.add(egui::Button::new(t).frame(false));
                    if flat(ui, RichText::new(here)).on_hover_text(t!("La branche · clic : la vue Git", "The branch · click: the Git view")).clicked() {
                        go_git = true;
                    }
                    let n = st.entries.len();
                    if n > 0 {
                        let (mut add, mut del) = (0u32, 0u32);
                        for (a, d) in st.staged_stats.values().chain(st.unstaged_stats.values()) {
                            add += a.unwrap_or(0);
                            del += d.unwrap_or(0);
                        }
                        let mut job = egui::text::LayoutJob::default();
                        let font = egui::FontId::proportional(12.5);
                        let fmt = |c: Color32| egui::TextFormat { font_id: font.clone(), color: c, ..Default::default() };
                        job.append(&if n == 1 { t!("1 fichier changé", "1 changed file").to_string() } else { tf!("{n} fichiers changés", "{n} changed files") }, 0.0, fmt(muted));
                        if add > 0 {
                            job.append(&format!("+{add}"), 6.0, fmt(highlight::green()));
                        }
                        if del > 0 {
                            job.append(&format!("−{del}"), 4.0, fmt(highlight::red()));
                        }
                        if ui.add(egui::Button::new(job).frame(false)).on_hover_text(t!("Clic : les voir dans la vue Git", "Click: see them in the Git view")).clicked() {
                            go_git = true;
                        }
                    }
                }
                if go_git {
                    self.pending.push(Cmd::ShowGit);
                }
                // Claude: finished and not seen yet, waiting for you, working
                let weak = muted;
                let (busy, waiting, done) = self.claude_states();
                if let Some((id, lit)) = done {
                    let col = if lit { ok() } else { weak };
                    if state_chip(ui, icons::ViewIcon::Claude, t!("Claude a fini", "Claude has finished"), col).on_hover_text(t!("Claude a fini de répondre · clic : voir la réponse", "Claude has finished answering · click: see the answer")).clicked() {
                        self.claude_go_to(id);
                    }
                }
                if !waiting.is_empty() {
                    let n = waiting.len();
                    let text = if n > 1 { tf!("{n} conversations attendent ta réponse", "{n} conversations wait for your answer") } else { t!("Claude attend ta réponse", "Claude waits for your answer").to_string() };
                    // what it waits for, as Claude Code says it (a permission, a question)
                    let what = self.claude_waiting_for().unwrap_or_else(|| t!("Claude attend ta réponse à ses questions", "Claude waits for your answer to its questions").to_string());
                    let tip = tf!("{what} · clic : y aller (Ctrl+Alt+W : la suivante)", "{what} · click: go there (Ctrl+Alt+W: the next one)");
                    if state_chip(ui, icons::ViewIcon::Claude, &text, warn()).on_hover_text(tip).clicked() {
                        self.claude_next_waiting();
                    }
                }
                if busy > 0 {
                    let text = if busy > 1 { tf!("{busy} conversations au travail", "{busy} conversations working") } else { t!("Claude au travail", "Claude working").to_string() };
                    if state_chip(ui, icons::ViewIcon::Claude, &text, self.hl.colors.accent).on_hover_text(t!("Claude répond", "Claude is answering")).clicked() {
                        self.open_claude();
                    }
                }
                // the diagnostic of the line, then the message of the moment (a click: the last ones)
                if let Some(d) = self.docs.get(self.active).filter(|_| text_doc) {
                    let l = d.line_col(d.primary_sel().head).0;
                    if let Some(g) = d.diagnostics.iter().find(|g| g.line == l) {
                        let col = if g.severity == Severity::Error { err() } else { warn() };
                        ui.add(egui::Label::new(RichText::new(&g.message).color(col)).truncate());
                    }
                }
                if let Some(m) = self.status.as_ref().filter(|m| m.shown()) {
                    let text = if m.error { RichText::new(format!("⚠ {}", m.text)).color(err()) } else { RichText::new(&m.text).weak() };
                    let r = ui.add(egui::Label::new(text).truncate().sense(Sense::click())).on_hover_text(t!("Derniers messages", "Last messages"));
                    if r.clicked() {
                        egui::Popup::toggle_id(ui.ctx(), messages_popup_id());
                    }
                    // the message disappears by itself: a repaint when its time is over
                    let left = Duration::from_secs(if m.error { 15 } else { 6 }).saturating_sub(m.at.elapsed());
                    ctx.request_repaint_after(left);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    // at the right end, the views of the bottom panel as tabs of their icon:
                    // Terminal, Débogueur, Problèmes, Sortie (a click shows it, again hides it)
                    self.bottom_tabs(ui);
                    ui.add_space(8.0);
                    // the file: its position, indentation, syntax (from the right); a click on the
                    // syntax picks another one, on the indentation switches spaces / tabs
                    let mut pending = Vec::new();
                    if let Some(d) = self.docs.get(self.active).filter(|_| text_doc) {
                        let p = d.primary_sel();
                        let (l, c) = d.line_col(p.head);
                        let pos = if d.sels.len() > 1 {
                            tf!("{} sélections · {}:{}", "{} selections · {}:{}", d.sels.len(), l + 1, c + 1)
                        } else if !p.is_empty() {
                            tf!("{} caractères · {}:{}", "{} characters · {}:{}", p.end() - p.start(), l + 1, c + 1)
                        } else {
                            format!("{}:{}", l + 1, c + 1)
                        };
                        ui.label(pos).on_hover_text(t!("Ligne : colonne (Ctrl+G : aller à une ligne)", "Line: column (Ctrl+G: go to a line)"));
                        let flat = |ui: &mut egui::Ui, text: String, tip: &str| ui.add(egui::Button::new(text).frame(false)).on_hover_text(tip);
                        let ind = if d.use_spaces { tf!("Espaces : {}", "Spaces: {}", d.tab_size) } else { tf!("Tabulations : {}", "Tabs: {}", d.tab_size) };
                        if flat(ui, ind, t!("Indentation · clic : passer aux espaces / aux tabulations", "Indentation · click: switch to spaces / tabs")).clicked() {
                            toggle_spaces = true;
                        }
                        if flat(ui, d.syntax.clone(), t!("Syntaxe du fichier · clic : en choisir une autre", "Syntax of the file · click: choose another one")).clicked() {
                            pending.push(Cmd::SetSyntax);
                        }
                        // LF is the usual: only CRLF is said
                        if d.crlf {
                            ui.label("CRLF").on_hover_text(t!("Fins de ligne Windows : le fichier est enregistré ainsi", "Windows line endings: the file is saved so"));
                        }
                    }
                    if let Some(d) = self.docs.get(self.active) {
                        // only shown when it is not UTF-8: the file is saved back in its encoding
                        if d.encoding != document::Encoding::Utf8
                            && ui
                                .add(egui::Button::new(RichText::new(d.encoding.label()).color(warn())).frame(false))
                                .on_hover_text(t!("Le fichier n'est pas en UTF-8 : il est enregistré dans son encodage.\nClic : l'enregistrer en UTF-8 désormais.", "The file is not in UTF-8: it is saved in its encoding.\nClick: save it in UTF-8 from now on."))
                                .clicked()
                        {
                            convert_utf8 = true;
                        }
                    }
                    // the language server, only when there is something to say (missing, to install)
                    if let Some((text, true, install)) = self.lsp_status_line() {
                        let t = RichText::new(format!("⚠ {text}")).color(warn());
                        match install {
                            Some(cmd) => {
                                let tip = if cmd == Cmd::InstallPylsp {
                                    t!("Installe python-lsp-server pour Florm (pip --target, sans toucher au Python système). Ou installe pyright.", "Installs python-lsp-server for Florm (pip --target, without touching the system Python). Or install pyright.")
                                } else {
                                    t!("Préférences → Langages : les outils de ce langage, à installer", "Preferences → Languages: the tools of this language, to install")
                                };
                                if ui.add(egui::Button::new(t).frame(false)).on_hover_text(tip).clicked() {
                                    pending.push(cmd);
                                }
                            }
                            None => {
                                ui.label(t);
                            }
                        }
                    }
                    self.pending.extend(pending);
                });
            });
        });
        if toggle_spaces {
            if let Some(d) = self.docs.get_mut(self.active) {
                d.use_spaces = !d.use_spaces;
            }
        }
        if convert_utf8 {
            if let Some(d) = self.docs.get_mut(self.active) {
                d.convert_to_utf8();
                self.set_status(t!("Sera enregistré en UTF-8 (Ctrl+S)", "Will be saved in UTF-8 (Ctrl+S)"));
            }
        }
    }

    /// Language server of the active file, for the status bar menu: (text, is a warning, the
    /// click installs pylsp).
    /// What the language server of the current file does: (text, a warning, the command a click runs).
    pub(super) fn lsp_status_line(&self) -> Option<(String, bool, Option<Cmd>)> {
        let path = self.docs.get(self.active).and_then(|d| d.path.as_deref()).filter(|_| self.settings.lsp)?;
        let fam = lsp::language_of(path, &self.settings.lsp_servers)?.0;
        let running = self.lsp.manager.clients.iter().flatten().find(|c| c.family == fam);
        match (running, self.lsp.notes.get(fam)) {
            (Some(c), _) if c.ready => Some((tf!("Serveur de langage : {}", "Language server: {}", c.name), false, None)),
            (Some(c), _) => Some((tf!("Serveur de langage : {} (démarrage…)", "Language server: {} (starting…)", c.name), false, None)),
            (None, Some(_)) if fam == "python" => Some((t!("Serveur de langage : installer pylsp", "Language server: install pylsp").into(), true, Some(Cmd::InstallPylsp))),
            // a language one does not always want a server for: said, not a warning; its pack
            // (Preferences → Languages) installs it
            (None, Some(why)) => Some((
                tf!("Pas de serveur de langage : {why} — ⬇ Langages…", "No language server: {why} — ⬇ Languages…"),
                lsp::usually_wanted(fam) || self.settings.lsp_servers.contains_key(fam),
                Some(Cmd::ShowLanguages),
            )),
            _ => None,
        }
    }

    pub(in crate::app) fn find_bar(&mut self, ui: &mut egui::Ui) {
        let ctx = &ui.ctx().clone();
        let (mut action, mut scope_toggled) = (None, false);
        egui::Panel::bottom("find").show(ui, |ui| {
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                let f = &mut self.find;
                if ui.toggle_value(&mut f.case, "Aa").on_hover_text(t!("Respecter la casse", "Match case")).changed()
                    | ui.toggle_value(&mut f.regex, ".*").on_hover_text(t!("Expression régulière", "Regular expression")).changed()
                    | ui.toggle_value(&mut f.whole, "« »").on_hover_text(t!("Mot entier", "Whole word")).changed()
                {
                    action = Some(FindAction::Incremental);
                }
                if ui
                    .toggle_value(&mut f.in_sel, t!("Sél.", "Sel."))
                    .on_hover_text(t!("Chercher et remplacer seulement dans la sélection actuelle (zone teintée)", "Find and replace only in the current selection (tinted area)"))
                    .changed()
                {
                    scope_toggled = true;
                }
                let w = (ui.available_width() - 330.0).max(120.0);
                let te = crate::input::add(ui,
                    egui::TextEdit::singleline(&mut f.query)
                        .desired_width(w)
                        .hint_text(t!("Rechercher (Entrée : suivant, Maj+Entrée : précédent, Alt+Entrée : tout sélectionner)", "Find (Enter: next, Shift+Enter: previous, Alt+Enter: select all)"))
                        .font(egui::TextStyle::Monospace),
                );
                if f.focus {
                    te.request_focus();
                    f.focus = false;
                }
                if te.has_focus() {
                    if let Some(t) = history_arrows(ui, &self.state.search_history, &mut self.search.hist_pos) {
                        f.query = t;
                        action = Some(FindAction::Incremental);
                    }
                }
                if te.changed() {
                    action = Some(FindAction::Incremental);
                }
                if te.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    let m = ui.input(|i| i.modifiers);
                    action = Some(if m.alt {
                        FindAction::All
                    } else if m.shift {
                        FindAction::Prev
                    } else {
                        FindAction::Next
                    });
                    if !m.alt {
                        te.request_focus();
                    }
                }
                if ui.button("◀").on_hover_text(t!("Précédent", "Previous")).clicked() {
                    action = Some(FindAction::Prev);
                }
                if ui.button("▶").on_hover_text(t!("Suivant", "Next")).clicked() {
                    action = Some(FindAction::Next);
                }
                if ui.button(t!("Tout", "All")).on_hover_text(t!("Sélectionner tous les résultats (multi-curseur)", "Select all the results (multi-cursor)")).clicked() {
                    action = Some(FindAction::All);
                }
                match &f.error {
                    Some(e) => ui.label(RichText::new(e.lines().last().unwrap_or("")).color(err())),
                    None => ui.label(RichText::new(tf!("{} résultat(s)", "{} result(s)", f.matches.len())).weak()),
                };
            });
            if self.find.replace_mode {
                ui.horizontal(|ui| {
                    ui.add_space(110.0);
                    let w = (ui.available_width() - 330.0).max(120.0);
                    let te = crate::input::add(ui, replace_field(&mut self.find.replacement, t!("Remplacer par ($1 pour les groupes en mode regex)", "Replace with ($1 for the groups in regex mode)")).desired_width(w)).on_hover_text(replace_tip());
                    if te.has_focus() && ui.input(|i| i.key_pressed(Key::Enter) && !i.modifiers.shift) {
                        action = Some(FindAction::ReplaceOne);
                    }
                    if ui.button(t!("Remplacer", "Replace")).clicked() {
                        action = Some(FindAction::ReplaceOne);
                    }
                    let all = if self.find.in_sel { t!("Tout remplacer dans la sélection", "Replace all in the selection") } else { t!("Tout remplacer", "Replace all") };
                    if ui.button(all).clicked() {
                        action = Some(FindAction::ReplaceAll);
                    }
                    ui.toggle_value(&mut self.find.preserve, t!("Garder la casse", "Keep case"))
                        .on_hover_text(t!("chat → chien, Chat → Chien, CHAT → CHIEN", "cat → dog, Cat → Dog, CAT → DOG"));
                });
            }
            ui.add_space(2.0);
        });
        if scope_toggled {
            let in_sel = self.find.in_sel;
            if let Some(d) = self.docs.get_mut(self.active) {
                let p = d.primary_sel();
                if !in_sel {
                    d.find_scope = None;
                } else if p.is_empty() {
                    self.find.in_sel = false;
                    self.set_status(t!("Sélectionne d'abord le texte dans lequel chercher", "First select the text to search in"));
                } else {
                    d.find_scope = Some((p.start(), p.end()));
                }
            }
            action = Some(FindAction::Incremental);
        }
        if matches!(action, Some(FindAction::Next | FindAction::Prev | FindAction::All)) {
            UiState::remember(&mut self.state.search_history, &self.find.query);
            project::save_state(&self.state);
            self.search.hist_pos = None;
        }
        match action {
            Some(FindAction::Incremental) => self.find_step(true, true),
            Some(FindAction::Next) => self.find_step(true, false),
            Some(FindAction::Prev) => self.find_step(false, false),
            Some(FindAction::All) => self.find_select_all(ctx),
            Some(FindAction::ReplaceOne) => self.replace_one(),
            Some(FindAction::ReplaceAll) => self.replace_all(),
            None => {}
        }
    }
}

impl App {
    /// The views of the bottom panel as tabs of their icon, at the right end of the status bar
    /// (laid out right to left): Terminal, Débogueur, Problèmes (their number), Sortie.
    fn bottom_tabs(&mut self, ui: &mut egui::Ui) {
        let tc = self.hl.tab_colors();
        let (accent, muted) = (self.hl.colors.accent, tc.text_inactive);
        let errs: usize = self.docs.iter().flat_map(|d| d.diagnostics.iter()).filter(|g| g.severity == Severity::Error).count();
        let warns: usize = self.docs.iter().map(|d| d.diagnostics.len()).sum::<usize>() - errs;
        let debug_color = match self.debug_status() {
            Some(true) => Some(warn()),
            Some(false) => Some(ok()),
            None => None,
        };
        let keys = |c: Cmd| {
            let k = self.keymap.label(c);
            if k.is_empty() { String::new() } else { format!(" ({k})") }
        };
        let problems = if errs + warns > 0 { Some((format!("{}", errs + warns), if errs > 0 { err() } else { warn() })) } else { None };
        let tabs = [
            (BottomTab::Output, icons::ViewIcon::Output, format!("{}{}", t!("Sortie", "Output"), keys(Cmd::ShowOutput)), Cmd::ShowOutput, None, None),
            (BottomTab::Problems, icons::ViewIcon::Problems, tf!("Problèmes : {errs} erreur(s), {warns} avertissement(s){}", "Problems: {errs} error(s), {warns} warning(s){}", keys(Cmd::ShowProblems)), Cmd::ShowProblems, problems.as_ref().map(|p| p.1), problems.as_ref().map(|p| p.0.clone())),
            (BottomTab::Debug, icons::ViewIcon::Debug, format!("{}{}", t!("Débogueur", "Debugger"), keys(Cmd::DebugStart)), Cmd::DebugShow, debug_color, None),
            (BottomTab::Terminal, icons::ViewIcon::Terminal, format!("Terminal{}", keys(Cmd::ToggleTerminal)), Cmd::ToggleTerminal, None, None),
        ];
        ui.spacing_mut().item_spacing.x = 0.0;
        self.messages_tab(ui, &tc, muted);
        // the screens of the extensions put at the bottom, at the left of the terminal
        let exts = self.ext_view_entries(super::super::extensions::Place::Bottom);
        let mut open_ext = None;
        let tabs: Vec<_> = tabs
            .into_iter()
            .map(|(tab, icon, tip, cmd, color, note)| (tab, icon, tip, Some(cmd), color, note))
            .chain(exts.iter().map(|e| (BottomTab::Ext(e.key), icons::ViewIcon::Glyph(e.glyph), e.title.clone(), None, None, None)))
            .collect();
        for (tab, icon, tip, cmd, color, note) in tabs {
            let shown = self.bottom == Some(tab);
            let color = color.unwrap_or(if shown { accent } else { muted });
            let note_g = note.map(|n| ui.painter().layout_no_wrap(n, egui::FontId::proportional(11.5), color));
            let w = 34.0 + note_g.as_ref().map_or(0.0, |g| g.size().x + 4.0);
            let (rect, r) = ui.allocate_exact_size(egui::vec2(w, ui.available_height()), Sense::click());
            let rect = egui::Rect::from_min_max(rect.min.round(), rect.max.round());
            let p = ui.painter();
            // the one shown on the panel's background: they join
            let fill = if shown { self.hl.bottom_paper() } else if r.hovered() { tc.close_hover } else { tc.bar };
            p.rect_filled(rect, 0.0, fill);
            let line = egui::Stroke::new(1.0_f32, tc.border);
            // laid out from the right (after the messages): each one draws its left line
            p.vline(rect.left() + 0.5, rect.y_range(), line);
            let icon_at = egui::pos2(rect.left() + 17.0, rect.center().y);
            icons::paint_view(p, icon_at, icon, color);
            if let Some(g) = note_g {
                p.galley(egui::pos2(rect.left() + 28.0, rect.center().y - g.size().y / 2.0), g, color);
            }
            if r.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if r.on_hover_text(tip).clicked() {
                if shown {
                    self.bottom = None;
                } else if let Some(cmd) = cmd {
                    self.pending.push(cmd);
                } else {
                    open_ext = exts.iter().position(|e| BottomTab::Ext(e.key) == tab);
                }
            }
        }
        if let Some(i) = open_ext {
            self.ext_view_open(&exts[i]);
        }
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.add_space(6.0);
    }
}

/// The popup of the last messages (opened by the 💬 at the right, or the message at the left).
fn messages_popup_id() -> egui::Id {
    egui::Id::unique("status_messages")
}

impl App {
    /// At the right end of the status bar, beside the views of the bottom panel: the last messages
    /// (one may have gone too fast), red while an error is shown.
    fn messages_tab(&mut self, ui: &mut egui::Ui, tc: &crate::highlight::TabColors, muted: Color32) {
        let (rect, r) = ui.allocate_exact_size(egui::vec2(34.0, ui.available_height()), Sense::click());
        let rect = egui::Rect::from_min_max(rect.min.round(), rect.max.round());
        let open = egui::Popup::is_id_open(ui.ctx(), messages_popup_id());
        let error = self.status.as_ref().is_some_and(|m| m.shown() && m.error);
        let p = ui.painter();
        p.rect_filled(rect, 0.0, if open || r.hovered() { tc.close_hover } else { tc.bar });
        let line = egui::Stroke::new(1.0_f32, tc.border);
        p.vline(rect.left() + 0.5, rect.y_range(), line);
        p.vline(rect.right() - 0.5, rect.y_range(), line);
        let color = if error { err() } else if open { self.hl.colors.accent } else { muted };
        icons::paint_view(p, egui::pos2(rect.left() + 17.0, rect.center().y), icons::ViewIcon::Messages, color);
        if r.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let r = r.on_hover_text(t!("Derniers messages", "Last messages"));
        if r.clicked() {
            egui::Popup::toggle_id(ui.ctx(), messages_popup_id());
        }
        let log = &self.status_log;
        egui::Popup::from_response(&r).id(messages_popup_id()).open_memory(None).align(egui::RectAlign::TOP_END).show(|ui| {
            ui.visuals_mut().override_text_color = None;
            ui.set_max_width(560.0);
            ui.label(RichText::new(t!("Derniers messages", "Last messages")).small().weak());
            if log.is_empty() {
                ui.label(RichText::new(t!("Aucun message pour l'instant.", "No message yet.")).weak());
            }
            egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                for m in log.iter().rev() {
                    let secs = m.at.elapsed().as_secs();
                    let ago = if secs < 60 { tf!("{secs} s", "{secs} s") } else if secs < 3600 { tf!("{} min", "{} min", secs / 60) } else { tf!("{} h", "{} h", secs / 3600) };
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(ago).small().weak());
                        let text = if m.error { RichText::new(format!("⚠ {}", m.text)).color(err()) } else { RichText::new(&m.text) };
                        ui.add(egui::Label::new(text).wrap());
                    });
                }
            });
        });
    }
}

/// A state of the status bar: the icon of its view and a short text, without a frame.
fn state_chip(ui: &mut egui::Ui, icon: icons::ViewIcon, text: &str, color: Color32) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(text.to_string(), egui::FontId::proportional(12.5), color);
    let (rect, r) = ui.allocate_exact_size(egui::vec2(galley.size().x + 26.0, 22.0), Sense::click());
    if r.hovered() {
        ui.painter().rect_filled(rect, 4.0, ui.visuals().widgets.hovered.weak_bg_fill);
    }
    icons::paint_view(ui.painter(), egui::pos2(rect.left() + 10.0, rect.center().y), icon, color);
    ui.painter().galley(egui::pos2(rect.left() + 20.0, rect.center().y - galley.size().y / 2.0), galley, color);
    r
}

/// The badge of a news line (`[ADD] Zone : …`: Nouveau, accent) and its text without the tag.
fn news_tag(line: &str) -> (Option<(&'static str, Color32)>, &str) {
    let tags = [("[ADD]", t!("Nouveau", "New"), Color32::from_rgb(0x6c, 0x9e, 0xf8)), ("[IMP]", t!("Amélioré", "Improved"), ok()), ("[FIX]", t!("Corrigé", "Fixed"), warn())];
    for (tag, label, color) in tags {
        if let Some(rest) = line.strip_prefix(tag) {
            return (Some((label, color)), rest.trim());
        }
    }
    (None, line)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bar at the top of the window: the F opens the menus (the version at their end), the views
    /// by their name, the preferences at the right.
    #[test]
    fn the_top_bar_has_the_menus_the_version_and_the_views() {
        let dir = std::env::temp_dir().join(format!("florm_status_f_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("settings.toml"), "check_updates = false\nlsp = false\n").unwrap();
        let _lock = config::TEST_CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("FLORM_CONFIG", &dir);
        let ctx = egui::Context::default();
        let mut app = App::with_ctx(&ctx, None);
        app.show_sidebar = false;
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 700.0));
        let frame = |app: &mut App, events: Vec<egui::Event>| {
            let out = crate::run_ui(&ctx, egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
                app.title_row(ui);
            });
            let mut texts = Vec::new();
            fn walk(s: &egui::Shape, out: &mut Vec<String>) {
                match s {
                    egui::Shape::Text(t) => out.push(t.galley.text().to_string()),
                    egui::Shape::Vec(v) => v.iter().for_each(|x| walk(x, out)),
                    _ => {}
                }
            }
            out.shapes.iter().for_each(|c| walk(&c.shape, &mut texts));
            texts
        };
        let mac = crate::os::window_controls() == crate::os::Controls::Mac;
        let x0 = if mac { crate::app::title_bar::MAC_BUTTONS_W } else { 0.0 };
        let before = frame(&mut app, Vec::new());
        let before = frame(&mut app, Vec::new()).into_iter().chain(before).collect::<Vec<_>>();
        let version = |texts: &[String]| texts.iter().any(|t| t.contains(crate::update::current()));
        assert!(version(&before), "the version, at the left of the preferences: {before:?}");
        assert!(!before.iter().any(|t| t == "Édition"));
        for want in ["Fichiers", "Recherche"] {
            assert!(before.iter().any(|t| t == want), "{want}: {before:?}");
        }
        let click = |app: &mut App, at: egui::Pos2| {
            let press = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            frame(app, vec![egui::Event::PointerMoved(at)]);
            frame(app, vec![press(true)]);
            frame(app, vec![press(false)]);
            frame(app, Vec::new())
        };
        // the F: the first thing at the left of the bar
        let mid = crate::app::panels::title_row::TITLE_ROW_H / 2.0;
        let after = click(&mut app, egui::pos2(x0 + 19.0, mid));
        for want in ["Fichier", "Édition", "Git", "Outils"] {
            assert!(after.iter().any(|t| t == want), "{want}: {after:?}");
        }
        assert!(version(&after), "{after:?}");
        // close the menus, then the preferences, at the right end
        frame(&mut app, vec![egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }]);
        app.pending.clear();
        let side = app.own_title_bar() && crate::os::window_controls() == crate::os::Controls::Side;
        let right = screen.width() - if side { crate::app::title_bar::WINDOW_BUTTONS_W } else { 0.0 } - 6.0;
        click(&mut app, egui::pos2(right - 15.0, mid));
        assert!(app.pending.contains(&Cmd::OpenSettings), "{:?}", app.pending);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
