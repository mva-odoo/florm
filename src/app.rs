use crate::commands::{self, Cmd};
use crate::config::{self, Settings};
use crate::document::{self, Document, Edit, EditKind, Sel};
use crate::editor_view::{self, editor_id};
use crate::fuzzy;
use crate::git;
use crate::highlight::{self, Highlighting};
use crate::history;
use crate::icons;
use crate::jobs::{JobResult, Jobs};
use crate::keymap::{self, Combo, Keymap, Seq, UNBOUND};
use crate::lint::{self, Severity};
use crate::logo;
use crate::lsp;
use crate::project::{self, Project, Session, SessionFile, UiState};
use crate::search::{self, FileHits};
use crate::sidebar::{self, Node, TreeAction};
use crate::symbols;
use crate::terminal::Terminal;
use eframe::egui::{self, text::LayoutJob, Align2, Color32, Event, Key, RichText, Sense, TextFormat};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

mod git_view;
pub(crate) mod profile;
mod ai_review;
mod ai_complete;
mod inline_ai;
mod vim_keys;
mod hints;
mod mermaid;
mod repo_init;
mod md;
mod quick_fix;
mod pulls;
mod view_tabs;
mod install_guide;
mod test_runs;
mod conflicts;
mod pr_claude;
mod pr_links;
mod claude_ui;
mod md_toolbar;
mod theme_edit;
mod template_edit;
mod explain;
mod trust;
mod panes;
mod compare;
mod lsp_client;
mod debugger;
mod packs_ui;
mod blame_popup;
mod extensions;
pub(crate) use debugger::DebugStart;
pub(crate) use blame_popup::CommitInfo;
mod maximize;
mod navigation;
mod projects;
mod search_panel;
mod save_lint;
mod settings;
mod git_actions;
mod job_results;
mod input;
mod find;
mod overlay;
mod panels;
mod disk_watch;
mod prefs;
mod title_bar;

/// Where the opener of links leaves its refusal, for the status bar.
const LINK_ERROR: &str = "florm_link_error";
/// Where it leaves the files clicked in a text (`md::FILE_LINK`), for the editor.
const FILE_LINKS: &str = "florm_file_links";

/// The links clicked anywhere (pull requests, READMEs, the terminal…) opened by Florm itself at
/// the end of each pass, before eframe would give them to the system as they are: only http(s)
/// addresses go to the browser (`os::open_url`).
fn install_link_opener(ctx: &egui::Context) {
    ctx.on_end_pass(
        "florm_links",
        std::sync::Arc::new(|ui: &mut egui::Ui| {
            let ctx = ui.ctx();
            let mut urls = Vec::new();
            ctx.output_mut(|o| {
                o.commands.retain(|c| match c {
                    egui::OutputCommand::OpenUrl(u) => {
                        urls.push(u.url.clone());
                        false
                    }
                    _ => true,
                })
            });
            for url in urls {
                // a file named in a text (Claude's answers): opened in the editor, next pass
                if let Some(f) = url.strip_prefix(md::FILE_LINK) {
                    let f = f.to_string();
                    ctx.data_mut(|d| d.get_temp_mut_or_default::<Vec<String>>(egui::Id::unique(FILE_LINKS)).push(f));
                    ctx.request_repaint();
                    continue;
                }
                if let Err(e) = crate::os::open_url(&url) {
                    ctx.data_mut(|d| d.insert_temp(egui::Id::unique(LINK_ERROR), e));
                    ctx.request_repaint();
                }
            }
        }),
    );
}

/// The same colors whatever egui thinks the system theme is.
/// The central part of a view (Git, pull requests, preferences…) on the editor's background, as in
/// Zed: its bars and side lists stay on the panels' surface.
pub(crate) fn work_panel(ui: &egui::Ui) -> egui::CentralPanel {
    egui::CentralPanel::default().frame(egui::Frame::central_panel(ui.style()).fill(ui.visuals().extreme_bg_color))
}

/// The frame of a side or top panel inside a view of the workspace: on the editor's background.
pub(crate) fn work_side(ui: &egui::Ui) -> egui::Frame {
    egui::Frame::side_top_panel(ui.style()).fill(ui.visuals().extreme_bg_color)
}

fn apply_visuals(ctx: &egui::Context, v: egui::Visuals) {
    ctx.set_visuals_of(egui::Theme::Dark, v.clone());
    ctx.set_visuals_of(egui::Theme::Light, v);
}

/// IBM Plex, Zed's fonts (assets/fonts, SIL Open Font License): Sans for the interface, Mono for
/// the code; then egui's fonts, and Hack as a fallback for the interface text (the arrows and
/// triangles → ↑ ▾ ● … that Plex Sans lacks).
/// The screen has fewer than 1.5 pixels per point (a 1080p laptop at 100 %, unlike a Retina Mac):
/// the text is drawn with the « Text » weight of IBM Plex, a little fuller. With 4 times fewer
/// pixels per letter, the regular weight looks thin and grey next to the same text on a Mac.
pub static LOW_DENSITY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn font_definitions() -> egui::FontDefinitions {
    let mut fonts = egui::FontDefinitions::default();
    let low = LOW_DENSITY.load(std::sync::atomic::Ordering::Relaxed);
    let (sans, mono): (&'static [u8], &'static [u8]) = if low {
        (include_bytes!("../assets/fonts/IBMPlexSans-Text.ttf"), include_bytes!("../assets/fonts/IBMPlexMono-Text.ttf"))
    } else {
        (include_bytes!("../assets/fonts/IBMPlexSans-Regular.ttf"), include_bytes!("../assets/fonts/IBMPlexMono-Regular.ttf"))
    };
    for (name, bytes, family) in [("plex_sans", sans, egui::FontFamily::Proportional), ("plex_mono", mono, egui::FontFamily::Monospace)] {
        // the interface's letters on whole pixels (as the code's, whose letters all have the same
        // width): at sub-pixel places they looked blurred beside the editor (the tree, the tabs)
        let tweak = egui::FontTweak { subpixel_binning: Some(family == egui::FontFamily::Monospace), ..Default::default() };
        fonts.font_data.insert(name.into(), std::sync::Arc::new(egui::FontData::from_static(bytes).tweak(tweak)));
        fonts.families.entry(family).or_default().insert(0, name.into());
    }
    fonts.families.entry(egui::FontFamily::Proportional).or_default().push("Hack".to_owned());
    // line icons (Lucide's, scripts/make-icon-font.py) at the code points of the symbols the
    // interface writes (✔ ⚠ ⟳ ✏ 🔍 …): first, so that they replace those symbols in the
    // interface; not in the code nor the terminal (monospace), which keep their own characters
    let icons = egui::FontData::from_static(include_bytes!("../assets/fonts/FlormIcons.ttf"));
    fonts.font_data.insert("florm_icons".into(), std::sync::Arc::new(icons));
    fonts.families.entry(egui::FontFamily::Proportional).or_default().insert(0, "florm_icons".into());
    fonts
}

fn err() -> Color32 {
    highlight::red()
}

fn warn() -> Color32 {
    highlight::yellow()
}

fn ok() -> Color32 {
    highlight::green()
}

/// Text color readable on a filled button (accent, status color): dark on light fills, white on dark ones.
fn text_on(fill: Color32) -> Color32 {
    let l = 0.2126 * fill.r() as f32 + 0.7152 * fill.g() as f32 + 0.0722 * fill.b() as f32;
    if l > 150.0 {
        Color32::from_rgb(0x14, 0x18, 0x20)
    } else {
        Color32::WHITE
    }
}

const MIN_FRAME: Duration = Duration::from_millis(8);
/// Between two images while the window is not in front (behind another window, in the background):
/// nothing moves on screen that anyone looks at, and the processor rests.
const BACKGROUND_FRAME: Duration = Duration::from_millis(250);

/// Loading spinner like egui's, which repaints the whole window at every frame (hundreds per
/// second without vsync): this one asks for the next frame at ~30 per second.
fn spinner(ui: &mut egui::Ui) -> egui::Response {
    spinner_sized(ui, ui.style().spacing.interact_size.y)
}

fn spinner_sized(ui: &mut egui::Ui, size: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    if ui.is_rect_visible(rect) {
        ui.ctx().request_repaint_after(Duration::from_millis(33));
        let radius = rect.height() / 2.0 - 2.0;
        let time = ui.input(|i| i.time);
        let start = time * std::f64::consts::TAU;
        let end = start + 240f64.to_radians() * time.sin();
        let points: Vec<egui::Pos2> = (0..20)
            .map(|i| {
                let (sin, cos) = egui::emath::lerp(start..=end, i as f64 / 20.0).sin_cos();
                rect.center() + radius * egui::vec2(cos as f32, sin as f32)
            })
            .collect();
        ui.painter().add(egui::Shape::line(points, egui::Stroke::new(3.0_f32, ui.visuals().strong_text_color())));
    }
    resp
}

/// Main action button, filled with `fill` (the theme accent, or a status color).
/// Field of a replacement: Maj+Entrée puts a line break in it (Entrée stays for the action).
fn replace_field<'t>(text: &'t mut String, hint: &str) -> egui::TextEdit<'t> {
    egui::TextEdit::multiline(text)
        .desired_rows(1)
        .return_key(egui::KeyboardShortcut::new(egui::Modifiers::SHIFT, Key::Enter))
        .hint_text(hint)
        .font(egui::TextStyle::Monospace)
}

fn replace_tip() -> &'static str {
    t!("Maj+Entrée : retour à la ligne dans le remplacement.\nEn mode regex (.*) : \\n retour à la ligne, \\t tabulation, \\\\ barre oblique inverse, $1 groupe.\nEx. : chercher \\\\n (regex), remplacer par \\n, pour changer les « \\n » écrits en vrais retours à la ligne.", "Shift+Enter: new line in the replacement.\nIn regex mode (.*): \\n new line, \\t tab, \\\\ backslash, $1 group.\nE.g.: find \\\\n (regex), replace with \\n, to turn written “\\n” into real new lines.")
}

const MODAL_BACKDROP: &str = "modal_backdrop";

/// Behind a dialog: the rest of Florm darkened, and its clicks ignored until the dialog is closed
/// (drawn between the panels and the windows). Without it a dialog looked like part of the view.
fn modal_backdrop(ctx: &egui::Context) {
    let screen = ctx.content_rect();
    // on the panels' layer, above them (an area shown goes on top of its order), below the windows
    egui::Area::new(egui::Id::unique(MODAL_BACKDROP)).order(egui::Order::Background).fixed_pos(screen.min).show(ctx, |ui| {
        let (rect, _) = ui.allocate_exact_size(screen.size(), egui::Sense::click_and_drag());
        let dark = if ui.visuals().dark_mode { 120 } else { 70 };
        ui.painter().rect_filled(rect, 0.0, Color32::from_black_alpha(dark));
    });
}

fn filled_button(text: impl Into<String>, fill: Color32) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.into()).color(text_on(fill)).strong()).fill(fill)
}

pub(crate) const TAB_STRIP_H: f32 = 34.0;

#[derive(PartialEq, Clone, Copy, Debug)]
enum BottomTab {
    Problems,
    Terminal,
    Output,
    Debug,
    /// A screen of an extension (its key in `ExtUi::views`).
    Ext(u64),
}

impl BottomTab {
    /// The view of `key` (settings, session).
    fn from_key(k: &str) -> Option<BottomTab> {
        Self::ALL.iter().map(|a| a.0).find(|b| b.key() == k)
    }

    /// The views of the bottom panel, in the order of its ▾ menu.
    /// The search is a page of its own (an editor tab), not here.
    const ALL: [(BottomTab, icons::ViewIcon, &'static str); 4] = [
        (BottomTab::Terminal, icons::ViewIcon::Terminal, "Terminal"),
        (BottomTab::Debug, icons::ViewIcon::Debug, "Débogueur"),
        (BottomTab::Problems, icons::ViewIcon::Problems, "Problèmes"),
        (BottomTab::Output, icons::ViewIcon::Output, "Sortie"),
    ];

    /// The views offered: those of the parts turned on.
    fn shown() -> impl Iterator<Item = (BottomTab, icons::ViewIcon, &'static str)> {
        Self::ALL.into_iter().map(|(t, i, l)| {
            let l = match l {
                "Problèmes" => t!(l, "Problems"),
                "Sortie" => t!(l, "Output"),
                "Débogueur" => t!(l, "Debugger"),
                _ => l,
            };
            (t, i, l)
        })
    }

    /// Its name in the settings (`views_in_tab`) and the session.
    fn key(self) -> String {
        format!("{self:?}").to_lowercase()
    }

    /// The command that opens it, for the shortcut shown in the ▾ menu of the bottom panel.
    fn cmd(self) -> Cmd {
        match self {
            BottomTab::Problems => Cmd::ShowProblems,
            BottomTab::Terminal => Cmd::ToggleTerminal,
            BottomTab::Output => Cmd::ShowOutput,
            BottomTab::Debug => Cmd::DebugShow,
            BottomTab::Ext(_) => Cmd::TogglePanel,
        }
    }
}

#[derive(Clone)]
enum Prompt {
    OpenFolder,
    OpenFile,
    SaveAs,
    NewFile(PathBuf),
    NewFolder(PathBuf),
    Rename(PathBuf),
    RenameProject(PathBuf),
    BranchAt(String),
    NewBranch,
    /// New name of a local branch; its upstream ("origin/x") is renamed too.
    RenameBranch { old: String, upstream: String },
    /// Tag on a commit.
    TagAt(String),
    /// "name url" of a new remote.
    AddRemote,
    /// "url [folder]" of a new submodule.
    AddSubmodule,
    /// A text asked by an extension (its title).
    ExtInput(String),
    /// What to look for in the history.
    HistorySearch(git::SearchKind),
    /// New name of the symbol under the cursor (LSP rename).
    RenameSymbol,
    /// Trigger of a new template, with its body (the selection) and the extension of the file.
    NewTemplate { body: String, ext: String },
    /// The other file (or folder) to compare the active file with.
    CompareWith,
    /// The test command to run (`pytest …`, `cargo test …`…), as a draft.
    TestTags(String),
    /// The command line of Vim (`:w`, `:q`, `:%s/a/b/g`…), without its « : ».
    VimCommand,
    /// The condition of the breakpoint of line `1` of document `0` (empty: a plain breakpoint).
    BreakpointCondition(u64, usize),
}

use git::BranchPick;

#[derive(Clone)]
enum Mode {
    Commands,
    Files,
    GotoLine,
    Syntax,
    Themes,
    Branches(BranchPick),
    Projects,
    Symbols,
    /// Templates to insert at the cursor.
    Templates,
    /// Several definitions of a word: choose one.
    Definitions(String),
    /// Where a symbol is used (language server).
    References(String),
    /// The calls of a function (its title: who calls it, or what it calls).
    Calls(String),
    Bookmarks,
    Prompt(Prompt),
    /// A list shown for an extension (its title).
    ExtPick(String),
}

#[derive(Clone)]
enum Action {
    Cmd(Cmd),
    /// Open entry n of `App::file_index` (go to file: no full path kept per entry, there may be a million).
    OpenIndexed(usize),
    Syntax(String),
    Theme(String),
    Branch(git::Branch, BranchPick),
    Project(PathBuf),
    /// Go to a line of the current file (symbol list).
    Line(usize),
    /// Open a file at a line (definitions).
    Location(PathBuf, usize),
    /// Insert template n (index in `App::templates`).
    Template(usize),
    /// Open a view where it lives (`#` in the palette).
    View(BottomTab),
    /// Show a terminal of the bottom panel (`#` in the palette).
    Terminal(u64),
    /// Show a Claude conversation (its id), where it is (`#` in the palette).
    Conversation(u64),
    /// Run command (id) of extension n.
    Ext(usize, String),
    /// Entry n of a list shown for an extension.
    ExtPick(usize),
}

struct Item {
    label: String,
    detail: String,
    action: Action,
}

/// The entries of an overlay: a list made for it, or the files of the project (go to file reads
/// them where they are kept, without one entry per file).
#[derive(Clone)]
enum Items {
    List(Arc<[Item]>),
    Files(Arc<crate::filelist::FileList>),
}

impl Items {
    fn len(&self) -> usize {
        match self {
            Items::List(l) => l.len(),
            Items::Files(f) => f.len(),
        }
    }

    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn label(&self, i: usize) -> &str {
        match self {
            Items::List(l) => &l[i].label,
            Items::Files(f) => f.get(i).unwrap_or(""),
        }
    }

    fn detail(&self, i: usize) -> &str {
        match self {
            Items::List(l) => &l[i].detail,
            Items::Files(_) => "",
        }
    }

