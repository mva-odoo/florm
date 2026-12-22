//! Every conversation in one Claude tab: the list on its left (what each does, its folder, how
//! long it has been working, what it cost), a click shows one, the others go on behind. A
//! conversation can still have its own tab (to put it beside a file), or the bottom panel.

use crate::menu::RightMenu;
use super::*;

/// `tab` of a conversation in the list of the Claude tab, not the one shown there.
pub(in crate::app) const LISTED: u64 = u64::MAX;

/// What a conversation is doing, for the list and the status bar.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::app) enum ConvState {
    Working,
    /// Its last answer asks questions: it waits for you.
    Waiting,
    /// It finished while you were elsewhere.
    Done,
    Idle,
}

/// What was done in the list.
pub(in crate::app) enum ListAct {
    Show(u64),
    New,
    /// A new conversation in a worktree of its own (a copy of the repository, on a new branch).
    NewInWorktree,
    Close(u64),
    Fork(u64),
    OwnTab(u64),
    /// Its `claude` started again (the conversation goes on where it was).
    Restart(u64),
    /// A file Claude changed: opened, or its changes (git diff) shown.
    OpenFile(PathBuf),
    /// Opened at a line (from 1).
    OpenFileAt(PathBuf, usize),
    DiffFile(PathBuf),
    /// Its new name (empty: its first message again).
    Rename(u64, String),
    /// A conversation of the history (not open): reopened, or forgotten.
    OpenSaved(u64),
    ForgetSaved(u64),
}

/// A conversation as the list shows it.
struct Row {
    id: u64,
    tab: Option<u64>,
    title: String,
    /// The project (repository or folder) it works in, the branch checked out there, its account
    /// (only with several accounts).
    project: String,
    branch: String,
    account: String,
    state: ConvState,
    /// What it waits for, as Claude Code says it (empty: not said).
    waiting: String,
    since: Option<Duration>,
    cost: f64,
    can_fork: bool,
    /// Its `claude` stopped after a long rest (💤).
    asleep: bool,
    /// Its `claude` runs.
    running: bool,
    /// Files it changed that are not committed yet.
    todo: usize,
    /// The tokens it used in all, its context (tokens read by its last answer, window), and
    /// since when it is at rest.
    tokens: u64,
    context: (u64, u64),
    ago: Option<Duration>,
}

/// A color of its own for each project, the same everywhere (list, header of the conversation):
/// two conversations of two projects are not mistaken for each other.
pub(in crate::app) fn project_color(name: &str, dark: bool) -> Color32 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    name.hash(&mut h);
    // hues far enough apart to be told apart at a glance
    const HUES: [f32; 8] = [0.58, 0.08, 0.36, 0.83, 0.0, 0.48, 0.70, 0.14];
    let hue = HUES[(h.finish() % HUES.len() as u64) as usize];
    let (sat, val) = if dark { (0.55, 0.92) } else { (0.75, 0.62) };
    egui::ecolor::Hsva::new(hue, sat, val, 1.0).into()
}

pub(in crate::app) fn conv_state(c: &ClaudeUi) -> ConvState {
    // Claude asks something: a permission, a question
    if c.term_waiting {
        ConvState::Waiting
    } else if c.busy {
        ConvState::Working
    } else if c.unseen {
        ConvState::Done
    } else {
        ConvState::Idle
    }
}

/// The items of a same project together, the projects in the order they first come.
fn by_project<T>(items: &mut [T], project: impl Fn(&T) -> String) {
    let mut order: Vec<String> = Vec::new();
    for p in items.iter().map(&project) {
        if !order.contains(&p) {
            order.push(p);
        }
    }
    items.sort_by_cached_key(|i| order.iter().position(|p| *p == project(i)));
}

/// The name of a project above its conversations: a band with its color, and how many they are.
fn project_head(ui: &mut egui::Ui, name: &str, n: usize, dark: bool) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 30.0), Sense::hover());
    let v = ui.visuals();
    let p = ui.painter().with_clip_rect(rect);
    p.rect_filled(rect, 0.0, v.code_bg_color.gamma_multiply(0.6));
    let y = rect.center().y;
    p.rect_filled(egui::Rect::from_center_size(egui::pos2(rect.left() + 20.0, y), egui::vec2(8.0, 8.0)), 2.0, project_color(name, dark));
    let name = if name.is_empty() { t!("Sans projet", "No project") } else { name };
    let count = p.text(egui::pos2(rect.right() - 14.0, y), Align2::RIGHT_CENTER, n, egui::FontId::proportional(12.0), v.weak_text_color());
    let mut job = egui::text::LayoutJob::single_section(name.into(), egui::TextFormat::simple(crate::icons::semibold(13.0), v.strong_text_color()));
    job.wrap = egui::text::TextWrapping::truncate_at_width((count.left() - rect.left() - 42.0).max(20.0));
    let g = ui.fonts_mut(|f| f.layout_job(job));
    p.galley(egui::pos2(rect.left() + 34.0, y - g.size().y / 2.0), g, v.strong_text_color());
}

/// A conversation of the history in the list: its title and when; a click reopens it
/// (Claude goes on with its context), × on hover forgets it.
fn older_row(ui: &mut egui::Ui, s: &SavedMeta, weak: Color32) -> Option<ListAct> {
    // as the open conversations: the title on up to two lines at the same place,
    // its date under it
    const X: f32 = 34.0;
    let room = (ui.available_width() - X - 30.0).max(20.0);
    let color = ui.visuals().text_color();
    let mut job = egui::text::LayoutJob::single_section(s.title.clone(), egui::TextFormat::simple(egui::FontId::proportional(13.5), color));
    job.wrap = egui::text::TextWrapping { max_width: room, max_rows: 2, break_anywhere: false, overflow_character: Some('…') };
    let title = ui.fonts_mut(|f| f.layout_job(job));
    let (pad, gap, sub_h) = (6.0, 2.0, 15.0);
    let h = pad * 2.0 + title.size().y + gap + sub_h;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), h), Sense::click());
    let hovered = ui.rect_contains_pointer(rect);
    if hovered {
        ui.painter().rect_filled(rect, 0.0, ui.visuals().widgets.hovered.weak_bg_fill);
    }
    let p = ui.painter().with_clip_rect(rect);
    let line1 = title.rows.first().map_or(16.0, |r| r.height());
    let title_h = title.size().y;
    p.galley(egui::pos2(rect.left() + X, rect.top() + pad), title, color);
    let below = egui::pos2(rect.left() + X, rect.top() + pad + title_h + gap);
    p.text(below, Align2::LEFT_TOP, git::ago(s.updated), egui::FontId::proportional(11.5), weak);
    let mut act = None;
    let mut on_x = false;
    if hovered {
        let x = egui::Rect::from_center_size(egui::pos2(rect.right() - 16.0, rect.top() + pad + line1 / 2.0), egui::vec2(18.0, 18.0));
        let xr = ui.interact(x, ui.make_persistent_id(("older_forget", s.key)), Sense::click());
        on_x = xr.hovered();
        crate::icons::paint_glyph(&p, x.center(), crate::icons::Glyph::Close, 8.0, if on_x { err() } else { weak });
        if xr.on_hover_text(t!("L'oublier (elle sort de l'historique)", "Forget it (it leaves the history)")).clicked() {
            act = Some(ListAct::ForgetSaved(s.key));
        }
    }
    if resp.on_hover_text(t!("La rouvrir : Claude reprend avec son contexte", "Reopen it: Claude goes on with its context")).clicked() && !on_x {
        act = Some(ListAct::OpenSaved(s.key));
    }
    act
}

