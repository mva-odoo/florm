//! Keyboard input and commands.

use super::*;

impl App {
    /// The keys of `cmd` as set (Cmd on macOS, changed in [keys]), for a message; none: the palette.
    pub(super) fn key_hint(&self, cmd: Cmd) -> String {
        let k = self.keymap.label(cmd);
        if k.is_empty() { t!("la palette (Ctrl+Maj+P)", "the palette (Ctrl+Shift+P)").to_string() } else { k }
    }

    pub(super) fn handle_keys(&mut self, ctx: &egui::Context) {
        if let Some(cap) = self.prefs.capture {
            self.capture_shortcut(ctx, cap);
            return;
        }
        let editor_focused = !self.special_shown() && ctx.memory(|m| m.has_focus(editor_id()));
        let term_focused = self.term.has_focus(ctx);
        if let Some(t) = self.drop_alt_text {
            if Instant::now() < t {
                ctx.input_mut(|i| i.events.retain(|e| !matches!(e, Event::Text(t) if t.chars().count() == 1)));
            } else {
                self.drop_alt_text = None;
            }
        }
        let events = ctx.input(|i| i.events.clone());
        let mut consumed = vec![false; events.len()];
        let mut cmds = Vec::new();
        // a chord ending with a plain letter (Ctrl+K Z): its text must not be typed as well
        let mut chord_letter = false;
        for (i, ev) in events.iter().enumerate() {
            let Event::Key { key, pressed: true, modifiers, .. } = ev else { continue };
            // AltGr (Ctrl+Alt on Windows) typed a character: not a shortcut
            if altgr_typing(&events, i) {
                continue;
            }
            let combo = Combo::from_event(*key, *modifiers);
            if !self.chord && self.keymap.is_chord_start(&combo) {
                self.chord = true;
                consumed[i] = true;
                continue;
            }
            let in_chord = std::mem::take(&mut self.chord);
            match self.keymap.lookup(combo, in_chord) {
                Some(cmd) => {
                    // a confirmation dialog holds the keyboard: Échap cancels it, Entrée and Tab
                    // go to its buttons
                    if self.confirm.is_some() && cmd != Cmd::Escape {
                        continue;
                    }
                    if cmd.is_editor() && (!editor_focused || self.overlay.is_some()) {
                        continue;
                    }
                    // in the terminal (and the Claude tab), keys go to the shell, except global shortcuts
                    if term_focused && !terminal_lets_through(cmd, combo) {
                        continue;
                    }
                    consumed[i] = true;
                    chord_letter |= in_chord && !modifiers.ctrl && !modifiers.command && !modifiers.alt;
                    cmds.push(cmd);
                }
                None if in_chord => consumed[i] = true,
                None => {}
            }
        }
        if consumed.iter().any(|c| *c) {
            ctx.input_mut(|inp| {
                let mut k = 0;
                inp.events.retain(|_| {
                    let keep = !consumed.get(k).copied().unwrap_or(false);
                    k += 1;
                    keep
                });
            });
        }
        // Alt+letter also arrives as typed text ("l" for Alt+L): drop the text of the key press
        // when it triggered a shortcut
        let alt_shortcut = events
            .iter()
            .zip(&consumed)
            .any(|(e, used)| *used && matches!(e, Event::Key { modifiers, .. } if modifiers.alt && !modifiers.ctrl && !modifiers.command));
        if alt_shortcut || chord_letter {
            ctx.input_mut(|i| i.events.retain(|e| !matches!(e, Event::Text(t) if t.chars().count() == 1)));
            // in case the text comes with the next frame
            self.drop_alt_text = Some(Instant::now() + Duration::from_millis(80));
        }
        for c in cmds {
            self.exec(ctx, c);
        }
    }

    /// Records the next key combination for the shortcut editor.
    fn capture_shortcut(&mut self, ctx: &egui::Context, cap: Capture) {
        let events = ctx.input(|i| i.events.clone());
        let mut first = cap.first;
        let mut result: Option<Option<Seq>> = None; // Some(None) = cancelled
        for ev in &events {
            let Event::Key { key, pressed: true, modifiers, .. } = ev else { continue };
            let combo = Combo::from_event(*key, *modifiers);
            if *key == Key::Escape && first.is_none() {
                result = Some(None);
                break;
            }
            if first.is_none() && self.keymap.is_chord_start(&combo) {
                first = Some(combo);
                continue;
            }
            result = Some(Some(first.into_iter().chain([combo]).collect()));
            break;
        }
        // the keys being recorded must not reach shortcuts or text fields
        ctx.input_mut(|i| i.events.retain(|e| !matches!(e, Event::Key { .. } | Event::Text(_) | Event::Copy | Event::Cut | Event::Paste(_))));
        self.chord = false;
        match result {
            Some(None) => self.prefs.capture = None,
            Some(Some(seq)) => {
                self.prefs.capture = None;
                self.propose_shortcut(cap.cmd, seq);
            }
            None => self.prefs.capture = Some(Capture { first, ..cap }),
        }
    }

    /// Runs `step` of a macro on the active document.
    fn macro_step(&mut self, step: &MacroStep) {
        let auto = self.active_lang().auto_pair;
        let Some(d) = self.docs.get_mut(self.active) else { return };
        match step {
            MacroStep::Cmd(c) => d.exec(*c, auto),
            MacroStep::Text(t) => d.insert_text(t, auto),
            MacroStep::Paste(t) => d.paste(t, false),
        }
    }

