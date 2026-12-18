//! Trusted folders: git (the configuration of a repository can name commands), the language
//! servers and the linters set up by the project (flake8 with its plugins, eslint) may run its
//! code, so they only run in a folder the developer trusted. Elsewhere a bar above the file and the
//! Git view offer to trust it (restricted mode).

use super::*;

impl App {
    /// The folder trusted or not for `path`: the folder open when the file is in it, else its
    /// repository, else its folder.
    pub(super) fn trust_root(&self, path: &Path) -> Option<PathBuf> {
        let repo = self.repo_for(path);
        match (self.root.clone().filter(|r| path.starts_with(r)), repo) {
            // a folder inside a repository: the repository is what would be trusted (its
            // configuration is read by git for any of its folders), so it is the one named
            (Some(r), Some(g)) if r.starts_with(&g) => Some(g),
            (Some(r), _) => Some(r),
            (None, Some(g)) => Some(g),
            (None, None) => path.parent().map(Path::to_path_buf),
        }
    }

    /// `path` is in a trusted folder (settings `trusted_folders`).
    pub(super) fn trusted(&self, path: &Path) -> bool {
        trusted_in(&self.settings.trusted_folders, path)
    }

    /// `dir` trusted from now on (written in settings.toml): its open files are linted again,
    /// their language servers start.
    pub(super) fn trust_folder(&mut self, dir: PathBuf) {
        let s = dir.to_string_lossy().into_owned();
        if !self.settings.trusted_folders.contains(&s) {
            self.settings.trusted_folders.push(s);
        }
        self.persist_trusted();
        for i in 0..self.docs.len() {
            if self.docs[i].path.as_deref().is_some_and(|p| p.starts_with(&dir)) {
                self.analyze(i, false);
            }
        }
        // git runs there now: its status, and the graph of the Git view
        self.git_refresh();
        if self.repo.as_ref().is_some_and(|r| r.starts_with(&dir)) {
            self.load_history();
        }
        self.set_status(tf!("🔓 {} : dossier de confiance", "🔓 {}: trusted folder", dir.display()));
    }

    /// The trust of `dir` taken back (Préférences): its open files go back to restricted mode, the
    /// language servers stop (those of the folders still trusted start again when needed).
    pub(super) fn untrust_folder(&mut self, dir: &str) {
        self.settings.trusted_folders.retain(|t| t != dir);
        self.persist_trusted();
        let now_restricted: Vec<usize> =
            (0..self.docs.len()).filter(|&i| self.docs[i].path.as_deref().is_some_and(|p| !self.trusted(p))).collect();
        self.lsp.manager.reset();
        self.lsp.requests.clear();
        self.lsp.completion = None;
        for i in now_restricted {
            self.docs[i].set_lsp_diagnostics(Vec::new());
            self.analyze(i, false);
        }
        self.git_refresh();
        self.set_status(tf!("🔒 {dir} : plus de confiance (mode restreint)", "🔒 {dir}: no longer trusted (restricted mode)"));
    }

    fn persist_trusted(&mut self) {
        // a JSON list of strings is a TOML list too
        let list = serde_json::to_string(&self.settings.trusted_folders).unwrap_or_else(|_| "[]".into());
        self.persist("trusted_folders", list);
        git::set_trusted(&self.settings.trusted_folders);
    }

    /// The folder to trust for the file of tab `i`, when something waits for that (a language
    /// server, eslint, the flake8 configuration of the project) and it was not put off.
    pub(super) fn trust_pending(&self, i: usize) -> Option<PathBuf> {
        let d = self.docs.get(i).filter(|d| d.view == document::View::Text)?;
        let path = d.path.as_deref()?;
        let waits = (self.settings.lsp && lsp::language_of(path, &self.settings.lsp_servers).is_some())
            || matches!(lint::lang_of(path), Some("python" | "javascript"))
            || !lint::generic_linters(path, &self.settings.linters).is_empty()
            || (crate::features::on(crate::features::Feature::Git) && self.repo_for(path).is_some());
        if !waits || self.trusted(path) {
            return None;
        }
        self.trust_root(path).filter(|dir| !self.trust_later.contains(dir))
    }