/// The files Claude changed in the conversation shown, under its row: folded, « ✏ 3 fichiers
/// modifiés »; a click opens one, right click shows its changes.
fn changed_ui(ui: &mut egui::Ui, c: &ClaudeUi, weak: Color32) -> Option<ListAct> {
    if c.changed.is_empty() {
        return None;
    }
    let mut act = None;
    egui::Frame::NONE.inner_margin(egui::Margin { left: 12, right: 8, top: 0, bottom: 6 }).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 1.0;
        let id = egui::Id::unique("claude_changed").with(c.id);
        let open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
        let n = c.changed.len();
        let head = format!("{}  {}", if open { "▾" } else { "▸" }, if n == 1 { t!("✏ 1 fichier modifié", "✏ 1 file changed").to_string() } else { tf!("✏ {n} fichiers modifiés", "✏ {n} files changed") });
        let r = ui.add(egui::Label::new(RichText::new(head).small().color(weak)).sense(Sense::click()));
        if r.on_hover_text(t!("Les fichiers que Claude a modifiés dans cette conversation", "The files Claude changed in this conversation")).clicked() {
            ui.data_mut(|d| d.insert_temp(id, !open));
        }
        if !open {
            return;
        }
        for p in &c.changed {
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let rel = c.dir.as_deref().and_then(|d| p.strip_prefix(d).ok()).unwrap_or(p);
            let folder = rel.parent().map(|d| d.display().to_string()).unwrap_or_default();
            let mut job = egui::text::LayoutJob::default();
            job.append(&name, 0.0, egui::TextFormat { font_id: egui::FontId::proportional(12.5), color: ui.visuals().text_color(), ..Default::default() });
            if !folder.is_empty() {
                job.append(&format!("  {folder}"), 0.0, egui::TextFormat { font_id: egui::FontId::proportional(11.5), color: weak, ..Default::default() });
            }
            job.wrap = egui::text::TextWrapping::truncate_at_width(ui.available_width());
            let r = ui.add(egui::Label::new(job).sense(Sense::click()).truncate());
            let r = r.on_hover_text(tf!("{}\nClic : l'ouvrir · clic droit : ses changements", "{}\nClick: open it · right click: its changes", rel.display()));
            if r.clicked() {
                act = Some(ListAct::OpenFile(p.clone()));
            }
            r.right_menu(|ui| {
                if ui.button(t!("Ouvrir", "Open")).clicked() {
                    act = Some(ListAct::OpenFile(p.clone()));
                    ui.close();
                }
                if ui.button(t!("± Voir ses changements (git diff)", "± See its changes (git diff)")).clicked() {
                    act = Some(ListAct::DiffFile(p.clone()));
                    ui.close();
                }
            });
        }
    });
    act
}

/// The repository a worktree of `.claude/worktrees/` belongs to (itself otherwise).
fn main_repo(repo: &Path) -> PathBuf {
    let s = repo.to_string_lossy();
    match s.find("/.claude/worktrees/") {
        Some(i) => PathBuf::from(&s[..i]),
        None => repo.to_path_buf(),
    }
}

/// "12 s", "4 min", "1 h 05".
/// « 840 tokens », « 52 k tokens », « 1,3 M tokens ».
fn tokens_label(n: u64) -> String {
    let fr = !crate::i18n::en();
    let dec = |x: f64| if fr { format!("{x:.1}").replace('.', ",") } else { format!("{x:.1}") };
    match n {
        0..=999 => format!("{n} tokens"),
        1_000..=999_999 => format!("{} k tokens", n / 1000),
        _ => format!("{} M tokens", dec(n as f64 / 1e6)),
    }
}

fn short_duration(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        0..=59 => format!("{s} s"),
        60..=3599 => format!("{} min", s / 60),
        _ => format!("{} h {:02}", s / 3600, s % 3600 / 60),
    }
}

impl App {
    /// All the conversations: the current one, then the others.
    pub(in crate::app) fn all_convs(&self) -> impl Iterator<Item = &ClaudeUi> {
        std::iter::once(&self.claude).chain(self.claude_others.iter())
    }

    fn conv_mut(&mut self, id: u64) -> Option<&mut ClaudeUi> {
        std::iter::once(&mut self.claude).chain(self.claude_others.iter_mut()).find(|c| c.id == id)
    }

    /// `tab` is an open editor tab (not the bottom panel, nor only the list).
    pub(in crate::app) fn claude_in_open_tab(&self, tab: Option<u64>) -> bool {
        tab.is_some_and(|u| u != LISTED && self.docs.iter().any(|d| d.uid == u))
    }

    /// Puts `conv` in the tab of the current conversation, which goes on in the list.
    pub(in crate::app) fn claude_in_place(&mut self, mut conv: ClaudeUi) {
        conv.tab = self.claude.tab;
        let mut old = std::mem::replace(&mut self.claude, conv);
        old.tab = Some(LISTED);
        // an empty conversation is not kept in the list
        if !old.is_empty() {
            self.claude_others.push(old);
        }
        self.claude.unseen = false;
        self.claude.focus = true;
    }

    /// Keeps the time each conversation started working (for the list).
    pub(in crate::app) fn claude_track_busy(&mut self) {
        for c in std::iter::once(&mut self.claude).chain(self.claude_others.iter_mut()) {
            match (c.busy, c.busy_since) {
                (true, None) => c.busy_since = Some(Instant::now()),
                (false, Some(_)) => c.busy_since = None,
                _ => {}
            }
        }
    }

    /// The conversations working, waiting for you, and the first one finished and not seen yet
    /// (its id, and whether it is lit while it blinks), for the status bar.
    /// What the first conversation waiting for you waits for, as Claude Code says it.
    pub(in crate::app) fn claude_waiting_for(&self) -> Option<String> {
        self.all_convs().find(|c| conv_state(c) == ConvState::Waiting).map(|c| c.term_state.message.clone()).filter(|m| !m.is_empty())
    }

