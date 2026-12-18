//! Editor panels: split view, view tabs, document bodies.

use super::*;

impl App {
    pub(super) fn is_split(&self) -> bool {
        self.docs.iter().any(|d| d.pane == 1)
    }

    /// Places new documents in the active panel, closes a panel left empty, and makes the
    /// active panel follow the active document (however it was activated).
    pub(super) fn normalize_panes(&mut self) {
        let focused = self.panes.focused;
        for d in self.docs.iter_mut().filter(|d| d.pane == document::NO_PANE) {
            d.pane = focused;
        }
        if !self.docs.iter().any(|d| d.pane == 0) {
            self.docs.iter_mut().for_each(|d| d.pane = 0);
        }
        self.panes.focused = self.docs.get(self.active).map_or(0, |d| d.pane);
        if let Some(d) = self.docs.get(self.active) {
            self.panes.active[self.panes.focused as usize] = Some(d.uid);
        }
        let other = 1 - self.panes.focused as usize;
        let ok = self.panes.active[other].is_some_and(|u| self.docs.iter().any(|d| d.uid == u && d.pane as usize == other));
        if !ok {
            self.panes.active[other] = self.docs.iter().rev().find(|d| d.pane as usize == other).map(|d| d.uid);
        }
    }

    /// Document shown in `pane`.
    pub(super) fn pane_doc(&self, pane: u8) -> Option<usize> {
        if pane == self.panes.focused {
            return (self.active < self.docs.len()).then_some(self.active);
        }
        let uid = self.panes.active[pane as usize]?;
        self.docs.iter().position(|d| d.uid == uid)
    }

    /// Sends tab `i` to the other panel (creating the split in `dir` if needed) and focuses it.
    pub(super) fn split_tab(&mut self, i: usize, dir: Option<SplitDir>) {
        // a tab opened since the last frame has no panel yet (NO_PANE)
        self.normalize_panes();
        let Some(d) = self.docs.get(i) else { return };
        let pane = d.pane;
        let alone = self.docs.iter().filter(|x| x.pane == pane).count() == 1;
        if alone && !self.is_split() {
            self.set_status(t!("Ouvre un deuxième fichier pour diviser l'éditeur (un fichier ne peut être que dans un panneau).", "Open a second file to split the editor (a file can only be in one pane)."));
            return;
        }
        if let Some(dir) = dir {
            self.panes.split_dir = dir;
        }
        self.docs[i].pane = 1 - pane;
        self.activate_tab(i);
    }

    pub(super) fn unsplit(&mut self) {
        self.docs.iter_mut().for_each(|d| d.pane = 0);
        self.panes.focused = 0;
    }

    pub(super) fn activate_tab(&mut self, i: usize) {
        let (old, new) = (self.docs.get(self.active).map(|d| d.uid), self.docs.get(i).map(|d| d.uid));
        if old != new && old.is_some() {
            self.panes.prev_tab = old;
        }
        self.active = i;
        self.pending_focus = true;
    }

    /// The banners above the code, one at a time, the most pressing first: the next one shows once
    /// it is answered.
    pub(super) fn banners(&mut self, ui: &mut egui::Ui, i: usize, pane: u8) {
        let before = crate::view_bar::notices(ui.ctx());
        let shown = |ui: &egui::Ui| crate::view_bar::notices(ui.ctx()) != before;
        self.conflict_bar(ui, i, pane);
        if !shown(ui) {
            self.disk_bar(ui, i, pane);
        }
        if !shown(ui) {
            self.trust_bar(ui, i, pane);
        }
        if !shown(ui) {
            self.pack_bar(ui, i, pane);
        }
    }

    /// One panel of a split editor: its tabs and its editor.
    pub(super) fn pane_ui(&mut self, ui: &mut egui::Ui, pane: u8) -> Option<egui::Response> {
        self.tabs_strip(ui, Some(pane));
        let rect = ui.available_rect_before_wrap();
        self.panes.drop_zones.panes.push((pane, rect));
        let i = self.pane_doc(pane)?;
        self.breadcrumbs_ui(ui, i, pane);
        self.banners(ui, i, pane);
        self.md_toolbar_ui(ui, i, pane);
        let focused = pane == self.panes.focused;
        let id = if focused { editor_id() } else { editor_view::other_editor_id() };
        let r = self.doc_body(ui, i, id, focused);
        focused.then_some(r?)
    }

