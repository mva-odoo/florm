//! Language servers: completion, definition, rename.

use super::*;

/// How long a renaming waits for the language servers to give the edits of the imports.
const RENAME_WAIT: Duration = Duration::from_secs(3);

impl App {
    /// Server for document `i` (started if needed) and its language id; sends the latest text.
    pub(super) fn lsp_for(&mut self, i: usize, ctx: &egui::Context, force_sync: bool) -> Option<(usize, &'static str)> {
        if !self.settings.lsp {
            return None;
        }
        let d = self.docs.get(i)?;
        if d.view != document::View::Text {
            return None;
        }
        let path = d.path.clone()?;
        if !self.settings.lang_of(Some(&path)).lsp {
            return None;
        }
        let (family, lang) = lsp::language_of(&path, &self.settings.lsp_servers)?;
        // a language server may run the code of the project (build.rs, macros, its own tsserver)
        if !self.trusted(&path) {
            return None;
        }
        let root = self.repo_for(&path).or_else(|| self.root.clone()).or_else(|| path.parent().map(Path::to_path_buf))?;
        // it works on the whole of `root` (a repository above the trusted folder: its build.rs)
        if !self.trusted(&root) {
            return None;
        }
        let ci = match self.lsp.manager.ensure(family, &root, &self.settings.lsp_servers, ctx) {
            Ok(ci) => ci,
            Err(e) => {
                if !e.is_empty() {
                    self.lsp.notes.insert(family.to_string(), e);
                }
                return None;
            }
        };
        let d = &self.docs[i];
        let sent = self.lsp.manager.client(ci).and_then(|c| c.opened.get(&d.uid).map(|o| o.0));
        // while typing, the whole text is sent at most every 200 ms
        if force_sync || sent.is_none() || (sent != Some(d.version) && d.last_change.elapsed() > Duration::from_millis(200)) {
            let (uid, version) = (d.uid, d.version);
            let rope = &self.docs[i].rope;
            if let Some(c) = self.lsp.manager.client(ci) {
                c.sync(uid, &path, lang, version, rope);
            }
        }
        Some((ci, lang))
    }

    pub(super) fn lsp_frame(&mut self, ctx: &egui::Context) {
        for (ci, msg) in self.lsp.manager.poll() {
            match msg {
                lsp::Incoming::Response { id, result } => {
                    let Some(req) = self.lsp.requests.remove(&(ci, id)) else { continue };
                    match result {
                        Ok(v) => self.lsp_response(ci, req, v, ctx),
                        // the hints are asked by themselves: no error shown for them
                        Err(_) if matches!(req, LspReq::InlayHints { .. } | LspReq::SemanticTokens { .. } | LspReq::CodeLens { .. } | LspReq::LensResolve { .. }) => {}
                        // a server without call hierarchy: the usages
                        Err(_) if matches!(req, LspReq::CallPrepare { .. }) => {
                            self.set_status(t!("Le serveur de langage ne donne pas les appels : les usages à la place", "The language server does not give the calls: the usages instead"));
                            self.find_references(ctx);
                        }
                        Err(_) if matches!(req, LspReq::WillRename { .. }) => {
                            if let LspReq::WillRename { token } = req {
                                self.rename_answered(token, None);
                            }
                        }
                        Err(e) => self.set_error(tf!("Serveur de langage : {e}", "Language server: {e}")),
                    }
                }
                lsp::Incoming::ApplyEdit(edit) => {
                    let (n, files) = self.apply_workspace_edit(&edit);
                    self.set_status(tf!("Serveur de langage : {n} modification(s) dans {files} fichier(s)", "Language server: {n} change(s) in {files} file(s)"));
                }
                lsp::Incoming::Diagnostics { uri, items } => self.lsp_diagnostics(&uri, &items),
                lsp::Incoming::Exited(name) => {
                    self.set_status(tf!("Le serveur de langage {name} s'est arrêté (LSP : redémarrer pour réessayer)", "The language server {name} stopped (LSP: restart to try again)"));
                }
            }
        }
        if self.active < self.docs.len() {
            self.lsp_for(self.active, ctx, false);
            self.request_inlay_hints(ctx);
            self.request_semantic_tokens(ctx);
            self.request_code_lenses(ctx);
            if let Some(k) = self.docs.get_mut(self.active).and_then(|d| d.lens_click.take()) {
                self.run_lens(ctx, k);
            }
        }
        // renamings whose servers take too long: done with the edits received
        let late: Vec<u64> = self.lsp.renames.iter().filter(|r| r.at.elapsed() >= RENAME_WAIT).map(|r| r.token).collect();
        for t in late {
            self.rename_finish(t);
        }
        if !self.lsp.renames.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        // closed tabs: didClose
        let alive: HashSet<u64> = self.docs.iter().map(|d| d.uid).collect();
        for c in self.lsp.manager.clients.iter_mut().flatten() {
            c.close_missing(&alive);
        }
        if self.lsp.complete_at.is_some_and(|t| Instant::now() >= t) {
            self.lsp.complete_at = None;
            if self.lsp.completion.is_none() {
                self.request_completion(ctx);
            }
        } else if let Some(t) = self.lsp.complete_at {
            ctx.request_repaint_after(t.saturating_duration_since(Instant::now()));
        }
        self.completion_filter();
    }

    pub(super) fn lsp_text_position(&self, i: usize) -> Option<(serde_json::Value, serde_json::Value)> {
        let d = self.docs.get(i)?;
        let uri = lsp::path_to_uri(d.path.as_ref()?);
        Some((serde_json::json!({ "uri": uri }), lsp::to_position(&d.rope, d.primary_sel().head)))
    }