    pub(super) fn editor_input(&mut self, ctx: &egui::Context) {
        if self.overlay.is_some() || self.confirm.is_some() || self.special_shown() || !ctx.memory(|m| m.has_focus(editor_id())) {
            return;
        }
        let events = ctx.input(|i| i.events.clone());
        let auto = self.active_lang().auto_pair;
        let Some(doc) = self.docs.get_mut(self.active) else { return };
        let mut want_signature = false;
        for ev in events {
            match ev {
                Event::Text(t) => {
                    doc.insert_text(&t, auto);
                    if let Some(rec) = self.macros.rec.as_mut() {
                        match rec.last_mut() {
                            Some(MacroStep::Text(prev)) => prev.push_str(&t),
                            _ => rec.push(MacroStep::Text(t.clone())),
                        }
                    }
                    // suggestions after "." or two letters of a word (if a server handles the file)
                    let last = t.chars().last();
                    let word = |c: char| c.is_alphanumeric() || c == '_';
                    let head = doc.primary_sel().head;
                    let typed = (head.saturating_sub(2)..head).all(|p| doc.char_at(p).is_some_and(word));
                    let has_server = self.settings.lsp && doc.path.as_deref().and_then(|p| lsp::language_of(p, &self.settings.lsp_servers)).is_some();
                    if self.settings.show_completions_on_input && self.lsp.completion.is_none() && ((has_server && last == Some('.')) || (last.is_some_and(word) && typed)) {
                        self.lsp.complete_at = Some(Instant::now() + Duration::from_millis(120));
                    }
                    // the parameters of the call: shown after ( and updated after ,
                    if has_server && matches!(last, Some('(' | ',')) {
                        want_signature = true;
                    } else if last == Some(')') {
                        self.lsp.signature = None;
                    }
                }
                Event::Copy => {
                    let (t, lw) = doc.copy_text();
                    self.last_line_copy = lw.then(|| t.clone());
                    ctx.copy_text(t);
                }
                Event::Cut => {
                    let (t, lw) = doc.cut();
                    self.last_line_copy = lw.then(|| t.clone());
                    ctx.copy_text(t);
                }
                Event::Paste(t) => {
                    let lw = self.last_line_copy.as_deref() == Some(t.replace("\r\n", "\n").as_str());
                    doc.paste(&t, lw);
                    if let Some(rec) = self.macros.rec.as_mut() {
                        rec.push(MacroStep::Paste(t.clone()));
                    }
                }
                _ => {}
            }
        }
        if want_signature {
            self.request_signature(ctx);
        }
    }