    fn action(&self, i: usize) -> Action {
        match self {
            Items::List(l) => l[i].action.clone(),
            Items::Files(_) => Action::OpenIndexed(i),
        }
    }
}

impl From<Vec<Item>> for Items {
    fn from(v: Vec<Item>) -> Self {
        Items::List(v.into())
    }
}

impl FromIterator<Item> for Items {
    fn from_iter<I: IntoIterator<Item = Item>>(it: I) -> Self {
        Items::List(it.into_iter().collect())
    }
}

struct Overlay {
    mode: Mode,
    query: String,
    selected: usize,
    focus: bool,
    /// Shared: go to file reuses the list of the whole project (up to a million files).
    items: Items,
    filtered: Vec<usize>,
    last_query: Option<String>,
    /// Added to the score of some items (go to file: the recent files), empty for the other lists.
    boost: HashMap<usize, i32>,
    /// Every item matching `.0` (not only the shown ones): a longer query only filters these.
    matched: Option<(String, Arc<Vec<usize>>)>,
    /// Number of the last query scored in the background (big lists): an older job stops, an
    /// older result is ignored.
    gen: Arc<AtomicU64>,
    /// A query is being scored in the background: the results shown are the previous ones.
    pending: bool,
    /// Path prompts: entries of the folder being typed, for the query they were listed for.
    paths: Option<(String, Vec<(String, bool)>)>,
}

/// Completion of a path typed in a prompt, like Tab in a shell: the entries of the folder being
/// typed that start with the last component, and the input completed as far as they agree
/// (with a separator after a single folder). `base` resolves relative paths.
fn complete_path(input: &str, base: &Path, dirs_only: bool) -> (String, Vec<(String, bool)>) {
    let cut = input.rfind(['/', '\\']).map_or(0, |i| i + 1);
    let (dir_part, prefix) = input.split_at(cut);
    let dir = match dir_part.strip_prefix("~/") {
        Some(rest) => config::home().join(rest),
        None if dir_part == "~" => config::home(),
        None if dir_part.is_empty() => base.to_path_buf(),
        None if Path::new(dir_part).is_absolute() => PathBuf::from(dir_part),
        None => base.join(dir_part),
    };
    let entries: Vec<(String, bool)> = std::fs::read_dir(&dir)
        .map(|rd| rd.flatten().map(|e| (e.file_name().to_string_lossy().into_owned(), e.path().is_dir())).collect())
        .unwrap_or_default();
    let pick = |exact: bool| -> Vec<(String, bool)> {
        let lower = prefix.to_lowercase();
        entries
            .iter()
            .filter(|(n, d)| (!dirs_only || *d) && if exact { n.starts_with(prefix) } else { n.to_lowercase().starts_with(&lower) })
            // hidden entries only when asked for with a dot
            .filter(|(n, _)| !n.starts_with('.') || prefix.starts_with('.'))
            .cloned()
            .collect()
    };
    let mut found = pick(true);
    if found.is_empty() {
        found = pick(false);
    }
    found.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase())));
    let completed = match found.as_slice() {
        [] => input.to_string(),
        [(n, true)] => format!("{dir_part}{n}{}", std::path::MAIN_SEPARATOR),
        [(n, false)] => format!("{dir_part}{n}"),
        many => {
            let first = &many[0].0;
            let mut len = first.len();
            for (n, _) in &many[1..] {
                len = first.char_indices().zip(n.chars()).take_while(|((_, a), b)| a == b).last().map_or(0, |((i, a), _)| i + a.len_utf8()).min(len);
            }
            if len >= prefix.len() { format!("{dir_part}{}", &first[..len]) } else { input.to_string() }
        }
    };
    (completed, found)
}

fn recent_cmds_path() -> PathBuf {
    config::config_dir().join("recent_commands")
}

/// Ids of the commands run from the palette lately (one per line), the unknown ones left out.
fn load_recent_cmds() -> Vec<&'static str> {
    let text = std::fs::read_to_string(recent_cmds_path()).unwrap_or_default();
    text.lines().filter_map(|l| commands::ALL.iter().find(|(id, ..)| *id == l.trim()).map(|(id, ..)| *id)).take(20).collect()
}

/// Message of the status bar.
#[derive(Clone)]
struct StatusMsg {
    text: String,
    at: Instant,
    error: bool,
}

impl StatusMsg {
    /// Still shown in the status bar: an error stays longer.
    fn shown(&self) -> bool {
        self.at.elapsed() < Duration::from_secs(if self.error { 15 } else { 6 })
    }
}

enum Confirm {
    CloseTab(u64),
    Quit,
    /// Quitting with everything saved, `confirm_quit` on.
    QuitAsk,
    /// Closing Florm while Claude works in this many conversations.
    QuitClaude(usize),
    /// A conversation where Claude works closed from the list: (its id, the Claude tab).
    CloseClaude(u64, u64),
    Delete(PathBuf),
    SwitchProject(PathBuf),
    ReplaceInFiles,
    /// Irreversible change requested from a diff (discarding uncommitted changes).
    DiffOp { msg: String, label: String, op: DiffOp },
    /// Deleting a stash: (its commit, what it is).
    DropStash(String, String),
    /// Saving a document whose file was changed by another program meanwhile.
    Overwrite(u64),
    /// git commands that lose something or rewrite what was pushed: run one after the other
    /// when confirmed; `alt`: a second choice (its button and its commands).
    /// `at`: the repository the commands run in (None: the selected one).
    Git { title: String, msg: String, yes: String, label: String, cmds: Vec<Vec<String>>, alt: Option<(String, Vec<Vec<String>>)>, at: Option<PathBuf> },
    /// `gh` commands on pull request `n` that cannot be undone (merge, close, delete a comment).
    Gh { title: String, msg: String, yes: String, label: String, repo: PathBuf, cmds: Vec<Vec<String>>, n: u64 },
}

/// Change to the files or the index requested from a diff.
enum DiffOp {
    /// `git apply <flags> --recount -` with this patch.
    Apply { patch: String, flags: Vec<&'static str> },
    Git(Vec<String>),
    Delete(PathBuf),
}

/// What a diff shows: unstaged changes, staged changes, or a commit.
#[derive(Clone, Copy, PartialEq)]
enum DiffSource {
    Worktree,
    Index,
    Commit,
    /// Difference between two commits: read only.
    Compare,
}

#[derive(Default)]
struct FindState {
    open: bool,
    replace_mode: bool,
    query: String,
    replacement: String,
    case: bool,
    regex: bool,
    whole: bool,
    matches: Vec<(usize, usize)>,
    key: Option<(u64, u64, String, bool, bool, bool, Option<(usize, usize)>)>,
    /// The text the positions of `matches` are in.
    last_text: Option<ropey::Rope>,
    /// `matches` are complete for the text of `key` (not waiting for the background).
    searched: bool,
    /// Number of the last search sent to the background: an older answer is dropped.
    ticket: u64,
    /// The compiled search, for (query, case, regex, whole word).
    re: Option<((String, bool, bool, bool), regex::Regex)>,
    error: Option<String>,
    focus: bool,
    /// Search only inside the range selected when the option was turned on (`Document::find_scope`).
    in_sel: bool,
    /// Replace keeping the case of each match.
    preserve: bool,
}

enum FindAction {
    Incremental,
    Next,
    Prev,
    All,
    ReplaceOne,
    ReplaceAll,
}

#[derive(Default)]
struct SearchUi {
    q: search::Query,
    replacement: String,
    show_replace: bool,
    files: Vec<FileHits>,
    /// (file index, hit index or None for the file header)
    rows: Vec<(usize, Option<usize>)>,
    /// Query that produced `files` (used to replace, even if the fields were edited since).
    done: search::Query,
    /// Files scanned, duration (ms), hit limit reached.
    stats: Option<(usize, u128, bool)>,
    error: Option<String>,
    running: bool,
    gen: Arc<AtomicU64>,
    focus: bool,
    cursor: Option<(usize, usize)>,
    /// Position in the search history while browsing it with ↑ / ↓.
    hist_pos: Option<usize>,
    /// Files whose hits are folded (indices in `files`).
    collapsed: HashSet<usize>,
    /// Scroll the results so that `cursor` is visible (set when it changes, e.g. with F4).
    scroll_to_cursor: bool,
    /// Syntax colors of the result lines, computed when first shown: (file, hit) -> spans.
    colors: HashMap<(usize, usize), Vec<(Color32, std::ops::Range<usize>)>>,
    /// Syntax of each result file.
    syntaxes: HashMap<usize, String>,
}

/// Appends `text[a..b]` to `job` with the syntax colors of `spans` (byte ranges of `text`).
fn append_colored(job: &mut LayoutJob, text: &str, a: usize, b: usize, spans: &[(Color32, std::ops::Range<usize>)], font: &egui::FontId, default: Color32) {
    let mut pos = a;
    for (c, r) in spans {
        let (x, y) = (r.start.max(pos), r.end.min(b));
        if x >= y {
            continue;
        }
        if x > pos {
            job.append(&text[pos..x], 0.0, TextFormat::simple(font.clone(), default));
        }
        job.append(&text[x..y], 0.0, TextFormat::simple(font.clone(), *c));
        pos = y;
    }
    if pos < b {
        job.append(&text[pos..b], 0.0, TextFormat::simple(font.clone(), default));
    }
}

/// Something clicked in the search results, applied once the panel is drawn.
enum SearchAct {
    Open(usize, usize),
    Fold(usize),
    Dismiss(usize, Option<usize>),
    Replace(usize, Option<usize>),
    ReplaceAll,
    Reveal(usize),
    Copy(String),
}

impl SearchUi {
    fn rebuild_rows(&mut self) {
        let collapsed = &self.collapsed;
        self.rows = self
            .files
            .iter()
            .enumerate()
            .flat_map(|(fi, f)| {
                let n = if collapsed.contains(&fi) { 0 } else { f.hits.len() };
                std::iter::once((fi, None)).chain((0..n).map(move |h| (fi, Some(h))))
            })
            .collect();
    }

    fn hit_count(&self) -> usize {
        self.files.iter().map(|f| f.hits.len()).sum()
    }