    /// Body of tab `i`: the editor, an image, or a Markdown preview. Returns the editor's response.
    pub(super) fn doc_body(&mut self, ui: &mut egui::Ui, i: usize, id: egui::Id, focused: bool) -> Option<egui::Response> {
        match self.docs.get(i)?.view {
            document::View::Text => {
                let tests = self.test_marks(i);
                let (debug, exec_line) = self.debug_marks(i);
                let matches: &[(usize, usize)] = if focused && self.find.open { &self.find.matches } else { &[] };
                // a file Claude changed: its changes in green and red in the text, as in a diff
                let by_claude = self.docs.get(i).and_then(|d| d.path.as_deref()).is_some_and(|p| self.claude_changed_files().iter().any(|c| c == p));
                // Python: the ruler at the line length of the project's linter, when it sets one
                // (the linter warns past it; a ruler elsewhere would say otherwise)
                let project_ruler: Option<[usize; 1]> = self.docs.get(i).and_then(|d| d.path.as_deref()).filter(|p| lint::lang_of(p) == Some("python")).and_then(|p| {
                    let root = self.repo_for(p).or_else(|| self.root.clone())?;
                    lint::project_line_length(&root).map(|n| [n])
                });
                let doc = self.docs.get_mut(i)?;
                let s = &self.settings;
                // the settings of the file's language over the general ones
                let lang = s.lang_of(doc.path.as_deref());
                let opts = editor_view::ViewOpts {
                    font_size: s.font_size,
                    line_height: s.line_height,
                    minimap: s.show_minimap,
                    wrap: lang.word_wrap,
                    inline_diff: s.inline_diff || by_claude,
                    sticky: s.sticky_scroll,
                    rulers: project_ruler.as_ref().map_or(&lang.rulers[..], |r| &r[..]),
                    notes: doc.path.as_ref().and_then(|p| self.pr.notes.get(p)).map_or(&[], |v| &v[..]),
                    tests: &tests,
                    rainbow: lang.rainbow_brackets,
                    whitespace: lang.show_whitespace,
                    debug,
                    exec_line,
                    blame_gutter: self.blame.gutter && doc.path.is_some(),
                    cursor_shape: &s.cursor_shape,
                    cursor_blink: s.cursor_blink,
                    line_numbers: s.line_numbers,
                    relative_numbers: s.relative_line_numbers,
                    current_line: s.current_line_highlight,
                    indent_guides: lang.indent_guides,
                    scroll_beyond: s.scroll_beyond_last_line,
                    scroll_margin: s.vertical_scroll_margin,
                    selection_highlight: s.selection_highlight,
                    hover_docs: s.hover_popover,
                    git_gutter: s.git_gutter,
                };
                let r = editor_view::show(ui, doc, &self.hl, &opts, matches, id);
                // a commit clicked in the blame of the gutter: in the Git view
                let open = doc.blame_open.take().zip(doc.path.clone());
                let test = doc.test_pick.take();
                self.blame_popup(ui.ctx(), i);
                if let Some((hash, path)) = open {
                    if let Some(repo) = self.repo_for(&path) {
                        self.git_show_commit(repo, hash);
                    }
                }
                if let Some(t) = test {
                    self.run_tests(t);
                }
                self.conflict_picked(i);
                Some(r)
            }
            document::View::Image => {
                self.image_view(ui, i);
                None
            }
            document::View::Preview(src) => {
                self.markdown_view(ui, src);
                None
            }
            document::View::Welcome => {
                egui::CentralPanel::default().frame(egui::Frame::NONE.fill(self.hl.colors.bg)).show(ui, |ui| self.welcome_ui(ui));
                None
            }
            document::View::Claude => {
                let uid = self.docs[i].uid;
                // one tab for every conversation: their list on the left, always there, even with
                // a single conversation: its « + » starts the next one
                let mut act = None;
                // as the tree of the files: on the panels' surface, a line at its edge
                let fill = self.hl.surfaces().surface;
                let edge = self.hl.edge();
                // Ctrl+B hides it, as the tree
                if self.show_sidebar {
                egui::Panel::left(egui::Id::unique("claude_list").with(uid))
                    .resizable(true)
                    .default_size(260.0)
                    .size_range(180.0..=480.0)
                    .show_separator_line(false)
                    .frame(egui::Frame::NONE.fill(fill))
                    .show(ui, |ui| {
                        let r = ui.max_rect();
                        ui.painter().vline(r.right() - 0.5, r.y_range(), egui::Stroke::new(1.0_f32, edge));
                        act = self.claude_list_ui(ui, uid);
                    });
                }
                // the files changed in its repository, at the right (none changed, or not in a Git repository: no panel)
                let changes = self.claude_repo_status(uid).is_some_and(|(_, st)| !st.entries.is_empty());
                // with the commands Claude hands over (nothing runs before a click)
                let cards = !self.claude.cards.is_empty();
                if changes || cards {
                    // the files and the diff of one under them: a third of the width at first
                    let full = ui.available_width();
                    let wide = self.claude_review.as_ref().is_some_and(|r| r.wide);
                    let panel = egui::Panel::right(egui::Id::unique("claude_changes").with(uid).with(wide));
                    let panel = if wide { panel.exact_size(full * 0.62) } else { panel.resizable(true).default_size((full * 0.32).max(420.0)) };
                    panel
                        .size_range(220.0..=1000.0)
                        .show_separator_line(false)
                        .frame(egui::Frame::NONE.fill(fill))
                        .show(ui, |ui| {
                            let r = ui.max_rect();
                            ui.painter().vline(r.left() + 0.5, r.y_range(), egui::Stroke::new(1.0_f32, edge));
                            let frame = egui::Frame::NONE.inner_margin(egui::Margin { left: 12, right: 12, top: 8, bottom: 2 });
                            if cards && changes {
                                egui::Panel::bottom(egui::Id::unique("claude_cards").with(uid))
                                    .frame(frame)
                                    .resizable(false)
                                    .show(ui, |ui| self.claude_cards_ui(ui));
                            } else if cards {
                                frame.show(ui, |ui| self.claude_cards_ui(ui));
                            }
                            if let Some(a) = changes.then(|| self.claude_changes_ui(ui, uid)).flatten() {
                                act = Some(a);
                            }
                        });
                }
                egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| self.claude_show(ui, uid));
                if let Some(a) = act {
                    self.claude_list_act(a, uid);
                }
                None
            }
            document::View::PullRequests => {
                // its column at the left from the top, as the tree
                egui::CentralPanel::default().frame(egui::Frame::NONE.fill(self.hl.colors.bg)).show(ui, |ui| self.pulls_ui(ui));
                None
            }
            document::View::Git => {
                crate::view_bar::header(egui::Id::unique("git_bar").with(self.docs[i].uid), ui).show(ui, |ui| {
                    crate::view_bar::style(ui);
                    self.git_bar(ui);
                });
                crate::app::work_panel(ui).show(ui, |ui| self.history_ui(ui));
                None
            }
            document::View::Settings => {
                egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| self.prefs_ui(ui));
                None
            }
            document::View::History => {
                crate::app::work_panel(ui).show(ui, |ui| self.line_history_ui(ui));
                None
            }
            document::View::Ext(key) => {
                crate::app::work_panel(ui).show(ui, |ui| self.ext_view_ui(ui, key));
                None
            }
            document::View::Help => {
                let (key, text) = if crate::i18n::en() {
                    ("guide_en", include_str!("../../assets/guide.en.md"))
                } else {
                    ("guide", include_str!("../../assets/guide.md"))
                };
                self.guide_view(ui, key, text);
                None
            }
            document::View::Search => {
                // on the editor's background, as in Zed
                let bg = ui.visuals().extreme_bg_color;
                let m = egui::Margin { left: 12, right: 12, top: 10, bottom: 4 };
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE.fill(bg).inner_margin(m))
                    .show(ui, |ui| self.search_ui(ui));
                None
            }
            document::View::Terminal(id) => {
                if self.term.cwd.is_none() {
                    self.term.cwd = self.root.clone();
                }
                let shell = self.term_shell();
                self.term.tab_ui(ui, id, shell.as_deref(), self.hl.colors, self.hl.is_light());
                None
            }
        }
    }

    /// Adds a read-only tab showing `view` (search, terminal) in the focused panel and shows it.
    pub(super) fn open_view_tab(&mut self, view: document::View, title: String) {
        if let Some(i) = self.docs.iter().position(|d| d.view == view) {
            self.activate_tab(i);
            return;
        }
        let uid = self.next_uid();
        let mut d = Document::new(uid, self.settings.tab_size, self.settings.translate_tabs_to_spaces);
        d.view = view;
        d.read_only = true;
        d.title_override = Some(title);
        self.docs.push(d);
        self.activate_tab(self.docs.len() - 1);
    }

    /// The "find in files" panel in an editor tab (instead of the bottom panel).
    pub(super) fn open_search_tab(&mut self) {
        self.open_view_tab(document::View::Search, t!("Recherche", "Search").into());
        self.search.focus = true;
    }

    /// A new terminal in an editor tab (it can be split beside a file like any tab).
    pub(super) fn open_terminal_tab(&mut self) {
        if self.term.cwd.is_none() {
            self.term.cwd = self.root.clone();
        }
        let shell = self.term_shell();
        let ctx = self.egui_ctx.clone();
        match self.term.open_tab(&ctx, shell.as_deref(), None) {
            Ok((id, title)) => self.open_view_tab(document::View::Terminal(id), title),
            Err(e) => self.set_error(tf!("Terminal impossible à ouvrir : {e}", "Cannot open a terminal: {e}")),
        }
    }

    /// Terminals moved into the editor ("⇱ Onglet"), or started from a terminal tab, get their tab;
    /// terminal tabs follow the title of their shell.
    pub(super) fn sync_terminal_tabs(&mut self) {
        if let Some(id) = self.term.dock_request.take() {
            self.term.set_docked(id, true);
            if self.bottom == Some(BottomTab::Terminal) && !self.term.has_panel_sessions() {
                // the panel would open a new terminal at once: close it instead
                self.bottom = None;
            }
        }
        // "⇲ Panneau du bas": its tab goes, the panel shows it
        let docked = self.term.docked_ids();
        let back = self.docs.iter().position(|d| matches!(d.view, document::View::Terminal(id) if !docked.contains(&id) && self.term.title_of(id).is_some()));
        if let Some(i) = back {
            self.close_tab(i, true);
            self.bottom = Some(BottomTab::Terminal);
        }
        for id in docked {
            if !self.docs.iter().any(|d| d.view == document::View::Terminal(id)) {
                let title = self.term.title_of(id).unwrap_or_default();
                self.open_view_tab(document::View::Terminal(id), title);
            }
        }
        for d in self.docs.iter_mut() {
            if let document::View::Terminal(id) = d.view {
                if let Some(t) = self.term.title_of(id) {
                    if d.title_override.as_ref() != Some(&t) {
                        d.title_override = Some(t);
                    }
                }
            }
        }
    }

    fn image_view(&mut self, ui: &mut egui::Ui, i: usize) {
        let Some(path) = self.docs[i].path.clone() else { return };
        let uri = crate::images::file_uri(&path);
        let bg = self.hl.colors.bg;
        let mut zoom = self.docs[i].zoom;
        egui::Panel::top(egui::Id::unique("image_bar").with(i)).show(ui, |ui| {
            ui.horizontal(|ui| {
                let size = egui::Image::new(uri.as_str()).load_for_size(ui.ctx(), egui::Vec2::splat(4096.0)).ok().and_then(|t| t.size());
                if let Some(s) = size {
                    ui.label(RichText::new(format!("{} × {} px", s.x as u32, s.y as u32)).strong());
                }
                if let Ok(m) = std::fs::metadata(&path) {
                    let kb = m.len() as f64 / 1024.0;
                    ui.label(RichText::new(if kb < 1024.0 { tf!("{kb:.1} Ko", "{kb:.1} KB") } else { tf!("{:.1} Mo", "{:.1} MB", kb / 1024.0) }).weak());
                }
                ui.separator();
                if ui.selectable_label(zoom == 0.0, t!("Ajuster", "Fit")).clicked() {
                    zoom = 0.0;
                }
                for (label, z) in [("50 %", 0.5), ("100 %", 1.0), ("200 %", 2.0)] {
                    if ui.selectable_label(zoom == z, label).clicked() {
                        zoom = z;
                    }
                }
                if ui.button(t!("Afficher dans le gestionnaire de fichiers", "Show in the file manager")).clicked() {
                    let _ = crate::os::reveal(&path);
                }
            });
        });
        egui::CentralPanel::default().frame(egui::Frame::NONE.fill(bg)).show(ui, |ui| {
            egui::ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
                let avail = ui.available_size();
                let img = egui::Image::new(uri.as_str()).show_loading_spinner(true);
                let img = match zoom {
                    0.0 => img.max_size(avail - egui::vec2(24.0, 24.0)).fit_to_original_size(1.0).maintain_aspect_ratio(true),
                    z => img.fit_to_original_size(z),
                };
                ui.vertical_centered(|ui| {
                    ui.add_space(12.0);
                    ui.add(img);
                });
            });
        });
        self.docs[i].zoom = zoom;
    }

    fn markdown_view(&mut self, ui: &mut egui::Ui, src: u64) {
        let Some(d) = self.docs.iter().find(|d| d.uid == src) else {
            ui.label(RichText::new(t!("Le fichier Markdown de cet aperçu a été fermé.", "The Markdown file of this preview was closed.")).weak());
            return;
        };
        // the text cut into pieces once per version, not at each frame
        if self.md_preview.as_ref().is_none_or(|p| p.key != (src, d.version)) {
            // its images: files of the project (of its folder when it is outside), or web addresses
            let dir = d.path.as_deref().and_then(Path::parent).map(Path::to_path_buf);
            let root = match (&self.root, &dir) {
                (Some(r), Some(dir)) if dir.starts_with(r) => Some(r.clone()),
                _ => dir.clone(),
            };
            let old = self.md_preview.take().filter(|p| p.key.0 == src);
            let chunks = md_chunks(&d.rope.to_string());
            // the heights measured before kept while the pieces are the same: no jump while typing
            let same = |k: usize, c: &MdChunk| old.as_ref().is_some_and(|o| o.chunks.get(k) == Some(c));
            let heights = chunks.iter().enumerate().map(|(k, c)| if same(k, c) { old.as_ref().map_or(0.0, |o| o.heights[k]) } else { 0.0 }).collect();
            let shown = chunks
                .iter()
                .enumerate()
                .map(|(k, c)| match c {
                    _ if same(k, c) => old.as_ref().map_or(String::new(), |o| o.shown[k].clone()),
                    MdChunk::Mermaid(_) => String::new(),
                    MdChunk::Md(md) => md::rewrite_images(md, |dest| match (&dir, &root) {
                        (Some(dir), Some(root)) => md::preview_image(dir, root, dest),
                        _ => crate::os::web_url(dest).map(|_| dest.to_string()),
                    }),
                })
                .collect();
            self.md_preview = Some(MdPreview { key: (src, d.version), chunks, shown, heights, width: old.map_or(0.0, |o| o.width) });
        }
        let bg = self.hl.colors.bg;
        let cache = &mut self.md_cache;
        let Some(p) = self.md_preview.as_mut() else { return };
        egui::CentralPanel::default().frame(egui::Frame::NONE.fill(bg)).show(ui, |ui| {
            egui::ScrollArea::vertical().id_salt(("md_preview", src)).auto_shrink([false, false]).show(ui, |ui| {
                let w = ui.available_width().min(880.0);
                let pad = ((ui.available_width() - w) / 2.0).max(16.0);
                if (p.width - w).abs() > 0.5 {
                    p.width = w;
                    p.heights.iter_mut().for_each(|h| *h = 0.0);
                }
                padded(ui, pad, 16.0, 40.0, |ui| {
                    ui.set_max_width(w);
                    let clip = ui.clip_rect();
                    for (k, chunk) in p.chunks.iter().enumerate() {
                        let top = ui.cursor().top();
                        // a piece measured and out of sight: only its place is kept
                        let h = p.heights[k];
                        if h > 0.0 && (top > clip.bottom() || top + h < clip.top()) {
                            ui.allocate_space(egui::vec2(w, h));
                            continue;
                        }
                        match chunk {
                            MdChunk::Mermaid(code) => {
                                ui.add_space(6.0);
                                super::mermaid::show(ui, code);
                                ui.add_space(10.0);
                            }
                            MdChunk::Md(_) => {
                                let viewer = egui_commonmark::CommonMarkViewer::new().explicit_image_uri_scheme(true);
                                viewer.max_image_width(Some(w as usize)).show(ui, cache, &p.shown[k]);
                            }
                        }
                        p.heights[k] = ui.cursor().top() - top;
                    }
                });
            });
        });
    }

    /// The guide: its intro, then a row of buttons to each `##` section (they scroll to it), then
    /// the sections, each under a rule.
    fn guide_view(&mut self, ui: &mut egui::Ui, key: &str, text: &str) {
        let bg = self.hl.colors.bg;
        let accent = self.hl.colors.accent;
        // cut into sections once (55 KB of Markdown), not at each frame
        if self.guide.as_ref().is_none_or(|g| g.key != key) {
            let (intro, sections) = md::sections(text);
            let heights = vec![0.0; sections.len()];
            self.guide = Some(GuideView { key: key.to_string(), intro, sections, heights, width: 0.0 });
        }
        let Some(g) = self.guide.as_mut() else { return };
        let mut go_to = None;
        let cache = &mut self.md_cache;
        egui::CentralPanel::default().frame(egui::Frame::NONE.fill(bg)).show(ui, |ui| {
            egui::ScrollArea::vertical().id_salt(key).auto_shrink([false, false]).show(ui, |ui| {
                let w = ui.available_width().min(880.0);
                let pad = ((ui.available_width() - w) / 2.0).max(16.0);
                if (g.width - w).abs() > 0.5 {
                    g.width = w;
                    g.heights.iter_mut().for_each(|h| *h = 0.0);
                }
                padded(ui, pad, 16.0, 40.0, |ui| {
                    ui.set_max_width(w);
                    egui_commonmark::CommonMarkViewer::new().show(ui, cache, &g.intro);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                        for (i, (title, _)) in g.sections.iter().enumerate() {
                            let chip = egui::Button::new(RichText::new(title).small().color(accent)).corner_radius(12.0);
                            if ui.add(chip).clicked() {
                                go_to = Some(i);
                            }
                        }
                    });
                    ui.add_space(12.0);
                    let clip = ui.clip_rect();
                    for (i, (_, body)) in g.sections.iter().enumerate() {
                        let top = ui.cursor().top();
                        // a section measured and out of sight: only its place is kept
                        let h = g.heights[i];
                        if h > 0.0 && go_to != Some(i) && (top > clip.bottom() || top + h < clip.top()) {
                            ui.allocate_space(egui::vec2(w, h));
                            continue;
                        }
                        let r = ui.scope(|ui| {
                            ui.separator();
                            egui_commonmark::CommonMarkViewer::new().show(ui, cache, body);
                        });
                        g.heights[i] = ui.cursor().top() - top;
                        if go_to == Some(i) {
                            r.response.scroll_to_me(Some(egui::Align::TOP));
                        }
                    }
                });
            });
        });
    }

    /// Opens (or shows) the rendered preview of the active Markdown file, in its panel or beside it.
    pub(super) fn markdown_preview(&mut self, side: bool) {
        let Some(d) = self.docs.get(self.active) else { return };
        let is_md = d.syntax.contains("Markdown") || d.path.as_deref().is_some_and(|p| p.extension().is_some_and(|e| e == "md" || e == "markdown"));
        if !is_md {
            self.set_status(t!("L'aperçu est pour les fichiers Markdown (.md)", "The preview is for Markdown files (.md)"));
            return;
        }
        let (src, title, src_pane) = (d.uid, d.title(), d.pane);
        let src_idx = self.active;
        if let Some(i) = self.docs.iter().position(|x| x.view == document::View::Preview(src)) {
            if side {
                self.docs[i].pane = 1 - src_pane;
                self.active = src_idx;
            } else {
                self.activate_tab(i);
            }
            return;
        }
        let uid = self.next_uid();
        let mut p = Document::new(uid, self.settings.tab_size, self.settings.translate_tabs_to_spaces);
        p.view = document::View::Preview(src);
        p.read_only = true;
        p.title_override = Some(tf!("Aperçu : {title}", "Preview: {title}"));
        p.pane = if side { 1 - src_pane } else { src_pane };
        self.docs.push(p);
        if side {
            // keep typing in the source, the preview follows beside it
            self.panes.split_dir = SplitDir::Right;
            self.active = src_idx;
        } else {
            self.active = self.docs.len() - 1;
        }
    }

    /// Bar above a file changed or deleted by another program while it had unsaved changes:
    /// which version to keep (saving without choosing asks first).
    pub(super) fn disk_bar(&mut self, ui: &mut egui::Ui, i: usize, pane: u8) {
        let Some(change) = self.docs.get(i).and_then(|d| d.disk_change) else { return };
        let (mut reload, mut keep, mut close) = (false, false, false);
        let (fill, edge) = (self.hl.colors.bg, self.hl.edge());
        crate::view_bar::notice(ui, ("disk", pane), fill, edge, |ui| {
                ui.horizontal_wrapped(|ui| {
                    match change {
                        document::DiskChange::Changed => {
                            ui.label(RichText::new(t!("⚠ Ce fichier a été modifié par un autre programme", "⚠ This file was changed by another program")).color(warn()));
                            reload = ui.button(t!("Recharger la version du disque", "Reload the version on disk")).on_hover_text(t!("Tes changements non enregistrés sont remplacés (Ctrl+Z pour les retrouver)", "Your unsaved changes are replaced (Ctrl+Z to get them back)")).clicked();
                            keep = ui.button(t!("Garder la mienne", "Keep mine")).on_hover_text(t!("Le prochain enregistrement écrase la version du disque", "The next save overwrites the version on disk")).clicked();
                        }
                        document::DiskChange::Deleted => {
                            ui.label(RichText::new(t!("⚠ Ce fichier a été supprimé du disque", "⚠ This file was deleted from the disk")).color(warn()));
                            close = ui.button(t!("Fermer l'onglet", "Close the tab")).clicked();
                            keep = ui.button(t!("Le garder", "Keep it")).on_hover_text(t!("Ctrl+S le recrée", "Ctrl+S creates it again")).clicked();
                        }
                    }
                });
        });
        if reload {
            if let Err(e) = self.docs[i].reload_from_disk() {
                self.set_error(tf!("Rechargement impossible : {e}", "Cannot reload: {e}"));
            }
        }
        if keep {
            self.docs[i].disk_change = None;
        }
        if close {
            self.close_tab(i, false);
        }
    }

    /// "dossier › fichier › Classe › méthode" above the editor; a click goes to the symbol.
    pub(super) fn breadcrumbs_ui(&mut self, ui: &mut egui::Ui, i: usize, pane: u8) {
        if !self.settings.breadcrumbs {
            return;
        }
        let root = self.root.clone();
        let untrusted = self.trust_pending(i);
        let (mut trust, mut later) = (false, false);
        let Some(d) = self.docs.get_mut(i) else { return };
        // the views (Claude, Git, GitHub, Docker, terminal…) have their own bar: no room lost
        if !matches!(d.view, document::View::Text | document::View::Image | document::View::Preview(_)) {
            return;
        }
        let line = d.rope.char_to_line(d.primary_sel().head);
        // folders of the path (relative to the project), with their absolute path for the menus
        let mut dirs: Vec<(String, Option<PathBuf>)> = Vec::new();
        let file = match &d.path {
            Some(p) => {
                let base = root.as_ref().filter(|r| p.starts_with(r)).cloned().unwrap_or_default();
                let rel = p.strip_prefix(&base).unwrap_or(p);
                let mut acc = base.clone();
                let mut comps: Vec<(String, Option<PathBuf>)> = rel
                    .components()
                    .map(|c| {
                        acc.push(c.as_os_str());
                        (c.as_os_str().to_string_lossy().into_owned(), Some(acc.clone()))
                    })
                    .collect();
                let f = comps.pop().map(|c| c.0).unwrap_or_default();
                if comps.len() > 3 {
                    comps.drain(..comps.len() - 3);
                    comps.insert(0, ("…".into(), None));
                }
                dirs = comps;
                f
            }
            None => d.title(),
        };
        let chain: Vec<(String, symbols::Kind, usize)> =
            symbols::path_at(d.symbols_lazy(), line).iter().map(|s| (s.name.clone(), s.kind, s.line)).collect();
        // the symbols kept while typing: computed again once it pauses
        if let Some(w) = d.symbols_wait() {
            ui.ctx().request_repaint_after(w);
        }
        let is_md = d.view == document::View::Text && d.syntax.contains("Markdown");
        let (mut goto, mut list, mut preview, mut open, mut reveal) = (None, false, false, None, None);
        let mut copy = None;
        let has_path = d.path.is_some();
        let bg = self.hl.colors.bg;
        let text = ui.visuals().text_color();
        // as in Zed: the path in the font of the code (`src/app/panes.rs › App › f`), on the
        // editor's background (one with the tab shown), a line between it and the text
        let mono = egui::FontId::monospace((self.settings.font_size - 0.5).max(9.0));
        egui::Panel::top(egui::Id::unique("crumbs").with(pane))
            .exact_size(TAB_STRIP_H)
            .frame(egui::Frame::NONE.fill(bg).inner_margin(egui::Margin { left: 16, right: 10, top: 0, bottom: 0 }))
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.spacing_mut().button_padding = egui::vec2(3.0, 1.0);
                    // as in Zed: plain text, no frame around each folder; a soft background
                    // under the pointer (and while its menu is open)
                    {
                        let w = &mut ui.visuals_mut().widgets;
                        let soft = w.hovered.weak_bg_fill.gamma_multiply(0.6);
                        w.inactive.weak_bg_fill = Color32::TRANSPARENT;
                        w.inactive.bg_fill = Color32::TRANSPARENT;
                        for v in [&mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
                            v.bg_stroke = egui::Stroke::NONE;
                            v.corner_radius = egui::CornerRadius::same(4);
                            v.expansion = 0.0;
                        }
                        for v in [&mut w.hovered, &mut w.active, &mut w.open] {
                            v.weak_bg_fill = soft;
                            v.bg_fill = soft;
                        }
                    }
                    let weak = ui.visuals().weak_text_color();
                    let sep = |ui: &mut egui::Ui| {
                        ui.label(RichText::new(" › ").font(mono.clone()).color(weak));
                    };
                    let slash = |ui: &mut egui::Ui| {
                        ui.label(RichText::new("/").font(mono.clone()).color(weak));
                    };
                    for (dname, dir) in &dirs {
                        match dir {
                            // a folder: its files and folders in a menu
                            Some(dir) => {
                                let r = ui.menu_button(RichText::new(dname).font(mono.clone()).color(text), |ui| {
                                    ui.set_max_height(420.0);
                                    if ui.button(t!("Afficher dans l'arborescence", "Show in the tree")).clicked() {
                                        reveal = Some(dir.clone());
                                        ui.close();
                                    }
                                    ui.separator();
                                    // read again every 2 s, not at every frame (slow on network folders)
                                    type Entries = std::sync::Arc<Vec<(String, PathBuf, bool)>>;
                                    let id = egui::Id::unique(("crumb_entries", dir));
                                    let cached = ui.ctx().data(|d| d.get_temp::<(Instant, Entries)>(id)).filter(|(t, _)| t.elapsed() < Duration::from_secs(2));
                                    let entries = match cached {
                                        Some((_, e)) => e,
                                        None => {
                                            let mut e: Vec<(String, PathBuf, bool)> = std::fs::read_dir(dir)
                                                .map(|rd| {
                                                    rd.flatten()
                                                        .filter(|e| e.file_name() != ".git")
                                                        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path(), e.path().is_dir()))
                                                        .collect()
                                                })
                                                .unwrap_or_default();
                                            e.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase())));
                                            let e: Entries = std::sync::Arc::new(e);
                                            ui.ctx().data_mut(|d| d.insert_temp(id, (Instant::now(), e.clone())));
                                            e
                                        }
                                    };
                                    egui::ScrollArea::vertical().max_height(380.0).show(ui, |ui| {
                                        for (name, path, is_dir) in entries.iter().cloned() {
                                            let label = if is_dir { format!("📁 {name}") } else { name };
                                            if ui.button(label).clicked() {
                                                if is_dir {
                                                    reveal = Some(path);
                                                } else {
                                                    open = Some(path);
                                                }
                                                ui.close();
                                            }
                                        }
                                    });
                                });
                                r.response.on_hover_text(dir.display().to_string());
                            }
                            None => {
                                ui.label(RichText::new(dname).font(mono.clone()).color(text));
                            }
                        }
                        slash(ui);
                    }
                    // as far from its `/` as the folders (they have the padding of a button)
                    if !dirs.is_empty() {
                        ui.add_space(3.0);
                    }
                    let r = ui.add(egui::Label::new(RichText::new(&file).font(mono.clone()).color(text)).sense(Sense::click())).on_hover_text(t!("Symboles du fichier (Ctrl+R)", "Symbols of the file (Ctrl+R)"));
                    if r.clicked() {
                        list = true;
                    }
                    for (name, _, l) in &chain {
                        sep(ui);
                        let text = RichText::new(name).font(mono.clone()).color(text);
                        if ui.add(egui::Label::new(text).sense(Sense::click())).on_hover_text(tf!("Aller à la ligne {}", "Go to line {}", l + 1)).clicked() {
                            goto = Some(*l);
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        // copy the path of the file; the other references in its menu (right click)
                        if has_path {
                            let (rect, r) = ui.allocate_exact_size(egui::vec2(22.0, 20.0), Sense::click());
                            let r = r.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(t!(
                                "Copier le chemin du fichier (clic droit : file:ligne, lien GitHub)",
                                "Copy the path of the file (right click: file:line, GitHub link)"
                            ));
                            let color = if r.hovered() { text } else { ui.visuals().weak_text_color() };
                            if r.hovered() {
                                ui.painter().rect_filled(rect, 4.0, ui.visuals().widgets.hovered.weak_bg_fill);
                            }
                            // two overlapping sheets, in thin lines
                            let st = egui::Stroke::new(1.2_f32, color);
                            let c = rect.center();
                            let back = egui::Rect::from_min_size(c + egui::vec2(-5.0, -6.0), egui::vec2(8.0, 9.0));
                            let front = back.translate(egui::vec2(3.0, 3.0));
                            ui.painter().rect_stroke(back, 1.5, st, egui::StrokeKind::Inside);
                            ui.painter().rect_filled(front, 1.5, bg);
                            ui.painter().rect_stroke(front, 1.5, st, egui::StrokeKind::Inside);
                            if r.clicked() {
                                copy = Some(Cmd::CopyFilePath);
                            }
                            r.context_menu(|ui| {
                                for (label, cmd) in [
                                    (t!("Copier le chemin du fichier", "Copy the path of the file"), Cmd::CopyFilePath),
                                    (t!("Copier la référence fichier:ligne", "Copy the file:line reference"), Cmd::CopyFileRef),
                                    (t!("Copier le lien GitHub de la ligne", "Copy the GitHub link of the line"), Cmd::CopyGithubLink),
                                ] {
                                    if ui.button(label).clicked() {
                                        copy = Some(cmd);
                                        ui.close();
                                    }
                                }
                            });
                        }
                        if let Some(dir) = &untrusted {
                            (trust, later) = Self::trust_inline(ui, dir);
                        }
                        if is_md {
                            if ui.small_button(t!("Aperçu", "Preview")).on_hover_text(t!("Aperçu Markdown à côté (Ctrl+K V)", "Markdown preview to the side (Ctrl+K V)")).clicked() {
                                preview = true;
                            }
                        }
                    });
                });
            });
        if let Some(dir) = untrusted {
            if trust {
                self.trust_folder(dir);
            } else if later {
                self.trust_later.insert(dir);
            }
        }
        if let Some(c) = copy {
            self.active = i;
            self.pending.push(c);
        }
        if let Some(l) = goto {
            if let Some(d) = self.docs.get_mut(i) {
                let ind = d.indent_len(l);
                d.goto_line(l, ind);
            }
            self.active = i;
            self.pending_focus = true;
        }
        if list {
            self.active = i;
            self.pending.push(Cmd::GotoSymbol);
        }
        if preview {
            self.active = i;
            self.markdown_preview(true);
        }
        if let Some(p) = open {
            self.open_path(p);
        }
        if let Some(p) = reveal {
            self.reveal_in_tree(&p);
            self.tree_nav.focus = true;
        }
    }

    /// Ends a tab drag: reorder in a tab strip, move to the other panel, or split.
    pub(super) fn resolve_tab_drag(&mut self, ctx: &egui::Context) {
        let Some(from) = self.panes.tab_drag else { return };
        let Some(p) = ctx.pointer_latest_pos() else { return };
        if from >= self.docs.len() {
            self.panes.tab_drag = None;
            return;
        }
        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        let accent = self.hl.colors.accent;
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("tab_drop")));
        let src = self.docs[from].pane;
        let split = self.is_split();
        let alone = self.docs.iter().filter(|d| d.pane == src).count() == 1;
        let zones = std::mem::take(&mut self.panes.drop_zones);
        let mut target = None;
        let hint = |r: egui::Rect, text: &str| {
            painter.rect_filled(r.shrink(4.0), 8.0, accent.gamma_multiply(0.18));
            painter.rect_stroke(r.shrink(4.0), 8.0, egui::Stroke::new(2.0_f32, accent), egui::StrokeKind::Middle);
            painter.text(r.center(), Align2::CENTER_CENTER, text, egui::FontId::proportional(16.0), accent);
        };
        if let Some((pane, _, tabs)) = zones.strips.iter().find(|(_, r, _)| r.contains(p)) {
            let k = tabs.iter().filter(|(r, _)| r.center().x < p.x).count();
            let before = tabs.get(k).map(|(_, g)| *g);
            let x = match tabs.get(k) {
                Some((r, _)) => r.left() - 1.0,
                None => tabs.last().map_or(p.x, |(r, _)| r.right() + 1.0),
            };
            let top = tabs.first().map_or(p.y - 10.0, |(r, _)| r.top() + 6.0);
            painter.rect_filled(egui::Rect::from_min_max(egui::pos2(x - 1.5, top), egui::pos2(x + 1.5, top + TAB_STRIP_H - 8.0)), 1.5, accent);
            // insertion index in the whole list: before a tab, or after the last one of the panel
            let to = before.unwrap_or_else(|| tabs.last().map_or(self.docs.len(), |(_, g)| g + 1));
            target = Some(TabDrop::Strip(*pane, to));
        } else if let Some((pane, r)) = zones.panes.iter().find(|(_, r)| r.contains(p)) {
            if *pane != src {
                hint(*r, t!("Déplacer dans ce panneau", "Move to this pane"));
                target = Some(TabDrop::Pane(*pane));
            } else if !split && !alone {
                if p.x > r.left() + r.width() * 0.6 {
                    hint(egui::Rect::from_min_max(egui::pos2(r.center().x, r.top()), r.max), t!("Diviser à droite", "Split right"));
                    target = Some(TabDrop::Split(SplitDir::Right));
                } else if p.y > r.top() + r.height() * 0.6 {
                    hint(egui::Rect::from_min_max(egui::pos2(r.left(), r.center().y), r.max), t!("Diviser en bas", "Split down"));
                    target = Some(TabDrop::Split(SplitDir::Down));
                }
            }
        }
        if !ctx.input(|i| i.pointer.primary_down()) {
            self.panes.tab_drag = None;
            match target {
                Some(TabDrop::Strip(pane, to)) => {
                    self.docs[from].pane = pane;
                    self.move_tab(from, to);
                }
                Some(TabDrop::Pane(pane)) => {
                    self.docs[from].pane = pane;
                    self.activate_tab(from);
                }
                Some(TabDrop::Split(dir)) => self.split_tab(from, Some(dir)),
                None => {}
            }
        }
    }

    /// Moves tab `from` before tab `to` (`to == len`: at the end); the moved tab becomes active.
    pub(super) fn move_tab(&mut self, from: usize, to: usize) {
        if from >= self.docs.len() {
            return;
        }
        let d = self.docs.remove(from);
        let to = if to > from { to - 1 } else { to }.min(self.docs.len());
        self.docs.insert(to, d);
        self.active = to;
        self.panes.tab_scrolled = None;
    }

    pub(super) fn close_tab(&mut self, idx: usize, force: bool) {
        let Some(doc) = self.docs.get(idx) else { return };
        if doc.is_dirty() && !force {
            self.confirm = Some(Confirm::CloseTab(doc.uid));
            return;
        }
        let was_active = idx == self.active;
        if doc.path.is_some() {
            self.ext_event("close", idx);
        }
        let d = self.docs.remove(idx);
        self.debug_keep_breakpoints(&d);
        if d.view == document::View::History {
            self.line_history = None;
        }
        if let document::View::Ext(key) = d.view {
            self.ext_view_closed(key);
        }
        // a terminal sent back to the bottom panel keeps running
        if let document::View::Terminal(id) = d.view.clone() {
            if self.term.docked_ids().contains(&id) {
                self.term.close(id);
            }
        }
        if let Some(p) = d.path {
            self.closed.push(p);
        }
        if was_active {
            // next tab of the same panel (the one on the right, else on the left)
            let same = self.docs.iter().enumerate().filter(|(_, x)| x.pane == d.pane).map(|(j, _)| j);
            self.active = same.min_by_key(|&j| (j < idx, j.abs_diff(idx))).unwrap_or(idx.min(self.docs.len().saturating_sub(1)));
        } else if idx < self.active {
            self.active -= 1;
        }
    }

    /// Shell chosen in the preferences (None: $SHELL, or cmd on Windows).
    pub(super) fn term_shell(&self) -> Option<String> {
        self.settings.shell.clone().filter(|s| !s.trim().is_empty())
    }
}

