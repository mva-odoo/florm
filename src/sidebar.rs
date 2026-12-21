//! Folder tree, loaded lazily (a directory is read only when expanded).

use crate::icons;
use eframe::egui::{self, Color32, CursorIcon, DragAndDrop, FontId, Id, Pos2, Rect, RichText, Sense, Stroke, Ui};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

pub enum TreeAction {
    /// Open the file, the keyboard going to the editor (Enter).
    Open(PathBuf),
    /// Open the file, the keyboard staying in the tree (click, Space): the arrows keep moving in it.
    Show(PathBuf),
    NewFile(PathBuf),
    NewFolder(PathBuf),
    Rename(PathBuf),
    /// Move a file or folder into a directory (drag & drop).
    Move(PathBuf, PathBuf),
    Delete(PathBuf),
    CopyPath(PathBuf),
    /// Show in the system file manager.
    Reveal(PathBuf),
    Terminal(PathBuf),
    /// Give the file or folder to Claude (written into its field).
    Claude(PathBuf),
    Refresh,
    /// Put the file or folder on the system clipboard (to paste it in the file manager or here).
    CopyFile(PathBuf),
    /// Paste the files copied on the system clipboard into this folder.
    Paste(PathBuf),
    /// `git init` in this folder (new project).
    InitRepo(PathBuf),
    /// A conversation with Claude (its id), from the rows of its project.
    Conversation(u64),
    /// The pull request `1` of the repository `0`.
    PullRequest(PathBuf, u64),
    /// Leave the folder out of go to file, the symbol index and find in files (`true`), or
    /// take it back.
    Exclude(PathBuf, bool),
    /// Compare two files, or two folders (the one chosen first, then this one).
    Compare(PathBuf, PathBuf),
    /// Chosen in the menu of the folder name at the top.
    SwitchProject(PathBuf),
    /// Take a project out of the list of the recent ones (its folder stays).
    ForgetProject(PathBuf),
    OpenFolder,
}

/// Keyboard navigation in the tree: the entry under the keyboard cursor, and a focus request.
#[derive(Default)]
pub struct Nav {
    pub cursor: Option<PathBuf>,
    /// Give the keyboard focus to the tree at the next frame.
    pub focus: bool,
    /// The folders given rows of their project (`Node::extra`) at the last frame.
    pub extras: Vec<PathBuf>,
}

/// Focus id of the tree (arrows, Enter… move in it instead of the editor).
const ROW_H: f32 = 25.0;
/// The names of the tree, as large as Zed's (its interface at 16 px): at 13 they looked small and
/// thin beside the code; the counts and badges beside them a step smaller.
const TREE_FONT: f32 = 14.0;
const TREE_SMALL: f32 = 12.5;
/// The step of each level of the tree.
const INDENT: f32 = 20.0;

pub fn tree_id() -> Id {
    Id::unique("florm_tree")
}

pub struct Node {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub expanded: bool,
    pub children: Option<Vec<Node>>,
    /// Modification time of the folder when its children were read (an entry added or removed
    /// by another program changes it).
    mtime: Option<std::time::SystemTime>,
    /// When they were read: a change in the same tick of the file system's clock as the reading
    /// keeps the same date, the names are compared then.
    read_at: Option<std::time::SystemTime>,
    /// `rows` as counted during pass `.0` of the window: counted once per pass, not again by each
    /// of the folders around (a big folder opened made each image count it many times).
    rows_seen: std::cell::Cell<(u64, usize)>,
    /// Rows of its project shown under it when open (Claude, the pull request), before its entries.
    extra: usize,
}

impl Node {
    pub fn new(path: PathBuf, is_dir: bool) -> Self {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        Node { path, name, is_dir, expanded: false, children: None, mtime: None, read_at: None, rows_seen: Default::default(), extra: 0 }
    }

    fn load(&mut self) {
        let (mtime, read_at, v) = read_listing(&self.path);
        (self.mtime, self.read_at, self.children) = (mtime, Some(read_at), Some(v));
    }

    /// Puts a listing read for this folder in place, keeping the subfolders that were open (they
    /// are not read again).
    fn set_listing(&mut self, mtime: Option<std::time::SystemTime>, read_at: std::time::SystemTime, children: Vec<Node>) {
        let old = self.children.replace(children).unwrap_or_default();
        let mut old: HashMap<PathBuf, Node> = old.into_iter().map(|n| (n.path.clone(), n)).collect();
        (self.mtime, self.read_at) = (mtime, Some(read_at));
        for c in self.children.as_mut().unwrap() {
            if let Some(o) = old.remove(&c.path).filter(|o| o.expanded && c.is_dir) {
                c.expanded = true;
                (c.children, c.mtime, c.read_at) = (o.children, o.mtime, o.read_at);
            }
        }
    }

    /// A file was written: a new one shows up, by reading again the folder of the tree it is
    /// missing from (the others are not read).
    pub fn saved(&mut self, path: &Path) {
        let mut p = path;
        while let Some(dir) = p.parent() {
            if self.find_mut(p).is_some() {
                return;
            }
            if let Some(n) = self.find_mut(dir).filter(|n| n.children.is_some()) {
                let (mtime, read_at, v) = read_listing(&n.path);
                n.set_listing(mtime, read_at, v);
                return;
            }
            p = dir;
        }
    }

    pub fn expanded_paths(&self, out: &mut Vec<PathBuf>) {
        for c in self.children.iter().flatten() {
            if c.is_dir && c.expanded {
                out.push(c.path.clone());
                c.expanded_paths(out);
            }
        }
    }

    pub fn expand_paths(&mut self, set: &HashSet<PathBuf>) {
        if self.children.is_none() {
            self.load();
        }
        for c in self.children.iter_mut().flatten() {
            if c.is_dir && set.contains(&c.path) {
                c.expanded = true;
                c.expand_paths(set);
            }
        }
    }

    /// Opens the folders down to `target` (loading them if needed); false if it is not inside.
    pub fn reveal(&mut self, target: &Path) -> bool {
        if !target.starts_with(&self.path) {
            return false;
        }
        if self.children.is_none() {
            self.load();
        }
        self.expanded = true;
        for c in self.children.iter_mut().flatten() {
            if c.path == target {
                return true;
            }
            if c.is_dir && target.starts_with(&c.path) {
                return c.reveal(target);
            }
        }
        false
    }

    /// The node at `path` (inside this one).
    pub fn find_mut(&mut self, path: &Path) -> Option<&mut Node> {
        if self.path == path {
            return Some(self);
        }
        if !path.starts_with(&self.path) {
            return None;
        }
        self.children.as_mut()?.iter_mut().find_map(|c| c.find_mut(path))
    }

    /// Entries shown below this node, in display order: (path, is_dir, expanded).
    fn visible(&self, out: &mut Vec<(PathBuf, bool, bool)>) {
        for c in self.children.iter().flatten() {
            out.push((c.path.clone(), c.is_dir, c.expanded));
            if c.is_dir && c.expanded {
                // the rows of its project: in the count, never under the keyboard cursor
                for k in 0..c.extra {
                    out.push((c.path.join(format!("{EXTRA}{k}")), false, false));
                }
                c.visible(out);
            }
        }
    }

