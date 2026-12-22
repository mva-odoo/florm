//! Find in files: panel and replace.

use crate::menu::RightMenu;
use super::*;

impl App {
    pub(super) fn start_search(&mut self) {
        let Some(root) = self.root.clone() else {
            self.set_status(t!("Ouvre d'abord un dossier", "Open a folder first"));
            return;
        };
        if self.search.q.pattern.is_empty() {
            return;
        }
        let q = &self.search.q;
        UiState::remember(&mut self.state.search_history, &q.pattern);
        UiState::remember(&mut self.state.include_history, &q.include);
        UiState::remember(&mut self.state.exclude_history, &q.exclude);
        self.state.last_include = q.include.trim().to_string();
        self.state.last_exclude = q.exclude.trim().to_string();
        project::save_state(&self.state);
        self.search.hist_pos = None;
        let gen = self.search.gen.fetch_add(1, Ordering::SeqCst) + 1;
        self.search.q.smart = self.settings.smartcase_search;
        let (q, current) = (self.search.q.clone(), self.search.gen.clone());
        self.search.done = q.clone();
        self.search.running = true;
        let ex = crate::walk::Exclusions::new(&root, &self.settings.exclude);
        self.jobs.spawn(move || JobResult::Search(gen, search::run(&root, &q, &ex, gen, &current)));
    }

    fn open_hit(&mut self, fi: usize, hi: usize) {
        let Some(f) = self.search.files.get(fi) else { return };
        let Some(h) = f.hits.get(hi) else { return };
        let (path, line, col, len) = (f.path.clone(), h.line, h.col, h.len);
        self.search.cursor = Some((fi, hi));
        if self.open_path(path) {
            if let Some(d) = self.docs.get_mut(self.active) {
                d.goto_line(line, col);
                let p = d.primary_sel().head;
                let end = (p + len).min(d.len());
                d.sels = vec![Sel::range(p, end)];
                d.primary = 0;
                d.flash = Some((p, end, Instant::now()));
            }
        }
        self.search.scroll_to_cursor = true;
    }

    pub(super) fn step_result(&mut self, forward: bool) {
        let s = &self.search;
        let hits: Vec<(usize, usize)> =
            s.files.iter().enumerate().flat_map(|(fi, f)| (0..f.hits.len()).map(move |h| (fi, h))).collect();
        let n = hits.len();
        if n == 0 {
            return;
        }
        let idx = match s.cursor.and_then(|c| hits.iter().position(|&x| x == c)) {
            Some(i) if forward => (i + 1) % n,
            Some(i) => (i + n - 1) % n,
            None if forward => 0,
            None => n - 1,
        };
        let (f, h) = hits[idx];
        if self.search.collapsed.remove(&f) {
            self.search.rebuild_rows();
        }
        self.open_hit(f, h);
    }

    /// Replaces every listed hit, those of one file (`Some((file, None))`) or a single one.
    pub(super) fn replace_in_files(&mut self, only: Option<(usize, Option<usize>)>) {
        let q = &self.search.done;
        let Ok(re) = document::build_regex(&q.pattern, q.case_sensitive(), q.regex, q.whole) else { return };
        let (rep, regex_mode, preserve) = (self.search.replacement.clone(), q.regex, self.search.q.preserve);
        let keep_all = |f: &FileHits| f.partial.then(|| f.hits.iter().map(|h| (h.line, h.col)).collect::<HashSet<_>>());
        let targets: Vec<(PathBuf, Option<HashSet<(usize, usize)>>)> = match only {
            None => self.search.files.iter().map(|f| (f.path.clone(), keep_all(f))).collect(),
            Some((fi, hit)) => {
                let Some(f) = self.search.files.get(fi) else { return };
                let keep = match hit.and_then(|h| f.hits.get(h)) {
                    Some(h) => Some([(h.line, h.col)].into()),
                    None => keep_all(f),
                };
                vec![(f.path.clone(), keep)]
            }
        };
        let (mut files, mut count, mut in_editor) = (0, 0, 0);
        let mut errors = Vec::new();
        for (p, keep) in targets {
            // Open files are changed in the editor (undoable, saved by the user).
            if let Some(d) = self.docs.iter_mut().find(|d| d.path.as_ref() == Some(&p)) {
                if let Some((new, n)) = search::replace_text(&re, &d.rope.to_string(), &rep, regex_mode, preserve, keep.as_ref()) {
                    d.set_text(&new);
                    (files, count, in_editor) = (files + 1, count + n, in_editor + 1);
                }
                continue;
            }
            match std::fs::read_to_string(&p) {
                Ok(text) => {
                    if let Some((new, n)) = search::replace_text(&re, &text, &rep, regex_mode, preserve, keep.as_ref()) {
                        match std::fs::write(&p, new) {
                            Ok(()) => (files, count) = (files + 1, count + n),
                            Err(e) => errors.push(format!("{} : {e}", p.display())),
                        }
                    }
                }
                Err(e) => errors.push(format!("{} : {e}", p.display())),
            }
        }
        for e in errors {
            self.log(e);
        }
        let open = if in_editor > 0 { tf!(" — {in_editor} fichier(s) ouvert(s) à enregistrer", " — {in_editor} open file(s) to save") } else { String::new() };
        self.set_status(tf!("{count} remplacement(s) dans {files} fichier(s){open}", "{count} replacement(s) in {files} file(s){open}"));
        self.start_search();
        self.git_refresh();
    }