    /// Removes a hit (or a whole file with `hit == None`) from the results: it will not be replaced.
    fn dismiss(&mut self, fi: usize, hit: Option<usize>) {
        let Some(f) = self.files.get_mut(fi) else { return };
        let drop_file = match hit {
            Some(h) if h < f.hits.len() => {
                f.hits.remove(h);
                f.partial = true;
                f.hits.is_empty()
            }
            Some(_) => false,
            None => true,
        };
        if drop_file {
            self.files.remove(fi);
            self.collapsed = self.collapsed.iter().filter(|&&c| c != fi).map(|&c| if c > fi { c - 1 } else { c }).collect();
        }
        self.cursor = None;
        self.colors.clear();
        self.syntaxes.clear();
        self.rebuild_rows();
    }
}

/// Commits loaded in the Git view; up to `HISTORY_MAX` to find an older one asked for.
const HISTORY_LIMIT: usize = 3000;
const HISTORY_MAX: usize = 100_000;

#[derive(Default)]
struct HistoryUi {
    /// Number of the last load: results of older ones are dropped.
    gen: u64,
    /// Commits loaded (0: the default); raised to find a commit asked for that is older.
    limit: usize,
    /// Scroll the commit list to the selected commit at the next frame.
    scroll_to_sel: bool,
    /// `select_hash` was asked for ("voir dans le graphe"): more commits are loaded to find it.
    seek: bool,
    repo: Option<PathBuf>,
    graph: Option<history::Graph>,
    error: Option<String>,
    loading: bool,
    all: bool,
    filter: String,
    /// The commits whose changes add or take away a text (`git log -S`): (the text, their hashes),
    /// shown with the filter while it is that text; being looked for.
    content: Option<(String, Arc<HashSet<String>>)>,
    content_loading: bool,
    selected: Option<usize>,
    details: Option<history::Details>,
    /// Diff shown under the commit list.
    diff: Option<HistoryDiff>,
    diff_loading: bool,
    /// Commit to select once the graph is loaded ("voir dans le graphe").
    select_hash: Option<String>,
    /// Message shown above the graph (e.g. why a split was refused).
    notice: Option<(String, Color32)>,
    /// Staged (true) / unstaged (false) changes selected instead of a commit.
    wip_sel: Option<bool>,
    /// Comparison shown instead of a commit: (from, to, title).
    compare: Option<(String, String, String)>,
    /// Interactive rebase being prepared.
    rebase: Option<RebaseUi>,
    /// Folded files of the diff (index of their "diff --git" line).
    collapsed: HashSet<usize>,
    /// Scroll the diff to a file / by a page at the next frame (arrow keys, file list).
    jump: Option<history::FileJump>,
    /// File to scroll to once the diff is loaded (a file clicked in the Git panel).
    jump_path: Option<String>,
    /// The commits matching `filter`, and for which filter, load, length and list of commits.
    filtered: Option<((String, u64, usize, usize, usize), Arc<Vec<usize>>)>,
}

/// A place in a document, for the cursor history (Alt+- / Alt++).
#[derive(Clone)]
struct NavPos {
    uid: u64,
    path: Option<PathBuf>,
    pos: usize,
}

/// Suggestions of the language server, filtered while typing.
struct CompletionUi {
    uid: u64,
    /// Start of the word being completed.
    start: usize,
    items: Vec<lsp::CompletionItem>,
    /// Indices in `items` matching the typed word, best first.
    shown: Vec<usize>,
    selected: usize,
    #[allow(dead_code)]
    incomplete: bool,
    client: usize,
}

/// What a pending LSP request was for.
enum LspReq {
    Completion { uid: u64, start: usize },
    /// The word is searched in the project index when the server finds nothing.
    Definition { word: String },
    Rename { name: String },
    /// Tooltip of the symbol at `range` in document `uid`.
    Hover { uid: u64, range: (usize, usize) },
    /// The parameters of the call being typed in document `uid`, on line `line`.
    Signature { uid: u64, line: usize },
    References { word: String },
    /// The inlay hints of document `uid` at `version`.
    InlayHints { uid: u64, version: u64 },
    /// The semantic tokens of document `uid` at `version`.
    SemanticTokens { uid: u64, version: u64 },
    /// The code lenses of document `uid` at `version`.
    CodeLens { uid: u64, version: u64 },
    /// One of them completed (codeLens/resolve): the lens at char `pos`.
    LensResolve { uid: u64, version: u64, pos: usize },
    /// The function under the cursor for its calls (`incoming`: who calls it), `word` its name.
    CallPrepare { word: String, incoming: bool },
    /// The calls of it.
    Calls { word: String, incoming: bool },
    /// The edits of the imports for the renaming `token` (workspace/willRenameFiles).
    WillRename { token: u64 },
    /// Code actions for the corrections of document `uid`.
    CodeActions { uid: u64 },
    /// A code action sent without its edit, completed by the server.
    ResolveAction,
    /// workspace/executeCommand: its edit comes as a workspace/applyEdit.
    Command,
    /// The whole document `uid` formatted by the server (its text edits, at `version`).
    Format { uid: u64, version: u64, then_save: bool },
}

/// Interactive rebase prepared in the graph (see rebase.rs).
struct RebaseUi {
    from: String,
    steps: Vec<crate::rebase::Step>,
}

/// A list of commits with the diff of the chosen one: history of a line or of a file, search in
/// the history, reflog.
struct LineHistoryUi {
    title: String,
    /// What was looked for (the lines and their file), above the lists.
    what: String,
    repo: PathBuf,
    loading: bool,
    error: Option<String>,
    commits: Vec<git::LineCommit>,
    /// Parsed diffs; None: read when the commit is chosen (`git show`).
    diffs: Vec<Option<Vec<history::DiffLine>>>,
    selected: usize,
    /// The reflog: its entries can bring a lost commit back.
    reflog: bool,
}

struct HistoryDiff {
    hash: String,
    path: Option<String>,
    text: String,
    lines: Vec<history::DiffLine>,
    /// Files of the diff, in order.
    files: Vec<history::DiffFile>,
}

/// `git status` of the repositories, one run at a time (`git_refresh`).
#[derive(Default)]
struct GitScan {
    /// A run is going on since then (one that would never end is forgotten after a minute).
    running: Option<Instant>,
    /// Asked meanwhile: run again once it is done (None: every repository).
    again: Option<Option<HashSet<PathBuf>>>,
    /// The last status of each repository.
    statuses: HashMap<PathBuf, Result<git::Status, String>>,
    /// `git remote -v` of each repository, and the dates of its git files it was read at.
    remotes: HashMap<PathBuf, (Vec<Option<std::time::SystemTime>>, String)>,
}

#[derive(Default)]
struct GitUi {
    /// Shared: the Git view reads it at every frame without copying it.
    status: Option<Arc<git::Status>>,
    scan: GitScan,
    /// Claude is writing the commit message.
    suggesting: bool,
    error: Option<String>,
    commit_msg: String,
    /// The message of the commit running: cleared from the box once it is done (a hook that
    /// refuses it, nothing to commit: it stays, not typed again).
    committing: Option<String>,
    /// The commit replaces the last one (`--amend`).
    amend: bool,
    busy: usize,
    /// Last failed git command (label, message): shown until dismissed or a later command succeeds.
    op_error: Option<(String, String)>,
    focus_commit: bool,
    /// AI review of the changes not committed yet.
    ai: ai_review::AiReview,
    /// Stashes of the repository (read when the Stash menu opens and after each stash command).
    stashes: Vec<git::Stash>,
    /// Message of the next stash, and whether the untracked files stay out of it.
    stash_msg: String,
    stash_tracked_only: bool,
    /// The stash panel is open (opened from ⋯, below the bar; the stashes are read when it opens).
    stash_shown: bool,
    /// Remotes of the selected repository (name, URL), read with its status.
    remotes: Vec<(String, String)>,
    /// absolute path -> status letter (directories inherit from their files)
    map: HashMap<PathBuf, char>,
    /// absolute path of a changed file -> lines added, removed (staged and not)
    lines: HashMap<PathBuf, (u32, u32)>,
}

/// Cursor history (back / forward between places).
#[derive(Default)]
struct NavState {
    /// Cursor history: previous / next places, and the place seen at the last frame.
    back: Vec<NavPos>,
    fwd: Vec<NavPos>,
    last: Option<(NavPos, usize)>,
    /// The cursor moved because of Alt+- / Alt++: do not record it.
    jumping: bool,
}

/// Indexes of the project: its files (go to file) and its symbols.
#[derive(Default)]
struct Indexes {
    /// Files of the project, relative and sorted (recent files are found by binary search);
    /// shared with the job that lists them again, which compares without the interface.
    files: Arc<crate::filelist::FileList>,
    /// When the file list was last asked for (Ctrl+P rebuilds it, at most every few seconds).
    files_at: Option<Instant>,
    /// Project symbols (go to definition / completion without a language server).
    symbols: Option<crate::index::Index>,
    /// The project index is being built for this folder.
    symbols_for: Option<PathBuf>,
    /// Files of the project opened lately, most recent first (go to file puts them first).
    recent: Vec<PathBuf>,
}

/// Language servers and what is waiting for them.
#[derive(Default)]
struct LspUi {
    manager: lsp::Manager,
    requests: HashMap<(usize, i64), LspReq>,
    completion: Option<CompletionUi>,
    /// Ask the server for suggestions at this moment (debounce while typing).
    complete_at: Option<Instant>,
    /// Why a language has no server (status bar).
    notes: HashMap<String, String>,
    /// Hovered symbol whose tooltip was asked to the server (document uid, range).
    hover_pending: Option<(u64, (usize, usize))>,
    /// The signature of the call being typed: (document uid, line, label, range of the
    /// parameter in it, documentation), shown above the cursor.
    signature: Option<(u64, usize, String, Option<(usize, usize)>, String)>,
    /// The diagnostics of the server for each document (uid), as it sent them: given back to it
    /// with a request of code actions (its fixes need their range, code and data).
    raw_diagnostics: HashMap<u64, Vec<serde_json::Value>>,
    /// The words of each document (uid) for the suggestions without a server: (version, when
    /// read, words).
    words: HashMap<u64, (u64, Instant, Vec<String>)>,
    /// Files being renamed (or moved), waiting for the servers to say which imports change.
    renames: Vec<RenameOp>,
    next_rename: u64,
}

/// A renaming waiting for the edits of the language servers (at most `RENAME_WAIT`).
struct RenameOp {
    token: u64,
    old: PathBuf,
    new: PathBuf,
    /// Servers that have not answered yet.
    waiting: usize,
    edits: Vec<serde_json::Value>,
    at: Instant,
}

pub struct App {
    settings: Settings,
    hl: Highlighting,
    docs: Vec<Document>,
    active: usize,
    uid_counter: u64,
    root: Option<PathBuf>,
    /// Selected repository (git panel, history, status bar).
    repo: Option<PathBuf>,
    /// All repositories found in the opened folder.
    repos: Vec<PathBuf>,
    history: HistoryUi,
    last_active_path: Option<PathBuf>,
    tree: Option<Node>,
    show_sidebar: bool,
    /// The diff of a changed file shown at the right of Claude, in place of their list.
    claude_diff: Option<claude_ui::FileDiff>,
    /// The last tab of the editor shown (not a view): where « Fichiers » goes back.
    last_file_tab: Option<u64>,
    /// Distraction-free mode: full screen, only the text, centered (Ctrl+K Z).
    zen: bool,
    /// Keyboard macros: the one being recorded, the last one.
    macros: MacroState,
    /// Auto-save: Florm had the focus at the last frame, and the document shown then.
    auto_save_seen: (bool, u64),
    /// The document whose repository was last followed (`follow_file_repo`).
    repo_followed: u64,
    bottom: Option<BottomTab>,
    /// The exclusions of the settings for the open folder (excluded folders are dimmed in the tree).
    tree_ex: Option<(PathBuf, Vec<String>, crate::walk::Exclusions)>,
    /// Tab of the bottom panel shown last: the panel button reopens it.
    last_bottom: BottomTab,
    overlay: Option<Overlay>,
    find: FindState,
    search: SearchUi,
    projects: Vec<Project>,
    last_session_save: Instant,
    /// Writes the sessions in order (`write_session`), and the number of the last one asked.
    session_saver: project::Saver,
    session_seq: u64,
    jobs: Jobs,
    git: GitUi,
    term: Terminal,
    /// Terminal the installation guides type their commands in (`install_guide`).
    install_term: Option<u64>,
    keymap: Keymap,
    chord: bool,
    confirm: Option<Confirm>,
    /// Commands run from the palette lately, most recent first (shown first there).
    recent_cmds: Vec<&'static str>,
    output: Vec<String>,
    status: Option<StatusMsg>,
    /// The last messages of the status bar, newest last: a message gone too fast can be read again.
    status_log: std::collections::VecDeque<StatusMsg>,
    /// Updates of Florm and the shared configuration.
    upd: UpdateState,
    /// Start of the last frame, when there is no vsync to pace the frames (Wayland).
    paced_frame: Option<Instant>,
    /// The density of the screen crossed 1.5 pixels per point (low: true), since then: the fonts
    /// follow once it stays so (a change of resolution on a Mac announces several densities).
    density_change: Option<(bool, Instant)>,
    /// The density of the screen was seen once: the first one applies at once (no flash of the
    /// other weight at startup).
    density_known: bool,
    /// Frame times in a corner, with `FLORM_PROFILE=1`.
    prof: profile::Profiler,
    pending: Vec<Cmd>,
    /// What changes on the disk without Florm: files open, repositories (checked every 2 s).
    watch: WatchState,
    /// Folders not trusted for which « Plus tard » was clicked (until Florm is closed).
    trust_later: HashSet<PathBuf>,
    /// Language packs: their tools there or not, the one being installed.
    packs: packs_ui::PacksUi,
    /// The window of a commit hovered in the blame of the gutter, and the commits' details read.
    blame_pop: Option<blame_popup::BlamePop>,
    commit_info: HashMap<String, Option<Result<blame_popup::CommitInfo, String>>>,
    /// Extensions: their processes, what they wait for.
    ext: extensions::ExtUi,
    last_line_copy: Option<String>,
    /// Closing Florm: what was confirmed, and « Fermer quand il aura fini ».
    quit: QuitState,
    closed: Vec<PathBuf>,
    last_title: String,
    visuals_dirty: bool,
    /// The tabs and the two panes of the editor (split view).
    panes: PaneState,
    /// Give the keyboard focus to the editor at the next frame (after a tab change).
    pending_focus: bool,
    md_cache: egui_commonmark::CommonMarkCache,
    /// The Markdown preview shown, cut into pieces for the version of its text.
    md_preview: Option<panes::MdPreview>,
    /// The guide shown, cut into its sections once.
    guide: Option<panes::GuideView>,
    /// AI completion while typing (see ai_complete.rs).
    ai: ai_complete::AiComplete,
    /// Inline edit with Claude (Ctrl+I).
    inline_ai: inline_ai::InlineAi,
    /// The keys of Vim (setting vim_mode).
    vim: crate::vim::Vim,
    /// The letters put on everything clickable (Alt alone), see `hints`.
    hints: hints::Hints,
    /// The window of a new git repository (right click on a folder in the tree).
    repo_init: Option<repo_init::RepoInitUi>,
    /// When the states of the conversations in a terminal were last read (Claude dans un terminal).
    claude_term_read: Option<Instant>,
    /// Corrections rapides (Ctrl+.) of the cursor, while their list is open.
    quick_fix: Option<quick_fix::QuickFix>,
    /// GitHub pull requests tab.
    pr: pulls::PrUi,
    tests: test_runs::Tests,
    /// Pull requests of branches and commits, creation of one.
    gh: pr_links::GhUi,
    /// Conversation with Claude Code and review of its changes: the one shown last.
    claude: claude_ui::ClaudeUi,
    /// The other conversations (each in its editor tab, or one in the bottom panel).
    claude_others: Vec<claude_ui::ClaudeUi>,
    /// Closing a conversation at work was confirmed (`Confirm::CloseClaude`).
    claude_close_ok: bool,
    /// The conversations kept between sessions (newest first), and whether the last one was
    /// brought back at the first showing of Claude.
    claude_saved: Vec<claude_ui::SavedMeta>,
    claude_loaded: bool,
    /// Use of the plan's quotas (5 hours, 7 days) of each Claude account (key:
    /// `App::claude_limits_key`), kept between sessions.
    claude_limits: HashMap<String, Vec<(String, f32, i64)>>,
    /// For the places without a context at hand (prompt submission).
    egui_ctx: egui::Context,
    /// The window has no system title bar: Florm draws its own (`title_bar`).
    title_bar_on: bool,
    /// File to bring into view in the tree ("afficher dans l'arborescence").
    tree_scroll: Option<PathBuf>,
    /// Keyboard cursor of the tree.
    tree_nav: sidebar::Nav,
    /// Branch / upstream (label) and remotes (tooltip) of each repository, shown on its folder in the tree.
    repo_info: HashMap<PathBuf, (String, String)>,
    /// The "go to line" prompt was opened by Alt+G: select the line(s).
    goto_select: bool,
    /// Ignore the letter of an Alt shortcut if it arrives just after it.
    drop_alt_text: Option<Instant>,
    /// A native file dialog is open (do not open a second one).
    dialog_open: bool,
    /// Blame mode: the author of the cursor line, asked as the cursor moves.
    blame: BlameState,
    line_history: Option<LineHistoryUi>,
    /// The window of the versions of a file (local history).
    local_history: Option<compare::LocalHistory>,
    /// Search history and last filters, shared by all projects.
    state: UiState,
    /// Documents with a live lint running.
    lint_inflight: HashSet<u64>,
    /// Python linter actually used for the last lint ("flake8", "ruff"… or "syntaxe").
    python_linter: Option<String>,
    prefs: PrefsUi,
    /// The conflicts: the operation stopped, the stops already shown.
    conflicts: conflicts::ConflictsUi,
    /// Templates (snippets) offered by "insérer un modèle", loaded when the list opens.
    templates: Vec<crate::templates::Template>,
    nav: NavState,
    index: Indexes,
    lsp: LspUi,
    debug: debugger::DebugUi,
}

/// Blame mode: the author of the cursor line, asked as the cursor moves.
struct BlameState {
    /// Ctrl+Shift+B: blame annotation following the cursor line.
    on: bool,
    req: Option<(u64, usize, u64)>,
    /// The line of the cursor (as `req`) and since when it is there.
    seen: Option<((u64, usize, u64), Instant)>,
    /// The blame of every line in the gutter (as in Zed), and the version asked per document.
    gutter: bool,
    lines_req: HashMap<u64, u64>,
}

/// Closing Florm: what was confirmed, and « Fermer quand il aura fini ».
struct QuitState {
    confirmed: bool,
    /// Closing while Claude works was accepted (the unsaved files may still be asked about), or
    /// Florm closes once no Claude works any more.
    claude_ok: bool,
    when_idle: bool,
}

/// Updates of Florm and the shared configuration.
struct UpdateState {
    /// Newer release of Florm, shown in the status bar until dismissed.
    found: Option<crate::update::Update>,
    /// The update is being downloaded and installed.
    installing: bool,
    /// Installed update: the program to start for the restart.
    ready: Option<PathBuf>,
    /// Program started when Florm quits ("Redémarrer" after an update).
    restart: Option<PathBuf>,
    /// The shared configuration is being synchronized / published.
    shared_busy: bool,
    /// Asked from the preferences, done once the setting is saved.
    shared_op: Option<crate::shared::Op>,
}

/// What changes on the disk without Florm: files open, repositories (checked every 2 s).
struct WatchState {
    /// What the disk thread checks (`disk_watch.rs`), and that thread started.
    input: disk_watch::SharedWatch,
    started: bool,
    /// Last `git::stamp` of each repository: a change made outside Florm (commit in a terminal…)
    /// refreshes the git panel and the gutter marks.
    git_stamps: HashMap<PathBuf, Vec<Option<std::time::SystemTime>>>,
    /// Last command run in a terminal: git and the files are checked more often for a while.
    term_enter: Option<Instant>,
    /// The window had the focus at the last frame (coming back to Florm checks the files at once).
    was_focused: bool,
}

/// The tabs and the two panes of the editor (split view).
struct PaneState {
    /// Tab last scrolled into view (to follow the active tab once).
    tab_scrolled: Option<usize>,
    /// Tab being dragged to another position.
    tab_drag: Option<usize>,
    /// The tab shown before the current one (Échap on Git or the preferences goes back to it).
    prev_tab: Option<u64>,
    /// Split editor: orientation, panel with the keyboard focus, document shown by each panel.
    split_dir: SplitDir,
    focused: u8,
    active: [Option<u64>; 2],
    drop_zones: DropZones,
}

/// Keyboard macros: the one being recorded, the last one.
struct MacroState {
    /// The macro being recorded (Ctrl+Alt+Q), and the last one recorded (Ctrl+Shift+Q plays it).
    rec: Option<Vec<input::MacroStep>>,
    last: Vec<input::MacroStep>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PrefSection {
    Appearance,
    Editor,
    Languages,
    Git,
    PullRequests,
    Claude,
    Terminal,
    Keys,
    Templates,
    Extensions,
    Advanced,
}

/// (section, French name, English name).
const PREF_SECTIONS: [(PrefSection, &str, &str); 11] = [
    (PrefSection::Appearance, "Apparence", "Appearance"),
    (PrefSection::Editor, "Éditeur", "Editor"),
    (PrefSection::Languages, "Langages", "Languages"),
    (PrefSection::Git, "Git", "Git"),
    (PrefSection::PullRequests, "Pull requests", "Pull requests"),
    (PrefSection::Claude, "Claude", "Claude"),
    (PrefSection::Terminal, "Terminal", "Terminal"),
    (PrefSection::Keys, "Raccourcis", "Shortcuts"),
    (PrefSection::Templates, "Modèles", "Templates"),
    (PrefSection::Extensions, "Extensions", "Extensions"),
    (PrefSection::Advanced, "Avancé", "Advanced"),
];

#[derive(Clone, Copy)]
struct Capture {
    cmd: Cmd,
    /// first key of a `ctrl+k` chord
    first: Option<Combo>,
}

#[derive(Clone, Copy)]
enum KeyAction {
    Capture(Cmd),
    Unbind(Cmd),
    Reset(Cmd),
    Confirm,
    Cancel,
}

struct PrefsUi {
    /// The skills of the user, read again every few seconds while shown.
    skills: Option<(Instant, Vec<crate::skills::Skill>)>,
    /// shortcut being recorded
    capture: Option<Capture>,
    /// shortcut waiting for confirmation because it is already used
    proposed: Option<(Cmd, Seq)>,
    key_action: Option<KeyAction>,
    section: PrefSection,
    filter: String,
    /// text buffers edited before being saved
    lint_args: String,
    /// Codes ignored by each linter of `lint::WITH_CODES` (comma separated).
    lint_ignore: [String; 4],
    /// The theme being made, shown live (the one chosen before stays in the settings).
    theme_draft: Option<theme_edit::ThemeDraft>,
    /// The themes with their previews and the user's own ones, for `Highlighting::generation`.
    themes: Option<(u64, Vec<(String, Option<highlight::ThemePreview>)>, HashSet<String>)>,
    /// The template being edited in Préférences → Modèles.
    template: Option<template_edit::TemplateDraft>,
    shell: String,
    /// `exclude` setting being edited (comma separated).
    exclude: String,
    /// `shared_config` setting being edited.
    shared: String,
    /// `rulers` setting being edited (comma separated columns).
    rulers: String,
    /// Fonts of the system, for the preferences (None until listed).
    font_list: Option<Vec<crate::fonts::FontInfo>>,
    font_list_loading: bool,
    /// Préférences → Claude → Comptes.
    accounts: prefs::AccountsUi,
    /// The page of a language shown in Préférences → Langages (None: all the languages).
    lang: Option<String>,
    /// Its rulers being edited: (language, comma separated columns).
    lang_rulers: Option<(String, String)>,
}

impl Default for PrefsUi {
    fn default() -> Self {
        PrefsUi { skills: None, capture: None, proposed: None, key_action: None, section: PrefSection::Appearance, filter: String::new(), lint_args: String::new(), lint_ignore: Default::default(), theme_draft: None, themes: None, template: None, shell: String::new(), exclude: String::new(), shared: String::new(), rulers: String::new(), font_list: None, font_list_loading: false, accounts: Default::default(), lang: None, lang_rulers: None }
    }
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, arg: Option<PathBuf>) -> Self {
        profile::startup_mark("fenêtre");
        Self::with_ctx(&cc.egui_ctx, arg)
    }