    /// Rows this node takes in the tree: itself and its shown descendants.
    /// `rows`, counted once during pass `pass`.
    fn rows_in(&self, pass: u64) -> usize {
        let (seen, n) = self.rows_seen.get();
        if seen == pass && pass != 0 {
            return n;
        }
        let n = 1 + if self.is_dir && self.expanded { self.extra + self.children.iter().flatten().map(|c| c.rows_in(pass)).sum::<usize>() } else { 0 };
        self.rows_seen.set((pass, n));
        n
    }

    fn toggle(&mut self) {
        self.expanded = !self.expanded;
        if self.expanded && self.children.is_none() {
            self.load();
        }
    }

    /// The shown folders, to look on a thread for those whose entries changed on disk (a folder
    /// created in a terminal, by git…).
    pub fn watched(&self) -> Vec<Watched> {
        let mut out = Vec::new();
        self.collect_watched(&mut out);
        out
    }

    fn collect_watched(&self, out: &mut Vec<Watched>) {
        if self.children.is_none() {
            return;
        }
        // changed just before it was read: its date cannot tell a later change, its names can
        let names = self.same_tick().then(|| self.children.iter().flatten().map(|c| c.name.clone()).collect());
        out.push(Watched { path: self.path.clone(), mtime: self.mtime, names });
        for c in self.children.iter().flatten().filter(|c| c.is_dir && c.expanded) {
            c.collect_watched(out);
        }
    }

    /// What `scan` found put in the tree; true when a folder changed.
    pub fn apply_scan(&mut self, found: Vec<(PathBuf, Scanned)>) -> bool {
        let mut any = false;
        for (path, s) in found {
            let Some(n) = self.find_mut(&path).filter(|n| n.children.is_some()) else { continue };
            match s {
                Scanned::Changed { mtime, read_at, children } => {
                    n.set_listing(mtime, read_at, children);
                    any = true;
                }
                Scanned::Settled(at) => n.read_at = Some(at),
            }
        }
        any
    }

    /// The folder changed less than 2 s before its children were read.
    fn same_tick(&self) -> bool {
        match (self.mtime, self.read_at) {
            (Some(m), Some(r)) => r.duration_since(m).map_or(true, |d| d < std::time::Duration::from_secs(2)),
            _ => false,
        }
    }

    /// Re-reads expanded directories while keeping what was open.
    pub fn refresh(&mut self) {
        if self.children.is_none() {
            return;
        }
        let (mtime, read_at, v) = read_listing(&self.path);
        self.set_listing(mtime, read_at, v);
        for c in self.children.iter_mut().flatten().filter(|c| c.expanded && c.is_dir) {
            c.refresh();
        }
    }
}

/// A shown folder as last read: its date, and its names when that date cannot tell a change.
#[derive(Clone)]
pub struct Watched {
    path: PathBuf,
    mtime: Option<std::time::SystemTime>,
    names: Option<Vec<String>>,
}

/// What `scan` found for a folder.
pub enum Scanned {
    /// Its entries changed: read again.
    Changed { mtime: Option<std::time::SystemTime>, read_at: std::time::SystemTime, children: Vec<Node> },
    /// Same names as read, long enough ago now for its date to tell the next change.
    Settled(std::time::SystemTime),
}

/// The folders of `watched` whose entries changed on disk, read again (on a thread: a slow disk
/// does not freeze the window).
pub fn scan(watched: Vec<Watched>) -> Vec<(PathBuf, Scanned)> {
    let mut out = Vec::new();
    for w in watched {
        let now = std::fs::metadata(&w.path).and_then(|m| m.modified()).ok();
        let changed = now != w.mtime
            || w.names.as_ref().is_some_and(|read| {
                let Ok(rd) = std::fs::read_dir(&w.path) else { return false };
                let mut disk: Vec<String> = rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n != ".git").collect();
                let mut read = read.clone();
                disk.sort();
                read.sort();
                disk != read
            });
        if changed {
            let (mtime, read_at, children) = read_listing(&w.path);
            out.push((w.path, Scanned::Changed { mtime, read_at, children }));
        } else if w.names.is_some() {
            out.push((w.path, Scanned::Settled(std::time::SystemTime::now())));
        }
    }
    out
}

/// The entries of folder `path` (sorted, folders first, without .git), with its date and when
/// they were read.
fn read_listing(path: &Path) -> (Option<std::time::SystemTime>, std::time::SystemTime, Vec<Node>) {
    let mtime = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    let read_at = std::time::SystemTime::now();
    let mut v = Vec::new();
    if let Ok(rd) = std::fs::read_dir(path) {
        for e in rd.flatten() {
            if e.file_name() == ".git" {
                continue;
            }
            let p = e.path();
            // the type comes with the listing; only a link needs the disk asked
            let is_dir = match e.file_type() {
                Ok(t) if t.is_symlink() => p.is_dir(),
                Ok(t) => t.is_dir(),
                Err(_) => p.is_dir(),
            };
            v.push(Node::new(p, is_dir));
        }
    }
    v.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    (mtime, read_at, v)
}

/// What git says of the entries of the tree: their status letter, the lines added and removed;
/// and what goes on in each project (its folder): Claude, its pull request.
#[derive(Clone, Copy)]
pub struct GitMarks<'a> {
    pub status: &'a HashMap<PathBuf, char>,
    pub lines: &'a HashMap<PathBuf, (u32, u32)>,
    pub projects: &'a HashMap<PathBuf, Project>,
}

/// What goes on in a project: rows under its folder when open, a word on it when closed.
#[derive(Default)]
pub struct Project {
    pub rows: Vec<ProjectRow>,
    /// On its row, at the right: what needs attention (Claude waits, works, finished; its pull request).
    pub label: Option<(String, Option<Color32>)>,
}

/// A row of a project: its conversation with Claude, its pull request.
pub struct ProjectRow {
    pub icon: icons::ViewIcon,
    pub title: String,
    pub right: String,
    pub right_color: Option<Color32>,
    pub link: ProjectLink,
}

#[derive(Clone)]
pub enum ProjectLink {
    Conversation(u64),
    PullRequest(PathBuf, u64),
}

/// The name of the n-th project row of a folder in `Node::visible` (not a file).
const EXTRA: &str = "\u{1}florm-row-";

fn is_extra(p: &Path) -> bool {
    p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(EXTRA))
}