/// A piece of a Markdown preview, ready to show.
#[derive(PartialEq)]
pub(super) enum MdChunk {
    /// A Mermaid diagram drawn apart.
    Mermaid(String),
    /// Markdown (HTML written in it already turned into Markdown).
    Md(String),
}

/// The preview of a Markdown file, cut into pieces (at the headings) for one version of its text:
/// only the pieces in sight are laid out at each frame.
pub(super) struct MdPreview {
    /// (uid of the document, its version).
    key: (u64, u64),
    chunks: Vec<MdChunk>,
    /// The Markdown pieces as shown: their images checked (`md::preview_image`).
    shown: Vec<String>,
    /// Height of each piece at the last frame it was shown (0: not measured yet).
    heights: Vec<f32>,
    width: f32,
}

/// The guide shown, cut into its sections.
pub(super) struct GuideView {
    /// Which guide (its language).
    key: String,
    intro: String,
    sections: Vec<(String, String)>,
    /// Height of each section at the last frame it was shown (0: not measured yet).
    heights: Vec<f32>,
    width: f32,
}

/// `text` cut into pieces: Mermaid diagrams apart, the rest cut before each heading (outside code).
fn md_chunks(text: &str) -> Vec<MdChunk> {
    let mut out = Vec::new();
    let mut pending = String::new();
    let flush = |out: &mut Vec<MdChunk>, md: &mut String| {
        if !md.trim().is_empty() {
            out.push(MdChunk::Md(md::html_to_md(md)));
        }
        md.clear();
    };
    for part in md::parts(text) {
        match part {
            md::MdPart::Code { lang, code } if lang.eq_ignore_ascii_case("mermaid") && super::mermaid::parse_sequence(&code).is_some() => {
                flush(&mut out, &mut pending);
                out.push(MdChunk::Mermaid(code));
            }
            md::MdPart::Code { lang, code } => {
                let fence = if code.contains("```") { "~~~~" } else { "```" };
                pending.push_str(&format!("{fence}{lang}\n{code}\n{fence}\n"));
            }
            md::MdPart::Text(t) => {
                for line in t.split_inclusive('\n') {
                    if line.starts_with('#') && !pending.trim().is_empty() {
                        flush(&mut out, &mut pending);
                    }
                    pending.push_str(line);
                }
            }
            // not made by `parts`
            md::MdPart::Table { .. } => {}
        }
    }
    flush(&mut out, &mut pending);
    out
}