    pub(in crate::app) fn claude_states(&self) -> (usize, Vec<u64>, Option<(u64, bool)>) {
        let busy = self.all_convs().filter(|c| c.busy).count();
        let waiting = self.all_convs().filter(|c| conv_state(c) == ConvState::Waiting).map(|c| c.id).collect();
        let done = self.all_convs().find(|c| conv_state(c) == ConvState::Done).map(|c| (c.id, self.claude_lit(c)));
        (busy, waiting, done)
    }

    /// Shows the conversation `id` where it is: its tab, else in the Claude tab.
    pub(in crate::app) fn claude_go_to(&mut self, id: u64) {
        let Some(tab) = self.all_convs().find(|c| c.id == id).map(|c| c.tab) else { return };
        match tab.filter(|u| *u != LISTED && self.docs.iter().any(|d| d.uid == *u)) {
            Some(uid) => {
                if let Some(i) = self.docs.iter().position(|d| d.uid == uid) {
                    self.activate_tab(i);
                }
            }
            None => {
                // the Claude tab: the one of the current conversation, else any, else a new one
                let hub = self.claude.tab.filter(|u| self.docs.iter().any(|d| d.uid == *u)).or_else(|| self.docs.iter().find(|d| d.view == document::View::Claude).map(|d| d.uid));
                let hub = hub.unwrap_or_else(|| self.new_claude_tab("Claude".into()));
                // the one shown there goes back to the list, this one takes its place
                for c in std::iter::once(&mut self.claude).chain(self.claude_others.iter_mut()) {
                    if c.tab == Some(hub) {
                        c.tab = Some(LISTED);
                    }
                }
                if let Some(c) = self.conv_mut(id) {
                    c.tab = Some(hub);
                    c.focus = true;
                }
                if let Some(i) = self.docs.iter().position(|d| d.uid == hub) {
                    self.activate_tab(i);
                }
            }
        }
    }

    /// « Claude : conversation suivante qui attend » : the next one waiting for you (or finished).
    pub(in crate::app) fn claude_next_waiting(&mut self) {
        let mut ids: Vec<(u64, ConvState)> = self.all_convs().map(|c| (c.id, conv_state(c))).collect();
        ids.sort_by_key(|(id, _)| *id);
        let after = |want: ConvState| {
            let cands: Vec<u64> = ids.iter().filter(|(_, s)| *s == want).map(|(id, _)| *id).collect();
            cands.iter().find(|&&id| id > self.claude.id).or(cands.first()).copied()
        };
        match after(ConvState::Waiting).or_else(|| after(ConvState::Done)) {
            Some(id) => self.claude_go_to(id),
            None => self.set_status(t!("Aucune conversation n'attend ta réponse", "No conversation is waiting for your answer")),
        }
    }