/// The rows of a project, drawn as the entries of the tree (`depth`: theirs).
fn project_rows(ui: &mut Ui, p: &Project, depth: usize, act: &mut Option<TreeAction>) {
    for row in &p.rows {
        let (_, rect) = ui.allocate_space(egui::vec2(ui.available_width(), ROW_H));
        let r = ui.interact(rect, Id::unique(("tree_project_row", &row.title, depth)), Sense::click());
        let v = ui.visuals();
        if r.hovered() {
            ui.painter().rect_filled(rect, 0.0, v.widgets.hovered.weak_bg_fill);
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        let painter = ui.painter().with_clip_rect(rect);
        let cy = rect.center().y;
        let x = rect.left() + 4.0 + depth as f32 * 14.0 + 16.0;
        icons::paint_view(&painter, Pos2::new(x + 6.0, cy), row.icon, v.weak_text_color());
        let right_g = (!row.right.is_empty()).then(|| {
            let col = row.right_color.unwrap_or(v.weak_text_color());
            painter.layout_no_wrap(row.right.clone(), FontId::proportional(TREE_SMALL), col)
        });
        let right_w = right_g.as_ref().map_or(0.0, |g| g.size().x + 14.0);
        let room = (rect.right() - 8.0 - right_w - (x + 18.0)).max(20.0);
        let mut job = egui::text::LayoutJob::simple_singleline(row.title.clone(), FontId::proportional(TREE_FONT), name_color(v));
        job.wrap = egui::text::TextWrapping { max_width: room, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
        let g = painter.layout_job(job);
        painter.galley(Pos2::new(x + 18.0, cy - g.size().y / 2.0), g, name_color(v));
        if let Some(g) = right_g {
            let col = row.right_color.unwrap_or(v.weak_text_color());
            painter.galley(Pos2::new(rect.right() - 8.0 - g.size().x, cy - g.size().y / 2.0), g, col);
        }
        if r.clicked() {
            *act = Some(match &row.link {
                ProjectLink::Conversation(id) => TreeAction::Conversation(*id),
                ProjectLink::PullRequest(repo, n) => TreeAction::PullRequest(repo.clone(), *n),
            });
        }
    }
}

/// `~/src`: the folder of the tree, the home folder shortened.
fn home_short(p: &Path) -> String {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from);
    match home.as_deref().and_then(|h| p.strip_prefix(h).ok()) {
        Some(rel) if rel.as_os_str().is_empty() => "~".into(),
        Some(rel) => format!("~/{}", rel.display()),
        None => p.display().to_string(),
    }
}

/// Changed: one color (deleted: red), as the maquette's ocre.
fn git_color(c: char) -> Option<Color32> {
    match c {
        'D' => Some(crate::highlight::red()),
        'M' | 'R' | 'A' | 'U' | '?' => Some(crate::highlight::yellow()),
        _ => None,
    }
}

/// The width of the panel that shows the longest name of the tree in full (a double click on its
/// border): indentation, icon, name, the eye of an excluded folder, the panel's margins.
pub fn fit_width(ctx: &egui::Context, root: &Node) -> f32 {
    let mut rows = Vec::new();
    root.visible(&mut rows);
    let font = FontId::proportional(TREE_FONT);
    let longest = ctx.fonts_mut(|f| {
        rows.iter()
            .map(|(path, _, _)| {
                let depth = path.strip_prefix(&root.path).map_or(0, |r| r.components().count().saturating_sub(1));
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let text = f.layout_no_wrap(name, font.clone(), Color32::WHITE).size().x;
                depth as f32 * INDENT + 6.0 + 22.0 + text + 60.0
            })
            .fold(0.0, f32::max)
    });
    longest + 10.0 + 8.0 + 12.0
}

/// The name of the folder, in capitals: a click shows the projects to switch to.
/// The name of the project, beside the F at the top left, with ▾: a click opens the list of projects.
fn folder_name(ui: &Ui, root: &Node) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let color = ui.visuals().strong_text_color();
    RichText::new(&root.name).size(13.0).strong().color(color).append_to(&mut job, ui.style(), egui::FontSelection::Default, egui::Align::Center);
    RichText::new("  ▾").size(11.0).color(ui.visuals().weak_text_color()).append_to(&mut job, ui.style(), egui::FontSelection::Default, egui::Align::Center);
    job
}

/// `scroll_to`: entry to bring into view (cleared once shown); `projects`: (name, folder) offered
/// by a click on the folder name; `title_at`: where to put that name (beside the round buttons of
/// macOS), else at the top of the tree.
#[allow(clippy::too_many_arguments)]
pub fn show(
    ui: &mut Ui,
    root: &mut Node,
    ex: &crate::walk::Exclusions,
    active: Option<&Path>,
    git: GitMarks,
    repos: &HashMap<PathBuf, (String, String)>,
    scroll_to: &mut Option<PathBuf>,
    nav: &mut Nav,
) -> Option<TreeAction> {
    let mut act = None;
    if root.children.is_none() {
        root.load();
        root.expanded = true;
    }
    // the whole panel takes the keyboard focus (rows drawn over it get the clicks)
    let bg = ui.interact(ui.available_rect_before_wrap(), tree_id(), Sense::click());
    // the empty part (under the rows, which take their own right clicks): new file or folder at the root
    bg.context_menu(|ui| {
        if ui.button(t!("Nouveau fichier…", "New file…")).clicked() {
            act = Some(TreeAction::NewFile(root.path.clone()));
            ui.close();
        }
        if ui.button(t!("Nouveau dossier…", "New folder…")).clicked() {
            act = Some(TreeAction::NewFolder(root.path.clone()));
            ui.close();
        }
        if ui.button(t!("Coller", "Paste")).clicked() {
            act = Some(TreeAction::Paste(root.path.clone()));
            ui.close();
        }
    });
    if std::mem::take(&mut nav.focus) || bg.clicked() {
        bg.request_focus();
        if nav.cursor.is_none() {
            nav.cursor = active.map(Path::to_path_buf).or_else(|| root.children.iter().flatten().next().map(|c| c.path.clone()));
        }
    }
    let focused = bg.has_focus();
    if focused {
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(tree_id(), egui::EventFilter { tab: false, horizontal_arrows: true, vertical_arrows: true, escape: false })
        });
        if let Some(a) = keyboard(ui, root, nav, scroll_to) {
            act = Some(a);
        }
    }
    let cursor = nav.cursor.clone().filter(|_| focused);
    let mut clicked = None;
    // a click on a pinned folder: its row at the top of the tree
    let offset_id = tree_id().with("scroll_to_top");
    let mut area = egui::ScrollArea::vertical().auto_shrink([false, false]);
    if let Some(y) = ui.data_mut(|d| d.remove_temp::<f32>(offset_id)) {
        area = area.vertical_scroll_offset(y);
    }
    // the folders of projects say how many rows they show before their entries
    for path in std::mem::take(&mut nav.extras) {
        if let Some(n) = root.find_mut(&path) {
            n.extra = 0;
        }
    }
    for (path, p) in git.projects {
        if *path == root.path || p.rows.is_empty() {
            continue;
        }
        if let Some(n) = root.find_mut(path) {
            n.extra = p.rows.len();
            nav.extras.push(path.clone());
        }
    }
    area.show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        // the folder of the tree, small: « ~/src »
        let (_, head) = ui.allocate_space(egui::vec2(ui.available_width(), 22.0));
        let weak = ui.visuals().weak_text_color();
        ui.painter().text(Pos2::new(head.left() + 10.0, head.center().y), egui::Align2::LEFT_CENTER, home_short(&root.path), FontId::proportional(12.0), weak);
        // the open folder is a project itself: its Claude and its pull request first
        if let Some(p) = git.projects.get(&root.path) {
            project_rows(ui, p, 0, &mut act);
        }
        let rows_top = ui.cursor().top();
        if let Some(children) = root.children.as_mut() {
            for c in children {
                node_ui(ui, c, 0, active, git, repos, ex, false, &mut act, scroll_to, cursor.as_deref(), &mut clicked);
            }
        }
        if let Some((path, y)) = sticky(ui, root, rows_top, &mut act) {
            nav.cursor = Some(path);
            bg.request_focus();
            let content_top = ui.min_rect().top();
            ui.data_mut(|d| d.insert_temp(offset_id, y - content_top));
        }
    });
    // a click moves the keyboard cursor there, and the tree keeps the keyboard (as in VS Code)
    if let Some(p) = clicked {
        nav.cursor = Some(p);
        bg.request_focus();
    }
    if let Some(p) = DragAndDrop::payload::<PathBuf>(ui.ctx()) {
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        egui::Tooltip::always_open(ui.ctx().clone(), ui.layer_id(), Id::unique("florm_dnd"), egui::PopupAnchor::Pointer).show(|ui| ui.label(tf!("Déplacer {name}", "Move {name}")));
    }
    act
}