    /// Start of the identifier before the cursor.
    pub(super) fn word_start(d: &Document) -> usize {
        let head = d.primary_sel().head;
        let mut p = head;
        while p > 0 && d.char_at(p - 1).is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '$') {
            p -= 1;
        }
        p
    }

    pub(super) fn request_completion(&mut self, ctx: &egui::Context) {
        let i = self.active;
        let Some((ci, _)) = self.lsp_for(i, ctx, true) else {
            self.local_completion(true);
            return;
        };
        let Some((doc, pos)) = self.lsp_text_position(i) else { return };
        let d = &self.docs[i];
        let (uid, start) = (d.uid, Self::word_start(d));
        if let Some(c) = self.lsp.manager.client(ci) {
            let id = c.request("textDocument/completion", serde_json::json!({ "textDocument": doc, "position": pos }));
            self.lsp.requests.insert((ci, id), LspReq::Completion { uid, start });
        }
    }

    /// Renames (or moves) `old` to `new`: the language servers that know how say first which imports
    /// change (applied, the files not open saved), then the file is renamed and they are told.
    pub(super) fn rename_entry(&mut self, old: PathBuf, new: PathBuf) {
        self.lsp.next_rename += 1;
        let token = self.lsp.next_rename;
        let params = serde_json::json!({ "files": [{ "oldUri": lsp::path_to_uri(&old), "newUri": lsp::path_to_uri(&new) }] });
        let mut waiting = 0;
        let mut sent = Vec::new();
        for (ci, c) in self.lsp.manager.clients.iter_mut().enumerate() {
            let Some(c) = c.as_mut().filter(|c| c.ready && c.will_rename && old.starts_with(&c.root)) else { continue };
            let id = c.request("workspace/willRenameFiles", params.clone());
            sent.push((ci, id));
            waiting += 1;
        }
        for (ci, id) in sent {
            self.lsp.requests.insert((ci, id), LspReq::WillRename { token });
        }
        self.lsp.renames.push(RenameOp { token, old, new, waiting, edits: Vec::new(), at: Instant::now() });
        if waiting == 0 {
            self.rename_finish(token);
        } else {
            self.set_status(t!("Renommage : le serveur de langage met à jour les imports…", "Renaming: the language server updates the imports…"));
        }
    }

    fn rename_answered(&mut self, token: u64, edit: Option<serde_json::Value>) {
        let Some(r) = self.lsp.renames.iter_mut().find(|r| r.token == token) else { return };
        r.waiting = r.waiting.saturating_sub(1);
        if let Some(e) = edit.filter(|e| !e.is_null()) {
            r.edits.push(e);
        }
        if r.waiting == 0 {
            self.rename_finish(token);
        }
    }

    /// The edits of the imports applied (with the old paths), then the file renamed.
    fn rename_finish(&mut self, token: u64) {
        let Some(k) = self.lsp.renames.iter().position(|r| r.token == token) else { return };
        let r = self.lsp.renames.remove(k);
        let open_before: HashSet<u64> = self.docs.iter().map(|d| d.uid).collect();
        let (mut n, mut files) = (0, 0);
        for e in &r.edits {
            let (a, b) = self.apply_workspace_edit(e);
            n += a;
            files += b;
        }
        // the files opened only to change their imports: saved and closed again
        let opened: Vec<u64> = self.docs.iter().map(|d| d.uid).filter(|u| !open_before.contains(u)).collect();
        for uid in opened {
            if let Some(i) = self.docs.iter().position(|d| d.uid == uid) {
                if self.save_opts(i, false, false) {
                    if let Some(i) = self.docs.iter().position(|d| d.uid == uid) {
                        self.close_tab(i, true);
                    }
                }
            }
        }
        if let Err(e) = std::fs::rename(&r.old, &r.new) {
            self.set_error(tf!("Renommage de {} impossible : {e}", "Cannot rename {}: {e}", r.old.display()));
            return;
        }
        self.relocate_docs(&r.old, &r.new);
        let params = serde_json::json!({ "files": [{ "oldUri": lsp::path_to_uri(&r.old), "newUri": lsp::path_to_uri(&r.new) }] });
        for c in self.lsp.manager.clients.iter_mut().flatten().filter(|c| c.ready && r.old.starts_with(&c.root)) {
            c.notify("workspace/didRenameFiles", params.clone());
        }
        self.exec_refresh_tree();
        if n > 0 {
            self.set_status(tf!(
                "Renommé : {} ; {n} import(s) mis à jour dans {files} fichier(s)",
                "Renamed: {}; {n} import(s) updated in {files} file(s)",
                r.new.display()
            ));
        } else {
            self.set_status(tf!("Renommé : {}", "Renamed: {}", r.new.display()));
        }
    }

    /// Asks the server for the inlay hints of the active document once typing pauses (those of
    /// the lines not changed stay meanwhile). Turned off: they go away.
    pub(super) fn request_inlay_hints(&mut self, ctx: &egui::Context) {
        let i = self.active;
        if !self.settings.inlay_hints {
            if let Some(d) = self.docs.get_mut(i).filter(|d| !d.inlays.is_empty() || d.inlays_asked.is_some()) {
                d.inlays.clear();
                d.inlays_asked = None;
            }
            return;
        }
        let Some(d) = self.docs.get(i) else { return };
        if d.inlays_asked == Some(d.version) {
            return;
        }
        let pause = Duration::from_millis(400);
        let since = d.last_change.elapsed();
        if since < pause {
            ctx.request_repaint_after(pause - since);
            return;
        }
        let Some((ci, _)) = self.lsp_for(i, ctx, true) else { return };
        // a server still starting: asked once it is ready (its capabilities known)
        let Some(gives) = self.lsp.manager.client(ci).map(|c| c.ready.then_some(c.inlay_hints)) else { return };
        let Some(gives) = gives else {
            ctx.request_repaint_after(Duration::from_millis(300));
            return;
        };
        let d = &mut self.docs[i];
        d.inlays_asked = Some(d.version);
        let Some(path) = d.path.as_ref().filter(|_| gives) else { return };
        let (uid, version) = (d.uid, d.version);
        let params = serde_json::json!({
            "textDocument": { "uri": lsp::path_to_uri(path) },
            "range": { "start": { "line": 0, "character": 0 }, "end": lsp::to_position(&d.rope, d.rope.len_chars()) }
        });
        if let Some(c) = self.lsp.manager.client(ci) {
            let id = c.request("textDocument/inlayHint", params);
            self.lsp.requests.insert((ci, id), LspReq::InlayHints { uid, version });
        }
    }

    /// Asks the server for the semantic tokens of the active document once typing pauses (like the
    /// inlay hints). Turned off: they go away.
    pub(super) fn request_semantic_tokens(&mut self, ctx: &egui::Context) {
        let i = self.active;
        if !self.settings.semantic_highlighting {
            if let Some(d) = self.docs.get_mut(i).filter(|d| !d.semantic.is_empty() || d.semantic_asked.is_some()) {
                d.semantic.clear();
                d.semantic_asked = None;
            }
            return;
        }
        let Some(d) = self.docs.get(i) else { return };
        if d.semantic_asked == Some(d.version) {
            return;
        }
        let pause = Duration::from_millis(300);
        let since = d.last_change.elapsed();
        if since < pause {
            ctx.request_repaint_after(pause - since);
            return;
        }
        let Some((ci, _)) = self.lsp_for(i, ctx, true) else { return };
        let Some(gives) = self.lsp.manager.client(ci).map(|c| c.ready.then_some(c.semantic_legend.is_some())) else { return };
        let Some(gives) = gives else {
            ctx.request_repaint_after(Duration::from_millis(300));
            return;
        };
        let d = &mut self.docs[i];
        d.semantic_asked = Some(d.version);
        let Some(path) = d.path.as_ref().filter(|_| gives) else { return };
        let (uid, version) = (d.uid, d.version);
        let params = serde_json::json!({ "textDocument": { "uri": lsp::path_to_uri(path) } });
        if let Some(c) = self.lsp.manager.client(ci) {
            let id = c.request("textDocument/semanticTokens/full", params);
            self.lsp.requests.insert((ci, id), LspReq::SemanticTokens { uid, version });
        }
    }

    /// Asks the server for the code lenses of the active document once typing pauses.
    pub(super) fn request_code_lenses(&mut self, ctx: &egui::Context) {
        let i = self.active;
        if !self.settings.code_lens {
            if let Some(d) = self.docs.get_mut(i).filter(|d| !d.lenses.is_empty() || d.lenses_asked.is_some()) {
                d.lenses.clear();
                d.lenses_asked = None;
            }
            return;
        }
        let Some(d) = self.docs.get(i) else { return };
        if d.lenses_asked == Some(d.version) {
            return;
        }
        let pause = Duration::from_millis(500);
        let since = d.last_change.elapsed();
        if since < pause {
            ctx.request_repaint_after(pause - since);
            return;
        }
        let Some((ci, _)) = self.lsp_for(i, ctx, true) else { return };
        let Some(gives) = self.lsp.manager.client(ci).map(|c| c.ready.then_some(c.code_lens.is_some())) else { return };
        let Some(gives) = gives else {
            ctx.request_repaint_after(Duration::from_millis(300));
            return;
        };
        let d = &mut self.docs[i];
        d.lenses_asked = Some(d.version);
        let Some(path) = d.path.as_ref().filter(|_| gives) else { return };
        let (uid, version) = (d.uid, d.version);
        let params = serde_json::json!({ "textDocument": { "uri": lsp::path_to_uri(path) } });
        if let Some(c) = self.lsp.manager.client(ci) {
            let id = c.request("textDocument/codeLens", params);
            self.lsp.requests.insert((ci, id), LspReq::CodeLens { uid, version });
        }
    }

    /// A code lens clicked. The commands meant for the editor (show the references, run a test of
    /// rust-analyzer) are done here; the others are run by the server.
    fn run_lens(&mut self, ctx: &egui::Context, k: usize) {
        let Some(d) = self.docs.get(self.active) else { return };
        let Some((title, cmd)) = d.lenses.get(k).and_then(|l| l.2.clone()) else { return };
        let name = cmd["command"].as_str().unwrap_or("").to_string();
        let args = cmd["arguments"].clone();
        if name.ends_with("showReferences") || name.ends_with("showImplementations") || name.ends_with("peekLocations") {
            let found = lsp::parse_locations(&args[2]);
            let root = self.root.clone();
            let items: Vec<Item> = found
                .into_iter()
                .map(|(p, pos)| {
                    let line = pos["line"].as_u64().unwrap_or(0) as usize;
                    let rel = root.as_ref().and_then(|r| p.strip_prefix(r).ok()).unwrap_or(&p).display().to_string();
                    Item { label: format!("{rel}:{}", line + 1), detail: String::new(), action: Action::Location(p, line) }
                })
                .collect();
            if items.is_empty() {
                self.set_status(tf!("{title} : rien à montrer", "{title}: nothing to show"));
            } else {
                self.open_overlay_with(Mode::Calls(title), items, String::new());
            }
            return;
        }
        if name == "rust-analyzer.runSingle" || name == "rust-analyzer.debugSingle" {
            let r = &args[0]["args"];
            let words = |k: &str| r[k].as_array().map(|a| a.iter().filter_map(|w| w.as_str()).map(shell_word).collect::<Vec<_>>().join(" ")).unwrap_or_default();
            let (cargo, exe) = (words("cargoArgs"), words("executableArgs"));
            let dir = r["cwd"].as_str().or(r["workspaceRoot"].as_str()).unwrap_or(".");
            let line = if exe.is_empty() { format!("cd {} && cargo {cargo}", shell_word(dir)) } else { format!("cd {} && cargo {cargo} -- {exe}", shell_word(dir)) };
            self.install_type(&line, false);
            if let Some(t) = self.install_term {
                self.term.type_text(t, "\r");
            }
            return;
        }
        let Some((ci, _)) = self.lsp_for(self.active, ctx, true) else { return };
        if let Some(c) = self.lsp.manager.client(ci) {
            let id = c.request("workspace/executeCommand", serde_json::json!({ "command": name, "arguments": args }));
            self.lsp.requests.insert((ci, id), LspReq::Command);
        }
        self.set_status(tf!("Serveur de langage : {title}", "Language server: {title}"));
    }

    /// Asks the server for the signature of the call around the cursor (after « ( » or « , »).
    pub(super) fn request_signature(&mut self, ctx: &egui::Context) {
        let i = self.active;
        let Some((ci, _)) = self.lsp_for(i, ctx, true) else { return };
        let Some((doc, pos)) = self.lsp_text_position(i) else { return };
        let d = &self.docs[i];
        let (uid, line) = (d.uid, d.rope.char_to_line(d.primary_sel().head));
        if let Some(c) = self.lsp.manager.client(ci) {
            let id = c.request("textDocument/signatureHelp", serde_json::json!({ "textDocument": doc, "position": pos }));
            self.lsp.requests.insert((ci, id), LspReq::Signature { uid, line });
        }
    }

    /// The signature of the call being typed, above the cursor line: the parameter being typed
    /// in bold, its documentation under it. Gone when the cursor leaves the line or the tab.
    pub(super) fn signature_popup(&mut self, ctx: &egui::Context) {
        let Some((uid, line, label, range, doc)) = &self.lsp.signature else { return };
        let Some(d) = self.docs.get(self.active).filter(|d| d.uid == *uid) else {
            self.lsp.signature = None;
            return;
        };
        let here = d.rope.char_to_line(d.primary_sel().head.min(d.len()));
        if here != *line || !ctx.memory(|m| m.has_focus(editor_id())) || self.overlay.is_some() {
            self.lsp.signature = None;
            return;
        }
        let Some((x, bottom)) = d.caret_screen else { return };
        let font = egui::FontId::monospace(self.settings.font_size * 0.92);
        let row = crate::editor_view::line_height(self.settings.font_size, self.settings.line_height, 0.0);
        let (fg, accent) = (self.hl.colors.fg, self.hl.colors.accent);
        egui::Area::new(egui::Id::unique("signature"))
            .order(egui::Order::Foreground)
            .pivot(Align2::LEFT_BOTTOM)
            .fixed_pos(egui::pos2(x - 8.0, bottom - row - 2.0))
            .interactable(false)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).inner_margin(egui::Margin::symmetric(8, 5)).show(ui, |ui| {
                    ui.set_max_width(560.0);
                    let mut job = egui::text::LayoutJob::default();
                    let chars: Vec<char> = label.chars().collect();
                    let (a, b) = range.unwrap_or((0, 0));
                    let part = |s: usize, e: usize| chars[s.min(chars.len())..e.min(chars.len())].iter().collect::<String>();
                    let plain = egui::TextFormat::simple(font.clone(), fg.gamma_multiply(0.8));
                    let strong = egui::TextFormat { color: accent, underline: egui::Stroke::new(1.0_f32, accent), ..egui::TextFormat::simple(font.clone(), accent) };
                    job.append(&part(0, a), 0.0, plain.clone());
                    job.append(&part(a, b), 0.0, strong);
                    job.append(&part(b, chars.len()), 0.0, plain);
                    job.wrap.max_width = 560.0;
                    ui.label(job);
                    if !doc.is_empty() {
                        let first: String = doc.lines().take(4).collect::<Vec<_>>().join("\n");
                        ui.label(egui::RichText::new(first).small().weak());
                    }
                });
            });
    }

    /// Word to look up for "go to definition": the identifier at the cursor.
    pub(super) fn definition_word(d: &Document) -> String {
        d.symbol_at(d.primary_sel().head).map(|(a, b)| d.slice(a, b)).unwrap_or_default()
    }

    /// Tooltip of the symbol under the mouse: the language server's documentation, else (or
    /// when it has nothing) its definitions in the project index.
    pub(super) fn update_hover(&mut self, ctx: &egui::Context) {
        // a definition clicked in the hover popup
        if let Some((p, l)) = self.docs.iter_mut().find_map(|d| d.goto_request.take()) {
            self.open_at(p, l);
            return;
        }
        let i = self.active;
        let Some(d) = self.docs.get(i) else { return };
        let Some(range) = d.hover_word else { return };
        let uid = d.uid;
        if d.hover_info.as_ref().is_some_and(|(r, _)| *r == range) || self.lsp.hover_pending == Some((uid, range)) {
            return;
        }
        let word = d.slice(range.0, range.1);
        // where it is defined, from the project index (one look per symbol hovered)
        if d.hover_defs.as_ref().map(|h| h.0) != Some(range) {
            let (defs, more) = self.index_defs(&word);
            self.docs[i].hover_defs = Some((range, defs, more));
        }
        let d = &self.docs[i];
        let pos = lsp::to_position(&d.rope, range.0);
        let uri = d.path.as_ref().map(|p| lsp::path_to_uri(p));
        if let (Some((ci, _)), Some(uri)) = (self.lsp_for(i, ctx, false), uri) {
            if let Some(cl) = self.lsp.manager.client(ci) {
                let id = cl.request("textDocument/hover", serde_json::json!({ "textDocument": { "uri": uri }, "position": pos }));
                self.lsp.requests.insert((ci, id), LspReq::Hover { uid, range });
                self.lsp.hover_pending = Some((uid, range));
                return;
            }
        }
        // without a language server, the popup only shows the definitions
        self.docs[i].hover_info = Some((range, String::new()));
    }

    /// Definitions of `word` in the project index: (file, 0-based line, what, where) for the
    /// first ones, and how many more there are.
    pub(super) fn index_defs(&self, word: &str) -> (Vec<(PathBuf, usize, String, String)>, usize) {
        // all of them, in a list to scroll and filter (a limit for the names defined everywhere)
        const SHOWN: usize = 500;
        if word.chars().count() < 2 || word.chars().all(|c| c.is_ascii_digit()) {
            return (Vec::new(), 0);
        }
        let Some(ix) = &self.index.symbols else { return (Vec::new(), 0) };
        let found = ix.lookup(word);
        let defs = found
            .iter()
            .take(SHOWN)
            .map(|(p, e)| {
                let rel = self.root.as_ref().and_then(|r| p.strip_prefix(r).ok()).unwrap_or(p).display().to_string();
                let what = if e.detail.is_empty() { format!("{} {}", e.kind.icon(), e.name) } else { format!("{} {}", e.kind.icon(), e.detail.trim()) };
                (p.clone(), e.line, what, format!("{rel}:{}", e.line + 1))
            })
            .collect();
        (defs, found.len().saturating_sub(SHOWN))
    }

    /// Who calls the function under the cursor (`incoming`), or what it calls: the call hierarchy of
    /// the language server; without one, its usages.
    pub(super) fn call_hierarchy(&mut self, ctx: &egui::Context, incoming: bool) {
        let i = self.active;
        let Some(d) = self.docs.get(i) else { return };
        let word = Self::definition_word(d);
        if word.trim().is_empty() {
            return;
        }
        if let Some((ci, _)) = self.lsp_for(i, ctx, true) {
            if let (Some((doc, pos)), Some(cl)) = (self.lsp_text_position(i), self.lsp.manager.client(ci)) {
                let id = cl.request("textDocument/prepareCallHierarchy", serde_json::json!({ "textDocument": doc, "position": pos }));
                self.lsp.requests.insert((ci, id), LspReq::CallPrepare { word, incoming });
                return;
            }
        }
        self.set_status(t!("Pas de serveur de langage ici : les usages à la place", "No language server here: the usages instead"));
        self.search_word_everywhere(word);
    }

    /// Where the symbol under the cursor is used: the language server's list, else a whole word
    /// search in the folder.
    pub(super) fn find_references(&mut self, ctx: &egui::Context) {
        let i = self.active;
        let Some(d) = self.docs.get(i) else { return };
        let word = Self::definition_word(d);
        if word.trim().is_empty() {
            return;
        }
        if let Some((ci, _)) = self.lsp_for(i, ctx, true) {
            if let (Some((doc, pos)), Some(cl)) = (self.lsp_text_position(i), self.lsp.manager.client(ci)) {
                let params = serde_json::json!({ "textDocument": doc, "position": pos, "context": { "includeDeclaration": true } });
                let id = cl.request("textDocument/references", params);
                self.lsp.requests.insert((ci, id), LspReq::References { word });
                return;
            }
        }
        self.search_word_everywhere(word);
    }

    /// Whole word search of `word` in the folder (the search page).
    pub(super) fn search_word_everywhere(&mut self, word: String) {
        self.search.q.pattern = word;
        self.search.q.whole = true;
        self.search.q.regex = false;
        self.open_search_tab();
        self.start_search();
    }

    pub(super) fn goto_definition(&mut self, ctx: &egui::Context) {
        let i = self.active;
        let Some(d) = self.docs.get(i) else { return };
        let word = Self::definition_word(d);
        if word.trim().is_empty() {
            return;
        }
        match self.lsp_for(i, ctx, true) {
            Some((ci, _)) => {
                let Some((doc, pos)) = self.lsp_text_position(i) else { return };
                if let Some(cl) = self.lsp.manager.client(ci) {
                    let id = cl.request("textDocument/definition", serde_json::json!({ "textDocument": doc, "position": pos }));
                    self.lsp.requests.insert((ci, id), LspReq::Definition { word });
                }
            }
            None => self.index_definition(&word),
        }
    }

    /// Like Sublime Text: definitions of `word` in the project index; one opens, several are listed.
    pub(super) fn index_definition(&mut self, word: &str) {
        let mut found: Vec<(PathBuf, crate::index::Entry)> = match &self.index.symbols {
            Some(ix) => ix.lookup(word),
            None => Vec::new(),
        };
        if found.is_empty() {
            // not indexed yet (or unsaved): the open documents
            for d in self.docs.iter_mut() {
                let Some(p) = d.path.clone() else { continue };
                for s in d.symbols().iter().filter(|s| s.name == word) {
                    found.push((p.clone(), crate::index::Entry { name: s.name.clone(), kind: s.kind, line: s.line, detail: s.detail.clone() }));
                }
            }
        }
        match found.len() {
            0 => {
                let more = if self.index.symbols.is_none() { t!(" (indexation du projet en cours…)", " (indexing the project…)") } else { "" };
                self.set_status(tf!("Aucune définition de « {word} » trouvée dans le projet{more}", "No definition of “{word}” found in the project{more}"));
            }
            1 => {
                let (p, e) = found.remove(0);
                self.open_at(p, e.line);
            }
            _ => {
                let root = self.root.clone();
                let items: Vec<Item> = found
                    .into_iter()
                    .map(|(p, e)| {
                        let rel = root.as_ref().and_then(|r| p.strip_prefix(r).ok()).unwrap_or(&p).display().to_string();
                        let detail = if e.detail.is_empty() { format!("{} {}", e.kind.icon(), e.name) } else { format!("{} {} · {}", e.kind.icon(), e.name, e.detail) };
                        Item { label: format!("{rel}:{}", e.line + 1), detail, action: Action::Location(p, e.line) }
                    })
                    .collect();
                self.open_overlay_with(Mode::Definitions(word.to_string()), items, String::new());
            }
        }
    }

    /// Suggestions without a language server, like Sublime Text: words of the open files and
    /// the project's symbols starting like the word being typed.
    pub(super) fn local_completion(&mut self, manual: bool) {
        let Some(d) = self.docs.get(self.active) else { return };
        if d.read_only || d.view != document::View::Text {
            return;
        }
        let (uid, start, head) = (d.uid, Self::word_start(d), d.primary_sel().head);
        let prefix = d.slice(start, head);
        if prefix.chars().count() < if manual { 1 } else { 2 } {
            return;
        }
        let lower = prefix.to_lowercase();
        let mut seen: HashSet<String> = HashSet::new();
        let mut items = Vec::new();
        let mut push = |w: &str, detail: &str, kind: u64| {
            if w != prefix && w.to_lowercase().starts_with(&lower) && seen.insert(w.to_string()) {
                items.push(lsp::CompletionItem {
                    label: w.to_string(),
                    detail: detail.to_string(),
                    kind,
                    filter: w.to_string(),
                    sort: w.to_string(),
                    insert: w.to_string(),
                    range: None,
                    template: None,
                });
            }
        };
        // the current file first, then the other open files
        let order: Vec<usize> = std::iter::once(self.active).chain((0..self.docs.len()).filter(|&k| k != self.active)).collect();
        let words = &mut self.lsp.words;
        let docs = &self.docs;
        words.retain(|uid, _| docs.iter().any(|d| d.uid == *uid));
        for k in order {
            let doc = &self.docs[k];
            if doc.view != document::View::Text || doc.rope.len_bytes() > 2_000_000 {
                continue;
            }
            let label = if k == self.active { "" } else { t!("autre fichier", "other file") };
            for w in doc_words(words, doc).iter() {
                push(w, label, 1);
            }
        }
        if let Some(ix) = &self.index.symbols {
            for n in ix.names_with_prefix(&prefix, 200) {
                push(n, t!("symbole du projet", "project symbol"), 6);
            }
            if prefix.chars().next().is_some_and(|c| c.is_lowercase()) {
                let cap: String = prefix.chars().take(1).flat_map(char::to_uppercase).chain(prefix.chars().skip(1)).collect();
                for n in ix.names_with_prefix(&cap, 100) {
                    push(n, t!("symbole du projet", "project symbol"), 7);
                }
            }
        }
        items.extend(self.template_completions(&prefix));
        if items.is_empty() {
            return;
        }
        self.lsp.completion = Some(CompletionUi { uid, start, items, shown: Vec::new(), selected: 0, incomplete: false, client: usize::MAX });
        self.completion_filter();
    }

    pub(super) fn lsp_response(&mut self, ci: usize, req: LspReq, v: serde_json::Value, ctx: &egui::Context) {
        match req {
            LspReq::Completion { uid, start } => {
                let Some(d) = self.docs.get(self.active).filter(|d| d.uid == uid) else { return };
                if d.primary_sel().head < start {
                    return;
                }
                let (mut items, incomplete) = lsp::parse_completion(&v);
                let prefix = d.slice(start, d.primary_sel().head);
                if items.is_empty() {
                    self.local_completion(false);
                    return;
                }
                if !prefix.is_empty() {
                    items.extend(self.template_completions(&prefix));
                }
                self.lsp.completion = Some(CompletionUi { uid, start, items, shown: Vec::new(), selected: 0, incomplete, client: ci });
                self.completion_filter();
            }
            LspReq::Definition { word } => match lsp::parse_location(&v) {
                Some((path, pos)) => {
                    if self.open_path(path) {
                        if let Some(d) = self.docs.get_mut(self.active) {
                            let p = lsp::from_position(&d.rope, &pos);
                            let (l, c) = d.line_col(p);
                            d.goto_line(l, c);
                        }
                        self.pending_focus = true;
                    }
                }
                None => self.index_definition(&word),
            },
            LspReq::Signature { uid, line } => {
                self.lsp.signature = lsp::parse_signature(&v).map(|(label, range, doc)| (uid, line, label, range, doc));
            }
            LspReq::Hover { uid, range } => {
                if self.lsp.hover_pending == Some((uid, range)) {
                    self.lsp.hover_pending = None;
                }
                // the definitions of the index are shown under it, in the popup
                let text = lsp::parse_hover(&v);
                if let Some(d) = self.docs.iter_mut().find(|d| d.uid == uid) {
                    d.hover_info = Some((range, text.lines().take(30).collect::<Vec<_>>().join("\n")));
                }
            }
            LspReq::References { word } => {
                let found = lsp::parse_locations(&v);
                if found.is_empty() {
                    self.search_word_everywhere(word);
                    return;
                }
                let root = self.root.clone();
                // each file read once, for the text of its lines
                let mut texts: HashMap<PathBuf, Vec<String>> = HashMap::new();
                let items: Vec<Item> = found
                    .into_iter()
                    .map(|(p, pos)| {
                        let line = pos["line"].as_u64().unwrap_or(0) as usize;
                        let rel = root.as_ref().and_then(|r| p.strip_prefix(r).ok()).unwrap_or(&p).display().to_string();
                        let lines = texts.entry(p.clone()).or_insert_with(|| {
                            std::fs::read_to_string(&p).map(|t| t.lines().map(str::to_string).collect()).unwrap_or_default()
                        });
                        let text = lines.get(line).map(|l| l.trim().to_string()).unwrap_or_default();
                        Item { label: format!("{rel}:{}", line + 1), detail: text, action: Action::Location(p, line) }
                    })
                    .collect();
                self.open_overlay_with(Mode::References(word), items, String::new());
            }
            LspReq::Rename { name } => {
                let (n, files) = self.apply_workspace_edit(&v);
                if n == 0 {
                    self.set_status(t!("Rien à renommer ici", "Nothing to rename here"));
                    return;
                }
                self.set_status(tf!("Renommé en « {name} » : {n} endroit(s) dans {files} fichier(s) — à enregistrer (Ctrl+Alt+S : tout enregistrer)", "Renamed to “{name}”: {n} place(s) in {files} file(s) — to save (Ctrl+Alt+S: save all)"));
            }
            LspReq::CodeActions { uid } => self.code_actions_loaded(ci, uid, v),
            LspReq::ResolveAction => {
                if v.get("edit").is_some() || v.get("command").is_some() {
                    self.run_code_action(ci, v, ctx);
                }
            }
            LspReq::Command => {}
            LspReq::WillRename { token } => self.rename_answered(token, Some(v)),
            LspReq::CallPrepare { word, incoming } => {
                let Some(item) = v.as_array().and_then(|a| a.first()).cloned() else {
                    self.set_status(tf!("« {word} » n'est pas une fonction connue du serveur", "“{word}” is not a function the server knows"));
                    return;
                };
                let method = if incoming { "callHierarchy/incomingCalls" } else { "callHierarchy/outgoingCalls" };
                if let Some(c) = self.lsp.manager.client(ci) {
                    let id = c.request(method, serde_json::json!({ "item": item }));
                    self.lsp.requests.insert((ci, id), LspReq::Calls { word, incoming });
                }
            }
            LspReq::Calls { word, incoming } => {
                let calls = lsp::parse_calls(&v, incoming);
                if calls.is_empty() {
                    self.set_status(if incoming { tf!("Personne n'appelle « {word} »", "Nobody calls “{word}”") } else { tf!("« {word} » n'appelle rien de connu", "“{word}” calls nothing known") });
                    return;
                }
                let root = self.root.clone();
                let items: Vec<Item> = calls
                    .into_iter()
                    .map(|(name, p, line)| {
                        let rel = root.as_ref().and_then(|r| p.strip_prefix(r).ok()).unwrap_or(&p).display().to_string();
                        Item { label: name, detail: format!("{rel}:{}", line + 1), action: Action::Location(p, line) }
                    })
                    .collect();
                let title = if incoming { tf!("Qui appelle « {word} »  (Entrée : aller à l'appel)", "Who calls “{word}”  (Enter: go to the call)") } else { tf!("Ce qu'appelle « {word} »", "What “{word}” calls") };
                self.open_overlay_with(Mode::Calls(title), items, String::new());
            }
            LspReq::CodeLens { uid, version } => {
                let resolve = self.lsp.manager.client(ci).and_then(|c| c.code_lens) == Some(true);
                let Some(d) = self.docs.iter_mut().find(|d| d.uid == uid && d.version == version) else { return };
                d.lenses = lsp::parse_code_lenses(&d.rope, &v);
                // those without a command yet: completed by the server
                let todo: Vec<(usize, serde_json::Value)> = if resolve { d.lenses.iter().filter(|l| l.2.is_none()).map(|l| (l.0, l.1.clone())).collect() } else { Vec::new() };
                if let Some(c) = self.lsp.manager.client(ci) {
                    for (pos, lens) in todo {
                        let id = c.request("codeLens/resolve", lens);
                        self.lsp.requests.insert((ci, id), LspReq::LensResolve { uid, version, pos });
                    }
                }
            }
            LspReq::LensResolve { uid, version, pos } => {
                if let Some(d) = self.docs.iter_mut().find(|d| d.uid == uid && d.version == version) {
                    if let Some(l) = d.lenses.iter_mut().find(|l| l.0 == pos && l.2.is_none()) {
                        l.2 = lsp::lens_command(&v);
                    }
                }
            }
            LspReq::SemanticTokens { uid, version } => {
                let legend = self.lsp.manager.client(ci).and_then(|c| c.semantic_legend.clone());
                if let (Some(legend), Some(d)) = (legend, self.docs.iter_mut().find(|d| d.uid == uid && d.version == version)) {
                    d.semantic = lsp::parse_semantic_tokens(&d.rope, &v, &legend);
                }
            }
            // an answer for a text changed since is dropped: asked again after the next pause
            LspReq::InlayHints { uid, version } => {
                if let Some(d) = self.docs.iter_mut().find(|d| d.uid == uid && d.version == version) {
                    d.inlays = lsp::parse_inlay_hints(&d.rope, &v);
                }
            }
            LspReq::Format { uid, version, then_save } => {
                let Some(idx) = self.docs.iter().position(|d| d.uid == uid) else { return };
                let d = &mut self.docs[idx];
                // typed meanwhile: the edits would go to the wrong places
                if d.version != version {
                    if !then_save {
                        self.set_status(t!("Le fichier a changé pendant le formatage : relance-le", "The file changed during the formatting: run it again"));
                    }
                    return;
                }
                let edits = v.as_array().cloned().unwrap_or_default();
                let changes: Vec<(usize, usize, String)> = edits
                    .iter()
                    .map(|e| (lsp::from_position(&d.rope, &e["range"]["start"]), lsp::from_position(&d.rope, &e["range"]["end"]), e["newText"].as_str().unwrap_or("").to_string()))
                    .collect();
                let n = changes.len();
                if n > 0 {
                    d.replace_keep(EditKind::Other, changes);
                }
                if then_save {
                    if n > 0 {
                        self.save_opts(idx, false, true);
                    }
                    return;
                }
                self.set_status(if n > 0 { t!("Fichier formaté (serveur de langage)", "File formatted (language server)") } else { t!("Déjà formaté", "Already formatted") });
            }
        }
    }

    /// The problems the server sees in a file open here: underlined with those of the linters.
    fn lsp_diagnostics(&mut self, uri: &str, items: &[serde_json::Value]) {
        let Some(path) = lsp::uri_to_path(uri) else { return };
        let Some(d) = self.docs.iter_mut().find(|d| d.path.as_ref().is_some_and(|p| *p == path || crate::os::canon(p) == crate::os::canon(&path))) else { return };
        self.lsp.raw_diagnostics.insert(d.uid, items.to_vec());
        let diags = items
            .iter()
            .filter_map(|it| {
                // 1 error, 2 warning, 3 information; 4 (a hint: unused, deprecated) is not a problem
                let severity = match it["severity"].as_u64().unwrap_or(1) {
                    1 => lint::Severity::Error,
                    2 | 3 => lint::Severity::Warning,
                    _ => return None,
                };
                let at = lsp::from_position(&d.rope, &it["range"]["start"]);
                let line = d.rope.char_to_line(at);
                let code = match &it["code"] {
                    serde_json::Value::String(s) => Some(s.clone()),
                    serde_json::Value::Number(n) => Some(n.to_string()),
                    _ => None,
                };
                Some(lint::Diagnostic { line, col: at - d.rope.line_to_char(line), severity, message: it["message"].as_str().unwrap_or("").to_string(), source: it["source"].as_str().unwrap_or("lsp").to_string(), code })
            })
            .collect();
        d.set_lsp_diagnostics(diags);
    }

    /// The file formatted by its language server (`textDocument/formatting`).
    pub(super) fn lsp_format(&mut self, _ctx: &egui::Context) {
        self.lsp_format_doc(self.active, false);
    }

    /// Document `i` formatted by its language server; `then_save`: just saved (format on save),
    /// saved again once formatted, and nothing said when it has no server.
    pub(super) fn lsp_format_doc(&mut self, i: usize, then_save: bool) {
        let Some(d) = self.docs.get(i).filter(|d| !d.read_only) else { return };
        let (uid, version) = (d.uid, d.version);
        let options = serde_json::json!({ "tabSize": d.tab_size, "insertSpaces": d.use_spaces });
        let ctx = self.egui_ctx.clone();
        let Some((ci, _)) = self.lsp_for(i, &ctx, true) else {
            if !then_save {
                self.set_status(t!("Pas de serveur de langage pour ce fichier (Préférences → Langages)", "No language server for this file (Preferences → Languages)"));
            }
            return;
        };
        let (Some((doc, _)), Some(cl)) = (self.lsp_text_position(i), self.lsp.manager.client(ci)) else { return };
        let id = cl.request("textDocument/formatting", serde_json::json!({ "textDocument": doc, "options": options }));
        self.lsp.requests.insert((ci, id), LspReq::Format { uid, version, then_save });
        if !then_save {
            self.set_status(t!("Formatage…", "Formatting…"));
        }
    }

    /// Makes the text edits of a workspace edit (files not open are opened, the active tab stays);
    /// returns (edits, files).
    pub(super) fn apply_workspace_edit(&mut self, v: &serde_json::Value) -> (usize, usize) {
        let edits = lsp::parse_workspace_edit(v);
        let back = self.docs.get(self.active).map(|d| d.uid);
        let (mut n, files) = (0, edits.len());
        for (path, list) in edits {
            let i = match self.docs.iter().position(|d| d.path.as_ref() == Some(&path)) {
                Some(i) => i,
                None if self.open_path(path.clone()) => self.active,
                None => continue,
            };
            let d = &mut self.docs[i];
            let changes: Vec<(usize, usize, String)> = list
                .iter()
                .map(|(range, t)| (lsp::from_position(&d.rope, &range["start"]), lsp::from_position(&d.rope, &range["end"]), t.clone()))
                .collect();
            n += changes.len();
            d.replace_keep(EditKind::Other, changes);
        }
        if let Some(i) = back.and_then(|u| self.docs.iter().position(|d| d.uid == u)) {
            self.active = i;
        }
        (n, files)
    }

    /// Keeps the suggestions matching the word being typed; closes the list when it no longer applies.
    pub(super) fn completion_filter(&mut self) {
        let Some(c) = self.lsp.completion.as_mut() else { return };
        let Some(d) = self.docs.get(self.active).filter(|d| d.uid == c.uid && d.sels.len() == 1) else {
            self.lsp.completion = None;
            return;
        };
        let head = d.primary_sel().head;
        if head < c.start || d.rope.char_to_line(head) != d.rope.char_to_line(c.start) {
            self.lsp.completion = None;
            return;
        }
        let prefix = d.slice(c.start, head);
        if prefix.chars().any(|ch| !(ch.is_alphanumeric() || ch == '_' || ch == '$')) {
            self.lsp.completion = None;
            return;
        }
        let lower = prefix.to_lowercase();
        let mut scored: Vec<(i32, usize)> = c
            .items
            .iter()
            .enumerate()
            .filter_map(|(k, it)| {
                if prefix.is_empty() {
                    return Some((0, k));
                }
                let f = it.filter.to_lowercase();
                // a template whose trigger is the word typed comes first
                let bonus = if it.template.is_some() && f == lower { 2000 } else if f.starts_with(&lower) { 1000 } else { 0 };
                fuzzy::score(&prefix, &it.filter).map(|s| (s + bonus, k))
            })
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| c.items[a.1].sort.cmp(&c.items[b.1].sort)));
        c.shown = scored.into_iter().map(|(_, k)| k).take(200).collect();
        if c.shown.is_empty() {
            self.lsp.completion = None;
            return;
        }
        c.selected = c.selected.min(c.shown.len() - 1);
    }

    fn accept_completion(&mut self, k: usize) {
        let Some(c) = self.lsp.completion.take() else { return };
        let Some(&item) = c.shown.get(k).as_ref() else { return };
        let it = &c.items[*item];
        if let Some(body) = &it.template {
            if let Some(d) = self.docs.get(self.active).filter(|d| d.uid == c.uid) {
                // a snippet of the server replaces its range (from the word typed, at most)
                let start = it.range.as_ref().map_or(c.start, |r| lsp::from_position(&d.rope, &r["start"]).min(c.start));
                let body = body.clone();
                self.expand_template_at(start, &body);
            }
            return;
        }
        let Some(d) = self.docs.get_mut(self.active).filter(|d| d.uid == c.uid) else { return };
        let head = d.primary_sel().head;
        let a = match &it.range {
            Some(r) => lsp::from_position(&d.rope, &r["start"]).min(c.start),
            None => c.start,
        };
        let n = it.insert.chars().count();
        d.replace_range(a, head, &it.insert);
        d.sels = vec![Sel::cursor(a + n)];
        d.primary = 0;
        let _ = c.client;
    }

    /// The templates, read from the disk the first time.
    fn loaded_templates(&mut self) -> &[crate::templates::Template] {
        if self.templates.is_empty() {
            self.templates = crate::templates::load_all();
        }
        &self.templates
    }

    /// Suggestions for the templates whose trigger starts with `prefix`, in the current file.
    fn template_completions(&mut self, prefix: &str) -> Vec<lsp::CompletionItem> {
        let ext = self.active_ext();
        crate::templates::with_trigger(self.loaded_templates(), &ext, prefix)
            .map(|t| lsp::CompletionItem {
                label: t.trigger.clone(),
                detail: t.name.clone(),
                kind: 15,
                filter: t.trigger.clone(),
                sort: t.trigger.clone(),
                insert: String::new(),
                range: None,
                template: Some(t.body.clone()),
            })
            .collect()
    }

    pub(super) fn active_ext(&self) -> String {
        self.docs
            .get(self.active)
            .and_then(|d| d.path.as_deref())
            .and_then(|p| p.extension())
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default()
    }

    /// What the variables of a snippet give in the active document (its file name).
    pub(super) fn snippet_vars(&self) -> crate::templates::Vars {
        let file_name = self.docs.get(self.active).and_then(|d| d.path.as_deref()).and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        crate::templates::Vars { file_name }
    }

    /// Replaces from `start` to the cursor with a snippet (a template, a suggestion of the
    /// server), indented like the line: its first place selected, Tab goes to the next ones.
    pub(super) fn expand_template_at(&mut self, start: usize, body: &str) {
        let vars = self.snippet_vars();
        let Some(d) = self.docs.get_mut(self.active) else { return };
        let head = d.primary_sel().head;
        let line = d.rope.char_to_line(start);
        let line_start = d.rope.line_to_char(line);
        let indent: String = d.line_text(line).chars().take(start - line_start).take_while(|c| *c == ' ' || *c == '\t').collect();
        let e = crate::templates::expand(body, &indent, &vars);
        let (a, b) = e.first();
        d.edit(EditKind::Other, vec![Edit { start, end: head, text: e.text.clone(), anchor: a, head: b }]);
        d.start_snippet(start, &e);
        d.scroll_to_cursor = true;
    }

    /// Tab / Shift+Tab while a snippet is filled: its next / previous place. Escape ends it.
    fn snippet_keys(&mut self, ctx: &egui::Context) {
        let Some(d) = self.docs.get_mut(self.active).filter(|d| d.snippet.is_some()) else { return };
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            d.snippet = None;
            return;
        }
        for back in [false, true] {
            let mods = if back { egui::Modifiers::SHIFT } else { egui::Modifiers::NONE };
            if ctx.input(|i| i.events.iter().any(|e| matches!(e, Event::Key { key: Key::Tab, pressed: true, modifiers, .. } if *modifiers == mods))) && d.snippet_step(back) {
                ctx.input_mut(|i| i.consume_key(mods, Key::Tab));
                return;
            }
        }
    }

    /// Tab right after the trigger of a template (`ipdb`) expands it, list open or not.
    fn tab_expands_trigger(&mut self, ctx: &egui::Context) {
        if !ctx.input(|i| i.events.iter().any(|e| matches!(e, Event::Key { key: Key::Tab, pressed: true, modifiers, .. } if modifiers.is_none()))) {
            return;
        }
        let Some(d) = self.docs.get(self.active).filter(|d| !d.read_only && d.view == document::View::Text && d.sels.len() == 1 && d.primary_sel().is_empty()) else { return };
        let start = Self::word_start(d);
        let word = d.slice(start, d.primary_sel().head);
        let ext = self.active_ext();
        let template = if word.is_empty() { None } else { crate::templates::with_trigger(self.loaded_templates(), &ext, &word).find(|t| t.trigger == word).map(|t| t.body.clone()) };
        let Some(body) = template else {
            self.tab_expands_emmet(ctx, &ext);
            return;
        };
        ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Tab));
        self.lsp.completion = None;
        self.lsp.complete_at = None;
        self.expand_template_at(start, &body);
    }

    /// Tab after an Emmet abbreviation (`ul>li*3`, `field[name=x]`) in HTML, JSX or XML: its tags.
    /// With the suggestions open, only an abbreviation with an operator (a plain `div` takes the
    /// suggestion).
    fn tab_expands_emmet(&mut self, ctx: &egui::Context, ext: &str) {
        if self.settings.emmet {
            let _ = self.expand_emmet(Some(ctx), ext);
        }
    }

    /// Expands the Emmet abbreviation before the cursor (Tab, or the command): false when there is none.
    pub(super) fn expand_emmet(&mut self, ctx: Option<&egui::Context>, ext: &str) -> bool {
        let Some(flavor) = crate::emmet::flavor(ext) else { return false };
        let Some(d) = self.docs.get(self.active).filter(|d| !d.read_only && d.sels.len() == 1 && d.primary_sel().is_empty()) else { return false };
        let head = d.primary_sel().head;
        let (l, col) = d.line_col(head);
        let Some((at, abbr)) = crate::emmet::abbreviation_before(&d.line_text(l), col) else { return false };
        let operator = abbr.chars().any(|c| ".#>+*^[{(!".contains(c));
        if ctx.is_some() && self.lsp.completion.is_some() && !operator {
            return false;
        }
        let Some(body) = crate::emmet::expand(&abbr, flavor, &d.indent_unit()) else { return false };
        let start = d.rope.line_to_char(l) + at;
        if let Some(ctx) = ctx {
            ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Tab));
        }
        self.lsp.completion = None;
        self.lsp.complete_at = None;
        self.expand_template_at(start, &body);
        true
    }

    /// Up / Down / Enter / Tab / Escape go to the suggestion list while it is open.
    pub(super) fn completion_keys(&mut self, ctx: &egui::Context) {
        if !ctx.memory(|m| m.has_focus(editor_id())) {
            return;
        }
        self.tab_expands_trigger(ctx);
        if self.lsp.completion.is_none() {
            self.snippet_keys(ctx);
            return;
        }
        let events = ctx.input(|i| i.events.clone());
        let mut used = vec![false; events.len()];
        let mut accept = None;
        for (k, ev) in events.iter().enumerate() {
            let Event::Key { key, pressed: true, modifiers, .. } = ev else { continue };
            if !modifiers.is_none() && !(modifiers.shift_only() && *key == Key::Tab) {
                continue;
            }
            let Some(c) = self.lsp.completion.as_mut() else { break };
            let n = c.shown.len();
            match key {
                Key::ArrowDown => c.selected = (c.selected + 1) % n,
                Key::ArrowUp => c.selected = (c.selected + n - 1) % n,
                Key::PageDown => c.selected = (c.selected + 8).min(n - 1),
                Key::PageUp => c.selected = c.selected.saturating_sub(8),
                Key::Enter | Key::Tab => accept = Some(c.selected),
                Key::Escape => self.lsp.completion = None,
                _ => continue,
            }
            used[k] = true;
        }
        if used.iter().any(|u| *u) {
            ctx.input_mut(|inp| {
                let mut k = 0;
                inp.events.retain(|_| {
                    let keep = !used.get(k).copied().unwrap_or(false);
                    k += 1;
                    keep
                });
            });
        }
        if let Some(k) = accept {
            self.accept_completion(k);
        }
    }

    pub(super) fn completion_popup(&mut self, ctx: &egui::Context) {
        let Some(c) = &self.lsp.completion else { return };
        let Some(d) = self.docs.get(self.active).filter(|d| d.uid == c.uid) else { return };
        let Some((x, y)) = d.caret_screen else { return };
        let mut clicked = None;
        let font = egui::TextStyle::Monospace.resolve(&ctx.global_style());
        egui::Area::new(egui::Id::unique("completion"))
            .order(egui::Order::Foreground)
            .fixed_pos(egui::pos2(x - 22.0, y + 2.0))
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).inner_margin(egui::Margin::same(4)).show(ui, |ui| {
                    ui.set_width(440.0);
                    egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for (row, &k) in c.shown.iter().enumerate() {
                            let it = &c.items[k];
                            let sel = row == c.selected;
                            let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 22.0), Sense::click());
                            if sel {
                                ui.painter().rect_filled(rect, 4.0, ui.visuals().selection.bg_fill);
                                resp.scroll_to_me(None);
                            } else if resp.hovered() {
                                ui.painter().rect_filled(rect, 4.0, ui.visuals().widgets.hovered.weak_bg_fill);
                            }
                            let p = ui.painter().with_clip_rect(rect);
                            let cy = rect.center().y;
                            p.text(egui::pos2(rect.left() + 10.0, cy), Align2::CENTER_CENTER, it.icon(), font.clone(), self.hl.colors.accent);
                            let r = p.text(egui::pos2(rect.left() + 22.0, cy), Align2::LEFT_CENTER, &it.label, font.clone(), ui.visuals().strong_text_color());
                            if !it.detail.is_empty() {
                                // the detail on the right, without covering the label
                                let p = p.with_clip_rect(egui::Rect::from_min_max(egui::pos2(r.right() + 12.0, rect.top()), rect.max));
                                p.text(
                                    egui::pos2(rect.right() - 6.0, cy),
                                    Align2::RIGHT_CENTER,
                                    it.detail.lines().next().unwrap_or(""),
                                    egui::FontId::proportional(11.5),
                                    ui.visuals().weak_text_color(),
                                );
                            }
                            if resp.clicked() {
                                clicked = Some(row);
                            }
                        }
                    });
                    ui.label(RichText::new(t!("↑ ↓ choisir · Entrée / Tab insérer · Échap fermer", "↑ ↓ choose · Enter / Tab insert · Escape close")).small().weak());
                });
            });
        if let Some(k) = clicked {
            self.accept_completion(k);
            self.pending_focus = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With clangd (when installed): the errors it sends are underlined and stay when a linter
    /// runs again, and the file is formatted by it.
    #[test]
    #[ignore = "runs the clangd installed: cargo test -- --ignored"]
    fn errors_and_formatting_of_a_language_server() {
        if !crate::tools::locate("clangd") {
            return;
        }
        let dir = std::env::temp_dir().join(format!("florm_lsp_diags_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (conf, proj) = (dir.join("conf"), dir.join("proj"));
        std::fs::create_dir_all(&conf).unwrap();
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::write(conf.join("settings.toml"), format!("check_updates = false\nlsp = true\ntrusted_folders = {:?}\n", [proj.to_string_lossy()])).unwrap();
        let file = proj.join("a.c");
        std::fs::write(&file, "int main(void) {\n  return undefined_name;\n}\n").unwrap();
        let _lock = config::TEST_CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("FLORM_CONFIG", &conf);
        let ctx = egui::Context::default();
        let mut app = App::with_ctx(&ctx, Some(proj.clone()));
        assert!(app.open_path(file.clone()));
        let wait = |app: &mut App, done: &dyn Fn(&App) -> bool| {
            let until = Instant::now() + Duration::from_secs(30);
            while Instant::now() < until && !done(app) {
                app.lsp_frame(&ctx);
                std::thread::sleep(Duration::from_millis(50));
            }
        };
        wait(&mut app, &|a| !a.docs[a.active].diagnostics.is_empty());
        let d = &app.docs[app.active];
        assert!(d.diagnostics.iter().any(|x| x.line == 1 && x.severity == lint::Severity::Error), "{:?}", d.diagnostics.iter().map(|x| (x.line, &x.message)).collect::<Vec<_>>());
        // a linter running again keeps them
        app.docs[app.active].set_lint_diagnostics(Vec::new());
        assert!(!app.docs[app.active].diagnostics.is_empty());
        // formatted by clangd (its default style keeps a short function on one line): the wrong spaces gone
        let i = app.active;
        let len = app.docs[i].rope.len_chars();
        app.docs[i].replace_keep(EditKind::Other, vec![(0, len, "int   main( void ){return 0;}\n".into())]);
        app.lsp_format(&ctx);
        wait(&mut app, &|a| a.docs[a.active].rope.to_string() != "int   main( void ){return 0;}\n");
        let text = app.docs[app.active].rope.to_string();
        assert_eq!(text, "int main(void) { return 0; }\n");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// The words of `doc` (3 chars or more, each once, in order), kept for each document: read again
/// when it changed, at most every 2 s while it is typed in.
fn doc_words<'a>(cache: &'a mut HashMap<u64, (u64, Instant, Vec<String>)>, doc: &Document) -> &'a [String] {
    let fresh = cache.get(&doc.uid).is_some_and(|(v, at, _)| *v == doc.version || at.elapsed() < Duration::from_secs(2));
    if !fresh {
        static WORD: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
        let re = WORD.get_or_init(|| regex::Regex::new(r"[A-Za-z_][A-Za-z0-9_]{2,}").unwrap());
        let text = doc.rope.to_string();
        let mut seen = HashSet::new();
        let words = re.find_iter(&text).map(|m| m.as_str()).filter(|w| seen.insert(*w)).map(str::to_string).collect();
        cache.insert(doc.uid, (doc.version, Instant::now(), words));
    }
    &cache[&doc.uid].2
}

/// A word for a shell command line, quoted when it has to be.
fn shell_word(w: &str) -> String {
    if !w.is_empty() && w.chars().all(|c| c.is_alphanumeric() || "-_./=:@+,".contains(c)) {
        w.to_string()
    } else {
        format!("'{}'", w.replace('\'', "'\\''"))
    }
}