    /// Bar above a file of a folder not trusted (when the path bar is hidden: else it is in it).
    pub(super) fn trust_bar(&mut self, ui: &mut egui::Ui, i: usize, pane: u8) {
        if self.settings.breadcrumbs {
            return;
        }
        let Some(dir) = self.trust_pending(i) else { return };
        let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| dir.display().to_string());
        let (mut trust, mut later) = (false, false);
        let (fill, edge) = (self.hl.colors.bg, self.hl.edge());
        crate::view_bar::notice(ui, ("trust", pane), fill, edge, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(t!("🔒 Mode restreint", "🔒 Restricted mode")).color(warn())).on_hover_text(dir.display().to_string());
                ui.label(RichText::new(t!("Git, LSP et linters arrêtés dans ce dossier", "Git, LSP and linters stopped in this folder")).weak()).on_hover_text(t!(
                    "Git, les serveurs de langage et les linters configurés par ce dossier ne tournent pas : ils peuvent exécuter son code",
                    "Git, the language servers and the linters set up by this folder do not run: they may run its code"
                ));
                trust = ui.button(tf!("Faire confiance à « {name} »", "Trust “{name}”")).on_hover_text(dir.display().to_string()).clicked();
                later = ui.button(t!("Plus tard", "Later")).on_hover_text(t!("Jusqu'à la fermeture de Florm", "Until Florm is closed")).clicked();
            });
        });
        if trust {
            self.trust_folder(dir);
        } else if later {
            self.trust_later.insert(dir);
        }
    }

    /// The same, small, at the right of the path bar: no band of its own above the code.
    /// `(trust, later)` clicked.
    pub(super) fn trust_inline(ui: &mut egui::Ui, dir: &Path) -> (bool, bool) {
        let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| dir.display().to_string());
        let small = |s: &str| RichText::new(s).size(12.0);
        let later = ui.add(egui::Button::new(small(t!("Plus tard", "Later")).weak())).on_hover_text(t!("Jusqu'à la fermeture de Florm", "Until Florm is closed")).clicked();
        ui.add_space(4.0);
        let trust = ui
            .add(egui::Button::new(small(t!("Faire confiance", "Trust"))).stroke(egui::Stroke::new(1.0_f32, warn().gamma_multiply(0.7))))
            .on_hover_text(tf!("Faire confiance à « {name} » ({})", "Trust “{name}” ({})", dir.display()))
            .clicked();
        ui.add_space(8.0);
        ui.label(RichText::new(t!("🔒 Mode restreint", "🔒 Restricted mode")).size(12.0).color(warn())).on_hover_text(t!(
            "Git, les serveurs de langage et les linters configurés par ce dossier ne tournent pas : ils peuvent exécuter son code",
            "Git, the language servers and the linters set up by this folder do not run: they may run its code"
        ));
        ui.add_space(10.0);
        (trust, later)
    }
}

impl App {
    /// The Git view of a repository not trusted: why nothing shows, and a button to trust it.
    pub(super) fn untrusted_git_ui(&mut self, ui: &mut egui::Ui, repo: &Path) {
        let dir = self.trust_root(repo).unwrap_or_else(|| repo.to_path_buf());
        let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| dir.display().to_string());
        let mut trust = false;
        ui.add_space(24.0);
        ui.vertical_centered(|ui| {
            ui.label(RichText::new(t!("🔒 Mode restreint", "🔒 Restricted mode")).color(warn()).strong().size(16.0));
            ui.add_space(6.0);
            ui.label(t!(
                "Git ne tourne pas dans ce dossier : la configuration d'un dépôt (.git/config, filtres de .gitattributes) peut lancer des commandes.",
                "Git does not run in this folder: the configuration of a repository (.git/config, filters of .gitattributes) can run commands."
            ));
            ui.add_space(8.0);
            trust = ui.button(tf!("Faire confiance à « {name} »", "Trust “{name}”")).on_hover_text(dir.display().to_string()).clicked();
        });
        if trust {
            self.trust_folder(dir);
        }
    }
}

/// `path` is in one of the folders `trusted` (or is one).
fn trusted_in(trusted: &[String], path: &Path) -> bool {
    trusted.iter().filter(|t| !t.trim().is_empty()).any(|t| path.starts_with(Path::new(t.trim())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_trusted_covers_what_is_inside() {
        let list = vec!["/home/a/projet".to_string(), String::new()];
        assert!(trusted_in(&list, Path::new("/home/a/projet/src/main.rs")));
        assert!(trusted_in(&list, Path::new("/home/a/projet")));
        // a folder whose name only begins the same is not inside
        assert!(!trusted_in(&list, Path::new("/home/a/projet2/main.rs")));
        assert!(!trusted_in(&list, Path::new("/home/a/main.rs")));
    }
}