/// The header of the tree, in the bar at the top of the window (the tab strip goes on from it):
/// the name of the project (a click: the projects to switch to; a right click: new file, new
/// folder, refresh, fold everything…; a drop: a move to its root).
pub fn header(ui: &mut Ui, root: &mut Node, projects: &[(String, PathBuf)]) -> Option<TreeAction> {
    let mut act = None;
    let r = ui
        .scope(|ui| {
            ui.set_max_width(ui.available_width().max(20.0));
            let name = folder_name(ui, root);
            ui.add(egui::Label::new(name).sense(Sense::click()).truncate())
        })
        .inner;
    let r = r.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(t!("Changer de projet (Ctrl+Alt+P) · clic droit : nouveau fichier, nouveau dossier, rafraîchir…", "Switch project (Ctrl+Alt+P) · right click: new file, new folder, refresh…"));
    let popup = Id::unique("project_menu");
    if r.clicked() {
        egui::Popup::toggle_id(ui.ctx(), popup);
    }
    // clicks in its filter field must not close it
    let shown = egui::Popup::from_response(&r).id(popup).open_memory(None).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
        ui.set_min_width(260.0);
        ui.label(RichText::new(t!("Projets", "Projects")).small().weak());
        let names: Vec<String> = projects.iter().map(|(n, _)| n.clone()).collect();
        let current = projects.iter().position(|(_, p)| *p == root.path);
        let (chosen, removed) = crate::pick::list_removable(ui, popup, &names, current);
        if let Some(k) = chosen {
            if Some(k) != current {
                act = Some(TreeAction::SwitchProject(projects[k].1.clone()));
            }
            egui::Popup::close_id(ui.ctx(), popup);
        }
        // its × : out of the list, the menu stays open
        if let Some(k) = removed {
            act = Some(TreeAction::ForgetProject(projects[k].1.clone()));
        }
        ui.separator();
        if ui.button(t!("Ouvrir un dossier…", "Open a folder…")).clicked() {
            act = Some(TreeAction::OpenFolder);
            egui::Popup::close_id(ui.ctx(), popup);
        }
    });
    // its filter starts empty at the next opening
    if shown.is_none() || act.is_some() {
        crate::pick::closed(ui, popup);
    }
    drop_target(ui, &r, &root.path, &mut act);
    let path = root.path.clone();
    r.context_menu(|ui| {
        if ui.button(t!("⟳ Rafraîchir l'arborescence", "⟳ Refresh the tree")).clicked() {
            act = Some(TreeAction::Refresh);
            ui.close();
        }
        if ui.button(t!("Tout replier", "Fold everything")).clicked() {
            fold_all(root);
            ui.close();
        }
        ui.separator();
        menu(ui, &path, true, None, &mut act);
    });
    act
}

/// Folds every folder of the tree (the root stays open).
fn fold_all(node: &mut Node) {
    for c in node.children.iter_mut().flatten() {
        c.expanded = false;
        fold_all(c);
    }
}

/// Folders accept dropped tree entries (files drop into their parent folder).
fn drop_target(ui: &Ui, r: &egui::Response, dir: &Path, act: &mut Option<TreeAction>) {
    let valid = |src: &Path| src != dir && !dir.starts_with(src) && src.parent() != Some(dir);
    if let Some(src) = r.dnd_hover_payload::<PathBuf>() {
        if valid(&src) {
            ui.painter().rect_stroke(r.rect.expand(1.0), 2.0, Stroke::new(1.5_f32, ui.visuals().selection.stroke.color), egui::StrokeKind::Middle);
        }
    }
    if let Some(src) = r.dnd_release_payload::<PathBuf>() {
        if valid(&src) {
            *act = Some(TreeAction::Move((*src).clone(), dir.to_path_buf()));
        }
    }
}