    /// The column of the search, in the place of the tree: the fields, then the results; a click
    /// shows one in the editor beside it.
    pub(super) fn search_ui(&mut self, ui: &mut egui::Ui) {
        let (mut go, mut act, mut close) = (false, None, false);
        let accent = self.hl.colors.accent;
        let st = &self.state;
        let hl = &self.hl;
        let s = &mut self.search;
        let enter = |r: &egui::Response, ui: &egui::Ui| r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        s.typing = false;
        egui::Frame::NONE.inner_margin(egui::Margin { left: 14, right: 14, top: 10, bottom: 8 }).show(ui, |ui| {
            crate::view_bar::style(ui);
            ui.spacing_mut().item_spacing = egui::vec2(4.0, 7.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(t!("Recherche", "Search")).font(icons::semibold(13.0)));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close = ui.button("×").on_hover_text(t!("Revenir à l'arborescence (Échap)", "Back to the tree (Escape)")).clicked();
                    ui.toggle_value(&mut s.show_replace, t!("Remplacer", "Replace")).on_hover_text(t!("Afficher / masquer le remplacement", "Show / hide the replacement"));
                    if !s.files.is_empty() {
                        let folded = s.collapsed.len() >= s.files.len();
                        if ui.button(if folded { t!("Déplier", "Unfold") } else { t!("Replier", "Fold") }).clicked() {
                            s.collapsed = if folded { Default::default() } else { (0..s.files.len()).collect() };
                            s.rebuild_rows();
                        }
                    }
                    if s.running {
                        spinner(ui);
                    }
                });
            });
            // the pattern, its options in the same frame
            let te = field(ui, |ui| {
                go |= history_menu(ui, &st.search_history, &mut s.q.pattern, t!("Recherches récentes", "Recent searches"));
                ui.toggle_value(&mut s.q.regex, ".*").on_hover_text(t!("Expression régulière", "Regular expression"));
                ui.toggle_value(&mut s.q.whole, "« »").on_hover_text(t!("Mot entier", "Whole word"));
                ui.toggle_value(&mut s.q.case, "Aa").on_hover_text(t!("Respecter la casse", "Match case"));
                line_edit(ui, &mut s.q.pattern, t!("Rechercher (Entrée)", "Search (Enter)"))
            });
            if std::mem::take(&mut s.focus) {
                te.request_focus();
            }
            if enter(&te, ui) {
                go = true;
                te.request_focus();
            }
            if te.has_focus() {
                if let Some(t) = history_arrows(ui, &st.search_history, &mut s.hist_pos) {
                    s.q.pattern = t;
                }
            }
            s.typing |= te.has_focus();
            if s.show_replace {
                let hint = if s.q.regex { t!("Remplacer par… ($1, \\n)", "Replace with… ($1, \\n)") } else { t!("Remplacer par… (vide = supprimer)", "Replace with… (empty = delete)") };
                let r = crate::input::add(ui, replace_field(&mut s.replacement, hint).desired_width(f32::INFINITY)).on_hover_text(replace_tip());
                s.typing |= r.has_focus();
                ui.horizontal(|ui| {
                    let n = s.hit_count();
                    if ui.add_enabled(n > 0 && !s.running, filled_button(tf!("Tout remplacer ({n})", "Replace all ({n})"), warn())).clicked() {
                        act = Some(SearchAct::ReplaceAll);
                    }
                    ui.toggle_value(&mut s.q.preserve, t!("Garder la casse", "Keep case")).on_hover_text(t!("chat → chien, Chat → Chien, CHAT → CHIEN", "cat → dog, Cat → Dog, CAT → DOG"));
                });
            }
            let inc = field(ui, |ui| {
                go |= history_menu(ui, &st.include_history, &mut s.q.include, t!("Filtres récents", "Recent filters"));
                line_edit(ui, &mut s.q.include, t!("Inclure : *.py, !tests", "Include: *.py, !tests"))
            })
                .on_hover_text(t!(
                    "Plusieurs règles, séparées par des virgules ; ! devant une règle l'exclut :\n\
                     *.py — tous les fichiers Python\n\
                     models/*.py — les fichiers Python des dossiers « models » (où qu'ils soient) et de leurs sous-dossiers\n\
                     tests — tout dossier (ou fichier) nommé « tests »\n\
                     ./src/*.rs ou /chemin/absolu/*.py — à partir de la racine du projet\n\
                     *.py, !tests — les .py, sauf ceux des dossiers « tests »\n\
                     florm/*.py, !florm/test — le nom du projet ouvert peut se mettre devant\n\
                     Aide → Guide de Florm pour plus d'exemples",
                    "Several rules, separated by commas; ! in front of a rule excludes it:\n\
                     *.py — all the Python files\n\
                     models/*.py — the Python files of the “models” folders (wherever they are) and of their subfolders\n\
                     tests — any folder (or file) named “tests”\n\
                     ./src/*.rs or /absolute/path/*.py — from the root of the project\n\
                     *.py, !tests — the .py files, except those of the “tests” folders\n\
                     florm/*.py, !florm/test — the name of the open project can go in front\n\
                     Help → Florm guide for more examples"
                ));
            let exc = field(ui, |ui| {
                go |= history_menu(ui, &st.exclude_history, &mut s.q.exclude, t!("Exclusions récentes", "Recent exclusions"));
                line_edit(ui, &mut s.q.exclude, t!("Exclure : tests, *.min.js", "Exclude: tests, *.min.js"))
            })
                .on_hover_text(t!(
                    "Ce qui est ignoré, en plus du .gitignore (mêmes règles que « Fichiers », séparées par des virgules) :\n\
                     tests — tout dossier nommé « tests »\n\
                     addons/sale/tests — seulement celui-là\n\
                     ./test ou florm/test — le dossier « test » à la racine du projet « florm »\n\
                     *.min.js, i18n — ces fichiers et ces dossiers\n\n\
                     Ex. : Fichiers « *.py » + Exclure « test » = les .py du projet, sauf le dossier test",
                    "What is ignored, on top of the .gitignore (same rules as “Files”, separated by commas):\n\
                     tests — any folder named “tests”\n\
                     addons/sale/tests — only that one\n\
                     ./test or florm/test — the “test” folder at the root of the “florm” project\n\
                     *.min.js, i18n — these files and folders\n\n\
                     E.g.: Files “*.py” + Exclude “test” = the .py files of the project, except the test folder"
                ));
            go |= enter(&inc, ui) || enter(&exc, ui);
            s.typing |= inc.has_focus() || exc.has_focus();

            // what was found
            if let Some(e) = &s.error {
                ui.label(RichText::new(format!("⚠ {e}")).color(err()));
            } else if let Some((scanned, millis, truncated)) = s.stats {
                let n = s.hit_count();
                let (text, color) = if scanned == 0 && !s.done.include.trim().is_empty() {
                    (tf!("Aucun fichier ne correspond au filtre « {} »", "No file matches the filter “{}”", s.done.include.trim()), warn())
                } else if n == 0 {
                    (tf!("Aucun résultat pour « {} »", "No result for “{}”", s.done.pattern), warn())
                } else {
                    let limit = if truncated { t!(" (limite atteinte)", " (limit reached)") } else { "" };
                    (tf!("{n} résultat(s) dans {} fichier(s){limit}", "{n} result(s) in {} file(s){limit}", s.files.len()), ui.visuals().weak_text_color())
                };
                ui.label(RichText::new(text).color(color)).on_hover_text(tf!("{scanned} fichiers parcourus en {millis} ms\nF4 / Maj+F4 : résultat suivant / précédent", "{scanned} files scanned in {millis} ms\nF4 / Shift+F4: next / previous result"));
            }
        });

        // --- results
        let v = ui.visuals().clone();
        let bg = v.panel_fill;
        let light = !v.dark_mode;
        let font = egui::FontId::monospace(12.0);
        let (fg, weak) = (v.text_color(), v.weak_text_color());
        let preview_re = if s.show_replace {
            let q = &s.done;
            document::build_regex(&q.pattern, q.case_sensitive(), q.regex, q.whole).ok()
        } else {
            None
        };
        let marked = |back: Color32| TextFormat { font_id: font.clone(), color: v.strong_text_color(), background: icons::mix(bg, back, if light { 0.28 } else { 0.38 }), ..Default::default() };
        let match_fmt = marked(accent);
        let old_fmt = TextFormat { strikethrough: egui::Stroke::new(1.0_f32, fg), ..marked(err()) };
        let new_fmt = marked(ok());
        let row_h = 25.0;
        ui.spacing_mut().item_spacing.y = 0.0; // show_rows positions rows with this spacing
        let mut area = egui::ScrollArea::vertical().id_salt("search_results").auto_shrink([false, false]);
        if std::mem::take(&mut s.scroll_to_cursor) {
            if let Some(i) = s.cursor.and_then(|(f, h)| s.rows.iter().position(|&r| r == (f, Some(h)))) {
                let (y, view_h) = (i as f32 * row_h, ui.available_height());
                let id = ui.make_persistent_id("search_results");
                let top = egui::scroll_area::State::load(ui.ctx(), id).map_or(0.0, |st| st.clamped_offset().y);
                if y < top || y + row_h > top + view_h {
                    area = area.vertical_scroll_offset((y - view_h / 2.0).max(0.0));
                }
            }
        }
        area.show_rows(ui, row_h, s.rows.len(), |ui, range| {
            for r in range {
                let (fi, hi) = s.rows[r];
                let f = &s.files[fi];
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), row_h), Sense::click());
                let hovered = ui.rect_contains_pointer(rect);
                let current = hi.is_some() && s.cursor == hi.map(|h| (fi, h));
                if current || hovered {
                    ui.painter().rect_filled(rect, 0.0, if current { v.widgets.hovered.weak_bg_fill } else { v.widgets.hovered.weak_bg_fill.gamma_multiply(0.5) });
                }
                let cy = rect.center().y;
                // the buttons of the row under the pointer, at its right: the text stops before them
                let mut right = rect.right() - 12.0;
                let mut clicked_button = false;
                if hovered {
                    let mut btn = |ui: &mut egui::Ui, text: &str, tip: &str| {
                        let w = 10.0 + 7.5 * text.chars().count() as f32;
                        let r = egui::Rect::from_min_max(egui::pos2(right - w, cy - 9.0), egui::pos2(right, cy + 9.0));
                        right -= w + 4.0;
                        ui.put(r, egui::Button::new(RichText::new(text).small())).on_hover_text(tip).clicked()
                    };
                    let tip = if hi.is_some() { t!("Écarter ce résultat (il ne sera pas remplacé)", "Drop this result (it will not be replaced)") } else { t!("Écarter ce fichier des résultats (il ne sera pas modifié)", "Drop this file from the results (it will not be changed)") };
                    if btn(ui, "×", tip) {
                        act = Some(SearchAct::Dismiss(fi, hi));
                        clicked_button = true;
                    }
                    let tip = if hi.is_some() { t!("Remplacer cette occurrence", "Replace this occurrence") } else { t!("Remplacer dans ce fichier", "Replace in this file") };
                    if s.show_replace && btn(ui, t!("Remplacer", "Replace"), tip) {
                        act = Some(SearchAct::Replace(fi, hi));
                        clicked_button = true;
                    }
                }
                let Some(h) = hi else {
                    // a file: its name, its folder, how many
                    let collapsed = s.collapsed.contains(&fi);
                    icons::paint_chevron(ui.painter(), egui::pos2(rect.left() + 19.0, cy), !collapsed, weak);
                    if !hovered {
                        let r = ui.painter().text(egui::pos2(right, cy), Align2::RIGHT_CENTER, f.hits.len(), egui::FontId::proportional(12.0), weak);
                        right = r.left() - 8.0;
                    }
                    let name = f.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    let mut x = rect.left() + 33.0;
                    let g = history::elided(ui, &name, icons::semibold(13.0), fg, right - x);
                    let w = g.size().x;
                    ui.painter().galley(egui::pos2(x, cy - g.size().y / 2.0).round(), g, fg);
                    x += w + 8.0;
                    let dir = f.rel.strip_suffix(&name).unwrap_or("").trim_end_matches(['/', '\\']);
                    if right - x > 24.0 {
                        let g = history::elided(ui, dir, egui::FontId::proportional(12.0), weak, right - x);
                        ui.painter().galley(egui::pos2(x, cy - g.size().y / 2.0).round(), g, weak);
                    }
                    let resp = resp.on_hover_text_at_pointer(f.path.display().to_string());
                    if resp.clicked() && !clicked_button {
                        act = Some(SearchAct::Fold(fi));
                    }
                    if resp.double_clicked() {
                        act = Some(SearchAct::Open(fi, 0));
                    }
                    resp.right_menu(|ui| {
                        let mut item = |ui: &mut egui::Ui, label: &str, a: SearchAct| {
                            if ui.button(label).clicked() {
                                act = Some(a);
                                ui.close();
                            }
                        };
                        item(ui, t!("Ouvrir le fichier", "Open the file"), SearchAct::Open(fi, 0));
                        item(ui, if collapsed { t!("Déplier", "Unfold") } else { t!("Replier", "Fold") }, SearchAct::Fold(fi));
                        ui.separator();
                        if s.show_replace {
                            item(ui, t!("Remplacer dans ce fichier", "Replace in this file"), SearchAct::Replace(fi, None));
                        }
                        item(ui, t!("Écarter ce fichier des résultats", "Drop this file from the results"), SearchAct::Dismiss(fi, None));
                        ui.separator();
                        item(ui, t!("Afficher dans le gestionnaire de fichiers", "Show in the file manager"), SearchAct::Reveal(fi));
                        item(ui, t!("Copier le chemin", "Copy the path"), SearchAct::Copy(f.path.display().to_string()));
                        item(ui, t!("Copier le chemin relatif", "Copy the relative path"), SearchAct::Copy(f.rel.clone()));
                    });
                    continue;
                };
                let hit = &f.hits[h];
                let syntax = s.syntaxes.entry(fi).or_insert_with(|| hl.detect(Some(&f.path), ""));
                let spans = s.colors.entry((fi, h)).or_insert_with(|| hl.line_spans(syntax, &hit.preview));
                let mut job = LayoutJob::default();
                // the column is narrow: a match far in its line is brought near its start
                let from = near(&hit.preview, hit.start, 14);
                if from > 0 {
                    job.append("…", 0.0, TextFormat::simple(font.clone(), weak));
                }
                append_colored(&mut job, &hit.preview, from, hit.start, spans, &font, fg);
                let matched = &hit.preview[hit.start..hit.end];
                match &preview_re {
                    Some(re) => {
                        job.append(matched, 0.0, old_fmt.clone());
                        // a line break of the replacement, on the one line of the result
                        let new = search::replacement_preview(re, matched, &s.replacement, s.done.regex, s.q.preserve).replace('\n', "↵");
                        job.append(&new, 0.0, new_fmt.clone());
                    }
                    None => job.append(matched, 0.0, match_fmt.clone()),
                }
                append_colored(&mut job, &hit.preview, hit.end, hit.preview.len(), spans, &font, fg);
                let x = rect.left() + 33.0;
                job.wrap = egui::text::TextWrapping { max_width: (right - x).max(20.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
                let galley = ui.fonts_mut(|fo| fo.layout_job(job));
                ui.painter().galley(egui::pos2(x, cy - galley.size().y / 2.0).round(), galley, fg);
                let ref_text = format!("{}:{}", f.rel, hit.line + 1);
                let resp = resp.on_hover_text_at_pointer(format!("{ref_text}\n{}", hit.preview));
                if resp.clicked() && !clicked_button {
                    act = Some(SearchAct::Open(fi, h));
                }
                resp.right_menu(|ui| {
                    let mut item = |ui: &mut egui::Ui, label: &str, a: SearchAct| {
                        if ui.button(label).clicked() {
                            act = Some(a);
                            ui.close();
                        }
                    };
                    item(ui, t!("Ouvrir", "Open"), SearchAct::Open(fi, h));
                    if s.show_replace {
                        item(ui, t!("Remplacer cette occurrence", "Replace this occurrence"), SearchAct::Replace(fi, Some(h)));
                    }
                    item(ui, t!("Écarter ce résultat", "Drop this result"), SearchAct::Dismiss(fi, Some(h)));
                    ui.separator();
                    item(ui, t!("Afficher dans le gestionnaire de fichiers", "Show in the file manager"), SearchAct::Reveal(fi));
                    item(ui, t!("Copier la référence fichier:ligne", "Copy the file:line reference"), SearchAct::Copy(ref_text.clone()));
                });
            }
        });
        if close {
            self.search_side = false;
        }
        if go {
            self.start_search();
        }
        match act {
            Some(SearchAct::Open(f, h)) => {
                self.open_hit(f, h);
                ui.ctx().memory_mut(|m| m.request_focus(editor_id()));
            }
            Some(SearchAct::Fold(f)) => {
                let s = &mut self.search;
                if !s.collapsed.remove(&f) {
                    s.collapsed.insert(f);
                }
                s.rebuild_rows();
            }
            Some(SearchAct::Dismiss(f, h)) => self.search.dismiss(f, h),
            Some(SearchAct::Replace(f, h)) => self.replace_in_files(Some((f, h))),
            Some(SearchAct::ReplaceAll) => self.confirm = Some(Confirm::ReplaceInFiles),
            Some(SearchAct::Reveal(f)) => {
                if let Some(p) = self.search.files.get(f).map(|f| f.path.clone()) {
                    self.reveal(&p);
                }
            }
            Some(SearchAct::Copy(t)) => {
                ui.ctx().copy_text(t.clone());
                self.set_status(tf!("Copié : {t}", "Copied: {t}"));
            }
            None => {}
        }
    }

}