    pub(super) fn exec(&mut self, ctx: &egui::Context, cmd: Cmd) {
        use Cmd::*;
        // a shortcut of a part turned off (GitHub, Claude)
        if let Some(f) = crate::features::of_cmd(cmd).filter(|f| !crate::features::on(*f)) {
            self.set_status(tf!("{} est désactivé (Préférences)", "{} is turned off (Preferences)", crate::features::name(f)));
            return;
        }
        if matches!(cmd, GitRevertChange | GitRevertFile) {
            if let Some(d) = self.docs.get_mut(self.active) {
                if d.diff_version != d.version {
                    d.refresh_diff();
                }
                let line = d.rope.char_to_line(d.primary_sel().head);
                let msg = if cmd == GitRevertChange && !d.hunks.iter().any(|h| h.contains(line)) {
                    t!("Pas de changement git sur cette ligne", "No git change on this line")
                } else if cmd == GitRevertFile && d.git_base.is_none() {
                    t!("Ce fichier n'est pas suivi par git", "This file is not tracked by git")
                } else if cmd == GitRevertChange {
                    t!("Changement git annulé (Ctrl+Z pour le récupérer) — à enregistrer", "Git change undone (Ctrl+Z to get it back) — to save")
                } else {
                    t!("Fichier remis comme au dernier commit (Ctrl+Z pour revenir) — à enregistrer", "File put back as at the last commit (Ctrl+Z to go back) — to save")
                };
                self.set_status(msg);
            }
        }
        if cmd == ToggleComment && self.docs.get(self.active).is_some_and(|d| d.comment_tokens().is_none()) {
            self.set_status(t!("Commenter : Florm ne sait pas comment ce langage écrit un commentaire", "Comment: Florm does not know how this language writes a comment"));
            return;
        }
        if cmd.is_editor() {
            let auto = self.active_lang().auto_pair;
            if let Some(d) = self.docs.get_mut(self.active) {
                d.exec(cmd, auto);
            }
            if let Some(rec) = self.macros.rec.as_mut() {
                rec.push(MacroStep::Cmd(cmd));
            }
            return;
        }
        match cmd {
            Escape => {
                if self.lsp.signature.take().is_some() {
                    return;
                }
                let peek_open = self.docs.get(self.active).is_some_and(|d| d.peek.is_some());
                if self.overlay.take().is_some() || self.confirm.take().is_some() {
                } else if self.zen {
                    self.zen = false;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
                } else if maximize::restore_shown(ctx) {
                } else if self.showing(document::View::History) {
                    self.leave_tab(document::View::History);
                } else if self.showing(document::View::Git) && self.history_detail_open() {
                    self.close_history_detail();
                } else if self.showing(document::View::Git) {
                    self.leave_tab(document::View::Git);
                } else if self.showing(document::View::Settings) {
                    self.leave_tab(document::View::Settings);
                } else if peek_open {
                    self.docs[self.active].peek = None;
                } else if self.find.open {
                    self.find.open = false;
                } else if let Some(d) = self.docs.get_mut(self.active) {
                    if d.sels.len() > 1 {
                        let p = d.primary_sel();
                        d.sels = vec![p];
                        d.primary = 0;
                    }
                }
                self.focus_editor(ctx);
            }
            CommandPalette => self.open_overlay(Mode::Commands),
            QuickOpen => {
                // the list is rebuilt in the background (new files), the last one is shown meanwhile
                if self.index.files.is_empty() || self.index.files_at.map_or(true, |t| t.elapsed() > Duration::from_secs(5)) {
                    self.refresh_index();
                }
                self.open_overlay(Mode::Files);
            }
            GotoLine | GotoLineSelect => {
                self.goto_select = cmd == GotoLineSelect;
                self.open_overlay(Mode::GotoLine);
            }
            // a view of diffs (pull request, Git): its own search
            Find if self.docs.get(self.active).is_some_and(|d| matches!(d.view, document::View::PullRequests | document::View::Git)) => {
                crate::history::open_diff_find(ctx);
            }
            Find | Replace => {
                self.find.open = true;
                self.find.replace_mode = cmd == Replace;
                self.find.focus = true;
                if let Some(d) = self.docs.get(self.active) {
                    let p = d.primary_sel();
                    if !p.is_empty() {
                        let t = d.slice(p.start(), p.end());
                        if !t.contains('\n') {
                            self.find.query = t;
                        }
                    }
                }
            }
            FindInFiles | FindInFilesTab => {
                // a page of its own (an editor tab)
                self.open_search_tab();
                self.search.focus = true;
                if let Some(d) = self.docs.get(self.active) {
                    let p = d.primary_sel();
                    let t = d.slice(p.start(), p.end());
                    if !t.is_empty() && !t.contains('\n') {
                        self.search.q.pattern = t;
                    }
                }
            }
            NextResult => self.step_result(true),
            PrevResult => self.step_result(false),
            SwitchProject => self.open_overlay(Mode::Projects),
            RenameProject => match self.projects.iter().find(|p| Some(&p.path) == self.root.as_ref()).cloned() {
                Some(p) => self.open_overlay_with(Mode::Prompt(Prompt::RenameProject(p.path)), Vec::new(), p.name),
                None => self.set_status(t!("Aucun dossier ouvert", "No folder open")),
            },
            CloseFolder => self.close_folder(),
            FindNext => self.find_step(true, false),
            FindPrev => self.find_step(false, false),
            FindAll => self.find_select_all(ctx),
            Save => self.save_formatted(self.active),
            SaveAs => {
                if !self.native_dialog(crate::os::Pick::SaveAs) {
                    self.open_prompt(Prompt::SaveAs);
                }
            }
            SaveAll => {
                for i in 0..self.docs.len() {
                    if self.docs[i].is_dirty() && self.docs[i].path.is_some() {
                        self.save_formatted(i);
                    }
                }
            }
            NewFile => self.new_doc(),
            OpenFile => {
                if !self.native_dialog(crate::os::Pick::File) {
                    self.open_prompt(Prompt::OpenFile);
                }
            }
            OpenFolder => {
                if !self.native_dialog(crate::os::Pick::Folder) {
                    self.open_prompt(Prompt::OpenFolder);
                }
            }
            OpenFolderPath => self.open_prompt(Prompt::OpenFolder),
            CloseTab => self.close_tab(self.active, false),
            ReopenClosed => {
                if let Some(p) = self.closed.pop() {
                    self.open_path(p);
                }
            }
            NextTab => self.tab_step(1),
            PrevTab => self.tab_step(-1),
            ToggleSidebar => self.show_sidebar = !self.show_sidebar,
            SplitRight | SplitDown => {
                let dir = if cmd == SplitRight { SplitDir::Right } else { SplitDir::Down };
                if self.is_split() {
                    self.panes.split_dir = dir;
                } else if self.active < self.docs.len() {
                    self.split_tab(self.active, Some(dir));
                }
            }
            Unsplit => self.unsplit(),
            FocusOtherPane => {
                if let Some(i) = self.pane_doc(1 - self.panes.focused) {
                    self.activate_tab(i);
                }
            }
            NewTerminalTab => self.open_terminal_tab(),
            TogglePanel => match self.bottom {
                Some(_) => {
                    self.bottom = None;
                    self.focus_editor(ctx);
                }
                None => {
                    let tab = self.last_bottom;
                    self.bottom = Some(tab);
                    match tab {
                        BottomTab::Terminal => self.term.want_focus = true,
                        _ => {}
                    }
                }
            },
            ToggleTerminal => {
                if self.bottom == Some(BottomTab::Terminal) {
                    self.bottom = None;
                    self.focus_editor(ctx);
                } else {
                    self.bottom = Some(BottomTab::Terminal);
                    self.term.want_focus = true;
                }
            }
            ShowProblems => self.bottom = Some(BottomTab::Problems),
            ShowOutput => self.bottom = Some(BottomTab::Output),
            ShowGit => self.open_git_view(),
            PullRequests => self.open_pulls(),
            TestAgain => match self.settings.test_history.first().cloned() {
                Some(t) => self.run_tests(t),
                None => self.run_tests(String::new()),
            },
            TestRun => self.run_tests(String::new()),
            TestHere => match self.test_tags_here() {
                Some(t) => self.run_tests(t),
                None => self.set_status(t!("Pas de test sous le curseur (pytest, jest, cargo, go)", "No test under the cursor (pytest, jest, cargo, go)")),
            },
            CreatePr => self.start_pr_create(),
            Claude => self.open_claude(),
            SuggestCommit => self.suggest_commit_message(),
            ClaudeAddSelection => self.claude_attach_selection(false),
            ClaudeAsk => self.claude_attach_selection(true),
            AiComplete => self.ai_complete_now(),
            ToggleAiComplete => self.ai_complete_toggle(),
            ClaudeNextWaiting => self.claude_next_waiting(),
            ClaudeResumeFile => self.claude_resume_file(),
            ClaudeAddFile => {
                if let Some(p) = self.docs.get(self.active).and_then(|d| d.path.clone()) {
                    self.claude_attach_path(p);
                }
            }
            ShowFiles => {
                // a second time: back to the editor
                if self.show_sidebar && ctx.memory(|m| m.has_focus(sidebar::tree_id())) {
                    self.focus_editor(ctx);
                } else {
                    self.show_sidebar = true;
                    // the keyboard goes to the tree, on the current file
                    if let Some(p) = self.docs.get(self.active).and_then(|d| d.path.clone()) {
                        if self.tree_nav.cursor.is_none() || !ctx.memory(|m| m.has_focus(sidebar::tree_id())) {
                            self.reveal_in_tree(&p);
                        }
                    }
                    self.tree_nav.focus = true;
                }
            }
            LocalHistory => self.open_local_history(),
            KeyboardHints => {
                self.hints.open_in = 3;
                self.egui_ctx.request_repaint();
            }
            CompareClipboard => self.compare_clipboard(),
            CompareWith => self.open_prompt(Prompt::CompareWith),
            RevealInTree => {
                if let Some(p) = self.docs.get(self.active).and_then(|d| d.path.clone()) {
                    self.reveal_in_tree(&p);
                }
            }
            NavBack => self.nav_go(true),
            NavForward => self.nav_go(false),
            Complete => self.request_completion(ctx),
            GotoDefinition => self.goto_definition(ctx),
            QuickFix => self.quick_fix_open(ctx),
            RenameSymbol => {
                let i = self.active;
                match self.lsp_for(i, ctx, true) {
                    None => {
                        self.set_status(t!("Renommer dans tout le projet demande un serveur de langage (pour Python : « installer pylsp » dans la barre d'état)", "Renaming in the whole project needs a language server (for Python: “install pylsp” in the status bar)"));
                    }
                    Some(_) => {
                        let w = self.word_under_cursor();
                        self.open_overlay_with(Mode::Prompt(Prompt::RenameSymbol), Vec::new(), w);
                    }
                }
            }
            InstallPylsp => {
                self.set_status(t!("Installation de pylsp (pip)…", "Installing pylsp (pip)…"));
                self.log(format!("pip install --target {} python-lsp-server", lint::tools_dir().display()));
                self.jobs.spawn(|| JobResult::ToolInstalled(lint::install_python_tool("python-lsp-server")));
            }
            LspRestart => {
                self.lsp.manager.reset();
                self.lsp.requests.clear();
                self.lsp.completion = None;
                self.lsp.notes.clear();
                self.set_status(t!("Serveurs de langage redémarrés", "Language servers restarted"));
            }
            MarkdownPreview => self.markdown_preview(false),
            MarkdownPreviewSide => self.markdown_preview(true),
            GotoSymbol => {
                if self.docs.get(self.active).is_some() {
                    self.open_overlay(Mode::Symbols);
                    if self.overlay.as_ref().is_some_and(|o| o.items.is_empty()) {
                        self.overlay = None;
                        self.set_status(t!("Aucun symbole reconnu dans ce fichier", "No symbol recognized in this file"));
                    }
                }
            }
            Fold | Unfold | FoldAll | UnfoldAll => {
                if let Some(d) = self.docs.get_mut(self.active) {
                    match cmd {
                        Fold => d.fold_at_cursor(),
                        Unfold => d.unfold_at_cursor(),
                        FoldAll => d.fold_all(),
                        _ => d.unfold_all(),
                    }
                }
            }
            ToggleBreadcrumbs => {
                self.settings.breadcrumbs = !self.settings.breadcrumbs;
                self.persist("breadcrumbs", self.settings.breadcrumbs.to_string());
            }
            ToggleWordWrap => {
                let on = self.toggle_lang_bool("word_wrap");
                self.set_status(if on { t!("Retour à la ligne automatique activé (Alt+Z)", "Word wrap on (Alt+Z)") } else { t!("Retour à la ligne automatique désactivé (Alt+Z)", "Word wrap off (Alt+Z)") });
            }
            ToggleMinimap => {
                self.settings.show_minimap = !self.settings.show_minimap;
                self.persist("show_minimap", self.settings.show_minimap.to_string());
            }
            ToggleWhitespace => {
                self.toggle_lang_bool("show_whitespace");
            }
            ToggleZen => {
                self.zen = !self.zen;
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.zen));
                if self.zen {
                    let k = self.key_hint(ToggleZen);
                    self.set_status(tf!("Mode sans distraction : Échap ou {k} pour en sortir", "Distraction-free mode: Escape or {k} to leave it"));
                }
                self.focus_editor(ctx);
            }
            MacroRecord => match self.macros.rec.take() {
                Some(steps) => {
                    let n = steps.len();
                    if n > 0 {
                        self.macros.last = steps;
                    }
                    self.set_status(tf!("Macro enregistrée ({n} étapes) : Ctrl+Maj+Q pour la rejouer", "Macro recorded ({n} steps): Ctrl+Shift+Q to play it"));
                }
                None => {
                    self.macros.rec = Some(Vec::new());
                    let k = self.key_hint(MacroRecord);
                    self.set_status(tf!("Enregistrement de la macro… {k} pour arrêter", "Recording the macro… {k} to stop"));
                }
            },
            ClaudeInlineEdit => self.inline_ai_open(String::new()),
            ToggleVim => {
                self.settings.vim_mode = !self.settings.vim_mode;
                self.vim = crate::vim::Vim::new();
                self.persist("vim_mode", self.settings.vim_mode.to_string());
                self.set_status(if self.settings.vim_mode { t!("Mode Vim activé (:w, :q, i pour écrire, Échap pour revenir)", "Vim mode on (:w, :q, i to type, Escape to come back)") } else { t!("Mode Vim désactivé", "Vim mode off") });
            }
            EmmetExpand => {
                let ext = self.active_ext();
                if crate::emmet::flavor(&ext).is_none() {
                    self.set_status(t!("Emmet : seulement en HTML, JSX et XML", "Emmet: only in HTML, JSX and XML"));
                } else if !self.expand_emmet(None, &ext) {
                    self.set_status(t!("Emmet : pas d'abréviation avant le curseur (ex. ul>li*3)", "Emmet: no abbreviation before the cursor (e.g. ul>li*3)"));
                }
            }
            MacroPlay => {
                if self.macros.rec.is_some() {
                    let k = self.key_hint(MacroRecord);
                    self.set_status(tf!("Arrête d'abord l'enregistrement ({k})", "Stop the recording first ({k})"));
                } else if self.macros.last.is_empty() {
                    let k = self.key_hint(MacroRecord);
                    self.set_status(tf!("Aucune macro : {k} pour en enregistrer une", "No macro: {k} to record one"));
                } else if self.docs.get(self.active).is_some_and(|d| d.read_only) {
                    self.set_status(t!("Fichier en lecture seule", "Read-only file"));
                } else {
                    for step in self.macros.last.clone() {
                        self.macro_step(&step);
                    }
                    if let Some(d) = self.docs.get_mut(self.active) {
                        d.scroll_to_cursor = true;
                    }
                }
            }
            Copy | Cut => {
                if let Some(d) = self.docs.get_mut(self.active) {
                    let (t, linewise) = if cmd == Cut && !d.read_only { d.cut() } else { d.copy_text() };
                    self.last_line_copy = linewise.then(|| t.clone());
                    ctx.copy_text(t);
                }
            }
            Paste => match arboard::Clipboard::new().and_then(|mut c| c.get_text()) {
                Ok(t) => {
                    let linewise = self.last_line_copy.as_deref() == Some(t.replace("\r\n", "\n").as_str());
                    if let Some(d) = self.docs.get_mut(self.active) {
                        d.paste(&t, linewise);
                    }
                }
                Err(e) => self.set_error(tf!("Presse-papiers illisible : {e}", "Clipboard unreadable: {e}")),
            },
            CopyFilePath | CopyFileRef => {
                if let Some(d) = self.docs.get(self.active) {
                    if let Some(p) = &d.path {
                        let text = if cmd == CopyFilePath {
                            p.display().to_string()
                        } else {
                            let rel = self.root.as_ref().and_then(|r| p.strip_prefix(r).ok()).unwrap_or(p);
                            format!("{}:{}", rel.display(), d.rope.char_to_line(d.primary_sel().head) + 1)
                        };
                        ctx.copy_text(text.clone());
                        self.set_status(tf!("Copié : {text}", "Copied: {text}"));
                    }
                }
            }
            CopyGithubLink => self.copy_github_link(ctx),
            RevealInOs => {
                if let Some(p) = self.docs.get(self.active).and_then(|d| d.path.clone()) {
                    self.reveal(&p);
                }
            }
            FindWordInFiles => {
                let w = self.word_under_cursor();
                if !w.is_empty() {
                    self.search.q.pattern = w;
                    self.open_search_tab();
                    self.start_search();
                }
            }
            FindReferences => self.find_references(ctx),
            CallsIncoming => self.call_hierarchy(ctx, true),
            CallsOutgoing => self.call_hierarchy(ctx, false),
            ToggleBookmark | NextBookmark | PrevBookmark | ClearBookmarks => {
                if let Some(d) = self.docs.get_mut(self.active).filter(|d| d.view == document::View::Text) {
                    let msg = match cmd {
                        ToggleBookmark if d.toggle_bookmark() => t!("Signet ajouté (F8 / Maj+F8 : suivant / précédent)", "Bookmark added (F8 / Shift+F8: next / previous)"),
                        ToggleBookmark => t!("Signet retiré", "Bookmark removed"),
                        ClearBookmarks => {
                            d.bookmarks.clear();
                            t!("Signets du fichier retirés", "Bookmarks of the file removed")
                        }
                        _ if d.goto_bookmark(cmd == NextBookmark) => "",
                        _ => t!("Aucun signet dans ce fichier (Ctrl+F2 pour en poser un)", "No bookmark in this file (Ctrl+F2 to set one)"),
                    };
                    if !msg.is_empty() {
                        self.set_status(msg);
                    }
                }
            }
            ListBookmarks => self.list_bookmarks(),
            // Python: ruff (fast, the project's settings); the other languages: their language server
            FormatDocument => {
                let python = self.docs.get(self.active).and_then(|d| d.path.as_deref()).and_then(lint::lang_of) == Some("python");
                let editable = self.docs.get(self.active).is_some_and(|d| !d.read_only);
                if !python && editable && self.formatter_job(self.active, false) {
                    // Biome or Prettier of the project
                } else if python {
                    self.python_rewrite(lint::Rewrite::Format);
                } else {
                    let ctx = self.egui_ctx.clone();
                    self.lsp_format(&ctx);
                }
            }
            FixDocument => self.python_rewrite(lint::Rewrite::Fix),
            NoqaLine => {
                if let Some(d) = self.docs.get_mut(self.active) {
                    let line = d.rope.char_to_line(d.primary_sel().head);
                    let codes = noqa_codes(d, line);
                    if !codes.is_empty() && !d.read_only {
                        d.add_noqa(line, &codes);
                    }
                }
            }
            DebugStart | DebugStop | DebugRestart | DebugPause | DebugStepOver | DebugStepInto | DebugStepOut | DebugToggleBreakpoint | DebugClearBreakpoints | DebugTest | DebugShow | DebugConfigs
            | DebugInstallDebugpy | DebugBreakpointCondition | DebugWatchSelection => self.debug_command(cmd),
            InstallFlake8 => {
                self.set_status(t!("Installation de flake8 (pip)…", "Installing flake8 (pip)…"));
                self.log(format!("pip install --target {} flake8", lint::tools_dir().display()));
                self.jobs.spawn(|| JobResult::ToolInstalled(lint::install_python_tool("flake8")));
            }
            ShowChange => {
                if let Some(d) = self.docs.get_mut(self.active) {
                    let line = d.rope.char_to_line(d.primary_sel().head);
                    let here = d.hunks.iter().find(|h| h.contains(line)).map(|h| h.mark_lines().start);
                    // the same again: hidden
                    d.peek = if here.is_some() && d.peek == here { None } else { here };
                    if here.is_none() {
                        self.set_status(t!("Pas de changement sur cette ligne (Alt+F5 : le suivant)", "No change on this line (Alt+F5: the next one)"));
                    }
                }
            }
            ClearSearchHistory => {
                self.state.search_history.clear();
                self.state.include_history.clear();
                self.state.exclude_history.clear();
                project::save_state(&self.state);
                self.set_status(t!("Historique de recherche effacé", "Search history cleared"));
            }
            GitBlameGutter => {
                self.blame.gutter = !self.blame.gutter;
                self.blame.lines_req.clear();
                if !self.blame.gutter {
                    for d in self.docs.iter_mut() {
                        d.blame_lines = None;
                    }
                }
                self.set_status(if self.blame.gutter {
                    { let k = self.key_hint(GitBlameGutter); tf!("Blame de chaque ligne dans la marge ({k} pour le masquer) ; clic : voir le commit", "Blame of every line in the gutter ({k} to hide it); click: see the commit") }
                } else {
                    t!("Blame de la marge masqué", "Gutter blame hidden").to_string()
                });
            }
            GitBlame => {
                self.blame.on = !self.blame.on;
                self.blame.req = None;
                if !self.blame.on {
                    for d in self.docs.iter_mut() {
                        d.blame = None;
                    }
                }
                self.set_status(if self.blame.on {
                    { let (k, h) = (self.key_hint(GitBlame), self.key_hint(GitLineHistory)); tf!("Blame activé ({k} pour masquer, {h} : historique de la ligne)", "Blame on ({k} to hide, {h}: line history)") }
                } else {
                    t!("Blame masqué", "Blame hidden").to_string()
                });
            }
            GitLineHistory => self.open_line_history(),
            GitFileHistory => self.open_file_history(),
            GitSearchHistory => self.open_prompt(Prompt::HistorySearch(git::SearchKind::Message)),
            GitReflog => self.open_reflog(),
            GitPullRebase => self.git_job("pull --rebase", &["pull", "--rebase", "--autostash"]),
            GitForcePush => self.force_push(),
            GitPushTags => match self.default_remote() {
                Some(r) => self.git_job("push --tags", &["push", &r, "--tags"]),
                None => self.set_error(t!("Aucun remote où pousser", "No remote to push to")),
            },
            GitMerge => self.pick_branch(BranchPick::Merge, None),
            // fetched first, so that the remote branches are up to date (offline: those known)
            GitRebaseOnto | GitFetchRebase => self.fetch_then_rebase(),
            GitRebaseInteractive => self.pick_branch(BranchPick::RebaseInteractive, None),
            GitRenameBranch => self.pick_branch(BranchPick::Rename, None),
            GitDeleteBranch => self.pick_branch(BranchPick::Delete, None),
            GitAmend => {
                self.open_git_view();
                self.start_amend();
            }
            GitClean => self.ask_clean(),
            GitCommitRules => self.open_commit_rules(),
            GitMyCommitRules => self.open_my_commit_rules(),
            ToggleDiffSideBySide => {
                let on = !history::side_by_side();
                history::SIDE_BY_SIDE.store(on, Ordering::Relaxed);
            }
            ToggleInlineDiff => {
                self.settings.inline_diff = !self.settings.inline_diff;
                self.persist("inline_diff", self.settings.inline_diff.to_string());
                self.set_status(if self.settings.inline_diff {
                    { let k = self.key_hint(ToggleInlineDiff); tf!("Diff dans l'éditeur : activé ({k} pour masquer)", "Diff in the editor: on ({k} to hide)") }
                } else {
                    t!("Diff dans l'éditeur : désactivé", "Diff in the editor: off").to_string()
                });
            }
            ZoomIn | ZoomOut => {
                let d = if cmd == ZoomIn { 1.0 } else { -1.0 };
                self.settings.font_size = (self.settings.font_size + d).clamp(7.0, 48.0);
                self.persist("font_size", format!("{:.1}", self.settings.font_size));
            }
            SetSyntax => self.open_overlay(Mode::Syntax),
            SelectTheme => self.open_overlay(Mode::Themes),
            Lint => {
                self.analyze(self.active, false);
                self.bottom = Some(BottomTab::Problems);
            }
            OpenSettings => self.open_settings(),
            ShowExtensions => {
                self.prefs.section = PrefSection::Extensions;
                self.prefs.filter.clear();
                self.ext.catalog = None;
                self.open_settings();
            }
            ShowLanguages => {
                self.prefs.section = PrefSection::Languages;
                self.prefs.lang = None;
                self.prefs.filter.clear();
                self.open_settings();
            }
            OpenSettingsFile => {
                self.open_path(config::settings_path());
            }
            CheckUpdate => self.check_update(true),
            SharedSync => self.shared_job(crate::shared::Op::Sync),
            SharedPublish => self.shared_job(crate::shared::Op::Publish),
            ShowGuide => self.open_view_tab(document::View::Help, t!("Guide de Florm", "Florm guide").into()),
            ShowWelcome => self.open_view_tab(document::View::Welcome, t!("Accueil", "Welcome").into()),
            InsertTemplate => self.open_overlay(Mode::Templates),
            OpenTemplatesFolder => {
                let dir = crate::templates::dir();
                crate::templates::install_readme(&dir);
                self.open_path(dir.join("README.md"));
                self.set_status(tf!("Dossier des modèles : {} — un fichier par modèle", "Templates folder: {} — one file per template", dir.display()));
            }
            NewTemplate => {
                let d = self.docs.get(self.active).filter(|d| d.view == document::View::Text);
                let body = d.map(|d| d.slice(d.primary_sel().start(), d.primary_sel().end())).unwrap_or_default();
                let ext = d
                    .and_then(|d| d.path.as_deref())
                    .and_then(|p| p.extension())
                    .map(|e| e.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
                self.open_prompt(Prompt::NewTemplate { body, ext });
            }
            RefreshTree => {
                if let Some(t) = self.tree.as_mut() {
                    t.refresh();
                }
                self.refresh_index();
            }
            Quit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            GitRefresh => self.git_refresh(),
            GitPull => self.git_job("pull", &["pull"]),
            GitPush => self.push(),
            GitFetch => self.git_job("fetch", &["fetch", "--all", "--prune"]),
            GitStageAll => self.git_job("add", &["add", "-A"]),
            GitCommit => {
                self.open_git_view();
                self.git.focus_commit = true;
            }
            GitStash => self.stash_act(super::git_actions::StashAct::Push),
            // the stashes read with the last state of the repository
            GitStashPop => {
                match self.git.stashes.first() {
                    Some(s) => {
                        let hash = s.hash.clone();
                        self.stash_act(super::git_actions::StashAct::Pop(hash));
                    }
                    None => self.set_status(t!("Aucun stash à reprendre", "No stash to take back")),
                }
            }
            GitAiReview => {
                self.open_git_view();
                self.show_wip(false);
                self.ai_review_wip();
            }
            GitExplain => match self.history.repo.clone().or_else(|| self.repo.clone()) {
                Some(repo) => self.explain_worktree(repo),
                None => self.set_status(t!("Pas de dépôt git ouvert", "No git repository open")),
            },
            GitCheckout => self.pick_branch(BranchPick::Checkout, None),
            GitNewBranch => self.open_prompt(Prompt::NewBranch),
            GitDiffFile => {
                let path = self.docs.get(self.active).and_then(|d| d.path.clone());
                match path.as_deref().and_then(|p| Some((p, self.repo_for(p)?))) {
                    Some((p, repo)) => {
                        let rel = p.strip_prefix(&repo).map(|r| r.to_string_lossy().into_owned()).unwrap_or_default();
                        self.select_repo(repo);
                        self.show_diff(rel, false);
                    }
                    None => self.set_status(t!("Fichier hors d'un dépôt git", "File outside a git repository")),
                }
            }
            GitHistory => {
                if self.showing(document::View::Git) {
                    self.leave_tab(document::View::Git);
                } else {
                    // hidden, the graph may have missed changes: read again
                    self.show_tab(document::View::Git);
                    self.load_history();
                    if let Some(r) = self.repo.clone() {
                        self.git_scan(Some(std::collections::HashSet::from([r])));
                    }
                }
            }
            _ => {}
        }
    }
}