fn node_ui(
    ui: &mut Ui,
    node: &mut Node,
    depth: usize,
    active: Option<&Path>,
    git: GitMarks,
    repos: &HashMap<PathBuf, (String, String)>,
    ex: &crate::walk::Exclusions,
    parent_excluded: bool,
    act: &mut Option<TreeAction>,
    scroll_to: &mut Option<PathBuf>,
    cursor: Option<&Path>,
    clicked: &mut Option<PathBuf>,
) {
    // out of sight (a big folder opened): its rows only take their room
    let wanted = scroll_to.as_deref().is_some_and(|p| p.starts_with(&node.path));
    if !wanted {
        let h = node.rows_in(ui.ctx().cumulative_pass_nr() + 1) as f32 * ROW_H;
        let top = ui.cursor().top();
        let clip = ui.clip_rect();
        if top + h < clip.top() || top > clip.bottom() {
            ui.allocate_space(egui::vec2(ui.available_width(), h));
            return;
        }
    }
    // left out of the index (exclusions of the preferences): a crossed out eye after the name of
    // what a rule excludes (the content of an excluded folder is excluded with it)
    let own_rule = ex.excludes(&node.path, node.is_dir);
    let excluded = parent_excluded || own_rule;
    let selected = !node.is_dir && active == Some(node.path.as_path());
    // the id of the row is its path: the rows skipped above do not change it (hover, drag)
    let (_, rect) = ui.allocate_space(egui::vec2(ui.available_width(), ROW_H));
    let r = ui.interact(rect, Id::unique(("tree_row", &node.path)), Sense::click_and_drag());
    if scroll_to.as_deref() == Some(node.path.as_path()) {
        r.scroll_to_me(Some(egui::Align::Center));
        *scroll_to = None;
    }
    let v = ui.visuals();
    // the selection: a rounded pill, a light tint of the accent (a full block was louder than
    // the tab of the file it repeats)
    let pill = rect.shrink2(egui::vec2(6.0, 1.0));
    let accent = v.selection.stroke.color;
    if selected {
        ui.painter().rect_filled(pill, 6.0, crate::icons::mix(v.panel_fill, accent, 0.22));
    } else if r.hovered() {
        ui.painter().rect_filled(pill, 6.0, v.widgets.hovered.weak_bg_fill);
    }
    if cursor == Some(node.path.as_path()) {
        ui.painter().rect_stroke(pill, 6.0, Stroke::new(1.0_f32, v.selection.stroke.color), egui::StrokeKind::Middle);
    }
    let painter = ui.painter().with_clip_rect(rect);
    let cy = rect.center().y;
    let mut x = rect.left() + 6.0 + depth as f32 * INDENT;
    // as in Zed: a line for each level the row is in, then the icon (a folder, filled when open,
    // or the file's type) in the color of the weak text, then the name
    for k in 0..depth {
        let gx = (rect.left() + 6.0 + k as f32 * INDENT + 7.5).round() + 0.5;
        painter.vline(gx, rect.y_range(), Stroke::new(1.0_f32, crate::icons::mix(v.panel_fill, v.text_color(), 0.14)));
    }
    // a folder in a touch of the accent: told apart from the files at a glance
    let icon_color = if node.is_dir { crate::icons::mix(v.weak_text_color(), accent, 0.65) } else { v.weak_text_color() };
    icons::paint_tree_icon(&painter, Pos2::new(x + 7.5, cy), &node.name, node.is_dir, node.expanded, icon_color);
    x += 22.0;
    // what git ignores (`target`, `node_modules`…): greyed, its content with it
    let ignored = node.path.ancestors().any(|a| git.status.get(a) == Some(&'!'));
    let color = if ignored { v.weak_text_color() } else { git.status.get(&node.path).and_then(|c| git_color(*c)).unwrap_or_else(|| if selected { v.strong_text_color() } else { name_color(v) }) };
    // the name first; a git repository's branch at the right of the row, in the room left
    // (shortened with "…", or not shown when there is too little)
    let name = painter.layout_no_wrap(node.name.clone(), FontId::proportional(TREE_FONT), color);
    let mut name_end = x + name.size().x;
    painter.galley(Pos2::new(x, cy - name.size().y / 2.0), name, color);
    if own_rule && !parent_excluded {
        icons::paint_eye_off(&painter, Pos2::new(name_end + 12.0, cy), v.weak_text_color());
        name_end += 20.0;
    }
    // a changed file: its lines added and removed at the right of the row
    if let Some(&(add, del)) = (!node.is_dir).then(|| git.lines.get(&node.path)).flatten() {
        let font = FontId::proportional(TREE_SMALL);
        let mut x_end = rect.right() - 8.0;
        for (n, sign, col) in [(del, "−", crate::highlight::red()), (add, "+", crate::highlight::green())] {
            if n == 0 {
                continue;
            }
            let g = painter.layout_no_wrap(format!("{sign}{n}"), font.clone(), col);
            let w = g.size().x;
            if x_end - w < name_end + 10.0 {
                break;
            }
            painter.galley(Pos2::new(x_end - w, cy - g.size().y / 2.0), g, col);
            x_end -= w + 5.0;
        }
    }
    // what goes on in the project (Claude, its pull request): said first, the branch on hover
    let plabel = node.is_dir.then(|| git.projects.get(&node.path)).flatten().and_then(|p| p.label.clone()).filter(|_| !r.hovered());
    if let Some((text, col)) = plabel {
        let col = col.unwrap_or(v.weak_text_color());
        let g = painter.layout_no_wrap(text, FontId::proportional(TREE_SMALL), col);
        if rect.right() - 6.0 - g.size().x >= name_end + 10.0 {
            painter.galley(Pos2::new(rect.right() - 8.0 - g.size().x, cy - g.size().y / 2.0), g, col);
        }
    } else if let Some((full, _)) = node.is_dir.then(|| repos.get(&node.path)).flatten() {
        // at rest only what needs attention (↑ to push, ↓ to pull, changed files); the branch
        // when the row is hovered
        let label = if r.hovered() {
            full.clone()
        } else {
            [" ↑", " ↓", " · "]
                .iter()
                .filter_map(|p| full.find(p))
                .min()
                .map(|i| full[i..].trim_start_matches(" · ").trim().to_string())
                .unwrap_or_default()
        };
        let room = rect.right() - 6.0 - (name_end + 10.0);
        let font = FontId::proportional(11.0);
        let tint = mix(v.hyperlink_color, v.weak_text_color(), 0.35);
        let mut text = label.clone();
        let mut g = painter.layout_no_wrap(text.clone(), font.clone(), tint);
        while g.size().x > room && text.chars().count() > 4 {
            text = format!("{}…", text.chars().take(text.chars().count().saturating_sub(2)).collect::<String>().trim_end_matches('…'));
            g = painter.layout_no_wrap(text.clone(), font.clone(), tint);
        }
        if room >= 30.0 && g.size().x <= room {
            painter.galley(Pos2::new(rect.right() - 6.0 - g.size().x, cy - g.size().y / 2.0), g, tint);
        }
    }
    let repo = node.is_dir.then(|| repos.get(&node.path)).flatten();
    if r.drag_started() {
        DragAndDrop::set_payload(ui.ctx(), node.path.clone());
    }
    let target = if node.is_dir { node.path.clone() } else { node.path.parent().map(Path::to_path_buf).unwrap_or_default() };
    drop_target(ui, &r, &target, act);
    if r.clicked() {
        *clicked = Some(node.path.clone());
        if node.is_dir {
            node.toggle();
        } else {
            *act = Some(TreeAction::Show(node.path.clone()));
        }
    }
    // the tip written only under the mouse (not for each row at each image)
    let r = if r.hovered() {
        let note = if excluded { t!("\n\nExclu de l'index : ni dans Ctrl+P, ni dans F12, ni dans la recherche", "\n\nExcluded from the index: not in Ctrl+P, F12 or the search").to_string() } else { String::new() };
        match repo {
            Some((_, tip)) => r.on_hover_text_at_pointer(format!("{}{note}\n\n{tip}", node.path.display())),
            None => r.on_hover_text_at_pointer(format!("{}{note}", node.path.display())),
        }
    } else {
        r
    };
    r.context_menu(|ui| menu(ui, &node.path, node.is_dir, node.is_dir.then_some(excluded), act));
    if node.is_dir && node.expanded {
        if let Some(p) = git.projects.get(&node.path).filter(|_| node.extra > 0) {
            project_rows(ui, p, depth + 1, act);
        }
        if let Some(children) = node.children.as_mut() {
            for c in children {
                node_ui(ui, c, depth + 1, active, git, repos, ex, excluded, act, scroll_to, cursor, clicked);
            }
        }
    }
}

