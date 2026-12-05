//! The sidebar: the tree of the folder and what it asks for.

use super::*;

/// The sidebar on the panels' surface, as in Zed.
pub(super) fn sidebar_fill(v: &egui::Visuals) -> Color32 {
    v.panel_fill
}

impl App {
    /// Thin strip at the left edge while the sidebar is hidden, the room the editor's card has on
    /// its right (no more): lit under the pointer, a click brings the sidebar back.
    pub(in crate::app) fn sidebar_strip(&mut self, ui: &mut egui::Ui) {
        let bar = self.hl.tab_colors().bar;
        egui::Panel::left("sidebar_strip").exact_size(6.0).resizable(false).show_separator_line(false).frame(egui::Frame::NONE.fill(bar)).show(ui, |ui| {
            let rect = ui.max_rect();
            let r = ui.interact(rect, egui::Id::unique("sidebar_strip_btn"), Sense::click());
            if r.hovered() {
                ui.painter().rect_filled(rect.shrink2(egui::vec2(1.5, 0.0)), 2.0, self.hl.colors.accent.gamma_multiply(0.6));
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            let k = self.key_hint(Cmd::ToggleSidebar);
            if r.on_hover_text(tf!("Afficher la barre latérale ({k})", "Show the sidebar ({k})")).clicked() {
                self.show_sidebar = true;
            }
        });
    }

    pub(in crate::app) fn sidebar(&mut self, ui: &mut egui::Ui) {
        let ctx = &ui.ctx().clone();
        let mut tree_action = None;
        let panel = sidebar_fill(&ctx.global_style().visuals);
        // the width fitted at the last frame (double click on its border), kept by egui from then on
        let fit_to = ctx.data_mut(|d| d.remove_temp::<f32>(egui::Id::unique("sidebar_fit")));
        let shown = egui::Panel::left("sidebar")
            .resizable(true)
            .default_size(260.0)
            .size_range(fit_to.map_or(150.0..=700.0, |w| w..=w))
            // flat, a shade apart from the editor, a thin line between them
            .show_separator_line(false)
            .frame(egui::Frame::NONE.fill(panel))
            .show(ui, |ui| {
            let edge = ui.max_rect();
            ui.painter().vline(edge.right() - 0.5, edge.y_range(), egui::Stroke::new(1.0_f32, self.hl.edge()));
            let card = egui::Frame::NONE.inner_margin(egui::Margin { left: 4, right: 4, top: 4, bottom: 4 });
            card.show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            // what is drawn inside (sticky folders, icons) on the same background
            ui.visuals_mut().panel_fill = panel;
            let pats = self.settings.exclude.clone();
            let projects = self.tree_projects();
            // only the tree: the views are reached from the status bar, the bottom panel's ▾ and the palette
            match self.tree.as_mut() {
                Some(tree) => {
                    let active = self.docs.get(self.active).and_then(|d| d.path.clone());
                    let empty = HashMap::new();
                    let info = if self.settings.tree_git_info { &self.repo_info } else { &empty };
                    if !self.tree_ex.as_ref().is_some_and(|(r, p, _)| *r == tree.path && *p == pats) {
                        let ex = crate::walk::Exclusions::new(&tree.path, &pats);
                        self.tree_ex = Some((tree.path.clone(), pats, ex));
                    }
                    let ex = &self.tree_ex.as_ref().expect("just set").2;
                    if let Some(a) = sidebar::show(ui, tree, ex, active.as_deref(), sidebar::GitMarks { status: &self.git.map, lines: &self.git.lines, projects: &projects }, info, &mut self.tree_scroll, &mut self.tree_nav) {
                        tree_action = Some(a);
                    }
                }
                None => {
                    ui.label(t!("Aucun dossier ouvert.", "No folder open."));
                    if ui.button(t!("Ouvrir un dossier…", "Open a folder…")).clicked() {
                        self.pending.push(Cmd::OpenFolder);
                    }
                }
            }
            });
        });
        // double click on the border between the sidebar and the editor: the width fits the longest name
        let edge = shown.response.rect.right();
        let fit = ctx.input(|i| {
            i.pointer.button_double_clicked(egui::PointerButton::Primary)
                && i.pointer.interact_pos().is_some_and(|p| (p.x - edge).abs() <= 5.0 && shown.response.rect.y_range().contains(p.y))
        });
        if fit {
            if let Some(tree) = self.tree.as_ref() {
                let width = sidebar::fit_width(ctx, tree).clamp(150.0, 700.0);
                ctx.data_mut(|d| d.insert_temp(egui::Id::unique("sidebar_fit"), width));
                ctx.request_repaint();
            }
        }
        if let Some(a) = tree_action {
            self.tree_action(ctx, a);
        }
    }

    /// What goes on in each project of the tree: its conversations with Claude, its pull request.
    fn tree_projects(&mut self) -> HashMap<PathBuf, sidebar::Project> {
        let mut out: HashMap<PathBuf, sidebar::Project> = HashMap::new();
        let mut rank: HashMap<PathBuf, u8> = HashMap::new();
        for (dir, row, r, label) in self.tree_conversations() {
            let p = out.entry(dir.clone()).or_default();
            p.rows.push(row);
            if r > 0 && rank.get(&dir).is_none_or(|&k| r > k) {
                rank.insert(dir, r);
                p.label = Some(label);
            }
        }
        // the repositories shown: the open folder and those in it
        let mut repos: Vec<PathBuf> = self.repos.clone();
        if let Some(r) = self.root.clone().filter(|r| crate::stat_cache::is_dir(&r.join(".git")) && !repos.contains(r)) {
            repos.push(r);
        }
        for repo in repos {
            let Some(pr) = self.tree_pr(&repo) else { continue };
            let p = out.entry(repo.clone()).or_default();
            let (right, col) = match pr.review_decision.as_deref() {
                _ if pr.is_draft => (t!("brouillon", "draft"), None),
                Some("APPROVED") => (t!("approuvée", "approved"), Some(ok())),
                Some("CHANGES_REQUESTED") => (t!("à corriger", "changes asked"), Some(warn())),
                _ => (t!("ouverte", "open"), None),
            };
            p.rows.push(sidebar::ProjectRow {
                icon: icons::ViewIcon::PullRequests,
                title: format!("PR #{} · {}", pr.number, pr.title),
                right: right.into(),
                right_color: col,
                link: sidebar::ProjectLink::PullRequest(repo.clone(), pr.number),
            });
            if p.label.is_none() {
                p.label = Some((format!("PR #{}", pr.number), None));
            }
        }
        out
    }

    pub(super) fn tree_action(&mut self, ctx: &egui::Context, a: TreeAction) {
        match a {
            TreeAction::Open(p) => {
                self.open_path(p);
                self.focus_editor(ctx);
            }
            TreeAction::Show(p) => {
                self.open_path(p);
            }
            TreeAction::NewFile(d) => self.open_prompt(Prompt::NewFile(d)),
            TreeAction::NewFolder(d) => self.open_prompt(Prompt::NewFolder(d)),
            TreeAction::Rename(p) => self.open_prompt(Prompt::Rename(p)),
            TreeAction::Move(src, dir) => self.move_entry(src, dir),
            TreeAction::Delete(p) => self.confirm = Some(Confirm::Delete(p)),
            TreeAction::CopyPath(p) => ctx.copy_text(p.display().to_string()),
            TreeAction::Reveal(p) => self.reveal(&p),
            TreeAction::Terminal(d) => {
                let shell = self.term_shell();
                self.term.open(ctx, shell.as_deref(), Some(d));
                self.bottom = Some(BottomTab::Terminal);
            }
            TreeAction::Refresh => self.exec_refresh_tree(),
            TreeAction::Claude(p) => self.claude_attach_path(p),
            TreeAction::Conversation(id) => self.claude_go_to(id),
            TreeAction::PullRequest(repo, n) => self.open_pr(repo, n),
            TreeAction::Compare(a, b) => self.compare_paths(a, b),
            TreeAction::SwitchProject(p) => self.switch_project(p),
            TreeAction::ForgetProject(p) => {
                self.projects.retain(|x| x.path != p);
                project::save_list(&self.projects);
            }
            TreeAction::Exclude(p, on) => self.exclude_folder(&p, on),
            TreeAction::OpenFolder => self.pending.push(Cmd::OpenFolder),
            TreeAction::CopyFile(p) => self.copy_entry(&p),
            TreeAction::Paste(d) => self.paste_into(d),
            TreeAction::InitRepo(d) => self.init_repo(d),
        }
    }

    /// Shows `path` in the file tree: sidebar opened, folders expanded, entry scrolled into view.
    pub(in crate::app) fn reveal_in_tree(&mut self, path: &Path) {
        let Some(tree) = self.tree.as_mut() else {
            self.set_status(t!("Aucun dossier ouvert", "No folder open"));
            return;
        };
        let path = crate::os::canon(path);
        if !tree.reveal(&path) {
            self.set_status(t!("Ce fichier n'est pas dans le dossier ouvert", "This file is not in the open folder"));
            return;
        }
        self.show_sidebar = true;
        self.tree_nav.cursor = Some(path.clone());
        self.tree_scroll = Some(path);
    }

    pub(in crate::app) fn reveal(&mut self, path: &Path) {
        if let Err(e) = crate::os::reveal(path) {
            self.set_error(e);
        }
    }
}
