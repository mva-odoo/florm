//! Panels around the editor: menus, tabs, status bar, sidebar, bottom panels.

use super::*;

mod bottom;
mod git_bar;
mod menus;
mod side_bar;
mod status;
mod tabs;

impl App {
    pub(super) fn central(&mut self, ui: &mut egui::Ui) {
        let ctx = &ui.ctx().clone();
        self.normalize_panes();
        self.panes.drop_zones = DropZones::default();
        if std::mem::take(&mut self.pending_focus) {
            ctx.memory_mut(|m| m.request_focus(editor_id()));
        }
        let mut welcome = false;
        let mut editor_resp = None;
        // nothing open: the welcome page, in a tab (the tab strip and its window buttons stay)
        if self.docs.is_empty() {
            self.open_view_tab(document::View::Welcome, t!("Accueil", "Welcome").into());
        }
        let two = self.is_split() && !self.zen;
        // the editor flat on its own background, from edge to edge
        let outer = egui::Frame::NONE.fill(self.hl.colors.bg);
        // distraction-free: the text alone, on the editor's background, about 100 columns wide
        if self.zen && self.active < self.docs.len() {
            let bg = self.hl.colors.bg;
            egui::CentralPanel::default().frame(egui::Frame::NONE.fill(bg)).show(ui, |ui| {
                let full = ui.max_rect();
                let cw = ui.fonts_mut(|f| f.glyph_width(&egui::FontId::monospace(self.settings.font_size), '0'));
                let w = (cw * 110.0).min(full.width());
                let rect = egui::Rect::from_min_size(egui::pos2(full.center().x - w / 2.0, full.top() + 24.0), egui::vec2(w, full.height() - 24.0));
                ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                    editor_resp = self.doc_body(ui, self.active, editor_id(), true);
                });
            });
            if let Some(r) = editor_resp {
                r.context_menu(|ui| self.editor_context_menu(ui));
            }
            return;
        }
        egui::CentralPanel::default().frame(outer).show(ui, |ui| {
            if two {
                let frame = egui::Frame::NONE;
                match self.panes.split_dir {
                    SplitDir::Right => {
                        let w = ui.available_width() / 2.0;
                        egui::Panel::right("pane_1").resizable(true).default_size(w).min_size(180.0).frame(frame).show(ui, |ui| {
                            let r = self.pane_ui(ui, 1);
                            editor_resp = editor_resp.take().or(r);
                        });
                    }
                    SplitDir::Down => {
                        let h = ui.available_height() / 2.0;
                        egui::Panel::bottom("pane_1").resizable(true).default_size(h).min_size(120.0).frame(frame).show(ui, |ui| {
                            let r = self.pane_ui(ui, 1);
                            editor_resp = editor_resp.take().or(r);
                        });
                    }
                }
                egui::CentralPanel::default().frame(frame).show(ui, |ui| {
                    let r = self.pane_ui(ui, 0);
                    editor_resp = editor_resp.take().or(r);
                });
                return;
            }
            self.tabs_strip(ui, None);
            let area = ui.available_rect_before_wrap();
            self.panes.drop_zones.panes.push((0, area));
            if self.active < self.docs.len() {
                self.breadcrumbs_ui(ui, self.active, 0);
                self.conflict_bar(ui, self.active, 0);
                self.disk_bar(ui, self.active, 0);
                self.trust_bar(ui, self.active, 0);
                self.pack_bar(ui, self.active, 0);
            }
            if self.active < self.docs.len() {
                editor_resp = self.doc_body(ui, self.active, editor_id(), true);
            } else {
                welcome = true;
            }
        });
        if let Some(r) = editor_resp {
            r.context_menu(|ui| self.editor_context_menu(ui));
        }
        // a click in the other panel's editor makes it the active panel
        if ctx.memory(|m| m.has_focus(editor_view::other_editor_id())) {
            if let Some(i) = self.pane_doc(1 - self.panes.focused) {
                self.active = i;
                ctx.memory_mut(|m| m.request_focus(editor_id()));
            }
        }
        self.resolve_tab_drag(ctx);
        if welcome {
            egui::CentralPanel::default().frame(egui::Frame::NONE.fill(self.hl.colors.bg)).show(ui, |ui| self.welcome_ui(ui));
        }
    }

    /// Selected text (single line) or the word under the cursor.
    pub(super) fn word_under_cursor(&self) -> String {
        let Some(d) = self.docs.get(self.active) else { return String::new() };
        let p = d.primary_sel();
        let (a, b) = if p.is_empty() { d.word_at(p.head) } else { (p.start(), p.end()) };
        let t = d.slice(a, b);
        if t.contains('\n') {
            String::new()
        } else {
            t
        }
    }

    /// Right click in the editor: actions on the line / word under the cursor.
    fn editor_context_menu(&mut self, ui: &mut egui::Ui) {
        ui.set_min_width(280.0);
        let word = self.word_under_cursor();
        let Some(d) = self.docs.get(self.active) else { return };
        let ro = d.read_only;
        let line = d.rope.char_to_line(d.primary_sel().head);
        let has_change = d.hunks.iter().any(|h| h.contains(line));
        let noqa = noqa_codes(d, line);
        let has_path = d.path.is_some();
        let has_folds = !d.folds.is_empty();
        let has_lsp = self.settings.lsp && d.path.as_deref().and_then(|p| lsp::language_of(p, &self.settings.lsp_servers)).is_some();
        let is_python = d.path.as_deref().and_then(lint::lang_of) == Some("python");
        let has_selection = !d.primary_sel().is_empty();
        let in_repo = d.path.as_deref().and_then(|p| self.repo_for(p)).is_some();
        let (km, blame_on, blame_gutter, has_root) = (&self.keymap, self.blame.on, self.blame.gutter, self.root.is_some());
        let mut chosen = None;
        let mut item = |ui: &mut egui::Ui, label: &str, cmd: Cmd, enabled: bool| {
            if !crate::features::cmd_on(cmd) {
                return;
            }
            let mod_key = if cfg!(target_os = "macos") { "Cmd" } else { "Ctrl" };
            let shortcut = match cmd {
                // handled by egui's clipboard events, not by the keymap
                Cmd::Copy => format!("{mod_key}+C"),
                Cmd::Cut => format!("{mod_key}+X"),
                Cmd::Paste => format!("{mod_key}+V"),
                _ => km.label(cmd),
            };
            if ui.add_enabled(enabled, egui::Button::new(label).shortcut_text(shortcut)).clicked() {
                chosen = Some(cmd);
                ui.close();
            }
        };
        ui.label(RichText::new(tf!("Ligne {}", "Line {}", line + 1)).small().weak());
        item(ui, t!("Couper", "Cut"), Cmd::Cut, !ro);
        item(ui, t!("Copier", "Copy"), Cmd::Copy, true);
        item(ui, t!("Coller", "Paste"), Cmd::Paste, !ro);
        if !word.is_empty() {
            let short: String = word.chars().take(28).collect();
            let short = if short.len() < word.len() { format!("{short}…") } else { short };
            ui.separator();
            item(ui, &tf!("Sélectionner toutes les occurrences de « {short} »", "Select all occurrences of “{short}”"), Cmd::SelectAllOccurrences, true);
            item(ui, &tf!("Rechercher « {short} » dans le dossier", "Find “{short}” in the folder"), Cmd::FindWordInFiles, has_root);
        }
        ui.separator();
        let what = if has_selection { t!("la sélection", "the selection") } else { t!("la ligne", "the line") };
        item(ui, &tf!("✳ Demander à Claude à propos de {what}…", "✳ Ask Claude about {what}…"), Cmd::ClaudeAsk, has_path);
        item(ui, &tf!("✳ Ajouter {what} au contexte de Claude", "✳ Add {what} to Claude's context"), Cmd::ClaudeAddSelection, has_path);
        item(ui, t!("✳ Ajouter le fichier au contexte de Claude", "✳ Add the file to Claude's context"), Cmd::ClaudeAddFile, has_path);
        ui.separator();
        item(ui, t!("Corrections rapides…", "Quick fixes…"), Cmd::QuickFix, true);
        item(ui, t!("Aller à la définition", "Go to definition"), Cmd::GotoDefinition, true);
        item(ui, t!("Rechercher les usages", "Find usages"), Cmd::FindReferences, true);
        item(ui, t!("Suggestions", "Suggestions"), Cmd::Complete, !ro);
        if has_lsp {
            item(ui, t!("Renommer le symbole…", "Rename symbol…"), Cmd::RenameSymbol, !ro);
        }
        if !noqa.is_empty() {
            ui.separator();
            item(ui, &tf!("Ignorer {} sur cette ligne (# noqa)", "Ignore {} on this line (# noqa)", noqa.join(", ")), Cmd::NoqaLine, !ro);
        }
        if is_python {
            ui.separator();
            item(ui, if has_selection { t!("Formater les lignes sélectionnées (ruff)", "Format the selected lines (ruff)") } else { t!("Formater le fichier (ruff)", "Format the file (ruff)") }, Cmd::FormatDocument, !ro);
            item(ui, t!("Corriger automatiquement (ruff --fix)", "Fix automatically (ruff --fix)"), Cmd::FixDocument, !ro);
        }
        ui.separator();
        item(ui, t!("Ajouter / retirer un signet", "Add / remove a bookmark"), Cmd::ToggleBookmark, true);
        item(ui, t!("Commenter / décommenter", "Comment / uncomment"), Cmd::ToggleComment, !ro);
        item(ui, t!("Replier le bloc", "Fold the block"), Cmd::Fold, true);
        item(ui, t!("Tout replier", "Fold all"), Cmd::FoldAll, true);
        item(ui, t!("Tout déplier", "Unfold all"), Cmd::UnfoldAll, has_folds);
        if in_repo {
            ui.separator();
            item(ui, if blame_on { t!("Masquer le blame", "Hide the blame") } else { t!("Blame de la ligne", "Line blame") }, Cmd::GitBlame, true);
            item(ui, if blame_gutter { t!("Masquer le blame de la marge", "Hide the gutter blame") } else { t!("Blame de chaque ligne", "Blame of every line") }, Cmd::GitBlameGutter, true);
            item(ui, t!("Historique de la ligne", "Line history"), Cmd::GitLineHistory, true);
            item(ui, t!("Historique du fichier", "File history"), Cmd::GitFileHistory, true);
            if has_change {
                item(ui, t!("Voir le changement", "Show the change"), Cmd::ShowChange, true);
                item(ui, t!("Revenir en arrière sur ce changement", "Revert this change"), Cmd::GitRevertChange, !ro);
            }
            item(ui, t!("Copier le lien GitHub de la ligne", "Copy the GitHub link of the line"), Cmd::CopyGithubLink, true);
        }
        if has_path {
            ui.separator();
            item(ui, t!("Copier la référence fichier:ligne", "Copy the file:line reference"), Cmd::CopyFileRef, true);
            item(ui, t!("Afficher dans l'arborescence", "Show in the tree"), Cmd::RevealInTree, true);
        }
        if let Some(c) = chosen {
            self.pending.push(c);
        }
    }

    pub(super) fn copy_github_link(&mut self, ctx: &egui::Context) {
        let Some(d) = self.docs.get(self.active) else { return };
        let Some(path) = d.path.clone() else { return };
        let line = d.rope.char_to_line(d.primary_sel().head);
        let head_line = d.head_line(line).unwrap_or(line);
        let Some(repo) = self.repo_for(&path) else {
            self.set_status(t!("Fichier hors d'un dépôt git", "File outside a git repository"));
            return;
        };
        let Some((owner, name)) = git::stdout(&repo, &["remote", "get-url", "origin"]).ok().and_then(|u| git::parse_github(u.trim()))
        else {
            self.set_status(t!("Le remote « origin » n'est pas un dépôt GitHub", "The “origin” remote is not a GitHub repository"));
            return;
        };
        let rev = git::stdout(&repo, &["rev-parse", "HEAD"]).map(|s| s.trim().to_string()).unwrap_or_else(|_| "HEAD".into());
        let rel = path.strip_prefix(&repo).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_default();
        let link = format!("https://github.com/{owner}/{name}/blob/{rev}/{rel}#L{}", head_line + 1);
        ctx.copy_text(link.clone());
        self.set_status(tf!("Lien copié : {link}", "Link copied: {link}"));
    }

    /// Start screen in the manner of Zed: one narrow centered column, in the colors of the
    /// editor theme — small logo and title, then the start actions and the recent projects.
    pub(super) fn welcome_ui(&mut self, ui: &mut egui::Ui) {
        let rect = ui.max_rect();
        let width = 440.0_f32.min(rect.width() - 32.0);
        let top = rect.top() + (rect.height() * 0.16).max(16.0);
        let inner = egui::Rect::from_min_max(egui::pos2(rect.center().x - width / 2.0, top), egui::pos2(rect.center().x + width / 2.0, rect.bottom() - 8.0));
        let mut cmd = None;
        let mut open = None;
        ui.scope_builder(egui::UiBuilder::new().max_rect(inner), |ui| {
            let dim = ui.visuals().weak_text_color();
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(egui::Vec2::splat(44.0), Sense::hover());
                logo::paint(ui.painter(), r, false);
                ui.add_space(8.0);
                ui.vertical(|ui| {
                    ui.add_space(2.0);
                    ui.label(RichText::new(t!("Bienvenue dans Florm", "Welcome to Florm")).size(19.0).strong());
                    ui.label(RichText::new(t!("L'éditeur de texte", "The text editor")).size(13.0).color(dim));
                });
            });
            ui.add_space(28.0);
            welcome_section(ui, t!("Démarrer", "Get started"));
            for (label, c) in [
                (t!("Nouveau fichier", "New file"), Cmd::NewFile),
                (t!("Ouvrir un dossier…", "Open a folder…"), Cmd::OpenFolder),
                (t!("Aller au fichier…", "Go to file…"), Cmd::QuickOpen),
                (t!("Palette de commandes", "Command palette"), Cmd::CommandPalette),
                (t!("Rechercher dans le dossier", "Find in folder"), Cmd::FindInFiles),
                (t!("Graphe git", "Git graph"), Cmd::GitHistory),
            ] {
                if welcome_row(ui, label, &self.keymap.label(c), true).clicked() {
                    cmd = Some(c);
                }
            }
            ui.add_space(20.0);
            welcome_section(ui, t!("Projets récents", "Recent projects"));
            for p in self.projects.iter().filter(|p| crate::stat_cache::is_dir(&p.path)).take(6) {
                let parent = p.path.parent().map(|d| d.display().to_string()).unwrap_or_default();
                let r = welcome_row(ui, &p.name, &parent, false).on_hover_text(p.path.display().to_string());
                if r.clicked() {
                    open = Some(p.path.clone());
                }
            }
            if self.projects.is_empty() {
                ui.label(RichText::new(t!("Aucun projet récent", "No recent project")).color(dim));
            }
        });
        if let Some(c) = cmd {
            self.pending.push(c);
        }
        if let Some(p) = open {
            self.switch_project(p);
        }
    }

    pub(super) fn periodic(&mut self, ctx: &egui::Context) {
        self.tests_check();
        // git found stopped on new conflicts: their first file
        if let Some(repo) = self.conflicts.open_pending.take() {
            self.open_next_conflict(&repo, None);
        }
        // with hot exit, unsaved changes are kept in the session: no question
        let keeps = self.settings.hot_exit;
        let working = self.claude_working();
        // Claude at work: closing would cut it; asked first (closing once it is done is offered)
        if ctx.input(|i| i.viewport().close_requested()) && !self.quit.claude_ok && working > 0 {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.confirm = Some(Confirm::QuitClaude(working));
        } else if ctx.input(|i| i.viewport().close_requested())
            && !self.quit.confirmed
            && !keeps
            && self.docs.iter().any(|d| d.is_dirty())
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.confirm = Some(Confirm::Quit);
        } else if ctx.input(|i| i.viewport().close_requested()) && !self.quit.confirmed && self.settings.confirm_quit && self.confirm.is_none() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.confirm = Some(Confirm::QuitAsk);
        }
        // « Fermer quand il aura fini »: the last Claude at work is done
        if self.quit.when_idle && working == 0 {
            self.quit.when_idle = false;
            self.quit.claude_ok = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if self.quit.when_idle {
            self.quit_when_idle_ui(ctx);
        }
        if ctx.input(|i| i.viewport().close_requested()) {
            self.save_session();
        } else if self.last_session_save.elapsed() > Duration::from_secs(30) {
            self.write_session(true);
        }
        self.analyze_shown();
        // Live lint for in-process linters (XML/JSON), debounced.
        if let Some(d) = self.docs.get_mut(self.active) {
            if d.lint_version != d.version {
                if let Some(lang) = d.path.as_deref().and_then(lint::lang_of).filter(|l| lint::is_in_process(l)) {
                    let el = d.last_change.elapsed();
                    if el >= Duration::from_millis(300) {
                        // on a thread (a copy of the rope costs nothing); the version marked now
                        // so that it is not asked twice
                        let (uid, version, rope) = (d.uid, d.version, d.rope.clone());
                        d.lint_version = version;
                        self.jobs.spawn(move || JobResult::LintedInProcess { uid, version, diags: lint::lint_in_process(lang, &rope.to_string()) });
                    } else {
                        ctx.request_repaint_after(Duration::from_millis(310) - el);
                    }
                }
            }
        }
        // Spelling of the Markdown, comments and commit messages, debounced; the dictionary is
        // loaded (downloaded the first time) on a thread when first needed.
        let spell_on = self.active_lang().spell_check;
        if let Some(d) = self.docs.get_mut(self.active) {
            let kind = d.path.as_deref().and_then(crate::spell::kind_of).filter(|_| spell_on && d.rope.len_bytes() < 2_000_000);
            match kind {
                None if !d.spelling.is_empty() => d.spelling.clear(),
                Some(kind) if d.spell_version != d.version => {
                    let el = d.last_change.elapsed();
                    if el < Duration::from_millis(400) {
                        ctx.request_repaint_after(Duration::from_millis(410) - el);
                    } else {
                        let repaint = ctx.clone();
                        if let Some(dict) = crate::spell::dict(move || repaint.request_repaint()) {
                            // on a thread (a copy of the rope costs nothing); the version marked
                            // now so that it is not asked twice
                            let (uid, version, rope) = (d.uid, d.version, d.rope.clone());
                            d.spell_version = version;
                            self.jobs.spawn(move || JobResult::Spelled { uid, version, list: crate::spell::check(&rope.to_string(), kind, &dict) });
                        }
                    }
                }
                _ => {}
            }
        }
        // Live diff against HEAD for the gutter, debounced while typing.
        if let Some(d) = self.docs.get_mut(self.active) {
            if d.diff_version != d.version {
                let el = d.last_change.elapsed();
                if el >= Duration::from_millis(150) || d.diff_version == u64::MAX {
                    // on a thread (a copy of the rope costs nothing); the version marked now so
                    // that it is not asked twice
                    let (uid, version, rope, base) = (d.uid, d.version, d.rope.clone(), d.git_base.clone());
                    d.diff_version = version;
                    match base {
                        Some(base) => self.jobs.spawn(move || JobResult::Diffed { uid, version, hunks: crate::diff::compute(&base, &rope.to_string()) }),
                        None => d.set_hunks(Vec::new(), version),
                    }
                } else {
                    ctx.request_repaint_after(Duration::from_millis(160) - el);
                }
            }
        }
        // Files changed outside the editor (checked at once when coming back to the window).
        let focused = ctx.input(|i| i.focused);
        if focused && !self.watch.was_focused {
            self.watch.last_check = Instant::now() - Duration::from_secs(10);
            // files may have been changed by another program: the Git view shows them at once
            if self.has_tab(document::View::Git) {
                self.git_refresh();
            }
        }
        self.watch.was_focused = focused;
        // a command run in a terminal (git commit, checkout…): its effect is shown within half a second
        if self.term.has_focus(ctx) && ctx.input(|i| i.key_pressed(Key::Enter)) {
            self.watch.term_enter = Some(Instant::now());
        }
        let busy_term = self.watch.term_enter.is_some_and(|t| t.elapsed() < Duration::from_secs(30));
        // window behind another one: less often (coming back to it checks at once)
        let every = match (busy_term, focused) {
            (true, _) => Duration::from_millis(500),
            (false, true) => Duration::from_secs(2),
            (false, false) => Duration::from_secs(5),
        };
        if self.watch.last_check.elapsed() > every && !self.watch.busy {
            self.watch.last_check = Instant::now();
            // the dates of the files open, of the repositories and of the folders shown in the tree
            // read on a thread: a slow disk (a network folder) does not freeze the window
            let watched = self.tree.as_ref().map(|t| t.watched()).unwrap_or_default();
            let repos = self.repos.clone();
            let files: Vec<(u64, std::time::SystemTime, PathBuf)> = self.docs.iter().filter_map(|d| Some((d.uid, d.mtime?, d.path.clone()?))).collect();
            let known = self.watch.git_stamps.clone();
            self.watch.busy = true;
            // nothing changed (most of the time): no new image just for that
            self.jobs.spawn_quiet(move || {
                // folders added or removed by another program show up in the tree
                let dirs = crate::sidebar::scan(watched);
                let stamps: Vec<_> = repos.into_iter().map(|r| {
                    let st = git::stamp(&r);
                    (r, st)
                }).collect();
                let files: Vec<_> = files.into_iter().map(|(uid, seen, p)| (uid, seen, std::fs::metadata(&p).and_then(|m| m.modified()).map_err(|e| e.kind()))).collect();
                let changed = !dirs.is_empty()
                    || stamps.iter().any(|(r, st)| known.get(r) != Some(st))
                    || files.iter().any(|(_, seen, now)| now.as_ref().ok() != Some(seen));
                (JobResult::DiskCheck { dirs, stamps, files }, changed)
            });
        }
        ctx.request_repaint_after(every);
        let mut title = String::from("Florm");
        if let Some(d) = self.docs.get(self.active) {
            title = format!("{}{} — Florm", d.title(), if d.is_dirty() { " •" } else { "" });
        }
        if let Some(r) = &self.root {
            title = format!("{title} — {}", r.file_name().map(|n| n.to_string_lossy()).unwrap_or_default());
        }
        if title != self.last_title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.last_title = title;
        }
    }
}