/// Arrow keys, Enter, Home / End, F2, Delete while the tree has the keyboard.
fn keyboard(ui: &Ui, root: &mut Node, nav: &mut Nav, scroll_to: &mut Option<PathBuf>) -> Option<TreeAction> {
    let keys: Vec<(egui::Key, egui::Modifiers)> = ui.input(|i| {
        i.events
            .iter()
            .filter_map(|e| match e {
                egui::Event::Key { key, pressed: true, modifiers, .. } => Some((*key, *modifiers)),
                _ => None,
            })
            .collect()
    });
    let mut act = None;
    for (key, m) in keys {
        // Ctrl+C / Ctrl+V on the entry under the keyboard cursor (the root when there is none)
        if m.command && !m.alt && !m.shift && matches!(key, egui::Key::C | egui::Key::V) {
            let (path, is_dir) = match &nav.cursor {
                Some(c) if *c != root.path => (c.clone(), root.find_mut(c).is_some_and(|n| n.is_dir)),
                _ => (root.path.clone(), true),
            };
            act = Some(if key == egui::Key::C {
                TreeAction::CopyFile(path)
            } else {
                TreeAction::Paste(if is_dir { path } else { path.parent().map(Path::to_path_buf).unwrap_or_else(|| root.path.clone()) })
            });
            continue;
        }
        if m.ctrl || m.alt || m.command {
            continue;
        }
        let mut flat = Vec::new();
        root.visible(&mut flat);
        flat.retain(|(p, ..)| !is_extra(p));
        if flat.is_empty() {
            return None;
        }
        let pos = nav.cursor.as_ref().and_then(|c| flat.iter().position(|(p, ..)| p == c));
        let (path, is_dir, expanded) = flat[pos.unwrap_or(0)].clone();
        let page = ((ui.available_height() / ROW_H) as usize).max(1);
        let to = |k: usize| Some(flat[k.min(flat.len() - 1)].0.clone());
        let next = match key {
            egui::Key::ArrowDown => pos.map_or(to(0), |p| to(p + 1)),
            egui::Key::ArrowUp => pos.map_or(to(0), |p| to(p.saturating_sub(1))),
            egui::Key::PageDown => to(pos.unwrap_or(0) + page),
            egui::Key::PageUp => to(pos.unwrap_or(0).saturating_sub(page)),
            egui::Key::Home => to(0),
            egui::Key::End => to(flat.len() - 1),
            egui::Key::ArrowRight if is_dir && !expanded => {
                if let Some(n) = root.find_mut(&path) {
                    n.toggle();
                }
                None
            }
            egui::Key::ArrowRight if is_dir => to(pos.unwrap_or(0) + 1).filter(|c| c.starts_with(&path)),
            egui::Key::ArrowLeft if is_dir && expanded => {
                if let Some(n) = root.find_mut(&path) {
                    n.toggle();
                }
                None
            }
            // to the parent folder (not above the opened one)
            egui::Key::ArrowLeft => path.parent().filter(|p| *p != root.path.as_path()).map(Path::to_path_buf),
            egui::Key::Enter | egui::Key::Space if is_dir => {
                if let Some(n) = root.find_mut(&path) {
                    n.toggle();
                }
                None
            }
            egui::Key::Enter => {
                act = Some(TreeAction::Open(path.clone()));
                None
            }
            egui::Key::Space => {
                act = Some(TreeAction::Show(path.clone()));
                None
            }
            egui::Key::F2 => {
                act = Some(TreeAction::Rename(path.clone()));
                None
            }
            egui::Key::Delete => {
                act = Some(TreeAction::Delete(path.clone()));
                None
            }
            _ => None,
        };
        if pos.is_none() {
            nav.cursor = Some(path);
        }
        if let Some(n) = next {
            *scroll_to = Some(n.clone());
            nav.cursor = Some(n);
        }
    }
    act
}

/// The folders to pin when the top of the tree is at `view_top` (at most `max`), from the
/// outermost: (row index, path, how much it is pushed up by the end of its content, ≤ 0).
fn pinned(root: &Node, rows_top: f32, view_top: f32, max: usize) -> Vec<(usize, PathBuf, f32)> {
    let mut flat = Vec::new();
    root.visible(&mut flat);
    let k = ((view_top - rows_top) / ROW_H).floor();
    if k < 0.0 || k as usize >= flat.len() {
        return Vec::new();
    }
    let k = k as usize;
    // the folders holding the first row on screen (and itself, an open folder)
    let (p, is_dir, expanded) = &flat[k];
    let Ok(rel) = p.strip_prefix(&root.path) else { return Vec::new() };
    let n = rel.components().count() - usize::from(!(*is_dir && *expanded));
    let mut out = Vec::new();
    for d in 0..n.min(max) {
        let path = root.path.join(rel.components().take(d + 1).collect::<PathBuf>());
        let Some(i) = (0..=k).rev().find(|&i| flat[i].0 == path) else { break };
        let slot = view_top + d as f32 * ROW_H;
        // at its place already
        if rows_top + i as f32 * ROW_H >= slot {
            break;
        }
        // the entry after its content pushes it up
        let end = (i + 1..flat.len()).find(|&j| !flat[j].0.starts_with(&path)).unwrap_or(flat.len());
        let end_y = rows_top + end as f32 * ROW_H;
        if end_y <= slot {
            break;
        }
        out.push((i, path, (end_y - slot - ROW_H).min(0.0)));
    }
    out
}

/// Most folders pinned at the top of the tree.
const STICKY_MAX: usize = 5;

