//! Cursor history and moves between places.

use super::*;

impl App {
    /// The bookmarks of all the open files, in a list to jump to one.
    pub(super) fn list_bookmarks(&mut self) {
        let root = self.root.clone();
        let mut items = Vec::new();
        for d in &self.docs {
            let Some(p) = &d.path else { continue };
            let rel = root.as_ref().and_then(|r| p.strip_prefix(r).ok()).unwrap_or(p).display().to_string();
            for l in d.bookmark_lines() {
                items.push(Item { label: format!("{rel}:{}", l + 1), detail: d.line_text(l).trim().to_string(), action: Action::Location(p.clone(), l) });
            }
        }
        if items.is_empty() {
            let k = self.key_hint(Cmd::ToggleBookmark);
            self.set_status(tf!("Aucun signet dans les fichiers ouverts ({k} pour en poser un)", "No bookmark in the open files ({k} to set one)"));
            return;
        }
        self.open_overlay_with(Mode::Bookmarks, items, String::new());
    }

    /// Records the previous place when the cursor jumps (another file, or 8+ lines away).
    /// A view (Git, Claude, the preferences…) is a place too: Alt+- comes back to it.
    pub(super) fn track_nav(&mut self) {
        let Some(d) = self.docs.get(self.active) else { return };
        let text = d.view == document::View::Text;
        let pos = if text { d.primary_sel().head } else { 0 };
        let line = if text { d.rope.char_to_line(pos) } else { 0 };
        let cur = NavPos { uid: d.uid, path: d.path.clone(), pos };
        if let Some((last, last_line)) = self.nav.last.take() {
            let jumped = last.uid != cur.uid || line.abs_diff(last_line) >= 8;
            if jumped && !std::mem::take(&mut self.nav.jumping) {
                let same = self.nav.back.last().is_some_and(|b| b.uid == last.uid && b.pos == last.pos);
                if !same {
                    self.nav.back.push(last);
                    if self.nav.back.len() > 100 {
                        self.nav.back.remove(0);
                    }
                }
                self.nav.fwd.clear();
            }
        }
        self.nav.jumping = false;
        self.nav.last = Some((cur, line));
    }

    /// Alt+- (back) / Alt++ (forward).
    pub(super) fn nav_go(&mut self, back: bool) {
        let here = self.docs.get(self.active).map(|d| NavPos { uid: d.uid, path: d.path.clone(), pos: d.primary_sel().head });
        loop {
            let target = if back { self.nav.back.pop() } else { self.nav.fwd.pop() };
            let Some(t) = target else {
                self.set_status(if back { t!("Pas de position précédente", "No previous position") } else { t!("Pas de position suivante", "No next position") });
                return;
            };
            // the document may have been closed: reopen it from its path
            let idx = match self.docs.iter().position(|d| d.uid == t.uid) {
                Some(i) => Some(i),
                None => t.path.clone().filter(|p| p.is_file()).and_then(|p| self.open_path(p).then_some(self.active)),
            };
            let Some(i) = idx else { continue };
            if let Some(h) = here.clone() {
                if back { self.nav.fwd.push(h) } else { self.nav.back.push(h) }
            }
            self.activate_tab(i);
            let d = &mut self.docs[i];
            if d.view == document::View::Text {
                let p = t.pos.min(d.len());
                let (l, c) = d.line_col(p);
                d.goto_line(l, c);
            }
            self.nav.jumping = true;
            return;
        }
    }

    /// Ctrl+Tab / Ctrl+Shift+Tab: the next (`step` 1) or previous (-1) tab of the strip, as shown:
    /// the tabs of the focused panel, not the views shown as icons (Git, Claude…).
    pub(super) fn tab_step(&mut self, step: isize) {
        let pane = self.is_split().then_some(self.panes.focused);
        let tabs: Vec<usize> = (0..self.docs.len()).filter(|&i| pane.is_none_or(|p| self.docs[i].pane == p) && !self.is_icon_view(self.docs[i].view)).collect();
        let Some(&last) = tabs.last() else { return };
        let next = match tabs.iter().position(|&i| i == self.active) {
            Some(k) => tabs[(k as isize + step).rem_euclid(tabs.len() as isize) as usize],
            None if step > 0 => tabs[0],
            None => last,
        };
        if next != self.active {
            self.activate_tab(next);
        }
    }

    pub(super) fn open_at(&mut self, p: PathBuf, line: usize) {
        if self.open_path(p) {
            if let Some(d) = self.docs.get_mut(self.active) {
                let ind = d.indent_len(line.min(d.rope.len_lines().saturating_sub(1)));
                d.goto_line(line, ind);
            }
            self.pending_focus = true;
        }
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctrl_tab_follows_the_strip_and_alt_minus_the_views() {
        let dir = std::env::temp_dir().join(format!("florm_nav_tabs_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (conf, proj) = (dir.join("conf"), dir.join("proj"));
        std::fs::create_dir_all(&conf).unwrap();
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::write(conf.join("settings.toml"), "check_updates = false\nlsp = false\n").unwrap();
        for n in ["a.txt", "b.txt"] {
            std::fs::write(proj.join(n), "x\n").unwrap();
        }
        let _lock = config::TEST_CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("FLORM_CONFIG", &conf);
        let ctx = egui::Context::default();
        let mut app = App::with_ctx(&ctx, Some(proj.clone()));
        app.docs.clear();
        app.open_path(proj.join("a.txt"));
        app.open_view_tab(document::View::Git, "Git".into());
        app.open_path(proj.join("b.txt"));
        let name = |app: &App| app.docs[app.active].path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
        let a = app.docs.iter().position(|d| d.path.as_ref().is_some_and(|p| p.ends_with("a.txt"))).unwrap();
        app.activate_tab(a);
        // Git is an icon: Ctrl+Tab goes from a to b and back to a
        app.tab_step(1);
        assert_eq!(name(&app).as_deref(), Some("b.txt"));
        app.tab_step(1);
        assert_eq!(name(&app).as_deref(), Some("a.txt"));
        app.tab_step(-1);
        assert_eq!(name(&app).as_deref(), Some("b.txt"));
        // from a view, Alt+- comes back to the file before it
        app.track_nav();
        let git = app.docs.iter().position(|d| d.view == document::View::Git).unwrap();
        app.activate_tab(git);
        app.track_nav();
        app.nav_go(true);
        assert_eq!(name(&app).as_deref(), Some("b.txt"));
        // and Alt++ goes back to the view
        app.track_nav();
        app.nav_go(false);
        assert_eq!(app.docs[app.active].view, document::View::Git);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