    /// The list of the conversations, on the left of the Claude tab `hub`.
    pub(in crate::app) fn claude_list_ui(&self, ui: &mut egui::Ui, hub: u64) -> Option<ListAct> {
        let accent = self.hl.colors.accent;
        let weak = ui.visuals().weak_text_color();
        // with several accounts, each conversation says its own
        let accounts = self.claude_accounts();
        // the files changed are at the right of the conversation when it is in a Git repository
        let side_changes = self.review().is_some();
        let mut rows: Vec<Row> = self
            .all_convs()
            .map(|c| {
                let project = c.dir.as_deref().map(|d| self.repo_label(d)).unwrap_or_default();
                // the branch checked out in its folder
                let branch = c.dir.as_deref().and_then(crate::stat_cache::head_branch).unwrap_or_default();
                let account = if accounts.len() > 1 { crate::claude_account::find(&accounts, &c.account).name.clone() } else { String::new() };
                let title = conv_title_long(c);
                Row {
                    id: c.id,
                    tab: c.tab,
                    title,
                    project,
                    branch,
                    account,
                    state: conv_state(c),
                    waiting: c.term_state.message.clone(),
                    since: c.busy_since.map(|t| t.elapsed()),
                    cost: c.cost,
                    can_fork: c.session_id.is_some(),
                    asleep: c.asleep && c.term.is_none(),
                    running: c.term.is_some_and(|t| t != 0),
                    todo: self.claude_todo(c),
                    tokens: c.term_state.tokens,
                    context: c.context,
                    ago: c.idle_since.or(c.done_at).map(|t| t.elapsed()),
                }
            })
            .collect();
        // by project, each under its name; the newest at the top, projects too
        rows.sort_by_key(|r| std::cmp::Reverse(r.id));
        by_project(&mut rows, |r| r.project.clone());
        let dark = ui.visuals().dark_mode;
        let mut act = None;
        // its header, as the « ~/src » of the tree: small and faint, as high as the bar of the
        // conversation (a line under both); 🔍 filters the list
        let filter_id = egui::Id::unique("claude_filter").with(hub);
        let mut filter: Option<String> = ui.data(|d| d.get_temp::<Option<String>>(filter_id)).flatten();
        let size = egui::vec2(ui.available_width(), crate::app::TAB_STRIP_H);
        let header = ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_size(size);
            ui.add_space(12.0);
            ui.label(RichText::new(t!("Conversations", "Conversations")).size(12.0).color(weak));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(6.0);
                let b = |s: &str| egui::Button::new(RichText::new(s).size(15.0).color(weak)).frame(false).min_size(egui::vec2(26.0, 24.0));
                if ui.add(b("+")).on_hover_text(t!("Nouvelle conversation : celle-ci continue dans la liste", "New conversation: this one goes on in the list")).clicked() {
                    act = Some(ListAct::New);
                }
                let more = ui.add(b("⋯")).on_hover_text(t!("Plus", "More"));
                crate::menu::popup(egui::Popup::menu(&more)).show(|ui| {
                    if ui.button(t!("🌿 Nouvelle conversation dans un worktree", "🌿 New conversation in a worktree")).on_hover_text(t!("Une copie du dépôt sur une nouvelle branche (claude/1, claude/2…), dans .claude/worktrees/. Plusieurs conversations sur le même dépôt ne se marchent plus dessus ; tu fusionnes la branche ensuite.", "A copy of the repository on a new branch (claude/1, claude/2…), in .claude/worktrees/. Several conversations on the same repository no longer get in each other's way; you merge the branch afterwards.")).clicked() {
                        act = Some(ListAct::NewInWorktree);
                    }
                    if ui.button(t!("🔍 Filtrer les conversations", "🔍 Filter the conversations")).clicked() {
                        filter = Some(String::new());
                    }
                });
                // a long list: the filter at hand
                if rows.len() + self.claude_saved.len() > 8 && ui.add(b("🔍")).on_hover_text(t!("Filtrer les conversations (titre, projet, branche)", "Filter the conversations (title, project, branch)")).clicked() {
                    filter = if filter.is_some() { None } else { Some(String::new()) };
                }
            });
        });
        let line = ui.visuals().widgets.noninteractive.bg_stroke;
        ui.painter().hline(ui.clip_rect().x_range(), header.response.rect.bottom(), line);
        let mut close_filter = false;
        if let Some(f) = filter.as_mut() {
            egui::Frame::NONE.inner_margin(egui::Margin { left: 10, right: 10, top: 6, bottom: 2 }).show(ui, |ui| {
                let te = ui.add(egui::TextEdit::singleline(f).hint_text(t!("Filtrer…", "Filter…")).desired_width(f32::INFINITY));
                if !te.has_focus() && !te.lost_focus() && f.is_empty() {
                    te.request_focus();
                }
                close_filter = ui.input(|i| i.key_pressed(egui::Key::Escape));
            });
        }
        if close_filter {
            filter = None;
        }
        ui.data_mut(|d| d.insert_temp(filter_id, filter.clone()));
        let needle = filter.as_deref().map(str::trim).filter(|f| !f.is_empty()).map(str::to_lowercase);
        let rows: Vec<Row> = match &needle {
            Some(n) => rows.into_iter().filter(|r| [&r.title, &r.project, &r.branch].iter().any(|t| t.to_lowercase().contains(n.as_str()))).collect(),
            None => rows,
        };
        // the quotas of the plan at the bottom, on one line: the account's, for every conversation
        let no_limits = Vec::new();
        let limits = self.claude_limits.get(&self.claude_limits_key(&self.claude.account)).unwrap_or(&no_limits);
        if !limits.is_empty() {
        egui::Panel::bottom(egui::Id::unique("claude_quotas").with(hub)).frame(egui::Frame::NONE.inner_margin(egui::Margin { left: 12, right: 12, top: 10, bottom: 6 })).resizable(false).show_separator_line(true).show(ui, |ui| {
            session::quotas_line(ui, limits);
        });
        }
        egui::ScrollArea::vertical().id_salt(("claude_list", hub)).auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.add_space(6.0);
            let surf = self.hl.surfaces();
            let name_col = {
                let v = ui.visuals();
                if self.hl.is_light() { crate::icons::mix(v.text_color(), Color32::BLACK, 0.12) } else { v.text_color() }
            };
            const ROW_H: f32 = 28.0;
            const TEXT_X: f32 = 34.0;
            // a conversation stays where it is when its state changes (the sections « À toi », « En
            // cours »… moved them)
            for (k, r) in rows.iter().enumerate() {
                if k == 0 || rows[k - 1].project != r.project {
                    let n = rows[k..].iter().take_while(|o| o.project == r.project).count();
                    project_head(ui, &r.project, n, dark);
                }
                let shown = r.tab == Some(hub);
                // in the row: its state, its title, its project; the rest in its tooltip
                let mut more: Vec<String> = Vec::new();
                if !r.project.is_empty() {
                    more.push(if r.branch.is_empty() { r.project.clone() } else { format!("{} · {}", r.project, r.branch) });
                }
                if r.todo > 0 {
                    more.push(if r.todo == 1 { t!("1 fichier à commiter", "1 file to commit").to_string() } else { tf!("{} fichiers à commiter", "{} files to commit", r.todo) });
                }
                if !r.account.is_empty() {
                    more.push(format!("👤 {}", r.account));
                }
                if r.cost > 0.0 {
                    more.push(format!("{:.2} $", r.cost));
                }
                match r.tab {
                    Some(LISTED) => {}
                    Some(u) if u == hub => {}
                    Some(_) => more.push(t!("dans son onglet", "in its tab").into()),
                    None => more.push(t!("dans le panneau du bas", "in the bottom panel").into()),
                }
                // a card in sections: its title, when it last worked with its branch and the tokens
                // it used, and how full its context is
                let (status, status_col) = match r.state {
                    ConvState::Waiting => (t!("à toi", "for you").to_string(), accent),
                    ConvState::Done => (t!("fini", "done").to_string(), weak),
                    ConvState::Working => (tf!("travaille depuis {}", "working for {}", r.since.map(short_duration).unwrap_or_default()), weak),
                    ConvState::Idle if r.asleep => (t!("en pause", "paused").to_string(), weak),
                    ConvState::Idle => (String::new(), weak),
                };
                let font = egui::FontId::proportional(14.0);
                let small = egui::FontId::proportional(12.0);
                let room = (ui.available_width() - TEXT_X - 30.0).max(20.0);
                let mut job = egui::text::LayoutJob::single_section(r.title.clone(), egui::TextFormat::simple(font.clone(), name_col));
                job.wrap = egui::text::TextWrapping { max_width: room, max_rows: 2, break_anywhere: false, overflow_character: Some('…') };
                let title = ui.fonts_mut(|f| f.layout_job(job));
                // its state or when it last worked, the tokens it used, what it cost
                let mut meta = egui::text::LayoutJob::default();
                let part = |meta: &mut egui::text::LayoutJob, text: &str, col: Color32| {
                    if !meta.text.is_empty() {
                        meta.append("  ·  ", 0.0, egui::TextFormat::simple(small.clone(), weak));
                    }
                    meta.append(text, 0.0, egui::TextFormat::simple(small.clone(), col));
                };
                if !status.is_empty() {
                    part(&mut meta, &status, status_col);
                } else if let Some(d) = r.ago {
                    part(&mut meta, &tf!("il y a {}", "{} ago", short_duration(d)), weak);
                }
                if !r.branch.is_empty() {
                    part(&mut meta, &r.branch, weak);
                }
                if r.tokens > 0 {
                    part(&mut meta, &tokens_label(r.tokens), weak);
                }
                if r.cost > 0.0 {
                    part(&mut meta, &format!("{:.2} $", r.cost), weak);
                }
                meta.wrap = egui::text::TextWrapping { max_width: room, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
                let meta = (!meta.text.is_empty()).then(|| ui.fonts_mut(|f| f.layout_job(meta)));
                let (pad, gap, gauge_h) = (9.0, 4.0, 14.0);
                // the context bar once it is worth watching (its part is in the tooltip before)
                let used = (r.context.1 > 0).then(|| r.context.0 as f32 / r.context.1 as f32).filter(|u| *u >= 0.6);
                let row_h = pad * 2.0
                    + title.size().y
                    + meta.as_ref().map_or(0.0, |g| gap + g.size().y)
                    + used.map_or(0.0, |_| gap + gauge_h);
                let row_h = row_h.max(ROW_H);
                let bg = ui.painter().add(egui::Shape::Noop);
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), row_h), Sense::click());
                let p = ui.painter().with_clip_rect(rect);
                // the middle of the title's first line: the state sign and × stand beside it
                let line1 = title.rows.first().map_or(16.0, |r| r.height());
                let cy = rect.top() + pad + line1 / 2.0;
                // the pointer anywhere on the row, × included (× under the pointer kept it shown)
                let close_zone = ui.rect_contains_pointer(rect);
                // its state, one sign at the left: ● waits for you, ◌ works, ✓ finished
                let mark = egui::pos2(rect.left() + 20.0, cy);
                match r.state {
                    ConvState::Waiting => {
                        p.circle_filled(mark, 3.5, accent);
                    }
                    ConvState::Working => {
                        p.circle_stroke(mark, 3.5, egui::Stroke::new(1.2, weak));
                    }
                    ConvState::Done => {
                        p.text(mark, Align2::CENTER_CENTER, "✓", egui::FontId::proportional(11.5), weak);
                    }
                    ConvState::Idle => {}
                }
                let mut y = rect.top() + pad + title.size().y;
                if let Some(g) = meta {
                    y += gap;
                    let h = g.size().y;
                    p.galley(egui::pos2(rect.left() + TEXT_X, y), g, weak);
                    y += h;
                }
                // the context: a bar (red past 90 %, orange past 70 %) and its part
                if let Some(used) = used {
                    y += gap;
                    let label = format!("{:.0} %", used * 100.0);
                    let lw = p.text(egui::pos2(rect.left() + TEXT_X + room, y + gauge_h / 2.0), Align2::RIGHT_CENTER, &label, egui::FontId::proportional(11.5), weak).width();
                    let track = egui::Rect::from_min_size(egui::pos2(rect.left() + TEXT_X, y + gauge_h / 2.0 - 2.0), egui::vec2((room - lw - 8.0).max(10.0), 4.0));
                    p.rect_filled(track, 2.0, ui.visuals().widgets.noninteractive.bg_stroke.color);
                    let col = if used > 0.9 { err() } else if used > 0.7 { warn() } else { accent };
                    p.rect_filled(egui::Rect::from_min_size(track.min, egui::vec2(track.width() * used.clamp(0.0, 1.0), 4.0)), 2.0, col);
                }
                // a fine line between the cards
                ui.painter().hline(rect.x_range().shrink(10.0), rect.bottom() - 0.5, egui::Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color));
                let x = rect.left() + TEXT_X;
                // ✏ Renommer: its name edited in place of its title (Enter keeps it, Échap leaves it)
                let rename_id = egui::Id::unique("claude_rename");
                if ui.data(|d| d.get_temp::<u64>(rename_id)) == Some(r.id) {
                    let buf_id = rename_id.with("text");
                    let mut text = ui.data(|d| d.get_temp::<String>(buf_id)).unwrap_or_default();
                    let field = egui::Rect::from_min_size(egui::pos2(x - 4.0, cy - 11.0), egui::vec2(rect.right() - x - 4.0, 22.0));
                    let te = ui.put(field, egui::TextEdit::singleline(&mut text).font(font.clone()).id(buf_id.with("field")));
                    if !te.has_focus() && !te.lost_focus() {
                        te.request_focus();
                    }
                    let escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
                    if te.lost_focus() || escape {
                        if !escape {
                            act = Some(ListAct::Rename(r.id, text.trim().to_string()));
                        }
                        ui.data_mut(|d| {
                            d.remove::<u64>(rename_id);
                            d.remove::<String>(buf_id);
                        });
                    } else {
                        ui.data_mut(|d| d.insert_temp(buf_id, text));
                    }
                } else {
                    p.galley(egui::pos2(x, rect.top() + pad), title, name_col);
                }
                // × on the hovered row: close it
                let mut on_close = false;
                if close_zone {
                    let xr = egui::Rect::from_center_size(egui::pos2(rect.right() - 16.0, cy), egui::vec2(18.0, 18.0));
                    let xr = ui.interact(xr, ui.scope_id().with(("conv_close", r.id)), Sense::click());
                    on_close = xr.hovered();
                    crate::icons::paint_glyph(&p, xr.rect.center(), crate::icons::Glyph::Close, 8.0, if xr.hovered() { err() } else { weak });
                    if xr.on_hover_text(t!("Fermer cette conversation (son processus claude s'arrête ; elle reste dans l'historique)", "Close this conversation (its claude process stops; it stays in the history)")).clicked() {
                        act = Some(ListAct::Close(r.id));
                    }
                }
                let tip = match r.state {
                    ConvState::Working => t!("Claude travaille", "Claude is working"),
                    ConvState::Waiting if !r.waiting.is_empty() => r.waiting.as_str(),
                    ConvState::Waiting => t!("Claude attend ta réponse à ses questions", "Claude waits for your answer to its questions"),
                    ConvState::Done => t!("Claude a fini, pas encore vu", "Claude has finished, not seen yet"),
                    ConvState::Idle if r.asleep => t!("En pause : son processus claude est arrêté pour libérer la mémoire ; un clic la reprend où elle en était", "Paused: its claude process is stopped to free the memory; a click takes it up where it was"),
                    ConvState::Idle => t!("Au repos", "Idle"),
                };
                let tip = if more.is_empty() { tip.to_string() } else { format!("{tip}\n{}", more.join(" · ")) };
                // what its context bar means, and its model
                let tip = match self.all_convs().find(|c| c.id == r.id) {
                    Some(c) => format!("{tip}\n{}", session::context_tip(c)),
                    None => tip,
                };
                // beside the list, not under the pointer: it hid the conversation below
                let open = egui::Tooltip::should_show_tooltip(&resp, false);
                egui::Popup::from_response(&resp)
                    .kind(egui::PopupKind::Tooltip)
                    .align(egui::RectAlign::RIGHT_START)
                    .gap(6.0)
                    .open(open)
                    .show(|ui| ui.label(tip));
                if resp.clicked() && !on_close {
                    act = Some(ListAct::Show(r.id));
                }
                // the one shown: the files it changed under it, when they are not at the right
                // (not in a Git repository)
                if shown && !side_changes {
                    if let Some(c) = self.all_convs().find(|c| c.id == r.id) {
                        egui::Frame::NONE.inner_margin(egui::Margin { left: 22, right: 0, top: 0, bottom: 2 }).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            if let Some(a) = changed_ui(ui, c, weak) {
                                act = Some(a);
                            }
                        });
                    }
                }
                // as the rows of the tree: flat, the one shown on the selected color
                if shown {
                    ui.painter().set(bg, egui::Shape::rect_filled(rect, 0.0, surf.selected));
                } else if close_zone {
                    ui.painter().set(bg, egui::Shape::rect_filled(rect, 0.0, surf.hover));
                }
                resp.right_menu(|ui| {
                    if ui.add_enabled(r.can_fork, egui::Button::new(t!("⇉ Dupliquer", "⇉ Duplicate"))).on_hover_text(t!("Une copie qui repart de la dernière réponse : pour essayer autre chose sans perdre celle-ci", "A copy that starts again from the last answer: to try something else without losing this one")).on_disabled_hover_text(t!("Après une première réponse de Claude", "After a first answer of Claude")).clicked() {
                        act = Some(ListAct::Fork(r.id));
                        ui.close();
                    }
                    if r.tab == Some(LISTED) && ui.button(t!("⇱ Ouvrir dans son propre onglet", "⇱ Open in its own tab")).on_hover_text(t!("Pour la mettre à côté d'un fichier", "To put it beside a file")).clicked() {
                        act = Some(ListAct::OwnTab(r.id));
                        ui.close();
                    }
                    if ui.button(t!("✏ Renommer", "✏ Rename")).on_hover_text(t!("Lui donner un nom à la place de son premier message (vide : son premier message revient)", "Give it a name in place of its first message (empty: its first message comes back)")).clicked() {
                        let rename_id = egui::Id::unique("claude_rename");
                        let current = self.all_convs().find(|c| c.id == r.id).map(conv_title_full).unwrap_or_default();
                        ui.data_mut(|d| {
                            d.insert_temp(rename_id, r.id);
                            d.insert_temp(rename_id.with("text"), current);
                        });
                        ui.close();
                    }
                    if r.running && ui.button(t!("⟳ Relancer Claude", "⟳ Restart Claude")).on_hover_text(t!("Son processus claude repart : la conversation reprend où elle en était", "Its claude process starts again: the conversation goes on where it was")).clicked() {
                        act = Some(ListAct::Restart(r.id));
                        ui.close();
                    }
                    ui.separator();
                    if ui.button(t!("× Fermer", "× Close")).clicked() {
                        act = Some(ListAct::Close(r.id));
                        ui.close();
                    }
                });
            }
            if rows.is_empty() && needle.is_some() {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.add_space(TEXT_X);
                    ui.label(RichText::new(t!("Aucune conversation", "No conversation")).size(12.0).color(weak));
                });
            }
            // the conversations of before (not open), folded under the others: « Historique (24) › »
            let open: HashSet<u64> = self.all_convs().map(|c| c.saved_key).filter(|k| *k != 0).collect();
            let mut older: Vec<&SavedMeta> = self
                .claude_saved
                .iter()
                .filter(|s| !open.contains(&s.key))
                .filter(|s| needle.as_ref().is_none_or(|n| s.title.to_lowercase().contains(n.as_str()) || self.repo_label_of(s.dir.as_deref()).to_lowercase().contains(n.as_str())))
                .collect();
            if !older.is_empty() {
                ui.add_space(6.0);
                let id = egui::Id::unique("claude_older").with(hub);
                let unfolded = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(true) || needle.is_some();
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW_H), Sense::click());
                if resp.hovered() {
                    ui.painter().rect_filled(rect, 0.0, surf.hover);
                }
                let head = format!("{} {}", tf!("Historique ({})", "History ({})", older.len()), if unfolded { "⌄" } else { "›" });
                ui.painter().text(egui::pos2(rect.left() + TEXT_X, rect.center().y), Align2::LEFT_CENTER, head, egui::FontId::proportional(12.0), weak);
                if resp.on_hover_text(t!("Les conversations d'avant, gardées entre les sessions (50 au plus) : un clic en rouvre une, Claude reprend avec son contexte", "The earlier conversations, kept between sessions (50 at most): a click reopens one, Claude goes on with its context")).clicked() {
                    ui.data_mut(|d| d.insert_temp(id, !unfolded));
                }
                if unfolded {
                    let label = |s: &&SavedMeta| self.repo_label_of(s.dir.as_deref());
                    by_project(&mut older, label);
                    for (k, s) in older.iter().enumerate() {
                        let project = label(s);
                        if k == 0 || label(&older[k - 1]) != project {
                            project_head(ui, &project, older[k..].iter().take_while(|o| label(o) == project).count(), dark);
                        }
                        if let Some(a) = older_row(ui, s, weak) {
                            act = Some(a);
                        }
                    }
                }
            }
        });
        act
    }

    /// The files `c` changed that are still to commit (in the status of their repository).
    fn claude_todo(&self, c: &ClaudeUi) -> usize {
        if c.changed.is_empty() {
            return 0;
        }
        c.changed
            .iter()
            .filter(|p| {
                self.repo_for(p).is_some_and(|repo| {
                    let rel = p.strip_prefix(&repo).unwrap_or(p);
                    matches!(self.git.scan.statuses.get(&repo), Some(Ok(st)) if st.entries.iter().any(|e| Path::new(&e.path) == rel))
                })
            })
            .count()
    }

    /// The changes of `path` (git diff against HEAD) in a tab; a new file is opened.
    fn claude_file_diff(&mut self, path: PathBuf) {
        let Some(repo) = self.repo_for(&path) else {
            self.open_path(path);
            return;
        };
        let rel = path.strip_prefix(&repo).unwrap_or(&path).to_string_lossy().into_owned();
        self.jobs.spawn(move || {
            let text = git::run(&repo, &["diff", "HEAD", "--", &rel]).unwrap_or_else(|e| e);
            // not known to git yet: the whole file is new
            let new = text.trim().is_empty() && git::run(&repo, &["status", "--porcelain", "--", &rel]).is_ok_and(|s| s.starts_with("??"));
            let text = if new {
                let body = std::fs::read_to_string(repo.join(&rel)).unwrap_or_default();
                format!("--- /dev/null\n+++ b/{rel}\n{}", body.lines().map(|l| format!("+{l}\n")).collect::<String>())
            } else {
                text
            };
            let text = if text.trim().is_empty() { t!("(aucune différence)", "(no difference)").into() } else { text };
            JobResult::NewTab { title: format!("diff : {rel}"), text, syntax: "Diff".into() }
        });
    }

    /// A new conversation in the Claude tab `hub`, in `dir` (None: the folder of the current one).
    fn claude_new_in_tab(&mut self, hub: u64, dir: Option<PathBuf>) {
        let mut fresh = self.claude_fresh(Some(hub));
        if dir.is_some() {
            fresh.dir = dir;
        }
        if self.claude.tab == Some(hub) {
            self.claude_in_place(fresh);
            self.claude_prepare();
        } else {
            let id = fresh.id;
            self.claude_others.push(fresh);
            self.claude_go_to(id);
        }
    }

    /// The worktree of « 🌿 » made: its conversation starts there.
    pub(in crate::app) fn claude_worktree_made(&mut self, hub: u64, r: Result<(PathBuf, String), String>) {
        match r {
            Ok((dir, branch)) => {
                self.set_status(tf!("🌿 Worktree {} sur la branche {branch} : la conversation y travaille", "🌿 Worktree {} on the branch {branch}: the conversation works there", dir.display()));
                self.claude_new_in_tab(hub, Some(dir));
            }
            Err(e) => self.set_error(tf!("🌿 Worktree non créé : {e}", "🌿 Worktree not made: {e}")),
        }
    }

    /// The name of the project of a conversation of the history.
    fn repo_label_of(&self, dir: Option<&Path>) -> String {
        dir.map(|d| self.repo_label(d)).unwrap_or_default()
    }

    /// What was chosen in the list of the Claude tab `hub` (its conversation is the current one,
    /// shown just before).
    pub(in crate::app) fn claude_list_act(&mut self, act: ListAct, hub: u64) {
        match act {
            ListAct::Show(id) if id == self.claude.id => self.claude.focus = true,
            ListAct::Show(id) => self.claude_go_to(id),
            ListAct::New => self.claude_new_in_tab(hub, None),
            ListAct::NewInWorktree => {
                let from = self.claude.dir.clone().or_else(|| self.repo.clone());
                let Some(repo) = from.and_then(|d| self.repo_for(&d)) else {
                    self.set_error(t!("🌿 Worktree : la conversation ne travaille pas dans un dépôt Git", "🌿 Worktree: the conversation does not work in a Git repository"));
                    return;
                };
                // a worktree of a worktree: made from its repository
                let repo = main_repo(&repo);
                self.set_status(t!("🌿 Création du worktree…", "🌿 Making the worktree…"));
                self.jobs.spawn(move || JobResult::ClaudeWorktree(hub, git::add_claude_worktree(&repo)));
            }
            // at work: asked first (it would stop in the middle of its task)
            ListAct::Close(id) if !self.claude_close_ok && self.all_convs().any(|c| c.id == id && c.busy) => {
                self.confirm = Some(Confirm::CloseClaude(id, hub));
            }
            ListAct::Close(id) if id == self.claude.id => {
                // the next one of the list takes its place (else an empty one)
                let next = self.claude_others.iter().filter(|o| o.tab == Some(LISTED)).max_by_key(|o| o.id).map(|o| o.id);
                let mut repl = match next.and_then(|n| self.claude_others.iter().position(|o| o.id == n)) {
                    Some(k) => self.claude_others.remove(k),
                    None => self.claude_fresh(None),
                };
                repl.tab = self.claude.tab;
                repl.unseen = false;
                // dropped: its claude process stops (it was saved in the history as it went)
                drop(std::mem::replace(&mut self.claude, repl));
                self.claude_prepare();
            }
            ListAct::Close(id) => {
                let Some(k) = self.claude_others.iter().position(|o| o.id == id) else { return };
                match self.claude_others[k].tab.filter(|u| *u != LISTED).and_then(|u| self.docs.iter().position(|d| d.uid == u)) {
                    // its own tab: closed with it
                    Some(i) => self.close_tab(i, true),
                    None => drop(self.claude_others.remove(k)),
                }
            }
            ListAct::Fork(id) => {
                let Some(src) = self.all_convs().find(|c| c.id == id) else { return };
                let Some(session) = src.session_id.clone() else { return };
                let mut copy = self.claude_fresh(Some(LISTED));
                copy.dir = src.dir.clone();
                copy.wish = src.wish.clone();
                copy.given = src.given.clone();
                copy.context = src.context;
                (copy.account, copy.session_account) = (src.account.clone(), src.session_account.clone());
                // its `claude` starts with a copy of the session (`--fork-session`)
                copy.session_id = Some(session);
                copy.forked = true;
                copy.focus = true;
                let new_id = copy.id;
                self.claude_others.push(copy);
                self.claude_go_to(new_id);
            }
            ListAct::OpenFile(p) => {
                self.open_path(p);
            }
            ListAct::OpenFileAt(p, line) => {
                if self.open_path(p) {
                    if let Some(d) = self.docs.get_mut(self.active) {
                        d.goto_line(line.saturating_sub(1), 0);
                    }
                    self.pending_focus = true;
                }
            }
            ListAct::DiffFile(p) => self.claude_file_diff(p),
            ListAct::Rename(id, name) => {
                let Some(c) = self.conv_mut(id) else { return };
                c.name = Some(name).filter(|n| !n.is_empty());
                let (tab, title) = (c.tab, conv_title(c));
                // its own tab follows (not the Claude tab of the list)
                if let Some(d) = tab.filter(|u| *u != LISTED && *u != hub).and_then(|u| self.docs.iter_mut().find(|d| d.uid == u)) {
                    if d.title_override.is_some() {
                        d.title_override = Some(title);
                    }
                }
                self.claude_save_conv(id);
            }
            ListAct::Restart(id) if id == self.claude.id => self.claude_term_stop(),
            ListAct::Restart(id) => {
                if let Some(c) = self.conv_mut(id) {
                    c.drop_term();
                }
            }
            ListAct::OpenSaved(key) => self.claude_open_saved(key),
            ListAct::ForgetSaved(key) => self.claude_forget_saved(key),
            ListAct::OwnTab(id) => {
                let Some(title) = self.all_convs().find(|c| c.id == id && c.tab == Some(LISTED)).map(conv_title) else { return };
                let uid = self.new_claude_tab(title);
                if let Some(c) = self.conv_mut(id) {
                    c.tab = Some(uid);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states_of_a_conversation() {
        let mut c = ClaudeUi::default();
        assert_eq!(conv_state(&c), ConvState::Idle);
        c.unseen = true;
        assert_eq!(conv_state(&c), ConvState::Done);
        c.unseen = false;
        c.busy = true;
        assert_eq!(conv_state(&c), ConvState::Working);
        // a permission or a question: it waits for you
        c.term_waiting = true;
        assert_eq!(conv_state(&c), ConvState::Waiting);
        assert_eq!(short_duration(Duration::from_secs(3725)), "1 h 02");
        assert_eq!(short_duration(Duration::from_secs(42)), "42 s");
    }

    #[test]
    fn a_worktree_of_a_worktree_comes_from_its_repository() {
        assert_eq!(main_repo(Path::new("/src/shop/.claude/worktrees/claude-2")), Path::new("/src/shop"));
        assert_eq!(main_repo(Path::new("/src/shop")), Path::new("/src/shop"));
    }

    #[test]
    fn conversations_of_a_project_together() {
        let mut v = vec![("b", 5), ("a", 4), ("b", 3), ("a", 1)];
        by_project(&mut v, |i| i.0.to_string());
        assert_eq!(v, [("b", 5), ("b", 3), ("a", 4), ("a", 1)]);
    }

    #[test]
    fn each_project_its_color() {
        // the same name, the same color; light and dark themes differ
        assert_eq!(project_color("shop", true), project_color("shop", true));
        assert_ne!(project_color("shop", true), project_color("shop", false));
        let names = ["shop", "billing", "florm", "themes", "api", "internal"];
        let colors: HashSet<[u8; 4]> = names.iter().map(|n| project_color(n, false).to_array()).collect();
        assert!(colors.len() >= 3, "{}", colors.len());
    }
}

#[cfg(test)]
mod list_tests {
    use super::*;

    /// The list as drawn: the conversation shown with its details, the quotas at the bottom, and
    /// the × of a row that stays under the pointer and closes it.
    #[test]
    fn details_quotas_and_a_close_that_works() {
        let dir = std::env::temp_dir().join(format!("florm_claude_list_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("settings.toml"), "check_updates = false\nlsp = false\n").unwrap();
        let _lock = config::TEST_CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("FLORM_CONFIG", &dir);
        let ctx = egui::Context::default();
        let mut app = App::with_ctx(&ctx, None);
        let hub = 77;
        app.claude = app.claude_fresh(Some(hub));
        app.claude.context = (50_000, 200_000);
        let mut other = app.claude_fresh(Some(LISTED));
        other.wish = Some("deuxième conversation".into());
        let other_id = other.id;
        app.claude_others.push(other);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300.0, 800.0));
        let frame = |app: &App, events: Vec<egui::Event>| {
            let mut act = None;
            let out = crate::run_ui(&ctx, egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
                egui::CentralPanel::default().show(ui, |ui| act = app.claude_list_ui(ui, hub));
            });
            let mut texts = Vec::new();
            fn walk(s: &egui::Shape, out: &mut Vec<(String, egui::Rect)>) {
                match s {
                    egui::Shape::Text(t) => out.push((t.galley.text().to_string(), t.galley.rect.translate(t.pos.to_vec2()))),
                    // the strokes of a drawn ×: a square of a few points
                    egui::Shape::LineSegment { points, .. } if (points[1] - points[0]).abs().min_elem() > 4.0 => {
                        out.push(("×".into(), egui::Rect::from_two_pos(points[0], points[1])))
                    }
                    egui::Shape::Vec(v) => v.iter().for_each(|x| walk(x, out)),
                    _ => {}
                }
            }
            out.shapes.iter().for_each(|c| walk(&c.shape, &mut texts));
            (act, texts)
        };
        frame(&app, Vec::new());
        let (_, texts) = frame(&app, Vec::new());
        let has = |texts: &[(String, egui::Rect)], t: &str| texts.iter().any(|(x, _)| x.contains(t));
        // no section (the rows stay in place), no quota before they are known
        for absent in ["AU REPOS", "Limite 5 h"] {
            assert!(!has(&texts, absent), "{absent}: {texts:?}");
        }
        // the row of the other conversation, then its ×, several frames on it, then a click
        let row = texts.iter().find(|(t, _)| t.contains("deuxième")).map(|(_, r)| *r).unwrap();
        let (_, texts) = frame(&app, vec![egui::Event::PointerMoved(row.center())]);
        let x = texts.iter().find(|(t, r)| t == "×" && (r.center().y - row.center().y).abs() < 20.0).map(|(_, r)| r.center()).expect("× on the hovered row");
        for _ in 0..3 {
            let (_, texts) = frame(&app, vec![egui::Event::PointerMoved(x)]);
            assert!(texts.iter().any(|(t, r)| t == "×" && r.contains(x)), "× stays under the pointer");
        }
        let click = |pressed| egui::Event::PointerButton { pos: x, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(&app, vec![click(true)]);
        let (act, _) = frame(&app, vec![click(false)]);
        assert!(matches!(act, Some(ListAct::Close(id)) if id == other_id));
        // the conversations of before, under the others (unfolded: the list has room): a click
        // reopens one
        app.claude_saved = vec![SavedMeta { key: 42, title: "ancienne conversation".into(), dir: None, updated: now_secs() - 3600, given: Vec::new() }];
        frame(&app, Vec::new());
        let (_, texts) = frame(&app, Vec::new());
        assert!(has(&texts, "Historique (1)"), "older section");
        let at = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let old = texts.iter().find(|(t, _)| t.contains("ancienne conversation")).map(|(_, r)| r.center()).expect("unfolded");
        frame(&app, vec![egui::Event::PointerMoved(old), at(old, true)]);
        let (act, _) = frame(&app, vec![at(old, false)]);
        assert!(matches!(act, Some(ListAct::OpenSaved(42))));
        // the files it changed, folded under it: unfolded, a click opens one
        app.claude.changed = vec![PathBuf::from("/p/src/a.py"), PathBuf::from("/p/b.py")];
        frame(&app, Vec::new());
        let (_, texts) = frame(&app, Vec::new());
        let head = texts.iter().find(|(t, _)| t.contains("2 fichiers modifiés")).map(|(_, r)| r.center()).expect("files changed");
        frame(&app, vec![egui::Event::PointerMoved(head), at(head, true)]);
        frame(&app, vec![at(head, false)]);
        let (_, texts) = frame(&app, Vec::new());
        let f = texts.iter().find(|(t, _)| t.starts_with("a.py")).map(|(_, r)| r.center()).expect("a.py listed");
        frame(&app, vec![egui::Event::PointerMoved(f), at(f, true)]);
        let (act, _) = frame(&app, vec![at(f, false)]);
        assert!(matches!(act, Some(ListAct::OpenFile(p)) if p == Path::new("/p/src/a.py")));
        // ✏ Renommer: the field in place of the title, Enter keeps the name
        let id = app.claude.id;
        app.claude.wish = Some("corrige la migration".into());
        let rename_id = egui::Id::unique("claude_rename");
        ctx.data_mut(|d| {
            d.insert_temp(rename_id, id);
            d.insert_temp(rename_id.with("text"), String::new());
        });
        frame(&app, Vec::new());
        frame(&app, vec![egui::Event::Text("Migration v18".into())]);
        let enter = egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
        let (act, _) = frame(&app, vec![enter]);
        let Some(ListAct::Rename(rid, name)) = act else { panic!("renamed") };
        assert_eq!((rid, name.as_str()), (id, "Migration v18"));
        app.claude_list_act(ListAct::Rename(id, name), hub);
        assert_eq!(conv_title(&app.claude), "Migration v18");
        assert_eq!(app.claude_saved.first().map(|s| s.title.as_str()), Some("Migration v18"));
        // empty: its first message again
        app.claude_list_act(ListAct::Rename(id, String::new()), hub);
        assert_eq!(conv_title(&app.claude), "corrige la migration");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod glyph_tests {
    use eframe::egui;

    /// The symbols of the list are in the fonts built into Florm (a missing one shows as a box).
    #[test]
    fn symbols_of_the_list_exist() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::app::font_definitions());
        let _ = crate::run_ui(&ctx, Default::default(), |_| {});
        let id = egui::FontId::proportional(13.0);
        let missing: Vec<char> = "⟳❓✔·⇉+⇱×📄👤✏⇄■▶⚠💤↶🌿▸▾".chars().filter(|c| !ctx.fonts_mut(|f| f.has_glyphs(&id, &c.to_string()))).collect();
        assert!(missing.is_empty(), "{missing:?}");
    }
}