/// The folders containing the first entry on screen stay pinned at the top of the tree, the
/// deepest one pushed up by the end of its content (as the class / def lines in the editor).
/// `rows_top`: top of the first entry. A click on one: (the folder, top of its row) to scroll to.
fn sticky(ui: &mut Ui, root: &Node, rows_top: f32, act: &mut Option<TreeAction>) -> Option<(PathBuf, f32)> {
    let view = ui.clip_rect();
    if view.top() <= rows_top {
        return None;
    }
    let max = STICKY_MAX.min(((view.height() * 0.4) / ROW_H) as usize);
    let stack = pinned(root, rows_top, view.top(), max);
    if stack.is_empty() {
        return None;
    }
    let depth = |p: &Path| p.strip_prefix(&root.path).map_or(0, |r| r.components().count().saturating_sub(1));
    let v = ui.visuals().clone();
    let bg = v.panel_fill;
    let mut go = None;
    // drawn from the deepest, the others over it
    for (s, (i, path, push)) in stack.iter().enumerate().rev() {
        let top = view.top() + s as f32 * ROW_H + push;
        let rect = Rect::from_min_max(Pos2::new(ui.max_rect().left(), top), Pos2::new(ui.max_rect().right(), top + ROW_H));
        let r = ui.interact(rect, Id::unique(("tree_sticky", path)), Sense::click());
        let painter = ui.painter().with_clip_rect(view);
        painter.rect_filled(rect, 0.0, bg);
        if r.hovered() {
            painter.rect_filled(rect, 5.0, v.widgets.hovered.weak_bg_fill);
        }
        let painter = painter.with_clip_rect(rect.intersect(view));
        let cy = rect.center().y;
        let x = rect.left() + 6.0 + depth(path) as f32 * INDENT;
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        icons::paint_tree_icon(&painter, Pos2::new(x + 7.5, cy), &name, true, true, v.weak_text_color());
        let g = painter.layout_no_wrap(name, FontId::proportional(TREE_FONT), name_color(&v));
        painter.galley(Pos2::new(x + 22.0, cy - g.size().y / 2.0), g, name_color(&v));
        let r = r.on_hover_text_at_pointer(path.display().to_string());
        if r.clicked() {
            go = Some((path.clone(), rows_top + *i as f32 * ROW_H));
        }
        r.context_menu(|ui| menu(ui, path, true, None, act));
    }
    // a thin shadow under the pinned folders
    let bottom = stack.iter().enumerate().map(|(s, (.., push))| view.top() + (s + 1) as f32 * ROW_H + push).fold(view.top(), f32::max);
    let shadow = Rect::from_min_max(Pos2::new(view.left(), bottom), Pos2::new(view.right(), bottom + 4.0));
    let dark = Color32::from_black_alpha(if bg.r() as u32 + bg.g() as u32 + bg.b() as u32 > 384 { 30 } else { 70 });
    let mut mesh = egui::epaint::Mesh::default();
    mesh.colored_vertex(shadow.left_top(), dark);
    mesh.colored_vertex(shadow.right_top(), dark);
    mesh.colored_vertex(shadow.right_bottom(), Color32::TRANSPARENT);
    mesh.colored_vertex(shadow.left_bottom(), Color32::TRANSPARENT);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    ui.painter().with_clip_rect(view).add(mesh);
    go
}

/// The names of the tree: as in Zed, the text color softened a little toward the panel (pure,
/// egui's text looks bold).
/// The names of the tree a step below the code (the open file's in full).
fn name_color(v: &egui::Visuals) -> Color32 {
    mix(v.text_color(), v.panel_fill, 0.25)
}

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t) as u8;
    Color32::from_rgb(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
}

