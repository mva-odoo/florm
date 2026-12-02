//! Overlay: command palette, go to file, prompts.

use super::*;
use crate::os::Pick;

impl App {
    pub(super) fn open_overlay(&mut self, mode: Mode) {
        let items: Items = match &mode {
            // the views first (Claude, Git…), then the commands
            Mode::Commands => {
                let mut v = self.view_items("# ");
                v.extend(
                    commands::ALL
                        .iter()
                        // the palette itself: it is already open
                        .filter(|(_, l, c)| !l.is_empty() && crate::features::cmd_on(*c) && *c != Cmd::CommandPalette)
                        .map(|(id, l, c)| Item { label: commands::label(id, l).to_string(), detail: self.keymap.label(*c), action: Action::Cmd(*c) }),
                );
                v.extend(self.ext_items());
                v.into()
            }
            Mode::Files => self.file_items(),
            Mode::Projects => self
                .projects
                .iter()
                .filter(|p| p.path.is_dir())
                .map(|p| Item { label: p.name.clone(), detail: p.path.display().to_string(), action: Action::Project(p.path.clone()) })
                .collect(),
            Mode::Syntax => self
                .hl
                .syntax_names()
                .into_iter()
                .map(|n| Item { label: n.clone(), detail: String::new(), action: Action::Syntax(n) })
                .collect(),
            Mode::Symbols => match self.docs.get_mut(self.active) {
                Some(d) => {
                    let syms = d.symbols().to_vec();
                    syms.iter()
                        .map(|sy| {
                            let parents: Vec<&str> =
                                symbols::path_at(&syms, sy.line).iter().filter(|p| p.line != sy.line).map(|p| p.name.as_str()).collect();
                            let mut detail = parents.join(" › ");
                            if !sy.detail.is_empty() {
                                detail = if detail.is_empty() { sy.detail.clone() } else { format!("{detail} · {}", sy.detail) };
                            }
                            let detail = if detail.is_empty() { tf!("ligne {}", "line {}", sy.line + 1) } else { tf!("{detail} · ligne {}", "{detail} · line {}", sy.line + 1) };
                            Item { label: format!("{}  {}", sy.kind.icon(), sy.name), detail, action: Action::Line(sy.line) }
                        })
                        .collect()
                }
                None => Vec::new().into(),
            },
            Mode::Templates => {
                self.templates = crate::templates::load_all();
                let ext = self
                    .docs
                    .get(self.active)
                    .and_then(|d| d.path.as_deref())
                    .and_then(|p| p.extension())
                    .map(|e| e.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
                // the templates for the current kind of file first
                let mut order: Vec<usize> = (0..self.templates.len()).collect();
                order.sort_by_key(|&i| self.templates[i].ext != ext);
                order
                    .into_iter()
                    .map(|i| {
                        let t = &self.templates[i];
                        let detail = match (&t.path, t.ext.is_empty()) {
                            (Some(_), _) => tf!(".{} · perso", ".{} · own", t.ext),
                            (None, false) => format!(".{}", t.ext),
                            (None, true) => String::new(),
                        };
                        Item { label: t.name.clone(), detail, action: Action::Template(i) }
                    })
                    .collect()
            }
            Mode::Themes => self
                .hl
                .theme_names()
                .into_iter()
                .map(|n| Item { label: n.clone(), detail: String::new(), action: Action::Theme(n) })
                .collect(),
            _ => Vec::new().into(),
        };
        // the recent files first in go to file, the recent commands first in the palette
        let boost = match mode {
            Mode::Files => Some(self.recent_boost()),
            Mode::Commands => Some(self.recent_cmd_boost(&items)),
            _ => None,
        };
        self.open_overlay_with(mode, items, String::new());
        if let (Some(boost), Some(o)) = (boost, self.overlay.as_mut()) {
            o.boost = boost;
        }
    }

    /// The views, the terminals of the bottom panel and the Claude conversations (when there are
    /// several), each label after `prefix` (the palette puts them after a #).
    fn view_items(&self, prefix: &str) -> Vec<Item> {
        let mut v = Vec::new();
        // the views in a tab of every day: Claude, Git, the pull requests
        use crate::features::{on, Feature};
        for (on, label, cmd) in [
            (on(Feature::Claude), "Claude", Cmd::Claude),
            (on(Feature::Git), "Git", Cmd::ShowGit),
            (on(Feature::GitHub), t!("Pull requests (GitHub)", "Pull requests (GitHub)"), Cmd::PullRequests),
        ] {
            if on {
                v.push(Item { label: format!("{prefix}{label}"), detail: self.keymap.label(cmd), action: Action::Cmd(cmd) });
            }
        }
        for (tab, _, label) in BottomTab::shown() {
            v.push(Item { label: format!("{prefix}{label}"), detail: self.keymap.label(tab.cmd()), action: Action::View(tab) });
        }
        for (id, title, _, ended) in self.term.panel_sessions() {
            let detail = if ended { t!("terminé", "ended") } else { "" };
            v.push(Item { label: format!("{prefix}Terminal › {title}"), detail: detail.into(), action: Action::Terminal(id) });
        }
        let convs = self.claude_conversations();
        if convs.len() > 1 {
            for (id, _, title, busy, done) in convs {
                let detail = if busy { t!("au travail", "working") } else if done { "✔" } else { "" };
                v.push(Item { label: format!("{prefix}Claude › {title}"), detail: detail.into(), action: Action::Conversation(id) });
            }
        }
        v
    }

    pub(super) fn file_items(&mut self) -> Items {
        if self.root.is_none() {
            return Vec::new().into();
        }
        Items::Files(self.index.files.clone())
    }

    /// Go to file: bonus of each entry of the file list, for the files opened lately (the more
    /// recent, the higher; the current file gets none, it is already in front of you).
    pub(super) fn recent_boost(&self) -> HashMap<usize, i32> {
        let Some(root) = &self.root else { return HashMap::new() };
        let current = self.docs.get(self.active).and_then(|d| d.path.as_ref());
        self.index
            .recent
            .iter()
            .filter(|p| Some(*p) != current)
            .filter_map(|p| p.strip_prefix(root).ok())
            .enumerate()
            .filter_map(|(k, p)| self.index.files.position(p).map(|i| (i, 60 - k as i32)))
            .collect()
    }

    /// Command palette: bonus of the commands run from it lately (the more recent, the higher).
    fn recent_cmd_boost(&self, items: &Items) -> HashMap<usize, i32> {
        (0..items.len())
            .filter_map(|i| {
                let Action::Cmd(c) = items.action(i) else { return None };
                let id = commands::ALL.iter().find(|(_, _, x)| *x == c)?.0;
                let k = self.recent_cmds.iter().position(|r| *r == id)?;
                Some((i, 40 - k as i32))
            })
            .collect()
    }

    /// Remembers that `c` was run from the palette (kept between sessions).
    fn note_recent_cmd(&mut self, c: Cmd) {
        let Some(&(id, ..)) = commands::ALL.iter().find(|(_, _, x)| *x == c) else { return };
        self.recent_cmds.retain(|r| *r != id);
        self.recent_cmds.insert(0, id);
        self.recent_cmds.truncate(20);
        let _ = std::fs::create_dir_all(config::config_dir());
        let _ = std::fs::write(super::recent_cmds_path(), self.recent_cmds.join("\n"));
    }

    pub(super) fn open_overlay_with(&mut self, mode: Mode, items: impl Into<Items>, query: String) {
        let items = items.into();
        self.overlay = Some(Overlay { mode, query, selected: 0, focus: true, items, filtered: Vec::new(), last_query: None, boost: HashMap::new(), matched: None, paths: None, gen: Default::default(), pending: false });
    }

    pub(super) fn open_prompt(&mut self, p: Prompt) {
        let root = self.root.clone().unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
        let with_sep = |p: &Path| format!("{}{}", p.display(), std::path::MAIN_SEPARATOR);
        let query = match &p {
            Prompt::OpenFolder => with_sep(&root),
            Prompt::OpenFile | Prompt::CompareWith => with_sep(&root),
            Prompt::TestTags(draft) => draft.clone(),
            Prompt::BreakpointCondition(uid, line) => self.docs.iter().find(|d| d.uid == *uid).and_then(|d| d.breakpoint_conditions().get(line).cloned()).unwrap_or_default(),
            Prompt::SaveAs => match self.docs.get(self.active).and_then(|d| d.path.clone()) {
                Some(path) => path.display().to_string(),
                None => with_sep(&root),
            },
            Prompt::Rename(path) => path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            _ => String::new(),
        };
        self.open_overlay_with(Mode::Prompt(p), Vec::new(), query);
    }

    pub(super) fn overlay_ui(&mut self, ctx: &egui::Context) {
        let Some(mut ov) = self.overlay.take() else { return };
        // search in the history: Tab goes to the next criterion
        if let Mode::Prompt(Prompt::HistorySearch(k)) = &mut ov.mode {
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Tab)) {
                let all = git::SearchKind::ALL;
                *k = all[(all.iter().position(|x| x == k).unwrap_or(0) + 1) % all.len()];
            }
        }
        let title = match &ov.mode {
            Mode::Commands => t!("Palette de commandes", "Command palette").to_string(),
            Mode::Files => t!("Aller au fichier   (fichier:ligne, ou :ligne dans le fichier courant)", "Go to file   (file:line, or :line in the current file)").into(),
            Mode::GotoLine if self.goto_select => {
                t!("Sélectionner la ligne   (42, ou 10-20 pour plusieurs lignes ; vide + Entrée : la ligne courante)", "Select line   (42, or 10-20 for several lines; empty + Enter: the current line)").into()
            }
            Mode::GotoLine => t!("Aller à la ligne   (ligne ou ligne:colonne)", "Go to line   (line or line:column)").into(),
            Mode::Syntax => t!("Syntaxe du fichier", "Syntax of the file").into(),
            Mode::Themes => t!("Thème", "Theme").into(),
            Mode::Templates => t!("Insérer un modèle   (${model}, ${Model}, ${module} remplis d'après le fichier courant)", "Insert a template   (${model}, ${Model}, ${module} filled from the current file)").into(),
            Mode::Branches(pick) => {
                let cur = self.git.status.as_ref().map(|s| s.branch.clone()).unwrap_or_default();
                match pick {
                    BranchPick::Checkout => t!("Changer de branche", "Switch branch").into(),
                    BranchPick::Merge => tf!("Fusionner une branche dans « {cur} »", "Merge a branch into “{cur}”"),
                    BranchPick::Rebase => tf!("Rebaser « {cur} » sur la branche…", "Rebase “{cur}” onto the branch…"),
                    BranchPick::RebaseInteractive => tf!(
                        "Rebase interactif : les commits de « {cur} » qui ne sont pas dans la branche…",
                        "Interactive rebase: the commits of “{cur}” that are not in the branch…"
                    ),
                    BranchPick::Rename => t!("Renommer la branche", "Rename the branch").into(),
                    BranchPick::Delete => t!("Supprimer la branche (demande confirmation)", "Delete the branch (asks for confirmation)").into(),
                }
            }
            Mode::Projects => t!("Changer de projet", "Switch project").into(),
            Mode::Symbols => t!("Aller au symbole   (classe, fonction, méthode, record XML, titre…)", "Go to symbol   (class, function, method, XML record, heading…)").into(),
            Mode::Definitions(w) => tf!("Définitions de « {w} »", "Definitions of “{w}”"),
            Mode::References(w) => tf!("Usages de « {w} »", "Usages of “{w}”"),
            Mode::Calls(title) => title.clone(),
            Mode::Bookmarks => t!("Signets", "Bookmarks").into(),
            Mode::ExtPick(title) => title.clone(),
            Mode::Prompt(p) => match p {
                Prompt::OpenFolder => t!("Ouvrir le dossier", "Open the folder").into(),
                Prompt::OpenFile => t!("Ouvrir le fichier", "Open the file").into(),
                Prompt::CompareWith => t!("Comparer le fichier avec   (un fichier, ou un dossier pour comparer son dossier ; Tab complète)", "Compare the file with   (a file, or a folder to compare its folder; Tab completes)").into(),
                Prompt::BreakpointCondition(_, l) => tf!("Condition du point d'arrêt ligne {}   (ex. partner.id == 42 ; « log: total = {{total}} » écrit sans s'arrêter ; vide : toujours)", "Condition of the breakpoint line {}   (e.g. partner.id == 42; “log: total = {{total}}” writes without stopping; empty: always)", l + 1),
                Prompt::VimCommand => t!(":   (w enregistrer, q fermer, wq, 42 aller à la ligne, s/a/b/g sur la ligne, %s/a/b/g partout)", ":   (w save, q close, wq, 42 go to line, s/a/b/g on the line, %s/a/b/g everywhere)").into(),
                Prompt::TestTags(_) => t!("Tests à lancer   (une commande : pytest …, cargo test …, go test …, npx jest … ; Entrée lance)", "Tests to run   (a command: pytest …, cargo test …, go test …, npx jest …; Enter runs)").into(),
                Prompt::SaveAs => t!("Enregistrer sous", "Save as").into(),
                Prompt::NewFile(d) => tf!("Nouveau fichier dans {}", "New file in {}", d.display()),
                Prompt::NewFolder(d) => tf!("Nouveau dossier dans {}", "New folder in {}", d.display()),
                Prompt::Rename(p) => tf!("Renommer {}", "Rename {}", p.display()),
                Prompt::NewBranch => t!("Nom de la nouvelle branche", "Name of the new branch").into(),
                Prompt::RenameSymbol => t!("Nouveau nom (renommé partout dans le projet)", "New name (renamed everywhere in the project)").into(),
                Prompt::NewTemplate { ext, .. } if ext.is_empty() => t!("Nouveau modèle : son déclencheur, avec l'extension des fichiers visés (ipdb.py)", "New template: its trigger, with the extension of the files it is for (ipdb.py)").into(),
                Prompt::NewTemplate { ext, .. } => tf!("Nouveau modèle pour les .{ext} : son déclencheur (ex. ipdb ; nom.xml pour un autre type)", "New template for .{ext} files: its trigger (e.g. ipdb; name.xml for another type)"),
                Prompt::RenameProject(_) => t!("Nom du projet", "Project name").into(),
                Prompt::BranchAt(h) => tf!("Nouvelle branche sur le commit {}", "New branch on commit {}", &h[..h.len().min(8)]),
                Prompt::RenameBranch { old, upstream } if upstream.is_empty() => tf!("Nouveau nom de la branche « {old} »", "New name of the branch “{old}”"),
                Prompt::RenameBranch { old, upstream } => tf!("Nouveau nom de « {old} » ({upstream} est renommée aussi)", "New name of “{old}” ({upstream} is renamed too)"),
                Prompt::TagAt(h) => tf!("Nom du tag sur le commit {}   (« v1.2 » ; « v1.2 message » : tag annoté)", "Name of the tag on commit {}   (“v1.2”; “v1.2 message”: annotated tag)", &h[..h.len().min(8)]),
                Prompt::AddRemote => t!("Nouveau remote : nom puis URL   (upstream git@github.com:propriétaire/dépôt.git)", "New remote: name then URL   (upstream git@github.com:owner/repo.git)").into(),
                Prompt::AddSubmodule => t!("Nouveau sous-module : URL, puis le dossier si besoin   (git@github.com:org/lib.git libs/lib)", "New submodule: URL, then the folder if needed   (git@github.com:org/lib.git libs/lib)").into(),
                Prompt::ExtInput(title) => title.clone(),
                Prompt::HistorySearch(k) => tf!("Rechercher dans l'historique — {}   (Tab : changer de critère)", "Search the history — {}   (Tab: change the criterion)", k.label()),
            },
        };
        let is_list = !matches!(ov.mode, Mode::Prompt(_) | Mode::GotoLine);
        // prompts asking for a path complete it with Tab, like a shell
        let path_base = match &ov.mode {
            Mode::Prompt(Prompt::OpenFolder | Prompt::OpenFile | Prompt::SaveAs | Prompt::CompareWith) => {
                Some((self.root.clone().unwrap_or_else(|| std::env::current_dir().unwrap_or_default()), matches!(ov.mode, Mode::Prompt(Prompt::OpenFolder))))
            }
            Mode::Prompt(Prompt::NewFile(d) | Prompt::NewFolder(d)) => Some((d.clone(), matches!(ov.mode, Mode::Prompt(Prompt::NewFolder(_))))),
            _ => None,
        };
        let mut cursor_to_end = false;
        // the same prompts can go through the system's file chooser
        let dialog_kind = match &ov.mode {
            Mode::Prompt(Prompt::OpenFolder) => Some(Pick::Folder),
            Mode::Prompt(Prompt::OpenFile) => Some(Pick::File),
            Mode::Prompt(Prompt::SaveAs) => Some(Pick::SaveAs),
            _ => None,
        };
        let mut browse = false;
        if let Some((base, dirs_only)) = &path_base {
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Tab)) {
                let (done, _) = complete_path(&ov.query, base, *dirs_only);
                ov.query = done;
                cursor_to_end = true;
            }
            if ov.paths.as_ref().map(|(q, _)| q) != Some(&ov.query) {
                let (_, found) = complete_path(&ov.query, base, *dirs_only);
                ov.paths = Some((ov.query.clone(), found));
            }
        }
        let files_mode = matches!(ov.mode, Mode::Files);
        let mut chosen: Option<Action> = None;
        // a project taken out of the list (its ×)
        let mut forget: Option<PathBuf> = None;
        let projects_mode = matches!(ov.mode, Mode::Projects);
        let mut submit = false;
        let mut goto_only: Option<String> = None;
        let indexing = files_mode && self.index.files.is_empty() && self.root.is_some();
        // at most one background scoring started per frame
        let mut send = files_mode.then(|| self.jobs.sender());
        let area = egui::Area::new(egui::Id::unique("overlay"))
            .anchor(Align2::CENTER_TOP, egui::vec2(0.0, 40.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).inner_margin(egui::Margin::same(12)).corner_radius(14.0).show(ui, |ui| {
                    ui.set_width(640.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&title).small().weak());
                        if ov.pending {
                            spinner_sized(ui, 10.0);
                        }
                        if dialog_kind.is_some() {
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                browse = ui.small_button(t!("📂 Parcourir…", "📂 Browse…")).on_hover_text(t!("Choisir dans le gestionnaire de fichiers", "Choose in the file manager")).clicked();
                            });
                        }
                    });
                    ui.add_space(2.0);
                    let te = ui.add(
                        egui::TextEdit::singleline(&mut ov.query)
                            .desired_width(f32::INFINITY)
                            .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(4, 2)))
                            .hint_text(if matches!(ov.mode, Mode::Commands) { t!("Tapez pour filtrer… (# : ouvrir une vue)", "Type to filter… (#: open a view)") } else { t!("Tapez pour filtrer…", "Type to filter…") })
                            .font(egui::FontId::proportional(17.0))
                            // Tab completes the path: it must not also move the focus to the next widget
                            .lock_focus(path_base.is_some()),
                    );
                    ui.add_space(4.0);
                    ui.separator();
                    if ov.focus {
                        te.request_focus();
                        ov.focus = false;
                        // the text field keeps its cursor from the previous prompt: put it at the end,
                        // or select the name (without extension) of the file to save
                        {
                            let mut st = egui::TextEdit::load_state(ui.ctx(), te.id).unwrap_or_default();
                            let chars: Vec<char> = ov.query.chars().collect();
                            let end = chars.len();
                            let name_start = chars.iter().rposition(|c| matches!(c, '/' | '\\')).map_or(0, |i| i + 1);
                            let range = match chars[name_start..].iter().rposition(|c| *c == '.') {
                                Some(dot) if matches!(ov.mode, Mode::Prompt(Prompt::SaveAs)) && dot > 0 => egui::text::CCursorRange::two(
                                    egui::text::CCursor::new(name_start),
                                    egui::text::CCursor::new(name_start + dot),
                                ),
                                _ => egui::text::CCursorRange::one(egui::text::CCursor::new(end)),
                            };
                            st.cursor.set_char_range(Some(range));
                            st.store(ui.ctx(), te.id);
                        }
                    }
                    if cursor_to_end {
                        if let Some(mut st) = egui::TextEdit::load_state(ui.ctx(), te.id) {
                            let end = egui::text::CCursor::new(ov.query.chars().count());
                            st.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
                            st.store(ui.ctx(), te.id);
                        }
                        te.request_focus();
                    }
                    let (down, up, enter) =
                        ui.input(|i| (i.key_pressed(Key::ArrowDown), i.key_pressed(Key::ArrowUp), i.key_pressed(Key::Enter)));
                    if let Some((_, found)) = ov.paths.as_ref().filter(|_| path_base.is_some()) {
                        let cut = ov.query.rfind(['/', '\\']).map_or(0, |i| i + 1);
                        let mut fill = None;
                        if found.is_empty() {
                            ui.label(RichText::new(t!("Tab : compléter le chemin", "Tab: complete the path")).small().weak());
                        } else {
                            ui.label(RichText::new(tf!("Tab : compléter · {} entrée(s)", "Tab: complete · {} entry(ies)", found.len())).small().weak());
                            egui::ScrollArea::vertical().max_height(220.0).auto_shrink([false, true]).show(ui, |ui| {
                                for (name, is_dir) in found.iter().take(200) {
                                    let label = if *is_dir { format!("{name}{}", std::path::MAIN_SEPARATOR) } else { name.clone() };
                                    let text = RichText::new(label.clone()).monospace();
                                    let text = if *is_dir { text.color(ui.visuals().hyperlink_color) } else { text };
                                    if ui.add(egui::Label::new(text).sense(Sense::click())).clicked() {
                                        fill = Some(format!("{}{label}", &ov.query[..cut]));
                                    }
                                }
                            });
                        }
                        if let Some(f) = fill {
                            ov.query = f;
                            ov.focus = true;
                            if let Some(mut st) = egui::TextEdit::load_state(ui.ctx(), te.id) {
                                let end = egui::text::CCursor::new(ov.query.chars().count());
                                st.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
                                st.store(ui.ctx(), te.id);
                            }
                        }
                    }
                    if !is_list {
                        submit = enter;
                        return;
                    }
                    if matches!(ov.mode, Mode::Files) && ov.query.starts_with(':') {
                        ui.label(RichText::new(t!("Entrée : aller à cette ligne du fichier courant", "Enter: go to this line of the current file")).weak());
                        if enter {
                            goto_only = Some(ov.query[1..].to_string());
                        }
                        return;
                    }
                    if ov.last_query.as_ref() != Some(&ov.query) {
                        ov.last_query = Some(ov.query.clone());
                        ov.selected = 0;
                        let q = ov.query.split(':').next().unwrap_or("").to_string();
                        let views = q.starts_with('#');
                        // typing one more letter: only the items that matched before can match
                        let narrowing = ov.matched.as_ref().filter(|(prev, _)| !prev.is_empty() && q.starts_with(prev.as_str()));
                        let pool = narrowing.map(|(_, m)| m.clone());
                        let boost = &ov.boost;
                        let gen = ov.gen.fetch_add(1, Ordering::SeqCst) + 1;
                        ov.pending = false;
                        if q.is_empty() {
                            // nothing typed: the boosted items (recent files), then the first ones,
                            // without scoring a whole project
                            let mut first: Vec<(i32, usize)> = boost.iter().map(|(&i, &b)| (b, i)).collect();
                            first.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
                            let rest = (0..ov.items.len()).filter(|i| !boost.contains_key(i)).take(300);
                            ov.filtered = first.into_iter().map(|(_, i)| i).chain(rest).take(300).collect();
                            ov.matched = None;
                        } else if pool.as_ref().map_or(ov.items.len(), |p| p.len()) > 50_000 {
                            // go to file in a big project: scored in the background, typing stays
                            // fluid; the next letter stops this job
                            ov.pending = true;
                            let (items, boost, cancel, send) = (ov.items.clone(), boost.clone(), ov.gen.clone(), send.take());
                            if let Some(send) = send {
                                std::thread::spawn(move || {
                                    let pool = pool.map_or_else(|| (0..items.len()).collect(), |p| p.as_ref().clone());
                                    if let Some(scored) = score_items(&q, &items, pool, &boost, Some((&cancel, gen))) {
                                        let matched = scored.iter().map(|(_, i)| *i).collect();
                                        send(JobResult::FileMatches { gen, query: q, matched, top: best(scored) });
                                    }
                                });
                            }
                        } else {
                            let pool = pool.map_or_else(|| (0..ov.items.len()).collect(), |p| p.as_ref().clone());
                            let scored = score_items(&q, &ov.items, pool, boost, None).unwrap_or_default();
                            ov.matched = Some((q.clone(), Arc::new(scored.iter().map(|(_, i)| *i).collect())));
                            ov.filtered = best(scored);
                        }
                        // the palette: a query starting with # lists the views, the others the
                        // commands, after the views whose name has every word typed (`pull request`
                        // → the pull requests first: going there is what is wanted most often)
                        if matches!(ov.mode, Mode::Commands) {
                            let items = &ov.items;
                            let q = ov.query.split(':').next().unwrap_or("");
                            // nothing typed: all the views first
                            let named = |i: usize| !views && (q.is_empty() && items.label(i).starts_with("# ") || view_named(q, items.label(i)));
                            let (mut first, rest): (Vec<usize>, Vec<usize>) =
                                ov.filtered.iter().filter(|&&i| items.label(i).starts_with('#') == views || named(i)).partition(|&&i| named(i));
                            first.extend(rest);
                            ov.filtered = first;
                        }
                    }
                    let n = ov.filtered.len();
                    if n > 0 && down {
                        ov.selected = (ov.selected + 1) % n;
                    }
                    if n > 0 && up {
                        ov.selected = (ov.selected + n - 1) % n;
                    }
                    // same height whatever the number of results: the window does not jump while typing
                    let fixed = matches!(ov.mode, Mode::Files | Mode::Commands);
                    // the others as tall as their rows (440 at most): the window keeps the size of
                    // the one shown before (a prompt without a list), the list would get one row
                    let rows = n as f32 * (30.0 + ui.spacing().item_spacing.y);
                    egui::ScrollArea::vertical()
                        .max_height(440.0)
                        .min_scrolled_height(if fixed { 440.0 } else { rows.min(440.0) })
                        .auto_shrink([false, !fixed])
                        .show(ui, |ui| {
                        for (row, &i) in ov.filtered.iter().enumerate() {
                            let (label, detail) = (ov.items.label(i), ov.items.detail(i));
                            // full-width row: label on the left, shortcut / detail on the right
                            let (full, r) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 30.0), Sense::click());
                            // a project: a × on the right takes it out of the list (the folder stays)
                            let (rect, x) = if projects_mode {
                                let xr = egui::Rect::from_center_size(egui::pos2(full.right() - 16.0, full.center().y), egui::vec2(22.0, 22.0));
                                let x = ui.interact(xr, egui::Id::unique(("project_forget", i)), Sense::click()).on_hover_text(t!("Retirer de la liste (le dossier reste)", "Take out of the list (the folder stays)"));
                                (egui::Rect::from_min_max(full.min, egui::pos2(full.right() - 30.0, full.bottom())), Some(x))
                            } else {
                                (full, None)
                            };
                            if row == ov.selected && (up || down) {
                                r.scroll_to_me(None);
                            }
                            if let Some(x) = &x {
                                if x.clicked() {
                                    if let Action::Project(p) = ov.items.action(i) {
                                        forget = Some(p);
                                    }
                                }
                            }
                            if r.clicked() && x.as_ref().is_none_or(|x| !x.clicked()) {
                                chosen = Some(ov.items.action(i));
                            }
                            // only the rows on screen are drawn (up to 300 in the list)
                            if !ui.is_rect_visible(rect) {
                                continue;
                            }
                            let v = ui.visuals();
                            let hot = r.hovered() || x.as_ref().is_some_and(|x| x.hovered());
                            if row == ov.selected {
                                ui.painter().rect_filled(full, 7.0, v.selection.bg_fill);
                            } else if hot {
                                ui.painter().rect_filled(full, 7.0, v.widgets.hovered.weak_bg_fill);
                            }
                            if let Some(x) = x.as_ref().filter(|_| hot || row == ov.selected) {
                                let c = if x.hovered() { err() } else { v.weak_text_color() };
                                ui.painter().text(x.rect.center(), Align2::CENTER_CENTER, "×", egui::FontId::proportional(16.0), c);
                            }
                            let text_color = if row == ov.selected { v.strong_text_color() } else { v.text_color() };
                            let detail_w = if detail.is_empty() {
                                0.0
                            } else {
                                let g = ui.painter().layout_no_wrap(detail.to_string(), egui::FontId::proportional(12.0), v.weak_text_color());
                                let w = g.size().x;
                                ui.painter().galley(egui::pos2(rect.right() - w - 12.0, rect.center().y - g.size().y / 2.0), g, v.weak_text_color());
                                w + 24.0
                            };
                            let clip = egui::Rect::from_min_max(rect.min, egui::pos2(rect.right() - detail_w, rect.bottom()));
                            let mut text_x = rect.left() + 12.0;
                            if files_mode {
                                let name = label.rsplit(['/', '\\']).next().unwrap_or(label);
                                let bg = if row == ov.selected { v.selection.bg_fill } else { v.window_fill };
                                let light = bg.r() as u32 + bg.g() as u32 + bg.b() as u32 > 384;
                                let r = egui::Rect::from_center_size(egui::pos2(rect.left() + 20.0, rect.center().y), egui::vec2(16.0, 16.0));
                                icons::paint_file(ui.painter(), r, name, bg, light);
                                text_x += 22.0;
                            }
                            if files_mode {
                                // the file name first, its folder after it in grey: the name is what
                                // is looked for, the folder tells two of them apart
                                let (dir, name) = label.rsplit_once(['/', '\\']).unwrap_or(("", label));
                                let p = ui.painter().with_clip_rect(clip);
                                let r = p.text(egui::pos2(text_x, rect.center().y), Align2::LEFT_CENTER, name, egui::FontId::proportional(14.0), v.strong_text_color());
                                if !dir.is_empty() {
                                    p.text(egui::pos2(r.right() + 10.0, rect.center().y), Align2::LEFT_CENTER, dir, egui::FontId::proportional(12.5), v.weak_text_color());
                                }
                            } else {
                                ui.painter().with_clip_rect(clip).text(
                                    egui::pos2(text_x, rect.center().y),
                                    Align2::LEFT_CENTER,
                                    label,
                                    egui::FontId::proportional(14.0),
                                    text_color,
                                );
                            }
                        }
                        if n == 0 && indexing {
                            ui.horizontal(|ui| {
                                spinner(ui);
                                ui.label(RichText::new(t!("Liste des fichiers du projet en cours…", "Listing the project files…")).weak());
                            });
                        } else if n == 0 {
                            ui.label(RichText::new(t!("Aucun résultat", "No result")).weak());
                        }
                    });
                    if enter {
                        if let Some(&i) = ov.filtered.get(ov.selected) {
                            chosen = Some(ov.items.action(i));
                        }
                    }
                });
            });
        // A click elsewhere closes the overlay: otherwise it would stay open, holding the keyboard
        // (the editor ignores typing while an overlay is open).
        if let Some(kind) = dialog_kind.filter(|_| browse) {
            self.file_dialog(kind);
            return;
        }
        let outside = ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !area.response.rect.contains(p)));
        if outside && chosen.is_none() && goto_only.is_none() && !submit {
            return;
        }

        if let Some(p) = forget {
            self.projects.retain(|x| x.path != p);
            project::save_list(&self.projects);
            let query = ov.query.clone();
            self.open_overlay(Mode::Projects);
            if let Some(o) = self.overlay.as_mut() {
                o.query = query;
            }
            return;
        }
        if let Some(spec) = goto_only {
            self.goto_spec(&spec);
            self.focus_editor(ctx);
        } else if let Some(action) = chosen {
            let line_spec = match ov.mode {
                Mode::Files => ov.query.split_once(':').map(|(_, l)| l.to_string()),
                _ => None,
            };
            if let (Mode::Commands, Action::Cmd(c)) = (&ov.mode, &action) {
                self.note_recent_cmd(*c);
            }
            self.choose(ctx, action);
            if let Some(spec) = line_spec {
                self.goto_spec(&spec);
            }
            if self.overlay.is_none() {
                self.focus_editor(ctx);
            }
        } else if submit && matches!(ov.mode, Mode::Prompt(_)) && ov.query.trim().is_empty() {
            // nothing typed: the prompt stays, instead of closing as if it had been done
            self.set_status(t!("Le champ est vide : tape un nom, ou Échap pour annuler", "The field is empty: type a name, or Esc to cancel"));
            self.overlay = Some(ov);
        } else if submit {
            match ov.mode {
                // 10-20 selects those lines (Ctrl+G as Alt+G)
                Mode::GotoLine if self.goto_select || ov.query.contains('-') => {
                    if let Some(d) = self.docs.get_mut(self.active) {
                        let cur = d.rope.char_to_line(d.primary_sel().head);
                        match document::parse_line_range(&ov.query, d.rope.len_lines(), cur) {
                            Some((a, b)) => d.select_lines(a, b),
                            None => self.set_status(t!("Numéro de ligne attendu : 42, ou 10-20", "Line number expected: 42, or 10-20")),
                        }
                    }
                }
                Mode::GotoLine => self.goto_spec(&ov.query),
                Mode::Prompt(p) => self.submit_prompt(p, ov.query.clone()),
                _ => {}
            }
            if self.overlay.is_none() {
                self.focus_editor(ctx);
            }
        } else {
            self.overlay = Some(ov);
        }
    }

    fn goto_spec(&mut self, spec: &str) {
        let mut it = spec.split(':').map(|s| s.trim().parse::<usize>().ok());
        let line = it.next().flatten();
        let col = it.next().flatten().unwrap_or(1);
        if let (Some(l), Some(d)) = (line, self.docs.get_mut(self.active)) {
            d.goto_line(l.saturating_sub(1), col.saturating_sub(1));
        }
    }

    fn choose(&mut self, ctx: &egui::Context, action: Action) {
        match action {
            Action::Cmd(c) => self.exec(ctx, c),
            Action::Ext(k, id) => self.ext_command(k, id),
            Action::ExtPick(i) => self.ext_picked(i),
            Action::OpenIndexed(i) => {
                if let (Some(root), Some(p)) = (self.root.clone(), self.index.files.get(i)) {
                    let p = root.join(p);
                    self.open_path(p);
                }
            }
            Action::Location(p, l) => self.open_at(p, l),
            Action::Line(l) => {
                if let Some(d) = self.docs.get_mut(self.active) {
                    let ind = d.indent_len(l);
                    d.goto_line(l, ind);
                }
            }
            Action::Syntax(n) => {
                if let Some(d) = self.docs.get_mut(self.active) {
                    d.syntax = n;
                }
            }
            Action::Theme(n) => {
                self.hl.set_theme(&n);
                apply_visuals(ctx, self.hl.visuals());
                self.settings.theme = n.clone();
                self.persist("theme", config::toml_str(&n));
                self.set_status(tf!("Thème « {n} » enregistré", "Theme “{n}” saved"));
            }
            Action::Branch(b, pick) => self.branch_act(b, pick),
            Action::Project(p) => self.switch_project(p),
            Action::Template(k) => self.insert_template(k),
            Action::View(tab) => self.open_tool(tab),
            Action::Conversation(id) => self.claude_go_to(id),
            Action::Terminal(id) => {
                self.bottom = Some(BottomTab::Terminal);
                self.term.show(id);
            }
        }
    }

    /// Inserts template `k` at every cursor, indented like the line, its first place selected (with
    /// one cursor, Tab then goes to its next places).
    fn insert_template(&mut self, k: usize) {
        let Some(t) = self.templates.get(k).cloned() else { return };
        if self.docs.get(self.active).map_or(true, |d| d.read_only || d.view != document::View::Text) {
            self.new_doc();
            let first = t.body.lines().next().unwrap_or("").to_string();
            let syntax = self.hl.detect(Some(Path::new(&format!("x.{}", t.ext))), &first);
            if let Some(d) = self.docs.get_mut(self.active) {
                d.syntax = syntax;
            }
        }
        let vars = self.snippet_vars();
        let Some(d) = self.docs.get_mut(self.active) else { return };
        let mut first = None;
        let items: Vec<Edit> = d
            .sels
            .clone()
            .iter()
            .map(|s| {
                let line = d.rope.char_to_line(s.start());
                let line_start = d.rope.line_to_char(line);
                let indent: String = d.line_text(line).chars().take(s.start() - line_start).take_while(|c| *c == ' ' || *c == '\t').collect();
                let e = crate::templates::expand(&t.body, &indent, &vars);
                let (a, b) = e.first();
                let edit = Edit { start: s.start(), end: s.end(), text: e.text.clone(), anchor: a, head: b };
                first.get_or_insert((s.start(), e));
                edit
            })
            .collect();
        let one = items.len() == 1;
        d.edit(EditKind::Other, items);
        if let Some((start, e)) = first.filter(|_| one) {
            d.start_snippet(start, &e);
        }
        d.scroll_to_cursor = true;
        self.set_status(tf!("Modèle « {} » inséré", "Template “{}” inserted", t.name));
    }

    pub(super) fn submit_prompt(&mut self, p: Prompt, text: String) {
        let text = text.trim().to_string();
        // an empty condition makes the breakpoint a plain one again
        if text.is_empty() && !matches!(p, Prompt::BreakpointCondition(..)) {
            return;
        }
        match p {
            Prompt::ExtInput(_) => self.ext_typed(text),
            Prompt::OpenFolder => {
                let path = self.resolve(PathBuf::from(&text));
                if path.is_dir() {
                    self.switch_project(path);
                } else {
                    self.set_error(tf!("Dossier introuvable : {}", "Folder not found: {}", path.display()));
                }
            }
            Prompt::OpenFile => {
                let path = self.resolve(PathBuf::from(&text));
                self.open_path(path);
            }
            Prompt::TestTags(_) => self.run_tests(text),
            Prompt::VimCommand => self.vim_command(&text),
            Prompt::BreakpointCondition(uid, line) => {
                if let Some(d) = self.docs.iter_mut().find(|d| d.uid == uid) {
                    d.set_breakpoint_condition(line, &text);
                }
            }
            Prompt::CompareWith => {
                let path = self.resolve(PathBuf::from(&text));
                self.compare_with(path);
            }
            Prompt::SaveAs => {
                let path = self.resolve(PathBuf::from(&text));
                if let Some(d) = self.docs.get_mut(self.active) {
                    let first = d.line_text(0);
                    d.path = Some(path.clone());
                    d.title_override = None;
                    d.read_only = false;
                    d.syntax = self.hl.detect(Some(&path), &first);
                }
                if self.save(self.active) {
                    self.refresh_index();
                }
            }
            Prompt::NewFile(dir) => {
                let path = dir.join(&text);
                if !path.exists() {
                    if let Some(parent) = path.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    if let Err(e) = std::fs::write(&path, "") {
                        self.set_error(tf!("Création de {} impossible : {e}", "Cannot create {}: {e}", path.display()));
                        return;
                    }
                }
                self.open_path(path);
                self.exec_refresh_tree();
            }
            Prompt::NewTemplate { body, ext } => {
                let dir = crate::templates::dir();
                crate::templates::install_readme(&dir);
                let name = if text.contains('.') || ext.is_empty() { text.clone() } else { format!("{text}.{ext}") };
                let path = dir.join(&name);
                if !path.exists() {
                    let body = if body.is_empty() { String::new() } else { format!("{body}$0") };
                    if let Err(e) = std::fs::write(&path, body) {
                        self.set_error(tf!("Création du modèle {} impossible : {e}", "Cannot create the template {}: {e}", path.display()));
                        return;
                    }
                }
                self.open_path(path);
                let trigger = name.split('.').next().unwrap_or("");
                self.set_status(tf!("Écris le modèle ($0 = place du curseur), enregistre, puis tape « {trigger} » + Tab", "Write the template ($0 = place of the cursor), save, then type “{trigger}” + Tab"));
            }
            Prompt::NewFolder(dir) => {
                if let Err(e) = std::fs::create_dir_all(dir.join(&text)) {
                    self.set_error(tf!("Création du dossier {} impossible : {e}", "Cannot create the folder {}: {e}", dir.join(&text).display()));
                }
                self.exec_refresh_tree();
            }
            Prompt::Rename(old) => {
                let new = old.with_file_name(&text);
                if new == old {
                    return;
                }
                // rename would replace the other file without a word (Linux, macOS)
                if new.symlink_metadata().is_ok() && !crate::os::same_file(&old, &new) {
                    self.set_error(tf!("{} existe déjà : choisis un autre nom", "{} already exists: choose another name", new.display()));
                    self.open_overlay_with(Mode::Prompt(Prompt::Rename(old)), Vec::new(), text);
                    return;
                }
                // the imports that name it changed first by the language server
                self.rename_entry(old, new);
            }
            Prompt::NewBranch if !ref_name_ok(&text) => self.set_error(t!("Nom de branche refusé : il ne doit pas commencer par « - »", "Branch name refused: it must not start with “-”")),
            Prompt::NewBranch => self.git_job("checkout -b", &["checkout", "-b", &text]),
            Prompt::BranchAt(_) if !ref_name_ok(&text) => self.set_error(t!("Nom de branche refusé : il ne doit pas commencer par « - »", "Branch name refused: it must not start with “-”")),
            Prompt::BranchAt(hash) => self.git_job("branch", &["branch", &text, &hash]),
            Prompt::RenameBranch { .. } if !ref_name_ok(&text) => self.set_error(t!("Nom de branche refusé : il ne doit pas commencer par « - »", "Branch name refused: it must not start with “-”")),
            Prompt::RenameBranch { old, upstream } => {
                let Some(repo) = self.repo.clone() else { return };
                if text == old {
                    return;
                }
                let mut cmds = vec![vec!["branch".to_string(), "-m".into(), old.clone(), text.clone()]];
                // the remote branch of the same name follows: pushed under the new name, the old one deleted
                let names: Vec<String> = self.git.remotes.iter().map(|(n, _)| n.clone()).collect();
                if let Some((remote, rb)) = git::split_remote(&names, &upstream) {
                    if rb == old {
                        cmds.push(vec!["push".into(), "-u".into(), remote.clone(), text.clone()]);
                        cmds.push(vec!["push".into(), remote, "--delete".into(), old]);
                    }
                }
                self.git_seq_at(repo, "branch -m", cmds);
            }
            Prompt::TagAt(hash) => {
                let (name, msg) = text.split_once(char::is_whitespace).map_or((text.as_str(), ""), |(n, m)| (n, m.trim()));
                if !ref_name_ok(name) {
                    self.set_error(t!("Nom de tag refusé : il ne doit pas commencer par « - »", "Tag name refused: it must not start with “-”"));
                } else if msg.is_empty() {
                    self.git_job("tag", &["tag", name, &hash]);
                } else {
                    self.git_job("tag", &["tag", "-a", name, "-m", msg, &hash]);
                }
            }
            Prompt::AddRemote => match text.split_once(char::is_whitespace) {
                Some((name, url)) => self.git_job("remote add", &["remote", "add", name, url.trim()]),
                None => {
                    self.set_error(t!("Donne le nom puis l'URL, séparés par un espace", "Give the name then the URL, separated by a space"));
                    self.open_overlay_with(Mode::Prompt(Prompt::AddRemote), Vec::new(), text);
                }
            },
            Prompt::AddSubmodule => {
                let mut args = vec!["submodule", "add"];
                args.extend(text.split_whitespace().take(2));
                self.git_job("submodule add", &args);
            }
            Prompt::HistorySearch(kind) => {
                if let Some(repo) = self.repo.clone() {
                    self.history_search(repo, kind, text);
                }
            }
            Prompt::RenameSymbol => {
                let ctx = self.egui_ctx.clone();
                let i = self.active;
                if let (Some((ci, _)), Some((doc, pos))) = (self.lsp_for(i, &ctx, true), self.lsp_text_position(i)) {
                    if let Some(c) = self.lsp.manager.client(ci) {
                        let id = c.request("textDocument/rename", serde_json::json!({ "textDocument": doc, "position": pos, "newName": text }));
                        self.lsp.requests.insert((ci, id), LspReq::Rename { name: text });
                    }
                }
            }
            Prompt::RenameProject(path) => {
                if let Some(p) = self.projects.iter_mut().find(|p| p.path == path) {
                    p.name = text;
                }
                project::save_list(&self.projects);
            }
        }
    }

    /// Closes the tabs of the files under `path`, just deleted: Ctrl+S would bring them back.
    /// Those with unsaved changes stay open, their text is not lost.
    fn close_deleted_tabs(&mut self, path: &Path) {
        for i in (0..self.docs.len()).rev() {
            let d = &self.docs[i];
            if !d.is_dirty() && d.path.as_deref().is_some_and(|f| f.starts_with(path)) {
                self.close_tab(i, true);
            }
        }
    }

    pub(super) fn exec_refresh_tree(&mut self) {
        if let Some(t) = self.tree.as_mut() {
            t.refresh();
        }
        self.refresh_index();
        self.git_refresh();
    }

    pub(super) fn confirm_ui(&mut self, ctx: &egui::Context) {
        let Some(c) = &self.confirm else { return };
        let (title, msg) = match c {
            Confirm::CloseTab(uid) => {
                let name = self.docs.iter().find(|d| d.uid == *uid).map(|d| d.title()).unwrap_or_default();
                (t!("Fichier modifié", "File changed"), tf!("Enregistrer les modifications de « {name} » ?", "Save the changes of “{name}”?"))
            }
            Confirm::Quit => (t!("Quitter", "Quit"), t!("Des fichiers ne sont pas enregistrés.", "Some files are not saved.").to_string()),
            Confirm::QuitAsk => (t!("Quitter", "Quit"), t!("Fermer Florm ?", "Close Florm?").to_string()),
            Confirm::QuitClaude(n) => (
                t!("Claude travaille", "Claude is working"),
                tf!("Claude travaille dans {n} conversation(s). Fermer Florm maintenant le coupe au milieu de sa tâche ; à la réouverture, tu pourras lui demander de reprendre.", "Claude is working in {n} conversation(s). Closing Florm now cuts it in the middle of its task; when you open it again, you can ask it to go on."),
            ),
            Confirm::CloseClaude(..) => (
                t!("Claude travaille", "Claude is working"),
                t!("Fermer cette conversation coupe Claude au milieu de sa tâche. Elle reste dans l'historique : tu pourras la rouvrir et lui demander de reprendre.", "Closing this conversation cuts Claude in the middle of its task. It stays in the history: you can open it again and ask it to go on.").to_string(),
            ),
            Confirm::Delete(p) => (t!("Supprimer", "Delete"), tf!("Mettre « {} » à la corbeille ?", "Move “{}” to the trash?", p.display())),
            Confirm::SwitchProject(p) => {
                (t!("Changer de projet", "Switch project"), tf!("Des fichiers ne sont pas enregistrés. Ouvrir « {} » ?", "Some files are not saved. Open “{}”?", p.display()))
            }
            Confirm::DiffOp { msg, .. } => (t!("Annuler le changement", "Undo the change"), msg.clone()),
            Confirm::Overwrite(uid) => {
                let name = self.docs.iter().find(|d| d.uid == *uid).map(|d| d.title()).unwrap_or_default();
                (
                    t!("Fichier modifié ailleurs", "File changed elsewhere"),
                    tf!("« {name} » a été modifié par un autre programme depuis son ouverture.\nEnregistrer remplace cette version par la tienne.", "“{name}” was changed by another program since it was opened.\nSaving replaces that version with yours."),
                )
            }
            Confirm::DropStash(_, what) => (t!("Supprimer le stash", "Delete the stash"), tf!("Supprimer définitivement « {what} » ?\nSes changements seront perdus.", "Delete “{what}” for good?\nIts changes will be lost.")),
            Confirm::Git { title, msg, .. } | Confirm::Gh { title, msg, .. } => (title.as_str(), msg.clone()),
            Confirm::ReplaceInFiles => {
                let n = self.search.hit_count();
                (
                    t!("Remplacer dans les fichiers", "Replace in files"),
                    tf!("Remplacer {n} occurrence(s) dans {} fichier(s) ?\nLes fichiers non ouverts sont modifiés directement sur le disque.", "Replace {n} occurrence(s) in {} file(s)?\nFiles that are not open are changed directly on disk.",
                        self.search.files.len()
                    ),
                )
            }
        };
        let mut choice = None;
        // the rest of the window darkened and out of reach while the question is open
        let screen = ctx.content_rect();
        egui::Area::new(egui::Id::unique("confirm_backdrop"))
            .order(egui::Order::Middle)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                ui.allocate_rect(screen, Sense::click());
                ui.painter().rect_filled(screen, 0.0, Color32::from_black_alpha(90));
            });
        // what loses something (or cannot be undone) is not chosen by Entrée alone
        let careful = matches!(c, Confirm::Delete(_) | Confirm::DropStash(..) | Confirm::DiffOp { .. } | Confirm::ReplaceInFiles | Confirm::Overwrite(_) | Confirm::Git { .. } | Confirm::Gh { .. });
        let (yes, no) = match c {
            Confirm::CloseTab(_) => (t!("Enregistrer", "Save"), Some(t!("Ne pas enregistrer", "Don't save"))),
            Confirm::Quit => (t!("Tout enregistrer et quitter", "Save all and quit"), Some(t!("Quitter sans enregistrer", "Quit without saving"))),
            Confirm::QuitAsk => (t!("Quitter", "Quit"), None),
            Confirm::QuitClaude(_) => (t!("Fermer quand il aura fini", "Close when it is done"), Some(t!("Fermer maintenant", "Close now"))),
            Confirm::CloseClaude(..) => (t!("Fermer et arrêter Claude", "Close and stop Claude"), None),
            Confirm::Delete(_) => (t!("Mettre à la corbeille", "Move to the trash"), Some(t!("Supprimer définitivement", "Delete for good"))),
            Confirm::SwitchProject(_) => (t!("Tout enregistrer et changer", "Save all and switch"), Some(t!("Changer sans enregistrer", "Switch without saving"))),
            Confirm::ReplaceInFiles => (t!("Remplacer", "Replace"), None),
            Confirm::DiffOp { .. } => (t!("Oui, annuler le changement", "Yes, undo the change"), None),
            Confirm::DropStash(..) => (t!("Supprimer", "Delete"), None),
            Confirm::Git { yes, alt, .. } => (yes.as_str(), alt.as_ref().map(|(l, _)| l.as_str())),
            Confirm::Gh { yes, .. } => (yes.as_str(), None),
            Confirm::Overwrite(_) => (t!("Écraser avec ma version", "Overwrite with mine"), Some(t!("Recharger la version du disque", "Reload the version on disk"))),
        };
        // the main action filled (red when it loses something); the other choice in red text
        // when it is the one that loses something (unsaved changes, a file for good)
        let yes_loses = matches!(c, Confirm::CloseClaude(..) | Confirm::DropStash(..) | Confirm::DiffOp { .. } | Confirm::ReplaceInFiles | Confirm::Overwrite(_) | Confirm::Git { .. } | Confirm::Gh { .. });
        let no_loses = matches!(c, Confirm::CloseTab(_) | Confirm::Quit | Confirm::QuitClaude(_) | Confirm::Delete(_) | Confirm::SwitchProject(_));
        let accent = self.hl.colors.accent;
        let (icon, icon_color) = if careful || no_loses { ("⚠", warn()) } else { ("?", accent) };
        modal_backdrop(ctx);
        egui::Window::new(title)
            .id(egui::Id::unique("confirm"))
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .order(egui::Order::Foreground)
            .frame(egui::Frame::window(&ctx.global_style()).inner_margin(egui::Margin::same(22)))
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                // a fixed width: the message (often a path) wraps the same way every time
                ui.set_width(500.0);
                let v = ui.visuals().clone();
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(egui::vec2(30.0, 30.0), Sense::hover());
                    ui.painter().circle_filled(r.center(), 15.0, icons::mix(v.window_fill, icon_color, 0.16));
                    ui.painter().text(r.center(), Align2::CENTER_CENTER, icon, egui::FontId::proportional(16.0), icon_color);
                    ui.add_space(6.0);
                    ui.label(RichText::new(title).size(17.0).strong());
                });
                ui.add_space(14.0);
                // the first line says what happens (the question), the next ones explain it: each a
                // paragraph of its own, quieter, with room between (in one block it read as a wall)
                let mut lines = msg.lines().map(str::trim).filter(|l| !l.is_empty());
                if let Some(first) = lines.next() {
                    ui.add(egui::Label::new(RichText::new(first).size(15.0).color(v.strong_text_color())).wrap());
                }
                let detail = icons::mix(v.text_color(), v.window_fill, 0.22);
                for line in lines {
                    ui.add_space(8.0);
                    ui.add(egui::Label::new(RichText::new(line).size(13.5).color(detail)).wrap());
                }
                ui.add_space(22.0);
                let mut buttons = Vec::new();
                // one row of a fixed height: a layout from the right would take all the height
                // left, and the window would grow to the whole screen
                ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 34.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().button_padding = egui::vec2(14.0, 6.0);
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let size = egui::vec2(0.0, 32.0);
                    let outlined = |text: &str, color: Color32| {
                        egui::Button::new(RichText::new(text).color(color)).fill(v.faint_bg_color).stroke(egui::Stroke::new(1.0_f32, v.widgets.noninteractive.bg_stroke.color.gamma_multiply(3.0))).min_size(size)
                    };
                    // right to left: the main action at the right end
                    let r = ui.add(filled_button(yes, if yes_loses { err() } else { accent }).min_size(size));
                    if r.clicked() {
                        choice = Some(1);
                    }
                    buttons.push(r);
                    if let Some(no) = no {
                        let r = ui.add(outlined(no, if no_loses { err() } else { v.text_color() }));
                        if r.clicked() {
                            choice = Some(2);
                        }
                        buttons.push(r);
                    }
                    let r = ui.add(outlined(t!("Annuler", "Cancel"), v.text_color()));
                    if r.clicked() {
                        choice = Some(0);
                    }
                    buttons.push(r);
                });
                // a button always has the focus (Entrée presses it, Tab goes to the next one):
                // the main action, or Cancel when it would lose something; ringed so it shows
                let focused = ui.ctx().memory(|m| m.focused());
                match buttons.iter().find(|b| Some(b.id) == focused) {
                    Some(b) => {
                        ui.painter().rect_stroke(b.rect.expand(3.0), 8.0, egui::Stroke::new(2.0_f32, accent), egui::StrokeKind::Middle);
                    }
                    None => {
                        let default = if careful { buttons.last() } else { buttons.first() };
                        if let Some(b) = default {
                            b.request_focus();
                            ui.ctx().request_repaint();
                        }
                    }
                }
                ui.add_space(12.0);
                ui.label(RichText::new(t!("Entrée : le bouton entouré · Tab : le suivant · Échap : annuler", "Enter: the ringed button · Tab: the next one · Esc: cancel")).small().weak());
            });
        let Some(choice) = choice else { return };
        let c = self.confirm.take().unwrap();
        match (c, choice) {
            (Confirm::DiffOp { label, op, .. }, 1) => self.run_diff_op(label, op),
            (Confirm::DropStash(hash, _), 1) => self.stash_act(super::git_actions::StashAct::Drop(hash)),
            (Confirm::Git { label, cmds, alt, at, .. }, 1 | 2) => {
                let cmds = if choice == 2 { alt.map(|(_, c)| c).unwrap_or_default() } else { cmds };
                if let (Some(repo), false) = (at.or_else(|| self.repo.clone()), cmds.is_empty()) {
                    self.git_seq_at(repo, &label, cmds);
                }
            }
            (Confirm::Gh { label, repo, cmds, n, .. }, 1) => self.pr_job(label, Some(n), None, move || crate::github::run_all(&repo, &cmds)),
            (Confirm::CloseTab(uid), 1 | 2) => {
                if let Some(i) = self.docs.iter().position(|d| d.uid == uid) {
                    if choice == 2 || self.save(i) {
                        self.close_tab(i, true);
                    }
                }
            }
            (Confirm::Quit, 1) => {
                for i in 0..self.docs.len() {
                    if self.docs[i].is_dirty() && !self.save(i) {
                        return;
                    }
                }
                self.quit.confirmed = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            (Confirm::Quit, 2) | (Confirm::QuitAsk, 1) => {
                self.quit.confirmed = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            (Confirm::SwitchProject(p), 1) => {
                for i in 0..self.docs.len() {
                    if self.docs[i].is_dirty() && !self.save(i) {
                        return;
                    }
                }
                self.do_switch(p);
            }
            (Confirm::Quit | Confirm::QuitAsk, _) => {
                self.upd.restart = None;
                self.quit.claude_ok = false;
            }
            (Confirm::QuitClaude(_), 1) => {
                self.quit.when_idle = true;
                self.set_status(t!("Florm se fermera quand Claude aura fini", "Florm will close when Claude is done"));
            }
            (Confirm::QuitClaude(_), 2) => {
                self.quit.claude_ok = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            (Confirm::QuitClaude(_), _) => self.upd.restart = None,
            (Confirm::CloseClaude(id, hub), 1) => {
                self.claude_close_ok = true;
                self.claude_list_act(claude_ui::ListAct::Close(id), hub);
                self.claude_close_ok = false;
            }
            (Confirm::SwitchProject(p), 2) => self.do_switch(p),
            (Confirm::Overwrite(uid), 1 | 2) => {
                if let Some(i) = self.docs.iter().position(|d| d.uid == uid) {
                    if choice == 1 {
                        self.docs[i].disk_change = None;
                        self.save(i);
                    } else if let Err(e) = self.docs[i].reload_from_disk() {
                        self.set_error(tf!("Rechargement impossible : {e}", "Cannot reload: {e}"));
                    }
                }
            }
            (Confirm::ReplaceInFiles, 1) => self.replace_in_files(None),
            (Confirm::Delete(p), 1 | 2) => {
                let r = if choice == 1 {
                    crate::os::trash(&p)
                } else if p.is_dir() {
                    std::fs::remove_dir_all(&p).map_err(|e| e.to_string())
                } else {
                    std::fs::remove_file(&p).map_err(|e| e.to_string())
                };
                match r {
                    Ok(()) => {
                        if choice == 1 {
                            self.set_status(tf!("Mis à la corbeille : {}", "Moved to the trash: {}", p.display()));
                        } else {
                            self.set_status(tf!("Supprimé : {}", "Deleted: {}", p.display()));
                        }
                        self.close_deleted_tabs(&p);
                        self.exec_refresh_tree();
                    }
                    Err(e) if choice == 1 => {
                        self.set_error(tf!("Corbeille impossible pour {} : {e}", "Cannot move {} to the trash: {e}", p.display()));
                        // the file stays: the dialog comes back, "Delete for good" is still possible
                        self.confirm = Some(Confirm::Delete(p));
                    }
                    Err(e) => self.set_error(tf!("Suppression de {} impossible : {e}", "Cannot delete {}: {e}", p.display())),
                }
            }
            _ => {}
        }
    }

    /// Native dialog of the system (Windows Explorer, macOS Finder) to choose a folder, a file
    /// to open or where to save. Returns false where Florm uses its own path entry (Linux).
    #[cfg(any(windows, target_os = "macos"))]
    pub(super) fn native_dialog(&mut self, kind: Pick) -> bool {
        self.file_dialog(kind);
        true
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    pub(super) fn native_dialog(&mut self, _kind: Pick) -> bool {
        false
    }

    /// File chooser of the system (Explorer, Finder, the desktop's one through the xdg portal on
    /// Linux) for a folder, a file to open or where to save.
    pub(super) fn file_dialog(&mut self, kind: Pick) {
        if self.dialog_open {
            return;
        }
        self.dialog_open = true;
        let current = self.docs.get(self.active).and_then(|d| d.path.clone());
        let dir = current
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .or_else(|| self.root.clone())
            .unwrap_or_else(config::home);
        let name = current.as_deref().and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned());
        self.jobs.spawn(move || {
            #[cfg(target_os = "linux")]
            let picked = crate::os::portal_pick(kind, &dir, name.as_deref().filter(|_| kind == Pick::SaveAs));
            #[cfg(not(target_os = "linux"))]
            let picked = {
                let d = rfd::FileDialog::new().set_directory(&dir);
                Ok(match kind {
                    Pick::Folder => d.set_title(t!("Ouvrir un dossier", "Open a folder")).pick_folder().into_iter().collect(),
                    Pick::File => d.set_title(t!("Ouvrir un fichier", "Open a file")).pick_file().into_iter().collect(),
                    Pick::ClaudeDir => d.set_title(t!("Le dossier où Claude travaille", "The folder Claude works in")).pick_folder().into_iter().collect(),
                    Pick::AccountProject => d.set_title(t!("Un dossier dont les conversations utilisent ce compte", "A folder whose conversations use this account")).pick_folder().into_iter().collect(),
                    Pick::AccountConfig => d.set_title(t!("Le dossier de configuration de ce compte Claude", "The configuration folder of this Claude account")).pick_folder().into_iter().collect(),
                    Pick::SkillsDir => d.set_title(t!("Le dossier de tes skills de Claude", "The folder of your skills of Claude")).pick_folder().into_iter().collect(),
                    Pick::DebugDir => d.set_title(t!("Le dossier où la commande est lancée", "The folder the command runs in")).pick_folder().into_iter().collect(),
                    Pick::Image => d.set_title(t!("Des images ou des PDF pour Claude", "Images or PDFs for Claude")).add_filter("Images, PDF", &["png", "jpg", "jpeg", "gif", "webp", "bmp", "pdf"]).pick_files().unwrap_or_default(),
                    Pick::SaveAs => {
                        let d = d.set_title(t!("Enregistrer sous", "Save as"));
                        match name {
                            Some(n) => d.set_file_name(n).save_file(),
                            None => d.save_file(),
                        }
                        .into_iter()
                        .collect()
                    }
                })
            };
            JobResult::Picked(kind, picked)
        });
    }
}

/// Fuzzy score of the items at `pool` (with their boost), the matching ones in `pool` order.
/// Go to file scores up to a million paths: big lists are split over the processor cores.
/// `cancel`: (query number, number of this one): `None` once a newer query is typed.
fn score_items(q: &str, items: &Items, pool: Vec<usize>, boost: &HashMap<usize, i32>, cancel: Option<(&AtomicU64, u64)>) -> Option<Vec<(i32, usize)>> {
    let stale = || cancel.is_some_and(|(c, gen)| c.load(Ordering::Relaxed) != gen);
    let score = |chunk: &[usize]| -> Option<Vec<(i32, usize)>> {
        let mut out = Vec::new();
        for part in chunk.chunks(16_384) {
            if stale() {
                return None;
            }
            out.extend(part.iter().filter_map(|&i| fuzzy::score(q, items.label(i)).map(|s| (s + boost.get(&i).copied().unwrap_or(0), i))));
        }
        Some(out)
    };
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(16);
    if pool.len() < 50_000 || threads == 1 {
        return score(&pool);
    }
    let size = pool.len().div_ceil(threads);
    std::thread::scope(|s| {
        let parts: Vec<_> = pool.chunks(size).map(|c| s.spawn(move || score(c))).collect();
        let mut all = Vec::new();
        for h in parts {
            all.extend(h.join().ok().flatten()?);
        }
        Some(all)
    })
}

/// Every word of `q` starts a word of the view `label` ("# Pull requests (GitHub)"), accents
/// and case aside.
fn view_named(q: &str, label: &str) -> bool {
    let Some(name) = label.strip_prefix("# ") else { return false };
    let fold = |s: &str| s.chars().map(fuzzy::fold).collect::<String>();
    let words: Vec<String> = fold(name).split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_string).collect();
    let typed: Vec<String> = q.split_whitespace().map(fold).collect();
    !typed.is_empty() && typed.iter().all(|t| words.iter().any(|w| w.starts_with(t.as_str())))
}

/// The 300 best of `scored` (score, index), best first: only those are shown.
fn best(mut scored: Vec<(i32, usize)>) -> Vec<usize> {
    if scored.len() > 300 {
        scored.select_nth_unstable_by(300, |a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        scored.truncate(300);
    }
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, i)| i).collect()
}

/// A name given to git: not empty, and not read as an option (`-d`, `--force`…).
fn ref_name_ok(name: &str) -> bool {
    !name.trim().is_empty() && !name.starts_with('-')
}