/// Content with `pad` on each side, `top` above and `bottom` below (a `Margin` is in whole points
/// up to 127 since egui 0.31: not enough to center a page on a wide window).
fn padded<R>(ui: &mut egui::Ui, pad: f32, top: f32, bottom: f32, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.add_space(top);
    let r = ui.available_rect_before_wrap();
    let inner = egui::Rect::from_min_max(egui::pos2(r.left() + pad, r.top()), egui::pos2(r.right() - pad, r.bottom()));
    let res = ui.scope_builder(egui::UiBuilder::new().max_rect(inner), add).inner;
    ui.add_space(bottom);
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A click on ⇲ of the second panel merges the panels; two quick clicks on ‹ › never open an
    /// empty tab.
    #[test]
    fn the_merge_button_merges_the_panels() {
        let dir = std::env::temp_dir().join(format!("florm_merge_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("settings.toml"), "check_updates = false\nlsp = false\n").unwrap();
        let _lock = config::TEST_CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("FLORM_CONFIG", &dir);
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let ctx = egui::Context::default();
        let mut app = App::with_ctx(&ctx, Some(root.clone()));
        app.open_path(root.join("src/main.rs"));
        app.open_path(root.join("src/app.rs"));
        app.split_tab(app.active, Some(SplitDir::Right));
        assert!(app.is_split());
        let screen = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 800.0)));
        let mut time = 0.0;
        let mut frame = |app: &mut App, events: Vec<egui::Event>| {
            time += 0.05;
            let out = crate::run_ui(&ctx, egui::RawInput { screen_rect: screen, events, time: Some(time), ..Default::default() }, |ui| app.central(ui));
            let mut at = None;
            fn walk(s: &egui::Shape, f: &mut Option<egui::Pos2>) {
                match s {
                    egui::Shape::Text(t) if t.galley.text() == "⇲" => *f = Some(t.pos + t.galley.rect.center().to_vec2()),
                    egui::Shape::Vec(v) => v.iter().for_each(|x| walk(x, f)),
                    _ => {}
                }
            }
            out.shapes.iter().for_each(|c| walk(&c.shape, &mut at));
            at
        };
        let mut at = None;
        for _ in 0..4 {
            at = frame(&mut app, Vec::new()).or(at);
        }
        let at = at.expect("⇲ on the second panel");
        let n = app.docs.len();
        let click = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(&mut app, vec![egui::Event::PointerMoved(at)]);
        frame(&mut app, vec![click(true)]);
        frame(&mut app, vec![click(false)]);
        frame(&mut app, Vec::new());
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!app.is_split(), "merged");
        assert_eq!(app.docs.len(), n, "no new tab");
    }
}