/// `excluded`: for a folder other than the root, whether it is left out of the index.
fn menu(ui: &mut Ui, path: &Path, is_dir: bool, excluded: Option<bool>, act: &mut Option<TreeAction>) {
    let dir = if is_dir { path.to_path_buf() } else { path.parent().map(Path::to_path_buf).unwrap_or_default() };
    let mut pick = |a: TreeAction, ui: &mut Ui| {
        *act = Some(a);
        ui.close();
    };
    if ui.button(t!("Nouveau fichier…", "New file…")).clicked() {
        pick(TreeAction::NewFile(dir.clone()), ui);
    }
    if ui.button(t!("Nouveau dossier…", "New folder…")).clicked() {
        pick(TreeAction::NewFolder(dir.clone()), ui);
    }
    ui.separator();
    if ui.button(t!("Copier", "Copy")).on_hover_text(t!("Sur le presse-papiers du système : à coller ici ou dans le gestionnaire de fichiers (Ctrl+C)", "On the system clipboard: paste it here or in the file manager (Ctrl+C)")).clicked() {
        pick(TreeAction::CopyFile(path.to_path_buf()), ui);
    }
    if ui.button(t!("Coller", "Paste")).on_hover_text(t!("Les fichiers copiés depuis le gestionnaire de fichiers (ou ici) arrivent dans ce dossier (Ctrl+V)", "The files copied from the file manager (or here) land in this folder (Ctrl+V)")).clicked() {
        pick(TreeAction::Paste(dir.clone()), ui);
    }
    if ui.button(t!("Renommer…", "Rename…")).clicked() {
        pick(TreeAction::Rename(path.to_path_buf()), ui);
    }
    if ui.button(t!("Supprimer", "Delete")).clicked() {
        pick(TreeAction::Delete(path.to_path_buf()), ui);
    }
    ui.separator();
    if crate::features::on(crate::features::Feature::Claude) && ui.button(t!("✳ Ajouter au contexte de Claude", "✳ Add to Claude's context")).clicked() {
        pick(TreeAction::Claude(path.to_path_buf()), ui);
    }
    if ui.button(t!("Copier le chemin", "Copy the path")).clicked() {
        pick(TreeAction::CopyPath(path.to_path_buf()), ui);
    }
    // compare: this one first, then "compare with" on the other (two files or two folders)
    let first_id = Id::unique("tree_compare_first");
    let first: Option<PathBuf> = ui.data(|d| d.get_temp(first_id));
    if let Some(f) = first.filter(|f| f != path && f.is_dir() == is_dir) {
        let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if ui.button(tf!("⇄ Comparer avec « {name} »", "⇄ Compare with “{name}”")).clicked() {
            ui.data_mut(|d| d.remove::<PathBuf>(first_id));
            pick(TreeAction::Compare(f, path.to_path_buf()), ui);
        }
    }
    let what = if is_dir { t!("⇄ Choisir ce dossier pour comparer", "⇄ Select this folder to compare") } else { t!("⇄ Choisir ce fichier pour comparer", "⇄ Select this file to compare") };
    if ui.button(what).on_hover_text(t!("Puis clic droit sur l'autre → Comparer avec", "Then right click the other one → Compare with")).clicked() {
        ui.data_mut(|d| d.insert_temp(first_id, path.to_path_buf()));
        ui.close();
    }
    if ui.button(t!("Afficher dans le gestionnaire de fichiers", "Show in the file manager")).clicked() {
        pick(TreeAction::Reveal(path.to_path_buf()), ui);
    }
    if ui.button(t!("Ouvrir dans le terminal", "Open in the terminal")).clicked() {
        pick(TreeAction::Terminal(dir.clone()), ui);
    }
    if ui.button(t!("Rafraîchir", "Refresh")).clicked() {
        pick(TreeAction::Refresh, ui);
    }
    // only outside any repository (a folder of a repository is already in it)
    if is_dir && !path.ancestors().any(|a| a.join(".git").exists()) {
        ui.separator();
        if ui.button(t!("Initialiser un dépôt git ici…", "Initialize a git repository here…")).on_hover_text(t!("git init, le remote à ajouter, puis tout committer (git add .) ou un commit vide, et pousser", "git init, the remote to add, then commit everything (git add .) or an empty commit, and push")).clicked() {
            pick(TreeAction::InitRepo(path.to_path_buf()), ui);
        }
    }
    match excluded {
        Some(false) => {
            ui.separator();
            if ui.button(t!("Exclure de l'index", "Exclude from the index")).on_hover_text(t!("Plus dans Ctrl+P, F12 et la complétion, ni dans la recherche (Préférences → Avancé → Fichiers exclus)", "No longer in Ctrl+P, F12 and completion, nor in the search (Preferences → Advanced → Excluded files)")).clicked() {
                pick(TreeAction::Exclude(path.to_path_buf(), true), ui);
            }
        }
        Some(true) => {
            ui.separator();
            if ui.button(t!("Remettre dans l'index", "Put back in the index")).clicked() {
                pick(TreeAction::Exclude(path.to_path_buf(), false), ui);
            }
        }
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Node {
        /// `watched`, `scan` and `apply_scan` in a row.
        fn refresh_changed(&mut self) -> bool {
            let w = self.watched();
            self.apply_scan(scan(w))
        }
    }

    #[test]
    fn folders_changed_on_disk_are_read_again() {
        let root = std::env::temp_dir().join(format!("florm_tree_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src/a")).unwrap();
        let mut t = Node::new(root.clone(), true);
        t.expand_paths(&HashSet::from([root.join("src")]));
        assert!(!t.refresh_changed());
        // a folder created by another program in an open folder
        std::fs::create_dir(root.join("src/b")).unwrap();
        assert!(t.refresh_changed());
        let src = t.find_mut(&root.join("src")).unwrap();
        assert!(src.expanded);
        assert_eq!(src.children.as_ref().unwrap().iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert!(!t.refresh_changed());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A folder created in the same tick of the clock of the file system as the reading (its
    /// date does not change): seen all the same, by its names.
    #[cfg(unix)]
    #[test]
    fn a_change_in_the_same_tick_is_seen() {
        let root = std::env::temp_dir().join(format!("florm_tree_tick_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("a")).unwrap();
        let mut t = Node::new(root.clone(), true);
        t.expand_paths(&HashSet::new());
        t.load();
        let date = std::fs::metadata(&root).unwrap().modified().unwrap();
        std::fs::create_dir(root.join("b")).unwrap();
        std::fs::File::open(&root).unwrap().set_modified(date).unwrap();
        assert_eq!(std::fs::metadata(&root).unwrap().modified().unwrap(), date);
        assert!(t.refresh_changed());
        assert_eq!(t.children.as_ref().unwrap().iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert!(!t.refresh_changed());
        // long after: the date is trusted again, the folder is no longer listed at each check
        t.read_at = Some(date + std::time::Duration::from_secs(10));
        assert!(!t.same_tick());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn reveal_opens_the_folders() {
        let root = std::env::temp_dir().join(format!("florm_tree_reveal_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("a/b")).unwrap();
        std::fs::create_dir_all(root.join("c")).unwrap();
        std::fs::write(root.join("a/b/f.py"), "").unwrap();
        let mut tree = Node::new(root.clone(), true);
        assert!(tree.reveal(&root.join("a/b/f.py")));
        let mut open = Vec::new();
        tree.expanded_paths(&mut open);
        assert_eq!(open, [root.join("a"), root.join("a/b")]);
        assert!(!tree.reveal(Path::new("/ailleurs/x.py")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn parent_folders_stay_pinned() {
        let root = std::env::temp_dir().join(format!("florm_tree_sticky_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        // rows: a, a/b, a/b/1..4, a/z.py, c.txt
        std::fs::create_dir_all(root.join("a/b")).unwrap();
        for f in ["1", "2", "3", "4"] {
            std::fs::write(root.join("a/b").join(f), "").unwrap();
        }
        std::fs::write(root.join("a/z.py"), "").unwrap();
        std::fs::write(root.join("c.txt"), "").unwrap();
        let mut tree = Node::new(root.clone(), true);
        assert!(tree.reveal(&root.join("a/b/1")));
        let paths = |v: &[(usize, PathBuf, f32)]| v.iter().map(|(_, p, _)| p.clone()).collect::<Vec<_>>();
        // not scrolled: nothing pinned
        assert!(pinned(&tree, 0.0, 0.0, 5).is_empty());
        // the top of the view on a/b/2 (row 3): a and a/b pinned, in place
        let s = pinned(&tree, 0.0, 3.0 * ROW_H, 5);
        assert_eq!(paths(&s), [root.join("a"), root.join("a/b")]);
        assert!(s.iter().all(|(.., push)| *push == 0.0));
        // further: the content of a/b ends under its slot, it goes up (a stays)
        let s = pinned(&tree, 0.0, 4.0 * ROW_H + 10.0, 5);
        assert_eq!(paths(&s), [root.join("a"), root.join("a/b")]);
        assert_eq!(s[0].2, 0.0);
        assert_eq!(s[1].2, -10.0);
        // its content all gone above: a/b too
        assert_eq!(paths(&pinned(&tree, 0.0, 5.0 * ROW_H + 10.0, 5)), [root.join("a")]);
        // on z.py: only a
        assert_eq!(paths(&pinned(&tree, 0.0, 6.0 * ROW_H, 5)), [root.join("a")]);
        assert_eq!(pinned(&tree, 0.0, 3.0 * ROW_H, 1).len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn keyboard_moves_in_the_tree() {
        let root = std::env::temp_dir().join(format!("florm_tree_keys_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("a/b")).unwrap();
        std::fs::write(root.join("a/x.py"), "").unwrap();
        std::fs::write(root.join("z.txt"), "").unwrap();
        let mut tree = Node::new(root.clone(), true);
        tree.load();
        let mut nav = Nav::default();
        let mut scroll = None;
        let ctx = egui::Context::default();
        let mut press = |tree: &mut Node, nav: &mut Nav, key: egui::Key| {
            let mut input = egui::RawInput::default();
            input.events.push(egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() });
            let mut out = None;
            let _ = crate::run_ui(&ctx, input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| out = keyboard(ui, tree, nav, &mut scroll));
            });
            out
        };
        // first key: the first entry ("a"), then into it
        press(&mut tree, &mut nav, egui::Key::ArrowDown);
        assert_eq!(nav.cursor.as_deref(), Some(root.join("a").as_path()));
        press(&mut tree, &mut nav, egui::Key::ArrowRight);
        assert!(tree.find_mut(&root.join("a")).unwrap().expanded);
        press(&mut tree, &mut nav, egui::Key::ArrowRight);
        assert_eq!(nav.cursor.as_deref(), Some(root.join("a/b").as_path()));
        press(&mut tree, &mut nav, egui::Key::ArrowDown);
        assert_eq!(nav.cursor.as_deref(), Some(root.join("a/x.py").as_path()));
        assert!(matches!(press(&mut tree, &mut nav, egui::Key::Enter), Some(TreeAction::Open(p)) if p == root.join("a/x.py")));
        // left: to the folder, left again: folds it
        press(&mut tree, &mut nav, egui::Key::ArrowLeft);
        assert_eq!(nav.cursor.as_deref(), Some(root.join("a").as_path()));
        press(&mut tree, &mut nav, egui::Key::ArrowLeft);
        assert!(!tree.find_mut(&root.join("a")).unwrap().expanded);
        press(&mut tree, &mut nav, egui::Key::End);
        assert_eq!(nav.cursor.as_deref(), Some(root.join("z.txt").as_path()));
        let _ = std::fs::remove_dir_all(&root);
    }
}