/// A step of a macro: an editor command, typed text, or pasted text.
#[derive(Clone)]
pub(super) enum MacroStep {
    Cmd(Cmd),
    Text(String),
    Paste(String),
}

/// Whether a shortcut still works while a terminal has the keyboard. The shell keeps plain keys,
/// Alt+key, Ctrl+key (Ctrl+C, Ctrl+R, Ctrl+D…) and the Ctrl+Shift keys it uses (copy, paste,
/// search, Ctrl+_); Florm takes the F-keys, Ctrl+Alt, the other Ctrl+Shift combos, tab switching and
/// the preferences (Ctrl+, means nothing to a shell).
fn terminal_lets_through(cmd: Cmd, c: Combo) -> bool {
    use Cmd::*;
    let fkey = matches!(
        c.key,
        Key::F1 | Key::F2 | Key::F3 | Key::F4 | Key::F5 | Key::F6 | Key::F7 | Key::F8 | Key::F9 | Key::F10 | Key::F11 | Key::F12
    );
    let shell_ctrl_shift = matches!(c.key, Key::C | Key::V | Key::X | Key::F | Key::Minus);
    fkey || (c.ctrl && c.alt)
        || (c.ctrl && c.shift && !shell_ctrl_shift)
        || matches!(cmd, ToggleTerminal | CommandPalette | QuickOpen | ToggleSidebar | NextTab | PrevTab | Claude | ClaudeNextWaiting | OpenSettings)
        // Cmd+Q on macOS, where Cmd means nothing to a shell
        || (cfg!(target_os = "macos") && cmd == Quit)
}