    /// `new` with only the egui context (the tests make an app without a window).
    fn with_ctx(egui_ctx: &egui::Context, arg: Option<PathBuf>) -> Self {
        let (settings, settings_err) = config::load();
        crate::features::set_all(settings.github, settings.claude, settings.git && crate::tools::Tool::Git.installed());
        crate::claude_account::set_default(claude_ui::default_account_dir(&settings));
        // Florm has its own palette: egui must not switch to its light / dark style with the system
        // theme (Windows), and both styles get the same settings
        egui_ctx.set_theme(egui::ThemePreference::Dark);
        egui_ctx.all_styles_mut(|s| {
            use egui::{FontId, TextStyle};
            s.spacing.item_spacing = egui::vec2(8.0, 5.0);
            s.spacing.button_padding = egui::vec2(8.0, 3.0);
            s.spacing.interact_size.y = 22.0;
            // the menus and tooltips: room around their text, and wide enough before it wraps
            // (in a monospace font a file name went past the 400 of egui)
            s.spacing.menu_margin = egui::Margin::symmetric(12, 8);
            s.spacing.menu_width = 480.0;
            s.spacing.tooltip_width = 540.0;
            s.spacing.window_margin = egui::Margin::same(12);
            s.spacing.scroll = egui::style::ScrollStyle::floating();
            // as before egui 0.34 and 0.37: no faded edges, no coasting nor rubber band after a trackpad scroll
            s.spacing.scroll.fade.strength = 0.0;
            s.spacing.scroll.kinetic = egui::style::KineticScrollStyle { decay_time: 0.0, rubber_band: false, ..Default::default() };
            s.text_styles.insert(TextStyle::Body, FontId::proportional(15.0));
            s.text_styles.insert(TextStyle::Button, FontId::proportional(15.0));
            s.text_styles.insert(TextStyle::Small, FontId::proportional(11.5));
            s.text_styles.insert(TextStyle::Heading, FontId::proportional(19.0));
            s.text_styles.insert(TextStyle::Monospace, FontId::monospace(settings.font_size));
        });
        profile::startup_mark("préférences");
        let mut hl = Highlighting::new(&settings.theme, &config::config_dir().join("themes"));
        if let Some(d) = crate::shared::sub("themes") {
            hl.add_folder(&d);
            hl.set_theme(&settings.theme);
        }
        hl.set_overrides(highlight::parse_hex(&settings.accent_color), settings.text_softness);
        hl.prepare_on_thread(egui_ctx.clone());
        history::SIDE_BY_SIDE.store(settings.diff_side_by_side, Ordering::Relaxed);
        git::set_trusted(&settings.trusted_folders);
        crate::syntax_tree::set_off(&settings.tree_sitter_off);
        profile::startup_mark("coloration (syntect)");
        apply_visuals(egui_ctx, hl.visuals());
        egui_ctx.set_fonts(crate::fonts::definitions(&settings.editor_font, &settings.ui_font));
        egui_extras::install_image_loaders(egui_ctx);
        crate::images::install(egui_ctx);
        install_link_opener(egui_ctx);
        profile::startup_mark("polices, images");
        let (keymap, _) = Keymap::new(&settings.keys);
        let mut app = App {
            hl,
            docs: Vec::new(),
            active: 0,
            uid_counter: 0,
            root: None,
            repo: None,
            repos: Vec::new(),
            history: HistoryUi::default(),
            last_active_path: None,
            tree: None,
            show_sidebar: true,
            last_file_tab: None,
            claude_diff: None,
            zen: false,
            macros: MacroState { rec: None, last: Vec::new() },
            auto_save_seen: (true, 0),
            repo_followed: 0,
            bottom: None,
            tree_ex: None,
            last_bottom: BottomTab::Terminal,
            overlay: None,
            find: FindState::default(),
            search: SearchUi::default(),
            projects: project::load_list(),
            last_session_save: Instant::now(),
            session_saver: Default::default(),
            session_seq: 0,
            jobs: Jobs::new(egui_ctx.clone()),
            git: GitUi::default(),
            term: Terminal::new(),
            install_term: None,
            keymap,
            chord: false,
            confirm: None,
            recent_cmds: load_recent_cmds(),
            output: Vec::new(),
            status: None,
            status_log: Default::default(),
            upd: UpdateState { found: None, installing: false, ready: None, restart: None, shared_busy: false, shared_op: None },
            // as if the last frame was long ago: the window has no focus yet at startup, and the first
            // frame must not wait the 250 ms of a window in the background
            paced_frame: std::env::var_os("WAYLAND_DISPLAY")
                .is_some()
                .then(|| Instant::now().checked_sub(BACKGROUND_FRAME).unwrap_or_else(Instant::now)),
            density_change: None,
            density_known: false,
            prof: profile::Profiler::new(),
            pending: Vec::new(),
            watch: WatchState { input: Default::default(), started: false, git_stamps: HashMap::new(), term_enter: None, was_focused: true },
            trust_later: HashSet::new(),
            packs: packs_ui::PacksUi::default(),
            blame_pop: None,
            commit_info: HashMap::new(),
            ext: extensions::ExtUi::default(),
            last_line_copy: None,
            quit: QuitState { confirmed: false, claude_ok: false, when_idle: false },
            closed: Vec::new(),
            last_title: String::new(),
            visuals_dirty: false,
            panes: PaneState { tab_scrolled: None, tab_drag: None, prev_tab: None, split_dir: SplitDir::Right, focused: 0, active: [None; 2], drop_zones: DropZones::default() },
            pending_focus: false,
            md_cache: egui_commonmark::CommonMarkCache::default(),
            md_preview: None,
            guide: None,
            ai: Default::default(),
            inline_ai: Default::default(),
            vim: Default::default(),
            hints: Default::default(),
            repo_init: None,
            claude_term_read: None,
            quick_fix: None,
            pr: {
                let mut pr = pulls::PrUi::default();
                pr.apply_settings(&settings.pr_default_state, &settings.pr_default_who, settings.pr_show_resolved);
                pr
            },
            tests: Default::default(),
            gh: Default::default(),
            claude: Default::default(),
            claude_others: Vec::new(),
            claude_close_ok: false,
            claude_saved: claude_ui::load_saved(),
            claude_loaded: false,
            claude_limits: claude_ui::load_limits(),
            egui_ctx: egui_ctx.clone(),
            title_bar_on: crate::os::draws_title_bar(),
            tree_scroll: None,
            tree_nav: sidebar::Nav::default(),
            repo_info: HashMap::new(),
            goto_select: false,
            drop_alt_text: None,
            dialog_open: false,
            blame: BlameState { on: settings.inline_blame, req: None, seen: None, gutter: false, lines_req: HashMap::new() },
            line_history: None,
            local_history: None,
            state: project::load_state(),
            lint_inflight: HashSet::new(),
            python_linter: None,
            prefs: PrefsUi::default(),
            conflicts: Default::default(),
            nav: NavState::default(),
            index: Indexes::default(),
            lsp: LspUi::default(),
            debug: debugger::DebugUi::default(),
            templates: Vec::new(),
            settings,
        };
        if let Some(e) = settings_err {
            app.log(e);
        }
        profile::startup_mark("état (projets, Claude…)");
        app.search = app.fresh_search();
        crate::update::cleanup();
        if app.settings.check_updates {
            app.check_update(false);
        }
        if !app.settings.shared_config.trim().is_empty() {
            app.shared_job(crate::shared::Op::Sync);
        }
        let cwd = std::env::current_dir().unwrap_or_default();
        let last_project = app.projects.iter().find(|p| p.path.is_dir()).map(|p| p.path.clone());
        match arg {
            Some(p) if p.is_dir() => app.open_project(p),
            Some(p) => {
                if cwd != config::home() {
                    app.open_project(cwd);
                } else {
                    app.rebuild_keymap();
                }
                let p = if p.is_absolute() { p } else { std::env::current_dir().unwrap_or_default().join(p) };
                app.open_path_soon(p);
            }
            // Without arguments: reopen the last project, like Sublime.
            None => match last_project {
                Some(p) => app.open_project(p),
                None if cwd != config::home() && cwd.parent().is_some() => app.open_project(cwd),
                None => app.rebuild_keymap(),
            },
        }
        if app.root.is_none() {
            app.restore_loose();
        }
        profile::startup_mark("projet et fichiers");
        if crate::crash::take_pending() {
            let log = crate::crash::log_path();
            app.log(tf!("Florm s'est fermé à cause d'une erreur. Détails : {}", "Florm closed because of an error. Details: {}", log.display()));
            app.set_error(tf!(
                "Florm s'est fermé à cause d'une erreur la dernière fois (détails dans {}).",
                "Florm closed because of an error last time (details in {}).",
                log.display()
            ));
        }
        app
    }

    // ------------------------------------------------------------------ helpers

    fn next_uid(&mut self) -> u64 {
        self.uid_counter += 1;
        self.uid_counter
    }

    fn log(&mut self, s: impl Into<String>) {
        let s: String = s.into();
        self.output.extend(s.lines().map(String::from));
        // cut by batches: draining one line at a time moved 5000 strings for each new line
        let n = self.output.len();
        if n > 6000 {
            self.output.drain(..n - 5000);
        }
    }

    fn set_status(&mut self, s: impl Into<String>) {
        self.push_status(s.into(), false);
    }

    /// A failure: shown in red, and longer than the other messages.
    fn set_error(&mut self, s: impl Into<String>) {
        self.push_status(s.into(), true);
    }

    fn push_status(&mut self, text: String, error: bool) {
        let m = StatusMsg { text, at: Instant::now(), error };
        if self.status_log.len() >= 50 {
            self.status_log.pop_front();
        }
        self.status_log.push_back(m.clone());
        self.status = Some(m);
    }

    /// Looks for a newer release in the background; `manual` also reports "up to date" and errors.
    fn check_update(&mut self, manual: bool) {
        if manual {
            self.set_status(t!("Recherche d'une mise à jour…", "Checking for an update…"));
        }
        self.jobs.spawn(move || JobResult::Update { manual, result: crate::update::check() });
    }

    /// Downloads and installs the update in the background; "Redémarrer" is offered when done.
    fn install_update(&mut self) {
        let Some(u) = self.upd.found.clone() else { return };
        if self.upd.installing || self.upd.ready.is_some() {
            return;
        }
        self.upd.installing = true;
        self.set_status(tf!("Téléchargement de Florm {}…", "Downloading Florm {}…", u.version));
        self.jobs.spawn(move || JobResult::UpdateInstalled { version: u.version.clone(), result: crate::update::install(&u) });
    }