/// A field with its buttons in the same frame, at its right; lit while it has the keyboard.
fn field(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> egui::Response) -> egui::Response {
    let v = ui.visuals().clone();
    let r = egui::Frame::NONE
        .fill(v.extreme_bg_color)
        .stroke(egui::Stroke::new(1.0_f32, v.widgets.noninteractive.bg_stroke.color))
        .corner_radius(4.0)
        .inner_margin(egui::Margin { left: 8, right: 2, top: 1, bottom: 1 })
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.spacing_mut().button_padding.x = 5.0;
            ui.horizontal(|ui| ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), add).inner).inner
        });
    if r.inner.has_focus() {
        ui.painter().rect_stroke(r.response.rect, 4.0, egui::Stroke::new(1.0_f32, v.selection.stroke.color), egui::StrokeKind::Middle);
    }
    r.inner
}

fn line_edit(ui: &mut egui::Ui, text: &mut String, hint: &str) -> egui::Response {
    ui.add(egui::TextEdit::singleline(text).frame(egui::Frame::NONE).align(Align2::LEFT_CENTER).desired_width(f32::INFINITY).hint_text(hint))
}

/// Where to start `text` for what is at byte `at` to be seen: its start, or `n` characters before.
fn near(text: &str, at: usize, n: usize) -> usize {
    if text[..at].chars().count() <= n + 6 { 0 } else { text[..at].char_indices().rev().nth(n - 1).map_or(0, |(i, _)| i) }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_far_match_is_brought_near() {
        assert_eq!(super::near("abc match", 4, 14), 0);
        let t = "é".repeat(40) + "match";
        assert_eq!(super::near(&t, 80, 14), 80 - 28);
    }
}