/// The key press `i` is AltGr typing a character: Windows reports AltGr as Ctrl+Alt, and the
/// character comes as text right after the key (egui gives no text for a real Ctrl+Alt).
fn altgr_typing(events: &[Event], i: usize) -> bool {
    let Some(Event::Key { modifiers, pressed: true, .. }) = events.get(i) else { return false };
    if !(modifiers.ctrl && modifiers.alt) || modifiers.mac_cmd {
        return false;
    }
    events[i + 1..]
        .iter()
        .find(|e| !matches!(e, Event::Key { pressed: false, .. }))
        .is_some_and(|e| matches!(e, Event::Text(t) if !t.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn combo(s: &str) -> Combo {
        Combo::parse(s).unwrap()
    }

    #[test]
    fn terminal_keeps_shell_keys() {
        let (km, _) = Keymap::new(&Default::default());
        let through = |s: &str| km.lookup(combo(s), false).is_some_and(|cmd| terminal_lets_through(cmd, combo(s)));
        // the shell's keys (Ctrl+R is "go to symbol", Ctrl+D "add the next occurrence")
        for s in ["ctrl+c", "ctrl+r", "ctrl+d", "ctrl+w", "ctrl+l", "ctrl+shift+f", "ctrl+shift+minus", "alt+l", "home", "ctrl+left"] {
            assert!(!through(s), "{s} should go to the shell");
        }
        // Florm's global shortcuts
        for s in [
            "ctrl+shift+g", "ctrl+alt+r", "ctrl+shift+j", "ctrl+tab", "ctrl+pageup", "ctrl+pagedown", "ctrl+f6",
            "ctrl+shift+f6", "ctrl+shift+p", "ctrl+p", "ctrl+b", "ctrl+alt+c", "ctrl+,",
        ] {
            assert!(through(s), "{s} should reach Florm");
        }
    }

    fn key(k: Key, modifiers: egui::Modifiers, pressed: bool) -> Event {
        Event::Key { key: k, physical_key: None, pressed, repeat: false, modifiers }
    }

    #[test]
    fn altgr_types_instead_of_shortcut() {
        let ctrl_alt = egui::Modifiers { ctrl: true, alt: true, command: true, ..Default::default() };
        // AltGr+Q on a German keyboard: '@'
        let ev = [key(Key::Q, ctrl_alt, true), Event::Text("@".into()), key(Key::Q, ctrl_alt, false)];
        assert!(altgr_typing(&ev, 0));
        // the release of another key may come in between
        let ev = [key(Key::Q, ctrl_alt, true), key(Key::E, ctrl_alt, false), Event::Text("@".into())];
        assert!(altgr_typing(&ev, 0));
        // a real Ctrl+Alt+Q: no text
        let ev = [key(Key::Q, ctrl_alt, true), key(Key::Q, ctrl_alt, false)];
        assert!(!altgr_typing(&ev, 0));
        // the text of the next key press is not this one's
        let ev = [key(Key::Q, ctrl_alt, true), key(Key::A, Default::default(), true), Event::Text("a".into())];
        assert!(!altgr_typing(&ev, 0));
        // Alt alone (Alt+L) is handled elsewhere
        let alt = egui::Modifiers { alt: true, ..Default::default() };
        let ev = [key(Key::L, alt, true), Event::Text("l".into())];
        assert!(!altgr_typing(&ev, 0));
    }
}