    /// Quits (with the usual questions for unsaved files) and starts the installed version.
    fn restart_for_update(&mut self, ctx: &egui::Context) {
        if let Some(exe) = self.upd.ready.clone() {
            self.upd.restart = Some(exe);
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn focus_editor(&self, ctx: &egui::Context) {
        ctx.memory_mut(|m| m.request_focus(editor_id()));
    }

    fn new_doc(&mut self) {
        let uid = self.next_uid();
        self.docs.push(Document::new(uid, self.settings.tab_size, self.settings.translate_tabs_to_spaces));
        self.active = self.docs.len() - 1;
    }

    fn new_scratch(&mut self, title: String, text: String, syntax: &str, read_only: bool) {
        let uid = self.next_uid();
        let mut d = Document::from_text(uid, &text, self.settings.tab_size, self.settings.translate_tabs_to_spaces);
        d.title_override = Some(title);
        d.syntax = syntax.to_string();
        d.read_only = read_only;
        self.docs.push(d);
        self.active = self.docs.len() - 1;
    }

    fn resolve(&self, p: PathBuf) -> PathBuf {
        let p = match p.to_str().and_then(|s| s.strip_prefix("~/")) {
            Some(rest) => config::home().join(rest),
            None => p,
        };
        if p.is_absolute() {
            p
        } else {
            self.root.clone().unwrap_or_else(|| std::env::current_dir().unwrap_or_default()).join(p)
        }
    }

    fn open_path(&mut self, path: PathBuf) -> bool {
        let path = crate::os::canon(&path);
        if path.is_dir() {
            self.switch_project(path);
            return true;
        }
        // the file is shown even if the graph, the preferences or a commit split was on screen
        if let Some(i) = self.docs.iter().position(|d| d.path.as_ref() == Some(&path)) {
            self.activate_tab(i);
            return true;
        }
        let uid = self.next_uid();
        let lang = self.settings.lang_of(Some(&path));
        match Document::open(uid, &path, lang.tab_size, lang.translate_tabs_to_spaces, &self.hl) {
            Ok(d) => {
                self.add_opened(d);
                true
            }
            Err(e) => {
                self.set_error(tf!("Ouverture impossible : {e}", "Cannot open: {e}"));
                false
            }
        }
    }

    /// A document just opened becomes the tab shown.
    fn add_opened(&mut self, d: Document) {
        // an empty document, or the welcome page, gives its place to the file
        if self.docs.len() == 1 && (self.docs[0].is_pristine_empty() || self.docs[0].view == document::View::Welcome) {
            self.docs.clear();
        }
        self.docs.push(d);
        // linted and compared with git once shown (`analyze_shown`): the tabs of a
        // session do not each start a linter and git at startup
        self.activate_tab(self.docs.len() - 1);
        self.ext_event("open", self.docs.len() - 1);
    }

    /// `open_path` for the file given at startup: a big one (a log of tens of MB) is read on a
    /// thread, so that the window shows up at once instead of after the reading.
    fn open_path_soon(&mut self, path: PathBuf) {
        const BIG: u64 = 4 << 20;
        let path = crate::os::canon(&path);
        if !path.is_file() || document::is_image(&path) || std::fs::metadata(&path).map_or(true, |m| m.len() < BIG) {
            self.open_path(path);
            return;
        }
        self.jobs.spawn(move || {
            let r = Document::read(&path);
            JobResult::FileRead(path, r)
        });
    }

    /// A big file given at startup, read (`open_path_soon`).
    fn file_read(&mut self, path: PathBuf, r: Result<document::Loaded, String>) {
        if let Some(i) = self.docs.iter().position(|d| d.path.as_ref() == Some(&path)) {
            self.activate_tab(i);
            return;
        }
        match r {
            Ok(l) => {
                let uid = self.next_uid();
                let lang = self.settings.lang_of(Some(&path));
                let d = Document::opened(uid, &path, l, lang.tab_size, lang.translate_tabs_to_spaces, &self.hl);
                self.add_opened(d);
            }
            Err(e) => self.set_error(tf!("Ouverture impossible : {e}", "Cannot open: {e}")),
        }
    }

    fn set_root(&mut self, path: PathBuf) {
        let path = crate::os::canon(&path);
        self.tree = Some(Node::new(path.clone(), true));
        self.term.cwd = Some(path.clone());
        self.root = Some(path.clone());
        project::touch(&mut self.projects, &path);
        project::save_list(&self.projects);
        // looking for the repositories reads many folders (slow on a network
        // folder): in the background, the window shows up at once
        self.repos.clear();
        self.repo = None;
        self.git = GitUi::default();
        self.history = HistoryUi::default();
        let r = path.clone();
        self.jobs.spawn(move || {
            let repos = git::find_repos(&r, 3);
            JobResult::Repos(r, repos)
        });
        self.index.files = Default::default();
        self.refresh_index();
        // the symbol index starts once the file list is done (they would compete for the disk)
        self.index.symbols = None;
        self.index.symbols_for = None;
        self.rebuild_keymap();
    }

    /// The repository of the file shown becomes the selected one (status bar, Git view) when
    /// another tab is shown: the branch at the bottom is the one of the file being edited. A
    /// repository chosen by hand in the Git view stays until another file is shown.
    fn follow_file_repo(&mut self) {
        let Some(d) = self.docs.get(self.active).filter(|d| d.view == document::View::Text) else { return };
        if d.uid == self.repo_followed {
            return;
        }
        self.repo_followed = d.uid;
        if let Some(r) = d.path.as_deref().and_then(|p| self.repo_for(p)) {
            self.select_repo(r);
        }
    }

    /// The innermost known repository containing `path`.
    fn repo_for(&self, path: &Path) -> Option<PathBuf> {
        self.repos.iter().filter(|r| path.starts_with(r)).max_by_key(|r| r.as_os_str().len()).cloned()
    }

    fn repo_label(&self, repo: &Path) -> String {
        match self.root.as_ref().and_then(|root| repo.strip_prefix(root).ok()) {
            Some(rel) if !rel.as_os_str().is_empty() => rel.display().to_string(),
            _ => repo.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        }
    }

    fn select_repo(&mut self, repo: PathBuf) {
        if self.repo.as_ref() == Some(&repo) {
            return;
        }
        // what is known of every repository stays (statuses, remotes, the scan running): only the
        // one chosen is read again. Starting over ran `git status` and `git remote -v` in every
        // repository of the project at each tab of another one: seconds of work behind each click.
        let map = std::mem::take(&mut self.git.map);
        let scan = std::mem::take(&mut self.git.scan);
        self.git = GitUi { map, scan, ..Default::default() };
        self.repo = Some(repo.clone());
        self.git_scan(Some(HashSet::from([repo])));
        if self.git_shown() {
            self.load_history();
        }
    }
}

impl eframe::App for App {
    /// Before egui reads a frame's input: the keyboard labels (Alt alone) take their keys.
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        self.hints_input(ctx, raw_input);
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        // opaque: only the rounded corners are made transparent (title_bar.rs, window_border)
        self.hl.tab_colors().bar.to_normalized_gamma_f32()
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // the Claude conversations being written are written before Florm stops
        claude_ui::wait_saved();
        if let Some(exe) = self.upd.restart.take() {
            if let Err(e) = crate::os::command(&exe).stdin(std::process::Stdio::null()).spawn() {
                eprintln!("{}", tf!("Redémarrage de Florm impossible ({}) : {e}", "Cannot restart Florm ({}): {e}", exe.display()));
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = &ui.ctx().clone();
        // Without vsync, an animation (scrolling, panel opening) would redraw as fast as the processor
        // allows: at most ~120 frames per second, and never later than an input (key, mouse).
        if let Some(last) = self.paced_frame {
            let el = last.elapsed();
            let gap = if ctx.input(|i| i.focused) { MIN_FRAME } else { BACKGROUND_FRAME };
            if el < gap && ctx.input(|i| i.raw.events.is_empty()) {
                std::thread::sleep(gap - el);
            }
            self.paced_frame = Some(Instant::now());
        }
        self.prof.begin();
        // the weight of the text follows the density of the screen (a window moved to another
        // screen too): « Text » under 1.5 pixels per point, regular on a Retina screen. Set again
        // once the density stays for 300 ms: a change of resolution on a Mac goes through several,
        // and the fonts set again at each one (all the glyphs drawn again) froze the window
        let low = ctx.pixels_per_point() < 1.5;
        if !std::mem::replace(&mut self.density_known, true) && low != LOW_DENSITY.load(std::sync::atomic::Ordering::Relaxed) {
            LOW_DENSITY.store(low, std::sync::atomic::Ordering::Relaxed);
            ctx.set_fonts(crate::fonts::definitions(&self.settings.editor_font, &self.settings.ui_font));
        } else if low == LOW_DENSITY.load(std::sync::atomic::Ordering::Relaxed) {
            self.density_change = None;
        } else {
            match self.density_change {
                Some((l, since)) if l == low => {
                    if since.elapsed() >= Duration::from_millis(300) {
                        self.density_change = None;
                        LOW_DENSITY.store(low, std::sync::atomic::Ordering::Relaxed);
                        ctx.set_fonts(crate::fonts::definitions(&self.settings.editor_font, &self.settings.ui_font));
                    } else {
                        ctx.request_repaint_after(Duration::from_millis(320).saturating_sub(since.elapsed()));
                    }
                }
                _ => {
                    self.density_change = Some((low, Instant::now()));
                    ctx.request_repaint_after(Duration::from_millis(320));
                }
            }
        }
        // the code everywhere (terminals, Claude, diffs) at the editor's size, its zoom included
        let mono = egui::FontId::monospace(self.settings.font_size);
        if ctx.global_style().text_styles.get(&egui::TextStyle::Monospace) != Some(&mono) {
            ctx.all_styles_mut(|s| {
                s.text_styles.insert(egui::TextStyle::Monospace, mono.clone());
            });
        }
        if std::mem::take(&mut self.visuals_dirty) {
            apply_visuals(ctx, self.hl.visuals());
        }
        self.process_jobs();
        self.prof.mark("jobs");
        if let Some(e) = ctx.data_mut(|d| d.remove_temp::<String>(egui::Id::unique(LINK_ERROR))) {
            self.set_error(e);
        }
        for f in ctx.data_mut(|d| d.remove_temp::<Vec<String>>(egui::Id::unique(FILE_LINKS))).unwrap_or_default() {
            let (path, line) = match f.rsplit_once("#L") {
                Some((p, l)) => (p.to_string(), l.parse::<usize>().ok()),
                None => (f, None),
            };
            if self.open_path(PathBuf::from(path)) {
                if let (Some(l), Some(d)) = (line, self.docs.get_mut(self.active)) {
                    d.goto_line(l.saturating_sub(1), 0);
                }
                self.pending_focus = true;
            }
        }
        // the update is installed and nothing is unsaved: Florm restarts by itself, without asking
        // (not while Claude works: it would be cut in the middle of its task)
        if self.upd.ready.is_some() && self.upd.restart.is_none() && !self.docs.iter().any(|d| d.is_dirty()) && self.claude_working() == 0 {
            self.restart_for_update(ctx);
        }
        self.sync_decorations(ctx);
        let (dropped, pos): (Vec<PathBuf>, _) = ctx.input(|i| (i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect(), i.pointer.latest_pos()));
        // images dropped on Claude: their paths written into its field
        let on_claude = self.claude.drop_area.is_some_and(|(f, r)| f + 2 >= ctx.cumulative_pass_nr() && pos.is_none_or(|p| r.contains(p)));
        // on a terminal (Claude's too): the paths typed at its prompt, as Ghostty or iTerm do
        let on_term = pos.and_then(|p| self.term.grid_at(p, ctx.cumulative_pass_nr()));
        let mut for_term = Vec::new();
        for p in dropped {
            if on_claude && claude_ui::is_image_file(&p) {
                self.claude_attach_image_file(&p);
            } else if on_term.is_some() {
                for_term.push(p);
            } else {
                self.open_path(p);
            }
        }
        if let (Some(id), false) = (on_term, for_term.is_empty()) {
            self.term.drop_paths(id, &for_term);
        }
        // The git panel follows the repository of the active file.
        let cur = self.docs.get(self.active).and_then(|d| d.path.clone());
        if cur != self.last_active_path {
            if let Some(r) = cur.as_deref().and_then(|p| self.repo_for(p)) {
                self.select_repo(r);
            }
            if let Some(p) = cur.clone().filter(|p| self.root.as_ref().is_some_and(|r| p.starts_with(r))) {
                self.index.recent.retain(|q| *q != p);
                self.index.recent.insert(0, p);
                self.index.recent.truncate(50);
            }
            self.last_active_path = cur;
        }
        self.prof.mark("début");
        self.lsp_frame(ctx);
        self.debug_frame(ctx);
        self.ext_frame(ctx);
        self.prof.mark("lsp, dap, ext.");
        self.update_hover(ctx);
        self.completion_keys(ctx);
        self.ai_complete_keys(ctx);
        self.quick_fix_keys(ctx);
        self.inline_ai_keys(ctx);
        self.vim_keys(ctx);
        self.handle_keys(ctx);
        self.editor_input(ctx);
        self.prof.mark("clavier");
        self.auto_save(ctx);
        self.ai_complete_frame(ctx);
        self.update_blame(ctx);
        self.update_live_lint(ctx);
        self.update_find_live();
        self.prof.mark("analyse");
        self.periodic(ctx);
        self.prof.mark("périodique");

        // Order matters: the sidebar takes the full height, the bottom panels and the
        // tab strip only span the editor area.
        // distraction-free: only the text
        if !self.zen {
            self.title_row(ui);
            self.status_bar(ui);
            self.prof.mark("barres");
            // the tree belongs to the files: not beside Claude, Git, the pull requests…
            if !self.files_shown() {
            } else if self.show_sidebar {
                self.sidebar(ui);
            } else {
                self.sidebar_strip(ui);
            }
            self.prof.mark("barre latérale");
            if self.bottom.is_some() {
                self.bottom_panel(ui);
                self.prof.mark("panneau du bas");
            }
        }
        if self.find.open {
            self.find_bar(ui);
        }
        self.central(ui);
        self.prof.mark("centre");
        self.sync_terminal_tabs();
        // Ctrl+clic on a traceback in a terminal
        // a selection of Claude's terminal « Coller dans le terminal »: typed in the bottom panel's
        if let Some(text) = self.term.to_panel.take() {
            // pasted, not typed: its line breaks run nothing (several lines stay to check)
            self.install_type("", true);
            if let Some(t) = self.install_term {
                self.term.paste(t, &text);
            }
            self.bottom = Some(BottomTab::Terminal);
            self.term.want_focus = true;
        }
        if let Some((p, line)) = self.term.open_request.take() {
            if p.is_file() {
                self.open_at(p, line.saturating_sub(1));
            } else {
                self.set_error(tf!("Fichier introuvable ici : {}", "File not found here: {}", p.display()));
            }
        }
        self.claude_poll_all();
        self.claude_take_picks();
        self.completion_popup(ctx);
        self.signature_popup(ctx);
        self.inline_ai_ui(ctx);
        self.quick_fix_ui(ctx);
        let (mb, mf) = ctx.input(|i| (i.pointer.button_pressed(egui::PointerButton::Extra1), i.pointer.button_pressed(egui::PointerButton::Extra2)));
        if mb || mf {
            self.nav_go(mb);
        }
        self.track_nav();
        self.follow_file_repo();
        self.sync_history_tab();
        self.window_border(ctx);
        // the button of the diffs changes it for all of them: kept for the next time
        let side = history::side_by_side();
        if side != self.settings.diff_side_by_side {
            self.settings.diff_side_by_side = side;
            self.persist("diff_side_by_side", side.to_string());
        }
        self.local_history_ui(ctx);
        self.pr_create_ui(ctx);
        self.repo_init_ui(ctx);
        self.overlay_ui(ctx);
        self.confirm_ui(ctx);
        self.hints_ui(ctx);

        if let Some(d) = self.docs.get_mut(self.active) {
            if std::mem::take(&mut d.request_inline_diff) {
                self.pending.push(Cmd::ToggleInlineDiff);
            }
        }
        // run at the end of the frame, after it was drawn: one more frame shows what they did (else
        // the screen waited for the next movement of the mouse)
        let cmds = std::mem::take(&mut self.pending);
        if !cmds.is_empty() {
            ctx.request_repaint();
        }
        for c in cmds {
            self.exec(ctx, c);
        }
        if self.overlay.is_none()
            && self.confirm.is_none()
            && !self.showing(document::View::Git)
            && !self.showing(document::View::Settings)
            && ctx.memory(|m| m.focused().is_none())
        {
            self.focus_editor(ctx);
        }
        if self.title_bar_on {
            self.resize_edges(ctx);
        }
        self.prof.mark("fin");
        let shown = || self.docs.get(self.active).map_or(String::new(), |d| format!("{:?}", d.view));
        self.prof.end(ctx, shown);
    }
}

/// What is drawn before the title of a tab.
#[derive(Clone, Copy)]
enum TabIcon {
    /// A file: its name alone.
    File,
    View(icons::ViewIcon),
}

/// The icon of a document tab, and its title without the symbol older sessions put in front
/// of the views ("🔍 Recherche", ">_ bash").
fn doc_tab(d: &Document) -> (TabIcon, String) {
    use document::View;
    use icons::ViewIcon;
    let view = match d.view {
        View::Search => Some(ViewIcon::Search),
        View::Terminal(_) => Some(ViewIcon::Terminal),
        View::Help => Some(ViewIcon::Help),
        View::Welcome => Some(ViewIcon::Welcome),
        View::PullRequests => Some(ViewIcon::PullRequests),
        View::Git | View::History => Some(ViewIcon::Git),
        View::Settings => Some(ViewIcon::Settings),
        View::Claude => Some(ViewIcon::Claude),
        View::Text | View::Image | View::Preview(_) | View::Ext(_) => None,
    };
    let title = d.title();
    match view {
        Some(v) => {
            let bare = ["🔍 ", ">_ ", "✳ ", "⇄ ", "❓ "].iter().find_map(|s| title.strip_prefix(s)).map(str::to_string);
            (TabIcon::View(v), bare.unwrap_or(title))
        }
        None => (TabIcon::File, title),
    }
}

/// One editor tab, as in Zed: square, side by side, a line on its right; the active one on the
/// editor's background (it is one with the editor), the others on the strip's surface, a shade
/// on hover; no line under the strip. After
/// the title: the parent folder when another tab has the same name (`hint`), the number of errors
/// in red. The close button shows on hover and on the active tab (else the "modified" dot, in the
/// accent). Positions are rounded to whole pixels so the text stays sharp.
/// Widest title of a tab, in points (the full one shows on hover).
const TAB_TITLE_MAX_W: f32 = 200.0;

/// The views shown as icon tabs: no tab of their own with a title in the strip.
fn icon_view(v: document::View) -> bool {
    matches!(v, document::View::Settings | document::View::Claude | document::View::Git | document::View::PullRequests | document::View::Search)
}

impl App {
    /// `v` is shown as an icon tab (the views above, the screens of extensions put at the top).
    fn is_icon_view(&self, v: document::View) -> bool {
        match v {
            document::View::Ext(key) => self.ext.views.get(&key).is_some_and(|e| e.place == extensions::Place::Top),
            _ => icon_view(v),
        }
    }

    /// The files are shown (« Fichiers » in the title bar): not a view of its own (Claude, Git, the
    /// pull requests, the search, the preferences…), which takes the window alone, without the
    /// tree nor the tabs of the files.
    fn files_shown(&self) -> bool {
        !self.docs.get(self.active).is_some_and(|d| self.is_icon_view(d.view))
    }

    /// « Fichiers »: the editor again, on the last tab of a file shown (never a view: the tab
    /// before could be Claude or Git), else any one, else the welcome page.
    fn show_files(&mut self) {
        if self.files_shown() {
            return;
        }
        let last = self.last_file_tab.and_then(|u| self.docs.iter().position(|d| d.uid == u));
        let any = || self.docs.iter().rposition(|d| !self.is_icon_view(d.view));
        match last.filter(|&i| !self.is_icon_view(self.docs[i].view)).or_else(any) {
            Some(i) => self.activate_tab(i),
            None => self.open_view_tab(document::View::Welcome, t!("Accueil", "Welcome").into()),
        }
    }
}

fn tab_widget(
    ui: &mut egui::Ui,
    title: &str,
    icon: TabIcon,
    dirty: bool,
    active: bool,
    // color of the title instead of the usual one (errors, Claude working or finished)
    tint: Option<Color32>,
    // the whole tab lit in this color (Claude just finished: it blinks)
    flash: Option<Color32>,
    // "…/folder" after the title, to tell apart two files of the same name
    hint: Option<&str>,
    errors: usize,
    tc: &crate::highlight::TabColors,
) -> (egui::Response, bool) {
    let font = egui::FontId::proportional(14.0);
    let small = egui::FontId::proportional(12.5);
    let text_color = tint.unwrap_or(if active { tc.text_active } else { tc.text_inactive });
    let dim = tc.text_inactive.gamma_multiply(0.75);
    // a long title (a conversation, a pull request) is cut: every tab stays a reasonable width
    let mut job = egui::text::LayoutJob::simple_singleline(title.to_string(), font, text_color);
    job.wrap = egui::text::TextWrapping { max_width: TAB_TITLE_MAX_W, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let galley = ui.painter().layout_job(job);
    let hint_g = hint.map(|h| ui.painter().layout_no_wrap(h.to_string(), small.clone(), dim));
    let count = (errors > 0).then(|| if errors > 9 { "9+".to_string() } else { errors.to_string() });
    let count_g = count.map(|c| ui.painter().layout_no_wrap(c, small, err()));
    let extra = hint_g.as_ref().map_or(0.0, |g| g.size().x + 8.0) + count_g.as_ref().map_or(0.0, |g| g.size().x + 6.0);
    // a file: its name alone, no icon (a view keeps its icon)
    let icon_w = if matches!(icon, TabIcon::View(_)) { 14.0 } else { 0.0 };
    let w = (galley.size().x + extra + icon_w + 50.0).round();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, TAB_STRIP_H), Sense::click_and_drag());
    let tab = egui::Rect::from_min_max(rect.min.round(), rect.max.round());
    let close_rect = egui::Rect::from_center_size(egui::pos2(tab.right() - 16.0, tab.center().y), egui::vec2(18.0, 18.0));
    let close = ui.interact(close_rect, resp.id.with("close"), Sense::click());
    let hovered = resp.hovered() || close.hovered();
    let p = ui.painter();
    let fill = if active {
        tc.active
    } else if hovered {
        tc.close_hover
    } else {
        tc.bar
    };
    let fill = flash.map_or(fill, |c| icons::mix(fill, c, 0.45));
    p.rect_filled(tab, 0.0, fill);
    let line = egui::Stroke::new(1.0_f32, tc.border);
    p.vline(tab.right() - 0.5, tab.y_range(), line);
    if active {
        // the line on its left too (the tab before it has its own on its right)
        p.vline(tab.left() - 0.5, tab.y_range(), line);
    } else {
        // the line under the strip, which the active tab leaves open
        p.hline(tab.x_range(), tab.bottom() - 0.5, line);
    }
    let y = tab.center().y.round();
    if let TabIcon::View(v) = icon {
        icons::paint_view(p, egui::pos2(tab.left() + 15.0, y), v, text_color);
    }
    let mut x = tab.left() + 15.0 + icon_w;
    let gw = galley.size().x;
    p.galley(egui::pos2(x, (y - galley.size().y / 2.0).round()), galley, text_color);
    x += gw;
    if let Some(g) = count_g {
        x += 6.0;
        let gw = g.size().x;
        p.galley(egui::pos2(x.round(), (y - g.size().y / 2.0).round()), g, err());
        x += gw;
    }
    if let Some(g) = hint_g {
        x += 8.0;
        p.galley(egui::pos2(x.round(), (y - g.size().y / 2.0).round()), g, dim);
    }
    if close.hovered() {
        p.rect_filled(close_rect, 4.0, tc.close_hover);
    }
    if dirty && !hovered {
        p.circle_filled(close_rect.center(), 3.5, tc.accent);
    } else if hovered {
        p.text(close_rect.center(), Align2::CENTER_CENTER, "×", egui::FontId::proportional(15.0), text_color);
    }
    let closed = close.on_hover_text(t!("Fermer (Ctrl+W)", "Close (Ctrl+W)")).clicked();
    (resp, closed)
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum SplitDir {
    #[default]
    Right,
    Down,
}

/// Where a dragged tab would land.
enum TabDrop {
    /// In a panel's tab strip, before this index of `docs` (or at the end).
    Strip(u8, usize),
    /// Into the other panel.
    Pane(u8),
    /// Into a new panel.
    Split(SplitDir),
}

/// Drop targets of the current frame: tab strips (panel, strip, tabs with their index) and editor areas.
#[derive(Default)]
struct DropZones {
    strips: Vec<(u8, egui::Rect, Vec<(egui::Rect, usize)>)>,
    panes: Vec<(u8, egui::Rect)>,
}

/// Right-click menu of a tab.
enum TabAct {
    Split(usize, SplitDir),
    MoveOther(usize),
    Unsplit,
    Flip,
    Close(usize),
    CloseOthers(usize),
    CopyPath(String),
    Reveal(PathBuf),
    Locate(usize),
    /// A command on this tab (it becomes the active one first).
    Cmd(usize, Cmd),
}

fn tab_menu(ui: &mut egui::Ui, i: usize, d: &Document, split: bool, alone: bool, act: &mut Option<TabAct>) {
    ui.set_min_width(240.0);
    let mut item = |ui: &mut egui::Ui, label: &str, a: TabAct, enabled: bool, tip: &str| {
        let r = ui.add_enabled(enabled, egui::Button::new(label));
        let r = if tip.is_empty() { r } else { r.on_disabled_hover_text(tip) };
        if r.clicked() {
            *act = Some(a);
            ui.close();
        }
    };
    if split {
        item(ui, t!("Déplacer dans l'autre panneau", "Move to the other pane"), TabAct::MoveOther(i), true, "");
        item(ui, t!("Fusionner les panneaux", "Merge the panes"), TabAct::Unsplit, true, "");
        item(ui, t!("Changer l'orientation (côte à côte / l'un sous l'autre)", "Change the orientation (side by side / one below the other)"), TabAct::Flip, true, "");
    } else {
        let tip = t!("Ouvre un deuxième fichier d'abord : un fichier ne peut être que dans un panneau.", "Open a second file first: a file can only be in one pane.");
        item(ui, t!("Diviser à droite", "Split right"), TabAct::Split(i, SplitDir::Right), !alone, tip);
        item(ui, t!("Diviser en bas", "Split down"), TabAct::Split(i, SplitDir::Down), !alone, tip);
    }
    ui.separator();
    item(ui, t!("Fermer", "Close"), TabAct::Close(i), true, "");
    item(ui, t!("Fermer les autres onglets", "Close the other tabs"), TabAct::CloseOthers(i), !alone, "");
    if let Some(p) = &d.path {
        ui.separator();
        item(ui, t!("Historique local…", "Local history…"), TabAct::Cmd(i, Cmd::LocalHistory), true, "");
        item(ui, t!("Comparer avec le presse-papiers", "Compare with the clipboard"), TabAct::Cmd(i, Cmd::CompareClipboard), true, "");
        item(ui, t!("Comparer avec…", "Compare with…"), TabAct::Cmd(i, Cmd::CompareWith), true, "");
        ui.separator();
        item(ui, t!("Afficher dans l'arborescence (Alt+L)", "Show in the tree (Alt+L)"), TabAct::Locate(i), true, "");
        item(ui, t!("Copier le chemin", "Copy the path"), TabAct::CopyPath(p.display().to_string()), true, "");
        item(ui, t!("Afficher dans le gestionnaire de fichiers", "Show in the file manager"), TabAct::Reveal(p.clone()), true, "");
    }
}


/// Action chosen in the commit graph (right click or details buttons).
enum HistAct {
    /// The last commit changed (`--amend`): its message in the box of the commit.
    Amend,
    /// `git checkout <target>`: a branch name, or a hash (detached HEAD).
    Checkout(String),
    BranchAt(String),
    Copy(String),
    Diff(String),
    CherryPick(String),
    Revert(String),
    /// Compare two revisions: (from, to, title).
    Compare(String, String, String),
    Rebase(String),
    /// Given to Claude (written into its field).
    Claude(String),
    /// `git merge` of a branch or commit into the current branch.
    Merge(String),
    /// The current branch moved to a commit: (hash, "--soft" / "--mixed" / "--hard").
    Reset(String, &'static str),
    RenameBranch(String),
    /// Local branch (asks first).
    DeleteBranch(String),
    /// Branch of a remote, "origin/x" (asks first).
    DeleteRemoteBranch(String),
    TagAt(String),
    PushTag(String),
    /// Local tag, and on the remotes (asks first).
    DeleteTag(String),
    /// `git bisect good|bad <hash>` (starts the bisect when needed).
    Bisect(String, &'static str),
}

/// What the commit menu needs to know of the repository.
struct MenuCtx<'a> {
    local: &'a [String],
    /// The branch checked out ("HEAD (no branch)" when detached).
    current: &'a str,
    bisecting: bool,
}

/// Right-click menu of a commit in the graph.
fn commit_menu(ui: &mut egui::Ui, c: &history::Commit, m: &MenuCtx, selected: Option<&str>, act: &mut Option<HistAct>) {
    let local = m.local;
    ui.set_min_width(260.0);
    fn item(ui: &mut egui::Ui, label: &str, a: HistAct, act: &mut Option<HistAct>) {
        if ui.button(label).clicked() {
            *act = Some(a);
            ui.close();
        }
    }
    let short = &c.hash[..c.hash.len().min(8)];
    ui.label(RichText::new(format!("{short}  {}", c.subject)).small().weak());
    // the last commit of the branch: undone, its changes kept (to fix them, commit them again)
    if c.refs.iter().any(|r| r.starts_with("HEAD")) && c.parents.len() == 1 {
        if ui.button(t!("↶ Annuler ce commit (garder les changements)", "↶ Undo this commit (keep the changes)")).on_hover_text(t!("git reset --soft HEAD~1 : le commit disparaît, ses changements restent dans tes fichiers, indexés. S'il était déjà poussé, il faudra forcer le push", "git reset --soft HEAD~1: the commit goes away, its changes stay in your files, staged. If it was already pushed, the push will have to be forced")).clicked() {
            *act = Some(HistAct::Reset(c.parents[0].clone(), "--soft"));
            ui.close();
        }
        if ui.button(t!("✏ Modifier ce commit (amend)…", "✏ Amend this commit…")).on_hover_text(t!("git commit --amend : son message dans la case du commit, à changer ; les fichiers indexés s'y ajoutent", "git commit --amend: its message in the commit box, to change; the staged files join it")).clicked() {
            *act = Some(HistAct::Amend);
            ui.close();
        }
        ui.separator();
    }
    // branches pointing here: local ones, and remote ones without a local branch of the same name
    let mut branches: Vec<(String, String)> = Vec::new();
    for r in &c.refs {
        let r = r.strip_prefix("HEAD -> ").unwrap_or(r);
        if r == "HEAD" || r.starts_with("tag: ") || r.ends_with("/HEAD") {
            continue;
        }
        if local.iter().any(|l| l == r) {
            branches.push((r.to_string(), tf!("Checkout de la branche « {r} »", "Checkout of the branch “{r}”")));
        } else if let Some((_, name)) = r.split_once('/') {
            if !local.iter().any(|l| l == name) && !c.refs.iter().any(|x| x == name) {
                branches.push((name.to_string(), tf!("Checkout de « {name} » (suit {r})", "Checkout of “{name}” (tracks {r})")));
            }
        }
    }
    for (target, label) in branches {
        item(ui, &label, HistAct::Checkout(target), act);
    }
    item(ui, t!("Checkout de ce commit (HEAD détachée)", "Checkout of this commit (detached HEAD)"), HistAct::Checkout(c.hash.clone()), act);
    item(ui, t!("Créer une branche ici…", "Create a branch here…"), HistAct::BranchAt(c.hash.clone()), act);
    item(ui, t!("Créer un tag ici…", "Create a tag here…"), HistAct::TagAt(c.hash.clone()), act);
    // the branches and tags pointing here: merge, rename, delete
    let cur = m.current;
    for r in &c.refs {
        let r = r.strip_prefix("HEAD -> ").unwrap_or(r);
        if r == "HEAD" || r.ends_with("/HEAD") {
            continue;
        }
        if let Some(tag) = r.strip_prefix("tag: ") {
            ui.menu_button(format!("🏷 {tag}"), |ui| {
                item(ui, t!("Pousser le tag", "Push the tag"), HistAct::PushTag(tag.to_string()), act);
                item(ui, t!("Supprimer le tag…", "Delete the tag…"), HistAct::DeleteTag(tag.to_string()), act);
            });
        } else if local.iter().any(|l| l == r) {
            ui.menu_button(format!("🔀 {r}"), |ui| {
                if r != cur {
                    item(ui, &tf!("Fusionner « {r} » dans « {cur} »", "Merge “{r}” into “{cur}”"), HistAct::Merge(r.to_string()), act);
                }
                item(ui, t!("Renommer…", "Rename…"), HistAct::RenameBranch(r.to_string()), act);
                if r != cur {
                    item(ui, t!("Supprimer…", "Delete…"), HistAct::DeleteBranch(r.to_string()), act);
                }
            });
        } else {
            ui.menu_button(format!("☁ {r}"), |ui| {
                item(ui, &tf!("Fusionner « {r} » dans « {cur} »", "Merge “{r}” into “{cur}”"), HistAct::Merge(r.to_string()), act);
                item(ui, t!("Supprimer la branche distante…", "Delete the remote branch…"), HistAct::DeleteRemoteBranch(r.to_string()), act);
            });
        }
    }
    ui.separator();
    item(ui, t!("Voir le diff complet", "See the full diff"), HistAct::Diff(c.hash.clone()), act);
    if crate::features::on(crate::features::Feature::Claude) {
        item(ui, t!("✳ Donner ce commit à Claude (contexte)", "✳ Give this commit to Claude (context)"), HistAct::Claude(c.hash.clone()), act);
    }
    if let Some(s) = selected {
        let title = format!("{} → {}", &s[..s.len().min(8)], short);
        item(ui, t!("Comparer avec le commit sélectionné", "Compare with the selected commit"), HistAct::Compare(s.to_string(), c.hash.clone(), title), act);
    }
    ui.menu_button(t!("Comparer avec la branche", "Compare with the branch"), |ui| {
        item(ui, t!("HEAD (branche courante)", "HEAD (current branch)"), HistAct::Compare(c.hash.clone(), "HEAD".into(), format!("{short} → HEAD")), act);
        for b in local {
            item(ui, b, HistAct::Compare(c.hash.clone(), b.clone(), format!("{short} → {b}")), act);
        }
    });
    ui.separator();
    item(ui, t!("Cherry-pick sur la branche courante", "Cherry-pick on the current branch"), HistAct::CherryPick(c.hash.clone()), act);
    item(ui, t!("Revert : annuler ce commit par un nouveau commit", "Revert: undo this commit with a new commit"), HistAct::Revert(c.hash.clone()), act);
    if c.parents.len() == 1 {
        item(ui, t!("Rebase interactif à partir d'ici…", "Interactive rebase from here…"), HistAct::Rebase(c.hash.clone()), act);
    }
    if !c.refs.iter().any(|r| r.starts_with("HEAD")) {
        item(ui, &tf!("Fusionner ce commit dans « {cur} »", "Merge this commit into “{cur}”"), HistAct::Merge(c.hash.clone()), act);
    }
    ui.menu_button(tf!("Ramener « {cur} » ici (reset)", "Move “{cur}” here (reset)"), |ui| {
        ui.label(RichText::new(t!("La branche pointera sur ce commit. Les commits d'après restent dans le reflog.", "The branch will point at this commit. The commits after it stay in the reflog.")).small().weak());
        item(ui, t!("Soft : garder les changements, indexés", "Soft: keep the changes, staged"), HistAct::Reset(c.hash.clone(), "--soft"), act);
        item(ui, t!("Mixed : garder les changements, non indexés", "Mixed: keep the changes, unstaged"), HistAct::Reset(c.hash.clone(), "--mixed"), act);
        item(ui, t!("Hard : tout jeter (demande confirmation)…", "Hard: throw everything away (asks for confirmation)…"), HistAct::Reset(c.hash.clone(), "--hard"), act);
    });
    ui.menu_button(t!("Bisect : trouver le commit fautif", "Bisect: find the faulty commit"), |ui| {
        if !m.bisecting {
            ui.label(RichText::new(t!("Marque un commit mauvais et un bon : git propose ceux du milieu, tu dis s'ils sont bons, jusqu'au premier mauvais.", "Mark a bad commit and a good one: git checks out the ones in between, you say whether they are good, down to the first bad one.")).small().weak());
        }
        item(ui, t!("× Ce commit est mauvais (bad)", "× This commit is bad"), HistAct::Bisect(c.hash.clone(), "bad"), act);
        item(ui, t!("✔ Ce commit est bon (good)", "✔ This commit is good"), HistAct::Bisect(c.hash.clone(), "good"), act);
    });
    ui.separator();
    item(ui, t!("Copier le hash", "Copy the hash"), HistAct::Copy(c.hash.clone()), act);
    item(ui, t!("Copier le message", "Copy the message"), HistAct::Copy(c.subject.clone()), act);
}

/// Section title of the welcome page: dimmed label followed by a thin rule.
fn welcome_section(ui: &mut egui::Ui, title: &str) {
    let dim = ui.visuals().weak_text_color();
    let line = ui.visuals().widgets.noninteractive.bg_stroke.color;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 22.0), Sense::hover());
    let p = ui.painter();
    let r = p.text(egui::pos2(rect.left() + 8.0, rect.center().y), Align2::LEFT_CENTER, title, egui::FontId::proportional(12.0), dim);
    if r.right() + 10.0 < rect.right() {
        p.hline(r.right() + 10.0..=rect.right() - 8.0, rect.center().y, egui::Stroke::new(1.0_f32, line));
    }
    ui.add_space(2.0);
}

/// Clickable line of the welcome page: label, then a shortcut (right-aligned) or a dimmed detail.
fn welcome_row(ui: &mut egui::Ui, label: &str, detail: &str, shortcut: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 26.0), Sense::click());
    let hovered = resp.hovered();
    let v = ui.visuals();
    let (text, dim) = (if hovered { v.strong_text_color() } else { v.text_color() }, v.weak_text_color());
    let p = ui.painter().with_clip_rect(rect);
    if hovered {
        p.rect_filled(rect, 4.0, v.widgets.hovered.weak_bg_fill);
    }
    let cy = rect.center().y;
    let lr = p.text(egui::pos2(rect.left() + 8.0, cy), Align2::LEFT_CENTER, label, egui::FontId::proportional(13.5), text);
    if !detail.is_empty() {
        let galley = p.layout_no_wrap(detail.to_string(), egui::FontId::proportional(12.0), dim);
        let w = galley.size().x;
        if shortcut {
            p.galley(egui::pos2(rect.right() - 8.0 - w, cy - galley.size().y / 2.0), galley, dim);
        } else {
            // path after the name, cut on the left when too long
            let x = lr.right() + 10.0;
            let room = rect.right() - 8.0 - x;
            if room > 30.0 {
                let mut d = detail.to_string();
                let mut g = galley;
                while g.size().x > room && d.chars().count() > 2 {
                    d = format!("…{}", d.chars().skip(4).collect::<String>());
                    g = p.layout_no_wrap(d.clone(), egui::FontId::proportional(12.0), dim);
                }
                p.galley(egui::pos2(x, cy - g.size().y / 2.0), g, dim);
            }
        }
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// "▾" button listing previous values; returns true when one was picked.
fn history_menu(ui: &mut egui::Ui, list: &[String], target: &mut String, title: &str) -> bool {
    let mut picked = false;
    // a small clock: clearer than an arrow for « the recent ones »
    let (rect, r) = ui.allocate_exact_size(egui::vec2(22.0, 22.0), Sense::click());
    let r = r.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(title);
    let popup = ui.make_persistent_id(("history_menu", title));
    let open = egui::Popup::is_id_open(ui.ctx(), popup);
    let color = if r.hovered() || open { ui.visuals().strong_text_color() } else { ui.visuals().text_color() };
    if r.hovered() || open {
        ui.painter().rect_filled(rect, 4.0, ui.visuals().widgets.hovered.weak_bg_fill);
    }
    let (c, st) = (rect.center(), egui::Stroke::new(1.3_f32, color));
    ui.painter().circle_stroke(c, 6.0, st);
    ui.painter().line_segment([c, c + egui::vec2(0.0, -3.5)], st);
    ui.painter().line_segment([c, c + egui::vec2(2.5, 1.5)], st);
    if r.clicked() {
        egui::Popup::toggle_id(ui.ctx(), popup);
    }
    egui::Popup::from_response(&r).id(popup).open_memory(None).close_behavior(egui::PopupCloseBehavior::CloseOnClick).width(240.0).show(|ui| {
        ui.set_min_width(220.0);
        ui.label(RichText::new(title).small().strong());
        if list.is_empty() {
            ui.label(RichText::new(t!("(vide)", "(empty)")).weak());
        }
        for h in list.iter().take(20) {
            if ui.button(RichText::new(h).monospace()).clicked() {
                *target = h.clone();
                picked = true;
            }
        }
    });
    picked
}

/// ↑ / ↓ in a focused field browse the history (most recent first).
fn history_arrows(ui: &egui::Ui, list: &[String], pos: &mut Option<usize>) -> Option<String> {
    if list.is_empty() {
        return None;
    }
    let (up, down) = ui.input(|i| (i.key_pressed(Key::ArrowUp), i.key_pressed(Key::ArrowDown)));
    if up {
        let next = pos.map_or(0, |p| (p + 1).min(list.len() - 1));
        *pos = Some(next);
        return Some(list[next].clone());
    }
    if down {
        if let Some(p) = *pos {
            if p == 0 {
                *pos = None;
                return Some(String::new());
            }
            *pos = Some(p - 1);
            return Some(list[p - 1].clone());
        }
    }
    None
}

/// flake8 / ruff codes reported on `line` (the ones "# noqa" understands).
fn noqa_codes(d: &Document, line: usize) -> Vec<String> {
    let mut codes: Vec<String> = d
        .diagnostics
        .iter()
        .filter(|g| g.line == line && matches!(g.source.as_str(), "flake8" | "ruff" | "pyflakes"))
        .filter_map(|g| g.code.clone())
        .collect();
    let mut seen = HashSet::new();
    codes.retain(|c| seen.insert(c.clone()));
    codes
}

#[cfg(test)]
mod snapshot;

#[cfg(test)]
mod font_tests {
    use super::*;

    /// Every symbol written in the sources must exist in the fonts (otherwise it shows as an empty box).
    #[test]
    fn all_symbols_have_glyphs() {
        let ctx = egui::Context::default();
        ctx.set_fonts(font_definitions());
        let _ = crate::run_ui(&ctx, Default::default(), |_| {});
        // every source file of Florm (a list kept by hand forgot some: 🧪 of the Docker view
        // showed as a box)
        let mut files = Vec::new();
        let mut dirs = vec![std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src")];
        while let Some(d) = dirs.pop() {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    dirs.push(p);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    let text = std::fs::read_to_string(&p).unwrap();
                    // the tests at the end of a file: their texts are data, never shown
                    let shown = text.find("#[cfg(test)]").map_or(text.as_str(), |i| &text[..i]).to_string();
                    files.push(shown);
                }
            }
        }
        assert!(files.len() > 50);
        let sources: Vec<&str> = files.iter().map(String::as_str).collect();
        let mut missing = std::collections::BTreeSet::new();
        for src in sources {
            for line in src.lines().filter(|l| !l.trim_start().starts_with("//")) {
                for ch in line.chars().filter(|c| !c.is_ascii()) {
                    for font in [egui::FontId::proportional(14.0), egui::FontId::monospace(14.0)] {
                        if !ctx.fonts_mut(|f| f.has_glyphs(&font, &ch.to_string())) {
                            missing.insert(format!("{ch} U+{:04X} ({:?})", ch as u32, font.family));
                        }
                    }
                }
            }
        }
        assert!(missing.is_empty(), "caractères sans glyphe : {missing:#?}");
        // the check does see missing glyphs, and the Hack fallback is what brings the arrows
        let prop = egui::FontId::proportional(14.0);
        assert!(!ctx.fonts_mut(|f| f.has_glyphs(&prop, "\u{2460}")));
        assert!(ctx.fonts_mut(|f| f.has_glyphs(&prop, "\u{2192}\u{25BE}\u{25CF}")));
        let plain = egui::Context::default();
        let _ = crate::run_ui(&plain, Default::default(), |_| {});
        assert!(!plain.fonts_mut(|f| f.has_glyphs(&prop, "\u{2192}")));
    }

    /// The image tabs rely on egui_extras' loaders: PNG and SVG files must decode.
    #[test]
    fn images_decode() {
        let dir = std::env::temp_dir().join(format!("florm_img_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let png = dir.join("a.png");
        image::RgbaImage::from_pixel(3, 2, image::Rgba([255, 0, 0, 255])).save(&png).unwrap();
        let svg = dir.join("b.svg");
        std::fs::write(&svg, r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><rect width="40" height="20" fill="blue"/></svg>"#).unwrap();
        let ctx = egui::Context::default();
        egui_extras::install_image_loaders(&ctx);
        for (path, want) in [(&png, egui::vec2(3.0, 2.0)), (&svg, egui::vec2(40.0, 20.0))] {
            assert!(document::is_image(path));
            let uri = crate::images::file_uri(path);
            let mut size = None;
            for _ in 0..200 {
                let _ = crate::run_ui(&ctx, Default::default(), |ui| {
                    let ctx = &ui.ctx().clone();
                    if let Ok(egui::load::TexturePoll::Ready { texture }) =
                        egui::Image::new(uri.as_str()).load_for_size(ctx, egui::Vec2::splat(512.0))
                    {
                        size = Some(texture.size);
                    }
                });
                if size.is_some() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            // a vector image is rasterized at the requested size: compare the proportions
            let got = size.unwrap_or_else(|| panic!("{} non décodé", path.display()));
            assert!((got.x / got.y - want.x / want.y).abs() < 0.01, "{}: {got:?}", path.display());
            if path == &png {
                assert_eq!(got, want);
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn definition_word_and_word_start() {
        let at = |text: &str, pos: usize| {
            let mut d = Document::from_text(1, text, 4, true);
            d.sels = vec![Sel::cursor(pos)];
            d.primary = 0;
            (App::definition_word(&d), App::word_start(&d))
        };
        assert_eq!(at("self.compute_total()", 8).0, "compute_total");
        assert_eq!(at("x = 'hello'", 7).0, "hello");
        assert_eq!(at("    record.amo", 14).1, 11);
    }

    /// The view tabs come back with the project. It changes the configuration folder of the
    /// process: `FLORM_TEST_APP=1 cargo test view_tabs`.
    #[test]
    fn view_tabs_come_back() {
        if std::env::var_os("FLORM_TEST_APP").is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("florm_views_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (conf, proj) = (dir.join("conf"), dir.join("proj"));
        std::fs::create_dir_all(&conf).unwrap();
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::write(conf.join("settings.toml"), "check_updates = false\nlsp = false\n").unwrap();
        std::fs::write(proj.join("a.py"), "x = 1\n").unwrap();
        let _lock = config::TEST_CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("FLORM_CONFIG", &conf);
        let ctx = egui::Context::default();
        let mut app = App::with_ctx(&ctx, Some(proj.clone()));
        app.open_path(proj.join("a.py"));
        app.claude_restore_tab(0);
        app.open_view_tab(document::View::Help, "Guide".into());
        app.save_session();
        let views = |app: &App| app.docs.iter().map(|d| d.view.clone()).collect::<Vec<_>>();
        let before = views(&app);
        let again = App::with_ctx(&ctx, Some(proj.clone()));
        assert_eq!(views(&again), before);
        assert_eq!(again.docs[again.active].view, document::View::Help);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Unsaved work done without a folder is kept, then moves into the project opened next.
    /// `FLORM_TEST_APP=1 cargo test loose_work`.
    #[test]
    fn loose_work_comes_back() {
        if std::env::var_os("FLORM_TEST_APP").is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("florm_loose_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (conf, proj) = (dir.join("conf"), dir.join("proj"));
        std::fs::create_dir_all(&conf).unwrap();
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::write(conf.join("settings.toml"), "check_updates = false\nlsp = false\n").unwrap();
        let _lock = config::TEST_CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("FLORM_CONFIG", &conf);
        let ctx = egui::Context::default();
        let mut app = App::with_ctx(&ctx, Some(proj.clone()));
        app.close_folder();
        assert!(app.root.is_none());
        app.new_doc();
        app.docs[app.active].set_text("pas encore enregistré");
        assert!(app.docs[app.active].is_dirty());
        app.save_session();
        // the next start opens the project: the loose work joins it, and is no longer loose
        let again = App::with_ctx(&ctx, Some(proj.clone()));
        assert!(again.docs.iter().any(|d| d.rope == "pas encore enregistré"));
        assert!(project::load_session(&std::path::PathBuf::new()).is_some_and(|s| s.files.is_empty()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A confirmation is a small window in the middle, not stretched over the whole height
    /// (a row of buttons from the right once took all of it). `FLORM_TEST_APP=1`.
    #[test]
    fn confirm_window_keeps_its_size() {
        if std::env::var_os("FLORM_TEST_APP").is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("florm_confirm_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (conf, proj) = (dir.join("conf"), dir.join("proj"));
        std::fs::create_dir_all(&conf).unwrap();
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::write(conf.join("settings.toml"), "check_updates = false\nlsp = false\n").unwrap();
        let _lock = config::TEST_CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("FLORM_CONFIG", &conf);
        let ctx = egui::Context::default();
        let mut app = App::with_ctx(&ctx, Some(proj.clone()));
        app.confirm = Some(Confirm::Delete(proj.join("a long name of a file to delete, to see it wrap.txt")));
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0))), ..Default::default() };
        for _ in 0..4 {
            let _ = crate::run_ui(&ctx, input.clone(), |ui| app.confirm_ui(ui.ctx()));
        }
        let r = ctx.memory(|m| m.area_rect(egui::Id::unique("confirm"))).expect("the window is shown");
        assert!(r.height() < 320.0 && r.width() < 560.0, "{r:?}");
        assert!(r.top() > 100.0, "in the middle of the screen: {r:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A list (branches, themes…) opened after a prompt without a list shows its rows, not one
    /// cut in half: the window keeps the size of the one before. `FLORM_TEST_APP=1`.
    #[test]
    fn overlay_list_shows_its_rows() {
        if std::env::var_os("FLORM_TEST_APP").is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("florm_overlay_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (conf, proj) = (dir.join("conf"), dir.join("proj"));
        std::fs::create_dir_all(&conf).unwrap();
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::write(conf.join("settings.toml"), "check_updates = false\nlsp = false\n").unwrap();
        let _lock = config::TEST_CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("FLORM_CONFIG", &conf);
        let ctx = egui::Context::default();
        let mut app = App::with_ctx(&ctx, Some(proj.clone()));
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0))), ..Default::default() };
        app.open_overlay_with(Mode::Prompt(Prompt::NewBranch), Vec::<Item>::new(), String::new());
        for _ in 0..3 {
            let _ = crate::run_ui(&ctx, input.clone(), |ui| app.overlay_ui(ui.ctx()));
        }
        let items: Vec<Item> = (0..20).map(|k| Item { label: format!("branch-{k}"), detail: String::new(), action: Action::Cmd(Cmd::Claude) }).collect();
        app.open_overlay_with(Mode::Themes, items, String::new());
        for _ in 0..3 {
            let _ = crate::run_ui(&ctx, input.clone(), |ui| app.overlay_ui(ui.ctx()));
        }
        let r = ctx.memory(|m| m.area_rect(egui::Id::unique("overlay"))).expect("the list is shown");
        assert!(r.height() > 400.0, "{r:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Two Claude accounts: the preferences list them, a conversation moved to the other one
    /// takes its session there (to go on with its context). `FLORM_TEST_APP=1`.
    #[test]
    fn claude_accounts() {
        if std::env::var_os("FLORM_TEST_APP").is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("florm_accounts_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (conf, proj, pro, perso) = (dir.join("conf"), dir.join("proj"), dir.join("pro"), dir.join("perso"));
        for d in [&conf, &proj, &pro.join("projects/-p"), &perso] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(pro.join("projects/-p/s1.jsonl"), "{}").unwrap();
        let toml = format!("check_updates = false\nlsp = false\nclaude_accounts = [\"Pro={}\", \"Perso={}\"]\n", pro.display(), perso.display());
        std::fs::write(conf.join("settings.toml"), toml).unwrap();
        let _lock = config::TEST_CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("FLORM_CONFIG", &conf);
        let ctx = egui::Context::default();
        let mut app = App::with_ctx(&ctx, Some(proj.clone()));
        assert_eq!(app.claude_accounts().iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["Pro", "Perso"]);
        app.prefs.section = PrefSection::Claude;
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0))), ..Default::default() };
        for _ in 0..3 {
            let _ = crate::run_ui(&ctx, input.clone(), |ui| {
                egui::CentralPanel::default().show(ui, |ui| app.prefs_ui(ui));
            });
        }
        // the conversation of the Pro account goes on with the Perso one
        app.claude.session_id = Some("s1".into());
        app.claude_set_account("Perso".into());
        assert_eq!(app.claude.account, "Perso");
        app.claude_session_to_account();
        assert!(perso.join("projects/-p/s1.jsonl").is_file());
        assert_eq!((app.claude.session_id.as_deref(), app.claude.session_account.as_str()), (Some("s1"), "Perso"));
        // the quotas of each account apart
        assert_eq!((app.claude_limits_key("Pro"), app.claude_limits_key("Perso")), (String::new(), "Perso".to_string()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A rebase stopped on a conflict: its file opens by itself (once), the bar above it reads
    /// the rebase, a link of the block keeps a side, the rebase goes on to its end.
    /// `FLORM_TEST_APP=1`.
    #[test]
    fn conflicts_in_the_editor() {
        if std::env::var_os("FLORM_TEST_APP").is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("florm_conflicts_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (conf, proj) = (dir.join("conf"), dir.join("proj"));
        std::fs::create_dir_all(&conf).unwrap();
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::write(conf.join("settings.toml"), "check_updates = false\nlsp = false\n").unwrap();
        let g = |args: &[&str]| git::run(&proj, args);
        g(&["init", "-q", "-b", "master"]).unwrap();
        for (k, v) in [("user.name", "t"), ("user.email", "t@t"), ("commit.gpgsign", "false")] {
            g(&["config", k, v]).unwrap();
        }
        std::fs::write(proj.join("f.py"), "a = 1\nb = 1\n").unwrap();
        g(&["add", "f.py"]).unwrap();
        g(&["commit", "-qm", "base"]).unwrap();
        g(&["checkout", "-qb", "feature"]).unwrap();
        std::fs::write(proj.join("f.py"), "a = 2\nb = 1\n").unwrap();
        g(&["commit", "-qam", "mine"]).unwrap();
        g(&["checkout", "-q", "master"]).unwrap();
        std::fs::write(proj.join("f.py"), "a = 3\nb = 1\n").unwrap();
        g(&["commit", "-qam", "theirs"]).unwrap();
        g(&["checkout", "-q", "feature"]).unwrap();
        assert!(g(&["-c", "merge.conflictStyle=diff3", "rebase", "master"]).is_err());
        let _lock = config::TEST_CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("FLORM_CONFIG", &conf);
        let ctx = egui::Context::default();
        let mut app = App::with_ctx(&ctx, Some(proj.clone()));
        app.repo = Some(proj.clone());
        app.repos = vec![proj.clone()];
        let st = git::status(&proj).unwrap();
        app.conflicts_found(&proj, &st);
        app.git.status = Some(Arc::new(st.clone()));
        let repo = app.conflicts.open_pending.take().expect("the first file opens");
        assert!(app.open_next_conflict(&repo, None));
        let i = app.active;
        assert_eq!(app.docs[i].path.as_deref(), Some(proj.join("f.py").as_path()));
        // the same stop seen again (a refresh): nothing opens a second time
        app.conflicts_found(&proj, &st);
        assert!(app.conflicts.open_pending.is_none());
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0))), ..Default::default() };
        for _ in 0..3 {
            let _ = crate::run_ui(&ctx, input.clone(), |ui| {
                egui::CentralPanel::default().show(ui, |ui| app.pane_ui(ui, 0));
            });
        }
        let info = app.conflicts.info.clone().expect("the rebase is read").2;
        assert_eq!((info.branch.as_str(), info.onto.as_str(), info.step), ("feature", "master", Some((1, 1))));
        // « Garder le bleu » (your commit, in a rebase) after the <<<<<<<
        let start = app.docs[i].conflicts()[0].start;
        app.docs[i].conflict_pick = Some((start, Some(document::Resolution::Theirs)));
        app.conflict_picked(i);
        assert_eq!(app.docs[i].rope.to_string(), "a = 2\nb = 1\n");
        assert!(app.save(i));
        g(&["add", "f.py"]).unwrap();
        g(&["-c", "core.editor=true", "rebase", "--continue"]).unwrap();
        assert_eq!(git::operation(&proj), None);
        assert_eq!(g(&["log", "--format=%s"]).unwrap().lines().collect::<Vec<_>>(), ["mine", "theirs", "base"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Too many tabs: the arrows appear, the wheel moves the strip. `FLORM_TEST_APP=1`.
    #[test]
    fn many_tabs_scroll() {
        if std::env::var_os("FLORM_TEST_APP").is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("florm_tabs_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (conf, proj) = (dir.join("conf"), dir.join("proj"));
        std::fs::create_dir_all(&conf).unwrap();
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::write(conf.join("settings.toml"), "check_updates = false\nlsp = false\n").unwrap();
        let _lock = config::TEST_CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("FLORM_CONFIG", &conf);
        let ctx = egui::Context::default();
        let mut app = App::with_ctx(&ctx, Some(proj.clone()));
        for k in 0..40 {
            let p = proj.join(format!("fichier_numero_{k}.py"));
            std::fs::write(&p, "").unwrap();
            app.open_path(p);
        }
        app.activate_tab(0);
        let screen = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 600.0)));
        let id = egui::Id::unique("tabs").with(None::<u8>);
        let frame = |app: &mut App, events: Vec<egui::Event>| {
            let _ = crate::run_ui(&ctx, egui::RawInput { screen_rect: screen, events, ..Default::default() }, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    app.tabs_strip(ui, None);
                });
            });
        };
        for _ in 0..3 {
            frame(&mut app, Vec::new());
        }
        assert_eq!(ctx.data(|d| d.get_temp::<bool>(id.with("over"))), Some(true));
        let offset = || ctx.data(|d| d.get_temp::<(f32, f32)>(id.with("offset"))).unwrap().0;
        assert_eq!(offset(), 0.0);
        let at = egui::pos2(300.0, 15.0);
        frame(&mut app, vec![egui::Event::PointerMoved(at)]);
        for _ in 0..30 {
            frame(&mut app, vec![egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0.0, -60.0), phase: egui::TouchPhase::Move, modifiers: Default::default(), source: egui::MouseWheelSource::Unknown }]);
        }
        for _ in 0..10 {
            frame(&mut app, Vec::new());
        }
        assert!(offset() > 300.0, "{}", offset());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The screens drawn without a window: the welcome tab when nothing is open, the advanced
    /// preferences, the sidebar with icons hidden. `FLORM_TEST_APP=1`.
    #[test]
    fn screens_draw() {
        if std::env::var_os("FLORM_TEST_APP").is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("florm_screens_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (conf, proj) = (dir.join("conf"), dir.join("proj"));
        std::fs::create_dir_all(&conf).unwrap();
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::write(conf.join("settings.toml"), "check_updates = false\nlsp = false\nshow_menu_bar = false\n").unwrap();
        let _lock = config::TEST_CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("FLORM_CONFIG", &conf);
        let ctx = egui::Context::default();
        let mut app = App::with_ctx(&ctx, Some(proj.clone()));
        let screen = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0)));
        let frame = |app: &mut App| {
            let _ = crate::run_ui(&ctx, egui::RawInput { screen_rect: screen, ..Default::default() }, |ui| {
                app.sidebar(ui);
                app.central(ui);
            });
        };
        for _ in 0..2 {
            frame(&mut app);
        }
        // nothing open: the welcome page is a tab
        assert_eq!(app.docs.iter().map(|d| d.view.clone()).collect::<Vec<_>>(), [document::View::Welcome]);
        // a file takes its place
        std::fs::write(proj.join("a.py"), "").unwrap();
        app.open_path(proj.join("a.py"));
        assert_eq!(app.docs.len(), 1);
        assert_eq!(app.docs[0].view, document::View::Text);
        app.prefs.section = PrefSection::Advanced;
        app.open_settings();
        for _ in 0..2 {
            frame(&mut app);
        }
        // the preferences and Git are tabs: Échap goes back to the file, they stay open
        let views = |app: &App| app.docs.iter().map(|d| d.view).collect::<Vec<_>>();
        assert_eq!(views(&app), [document::View::Text, document::View::Settings]);
        app.exec(&ctx, Cmd::Escape);
        assert_eq!(app.docs[app.active].view, document::View::Text);
        app.open_git_view();
        frame(&mut app);
        assert_eq!(views(&app), [document::View::Text, document::View::Settings, document::View::Git]);
        assert!(app.showing(document::View::Git));
        // Ctrl+W closes it like any tab
        app.exec(&ctx, Cmd::CloseTab);
        assert_eq!(views(&app), [document::View::Text, document::View::Settings]);
        // kept with the session
        app.save_session();
        let again = App::with_ctx(&ctx, Some(proj.clone()));
        assert_eq!(views(&again), views(&app));
        // every view of the bottom panel, and the search page
        let all = |app: &mut App| {
            let _ = crate::run_ui(&ctx, egui::RawInput { screen_rect: screen, ..Default::default() }, |ui| {
                app.sidebar(ui);
                if app.bottom.is_some() {
                    app.bottom_panel(ui);
                }
                app.central(ui);
            });
        };
        app.open_search_tab();
        all(&mut app);
        all(&mut app);
        assert!(app.docs.iter().any(|d| d.view == document::View::Search));
        for (tab, ..) in BottomTab::ALL {
            app.show_bottom(tab, false);
            all(&mut app);
            all(&mut app);
            assert_eq!(app.bottom, Some(tab));
        }
        // Ctrl+K alone opens nothing (Ctrl+Shift+P is the palette); a chord still works
        let press = |app: &mut App, key: Key, modifiers: egui::Modifiers| {
            let ev = egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers };
            let _ = crate::run_ui(&ctx, egui::RawInput { screen_rect: screen, events: vec![ev], ..Default::default() }, |ui| app.handle_keys(ui.ctx()));
        };
        let sidebar = app.show_sidebar;
        press(&mut app, Key::K, egui::Modifiers::CTRL);
        assert!(app.overlay.is_none());
        press(&mut app, Key::B, egui::Modifiers::CTRL);
        assert_eq!(app.show_sidebar, !sidebar);
        // the palette: the views first (those in a tab too), then the commands
        app.open_overlay(Mode::Commands);
        let frame = |app: &mut App| {
            let _ = crate::run_ui(&ctx, egui::RawInput { screen_rect: screen, ..Default::default() }, |ui| app.overlay_ui(ui.ctx()));
        };
        let shown = |app: &App| {
            let o = app.overlay.as_ref().unwrap();
            o.filtered.iter().map(|&i| o.items.label(i).to_string()).collect::<Vec<_>>()
        };
        frame(&mut app);
        let list = shown(&app);
        for v in ["# Claude", "# Git", "# Pull requests (GitHub)", "# Terminal"] {
            assert!(list.iter().any(|l| l == v), "{v} in {list:?}");
        }
        let first_cmd = list.iter().position(|l| !l.starts_with("# ")).unwrap();
        assert!(first_cmd >= 4 && list[first_cmd..].iter().all(|l| !l.starts_with("# ")), "{list:?}");
        // `pull request` gives the view first, then the commands
        app.overlay.as_mut().unwrap().query = "pull request".into();
        frame(&mut app);
        let list = shown(&app);
        assert_eq!(list.first().map(String::as_str), Some("# Pull requests (GitHub)"), "{list:?}");
        assert!(list.len() > 1 && !list[1].starts_with('#'), "{list:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn readable_text_on_filled_buttons() {
        // white on dark fills (a blue accent), dark on light ones (yellow)
        assert_eq!(text_on(Color32::from_rgb(0x00, 0x7a, 0xcc)), Color32::WHITE);
        assert_ne!(text_on(Color32::from_rgb(0xe5, 0xc0, 0x7b)), Color32::WHITE);
        assert_ne!(text_on(Color32::from_rgb(0x98, 0xc3, 0x79)), Color32::WHITE);
    }

    #[test]
    fn path_completion_like_a_shell() {
        let dir = std::env::temp_dir().join(format!("florm_complete_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("addons/sale")).unwrap();
        std::fs::create_dir_all(dir.join("addons/stock")).unwrap();
        std::fs::write(dir.join("addons/readme.md"), "").unwrap();
        std::fs::write(dir.join(".hidden"), "").unwrap();
        let sep = std::path::MAIN_SEPARATOR;
        // a single folder: completed with its separator
        assert_eq!(complete_path("add", &dir, false).0, format!("addons{sep}"));
        // several: as far as they agree
        let (done, found) = complete_path("addons/s", &dir, false);
        assert_eq!(done, "addons/s");
        assert_eq!(found.len(), 2);
        assert_eq!(complete_path("addons/sa", &dir, false).0, format!("addons/sale{sep}"));
        // folders only (open a folder), case-insensitive when nothing matches exactly
        assert_eq!(complete_path("addons/", &dir, true).1.len(), 2);
        assert_eq!(complete_path("addons/README", &dir, false).0, "addons/readme.md");
        // absolute paths, hidden files only with a dot
        let abs = format!("{}/", dir.display());
        assert!(complete_path(&abs, Path::new("/"), false).1.iter().all(|(n, _)| !n.starts_with('.')));
        assert_eq!(complete_path(&format!("{abs}.h"), Path::new("/"), false).0, format!("{abs}.hidden"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Time of a frame in the heavy views, without a window, on Florm's own repository:
    /// `FLORM_BENCH=1 cargo test --release bench_views -- --nocapture`.
    #[test]
    fn bench_views() {
        if std::env::var_os("FLORM_BENCH").is_none() {
            return;
        }
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let dir = std::env::temp_dir().join(format!("florm_bench_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("settings.toml"), "check_updates = false\nlsp = false\n").unwrap();
        let _lock = config::TEST_CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("FLORM_CONFIG", &dir);
        let ctx = egui::Context::default();
        let mut app = App::with_ctx(&ctx, Some(root.clone()));
        let screen = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0)));
        // one frame as `update` draws it, then its tessellation: (draw, tessellate)
        let frame = |app: &mut App, events: Vec<egui::Event>| {
            let t = Instant::now();
            app.process_jobs();
            let out = crate::run_ui(&ctx, egui::RawInput { screen_rect: screen, events, ..Default::default() }, |ui| {
                // the keys and the work that follows an edit, as in `update`
                let c = ui.ctx().clone();
                app.handle_keys(&c);
                app.editor_input(&c);
                app.update_live_lint(&c);
                app.update_find_live();
                app.status_bar(ui);
                app.sidebar(ui);
                if app.bottom.is_some() {
                    app.bottom_panel(ui);
                }
                app.central(ui);
            });
            let drawn = t.elapsed();
            let t = Instant::now();
            let _ = ctx.tessellate(out.shapes, out.pixels_per_point);
            (drawn, t.elapsed())
        };
        let run = |app: &mut App, name: &str, n: usize, events: &dyn Fn(usize) -> Vec<egui::Event>| {
            // warm up: caches, jobs
            for k in 0..5 {
                frame(app, events(k));
            }
            let (mut d, mut t, mut worst) = (Duration::ZERO, Duration::ZERO, Duration::ZERO);
            for k in 0..n {
                let (a, b) = frame(app, events(k));
                d += a;
                t += b;
                worst = worst.max(a + b);
            }
            let ms = |x: Duration| x.as_secs_f64() * 1000.0 / n as f64;
            eprintln!("{name:<28} dessin {:>6.2} ms  tessellation {:>5.2} ms  pire {:>6.2} ms", ms(d), ms(t), worst.as_secs_f64() * 1000.0);
        };
        let wait = |app: &mut App, done: &dyn Fn(&App) -> bool| {
            let t = Instant::now();
            while !done(app) && t.elapsed() < Duration::from_secs(20) {
                frame(app, Vec::new());
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        let none = |_: usize| Vec::new();
        let key = |k: egui::Key| egui::Event::Key { key: k, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
        let key_mod = |k: egui::Key, modifiers| egui::Event::Key { key: k, physical_key: None, pressed: true, repeat: false, modifiers };
        let editor_at = egui::pos2(900.0, 500.0);
        let wheel = move |k: usize| {
            let dy = if (k / 40) % 2 == 0 { -120.0 } else { 120.0 };
            vec![egui::Event::PointerMoved(editor_at), egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0.0, dy), phase: egui::TouchPhase::Move, modifiers: Default::default(), source: egui::MouseWheelSource::Unknown }]
        };
        let hover = move |k: usize| vec![egui::Event::PointerMoved(egui::pos2(300.0 + (k % 50) as f32 * 10.0, 300.0))];
        run(&mut app, "accueil", 60, &none);
        app.open_path(root.join("src/app/pulls.rs"));
        run(&mut app, "éditeur, immobile", 60, &none);
        run(&mut app, "éditeur, défilement", 160, &wheel);
        run(&mut app, "éditeur, souris qui bouge", 60, &hover);
        app.open_git_view();
        wait(&mut app, &|a| a.history.graph.is_some() && !a.history.loading);
        eprintln!("graphe : {} commits, vue {:?}", app.history.graph.as_ref().map_or(0, |g| g.commits.len()), app.docs[app.active].view);
        run(&mut app, "vue Git (graphe)", 60, &hover);
        app.file_history(root.clone(), "src/app.rs".into());
        wait(&mut app, &|a| a.line_history.as_ref().is_some_and(|l| !l.loading));
        run(&mut app, "historique du fichier", 60, &hover);
        // the conversation with Claude drawn from a long session (`FLORM_BENCH_TRANSCRIPT`)
        if let Some(t) = std::env::var_os("FLORM_BENCH_TRANSCRIPT") {
            app.exec(&ctx, crate::commands::by_id("claude").unwrap());
            let argv: Vec<String> = ["sh", "-c", "sleep 60"].iter().map(|s| s.to_string()).collect();
            app.claude.term = app.term.open_embedded(&ctx, &argv, root.clone(), &[]).ok();
            app.claude.dir = Some(root.clone());
            let mut tr = crate::transcript::Transcript::new(t.into());
            let start = Instant::now();
            tr.poll();
            eprintln!("{:<28} {:>6.0} ms ({} éléments)", "lire la session", start.elapsed().as_secs_f64() * 1000.0, tr.items.len());
            app.claude.transcript = Some(tr);
            app.claude.wish = Some("…".into());
            run(&mut app, "Claude, conversation", 60, &none);
            run(&mut app, "Claude, défilement", 160, &wheel);
        }
        // extreme files: a minified line of 2 MB (as it is, then wrapped), a log of 40 MB
        let typing = move |k: usize| {
            let e = if k % 2 == 0 { egui::Event::Text("a".into()) } else { key(egui::Key::Backspace) };
            vec![egui::Event::PointerMoved(editor_at), e]
        };
        let key_end = vec![key_mod(egui::Key::End, egui::Modifiers::COMMAND)];
        let min = dir.join("min.js");
        std::fs::write(&min, "var a={b:1,c:[2,3]};function f(x){return x*2+a.b}".repeat(40_000)).unwrap();
        app.open_path(min);
        app.focus_editor(&ctx);
        run(&mut app, "minifié 2 Mo, début", 60, &none);
        let v = app.docs[app.active].version;
        run(&mut app, "minifié 2 Mo, frappe début", 60, &typing);
        assert!(app.docs[app.active].version > v, "the typing reached the editor");
        frame(&mut app, key_end.clone());
        assert!(app.docs[app.active].primary_sel().head > 1_000_000, "at the end of the line");
        run(&mut app, "minifié 2 Mo, fin", 60, &none);
        run(&mut app, "minifié 2 Mo, frappe fin", 60, &typing);
        app.settings.word_wrap = true;
        run(&mut app, "minifié 2 Mo, à la ligne, fin", 60, &none);
        run(&mut app, "minifié, à la ligne, frappe", 60, &typing);
        app.settings.word_wrap = false;
        let log = dir.join("big.log");
        let line = "2026-11-25 14:03:12,345 INFO odoo.modules.loading: 42 modules loaded in 0.12s, 0 queries\n";
        std::fs::write(&log, line.repeat(40_000_000 / line.len())).unwrap();
        let t = Instant::now();
        app.open_path(log);
        app.focus_editor(&ctx);
        eprintln!("{:<28} {:>6.0} ms", "ouvrir un journal de 40 Mo", t.elapsed().as_secs_f64() * 1000.0);
        run(&mut app, "journal 40 Mo, défilement", 160, &wheel);
        run(&mut app, "journal 40 Mo, frappe début", 60, &typing);
        frame(&mut app, key_end);
        run(&mut app, "journal 40 Mo, frappe fin", 60, &typing);
        app.output = (0..5000).map(|k| format!("ligne de sortie numéro {k} : quelque chose s'est passé dans un outil")).collect();
        app.bottom = Some(BottomTab::Output);
        run(&mut app, "sortie, 5000 lignes", 60, &hover);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod open_tests {
    use super::*;

    /// A big file given at startup is read on a thread: the app is ready before it is read.
    #[test]
    fn a_big_file_at_startup_is_read_on_a_thread() {
        let dir = std::env::temp_dir().join(format!("florm_open_big_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("settings.toml"), "check_updates = false\nlsp = false\n").unwrap();
        let big = dir.join("big.log");
        std::fs::write(&big, "a line of a log\r\n".repeat(300_000)).unwrap();
        let _lock = config::TEST_CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("FLORM_CONFIG", &dir);
        let ctx = egui::Context::default();
        let mut app = App::with_ctx(&ctx, Some(big.clone()));
        let canon = crate::os::canon(&big);
        let t = Instant::now();
        while !app.docs.iter().any(|d| d.path.as_ref() == Some(&canon)) {
            assert!(t.elapsed() < Duration::from_secs(10));
            app.process_jobs();
            std::thread::sleep(Duration::from_millis(10));
        }
        let d = &app.docs[app.active];
        assert_eq!(d.path.as_ref(), Some(&canon));
        assert!(d.crlf);
        assert_eq!(d.rope.len_lines(), 300_001);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
