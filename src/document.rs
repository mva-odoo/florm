use crate::commands::Cmd;
use crate::diff::{self, Hunk};
use crate::highlight::{HlCache, Highlighting};
use crate::lint::Diagnostic;
use ropey::Rope;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

static CONTENT_IDS: AtomicU64 = AtomicU64::new(1);

fn next_content_id() -> u64 {
    CONTENT_IDS.fetch_add(1, Ordering::Relaxed)
}

/// A selection in char indices. `anchor == head` is a plain cursor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sel {
    pub anchor: usize,
    pub head: usize,
    /// Visual column to keep when moving vertically.
    pub goal: Option<usize>,
}

impl Sel {
    pub fn cursor(pos: usize) -> Self {
        Sel { anchor: pos, head: pos, goal: None }
    }
    pub fn range(anchor: usize, head: usize) -> Self {
        Sel { anchor, head, goal: None }
    }
    pub fn start(&self) -> usize {
        self.anchor.min(self.head)
    }
    pub fn end(&self) -> usize {
        self.anchor.max(self.head)
    }
    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Motion {
    Left,
    Right,
    Up,
    Down,
    WordLeft,
    WordRight,
    Home,
    End,
    PageUp,
    PageDown,
    DocStart,
    DocEnd,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum EditKind {
    Insert,
    Delete,
    Other,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GitMark {
    Added,
    Modified,
    Deleted,
}

#[derive(Clone, Copy, Debug)]
pub enum Drag {
    Normal(usize),
    Line(usize),
    Column(usize, usize),
}

/// One replacement per selection; `anchor`/`head` are offsets of the resulting
/// selection relative to the start of the inserted text.
pub struct Edit {
    pub start: usize,
    pub end: usize,
    pub text: String,
    pub anchor: usize,
    pub head: usize,
}

impl Edit {
    fn delete(start: usize, end: usize) -> Self {
        Edit { start, end, text: String::new(), anchor: 0, head: 0 }
    }
    fn stay(pos: usize, offset: usize) -> Self {
        Edit { start: pos, end: pos, text: String::new(), anchor: offset, head: offset }
    }
    fn insert(start: usize, end: usize, text: String) -> Self {
        let n = text.chars().count();
        Edit { start, end, text, anchor: n, head: n }
    }
}

struct Snapshot {
    rope: Rope,
    sels: Vec<Sel>,
    content: u64,
}

/// Chars between two visual columns kept for a long line (see `Document::vcol_marks`).
const VCOL_STEP: usize = 1024;

/// The visual columns of long lines at chars 0, `VCOL_STEP`, 2 × `VCOL_STEP`… (`Document::with_vcol_marks`):
/// counted only as far as asked, and kept across edits up to where the text changed (typing at the
/// end of a line of millions of chars counted it all again at each key).
#[derive(Default)]
struct VcolMarks {
    /// The text and its version they were counted in.
    text: Option<(u64, Rope)>,
    /// Per line: its marks, and whether they reach its end.
    lines: HashMap<usize, (Vec<usize>, bool)>,
}

/// How far the marks of a line are needed: to a char, or past a visual column.
enum MarksTo {
    Char(usize),
    Vcol(usize),
}

/// Pause in typing after which the symbols drawn at each frame are computed again.
const SYMBOLS_PAUSE: Duration = Duration::from_millis(300);

pub struct Document {
    pub uid: u64,
    pub rope: Rope,
    pub path: Option<PathBuf>,
    pub title_override: Option<String>,
    pub read_only: bool,
    pub sels: Vec<Sel>,
    pub primary: usize,
    /// Bumped on every change (cache key).
    pub version: u64,
    content_id: u64,
    saved_content: u64,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    last_edit: Option<(EditKind, Instant)>,
    pub last_change: Instant,
    pub syntax: String,
    pub highlight: HlCache,
    /// The problems shown: those of the linters and those of the language server together (each
    /// kept apart, so that one does not wipe out the other).
    pub diagnostics: Vec<Diagnostic>,
    lint_diagnostics: Vec<Diagnostic>,
    lsp_diagnostics: Vec<Diagnostic>,
    pub lint_version: u64,
    /// Linted and compared with git since opened (`App::analyze`): a tab is when first shown.
    pub analyzed: bool,
    /// The words the spell checker does not know, and the version they are of.
    pub spelling: Vec<crate::spell::Misspelled>,
    pub spell_version: u64,
    pub git_marks: HashMap<usize, GitMark>,
    /// File content in HEAD, the live diff is computed against it.
    pub git_base: Option<String>,
    pub hunks: Vec<Hunk>,
    pub diff_version: u64,
    /// Gutter line of the hunk whose inline diff is shown.
    pub peek: Option<usize>,
    /// Set by the inline diff popup to ask the app to switch to the inline diff view.
    pub request_inline_diff: bool,
    /// Symbol under the mouse pointer (char range), set by the editor view.
    pub hover_word: Option<(usize, usize)>,
    /// Lines (first, last) the user asked to give to Claude (✳ in the gutter).
    pub claude_pick: Option<(usize, usize)>,
    /// Tags of the test whose ▶ was clicked in the gutter.
    pub test_pick: Option<String>,
    /// A link above a conflict block was clicked: (its first line, the side kept; `None`:
    /// compare the two sides).
    pub conflict_pick: Option<(usize, Option<Resolution>)>,
    /// What the app found about a hovered symbol (its range, the text of the tooltip).
    pub hover_info: Option<((usize, usize), String)>,
    /// Where the hovered symbol is defined in the project (like Sublime Text): its range, the
    /// definitions (file, 0-based line, what, where) and how many more there are.
    pub hover_defs: Option<((usize, usize), Vec<(PathBuf, usize, String, String)>, usize)>,
    /// How the long lines are cut when the soft wrap is on.
    pub wraps: crate::wrap::Wraps,
    /// A definition clicked in the hover popup: the app opens it.
    pub goto_request: Option<(PathBuf, usize)>,
    /// The bulb of the cursor line was clicked: the app opens the corrections rapides.
    pub quick_fix_request: bool,
    /// Inline blame annotation: (line, document version, text).
    pub blame: Option<(usize, u64, String)>,
    /// The blame of the lines of HEAD (blame of the gutter): (key of the `git_base` it was read
    /// for, lines). The editor maps the lines of the buffer through `hunks`.
    pub blame_lines: Option<(u64, std::sync::Arc<Vec<crate::git::Blame>>)>,
    /// A commit clicked in the blame of the gutter: shown in the Git view by the app.
    pub blame_open: Option<String>,
    /// The commit of the line blame (`blame`, Ctrl+Shift+B) when it is committed: its window on hover.
    pub blame_commit: Option<crate::git::Blame>,
    /// The commit of the blame under the pointer, where it is, and whether its window opens under
    /// it (the line blame at the end of a line) or at its right (the column of the gutter).
    pub blame_hover: Option<(crate::git::Blame, eframe::egui::Rect, bool)>,
    pub mtime: Option<SystemTime>,
    /// The file was changed or deleted by another program while this one had unsaved changes:
    /// saving would lose the other version, the editor asks first.
    pub disk_change: Option<DiskChange>,
    pub crlf: bool,
    /// Encoding of the file on disk: kept when saving.
    pub encoding: Encoding,
    pub tab_size: usize,
    pub use_spaces: bool,
    // view state
    pub scroll_to_cursor: bool,
    pub center_cursor: bool,
    pub scroll_request: Option<f32>,
    pub scroll_y: f32,
    pub view_h: f32,
    pub page_lines: usize,
    pub drag: Option<Drag>,
    pub max_cols: usize,
    max_cols_version: u64,
    /// Visual columns of the long lines every `VCOL_STEP` chars, for the text as it was at
    /// (version, length): `vcol` and `col_at_vcol` do not count from the start of a minified line
    /// of millions of chars at each call (the cursor, the brackets, the text drawn at its end).
    vcol_marks: std::cell::RefCell<VcolMarks>,
    /// Char range picked in the search results, highlighted while it stays selected.
    pub flash: Option<(usize, usize, Instant)>,
    /// Editor panel showing the document (0 or 1 when split), `NO_PANE` until the app places it.
    pub pane: u8,
    /// Symbols of the text: (version, syntax, symbols).
    symbols_cache: Option<(u64, String, Vec<crate::symbols::Symbol>)>,
    /// Folded blocks: start of their first line (char position, follows the edits).
    pub folds: Vec<usize>,
    /// `hidden_ranges` for (version, folds, tab size): measured once, not at each frame.
    hidden_cache: std::cell::RefCell<Option<(u64, Vec<usize>, usize, Vec<(usize, usize)>)>>,
    /// Bookmarked lines, as the char position of their start (moved by the edits, like folds).
    pub bookmarks: Vec<usize>,
    /// The lines in a change of Claude (char position of their start): those waiting for a look,
    /// those looked at; what they were read for.
    review: [Vec<usize>; 2],
    pub review_seq: u64,
    /// Breakpoints of the debugger, kept like the bookmarks (char position of their line start).
    pub breakpoints: Vec<usize>,
    /// The conditions of breakpoints (`x > 3`, or `log: text {x}` for a logpoint): (start of their
    /// line, text), moved by the edits like the breakpoints.
    pub bp_conds: Vec<(usize, String)>,
    /// Right click in the column of the breakpoints: the app asks the condition of this line.
    pub bp_condition_request: Option<usize>,
    /// A breakpoint was put or taken away in the gutter: the debugger tells its adapter.
    pub breakpoints_changed: bool,
    /// The breakpoints kept for this file (closed and opened again) were given back.
    pub breakpoints_loaded: bool,
    /// Range searched by Ctrl+F "dans la sélection" (tinted in the editor).
    pub find_scope: Option<(usize, usize)>,
    conflicts_cache: Option<(u64, Vec<Conflict>)>,
    /// Merge conflicts were seen in this document (offer "mark as resolved" once they are gone).
    pub had_conflicts: bool,
    pub view: View,
    /// Image zoom (0 = fit to the window).
    pub zoom: f32,
    /// Screen position (x, bottom) of the primary cursor when drawn (completion popup).
    pub caret_screen: Option<(f32, f32)>,
    /// Suggestion of the AI completion shown in grey after the cursor: its place (char) and its
    /// text, not part of the file until Tab takes it.
    pub ghost: Option<(usize, String)>,
    /// Inlay hints of the language server (types, names of the parameters): (char position,
    /// text), sorted. Drawn before the char at their position, in columns of their own; moved by
    /// the edits, dropped from the lines changed until the server sends them again.
    pub inlays: Vec<(usize, String)>,
    /// The version of the text the inlay hints were last asked for.
    pub inlays_asked: Option<u64>,
    /// Semantic tokens of the language server: (start char, end char, kind of
    /// `lsp::semantic_kind`), sorted; moved and dropped by the edits like the inlay hints.
    pub semantic: Vec<(usize, usize, u8)>,
    pub semantic_asked: Option<u64>,
    /// Code lenses of the language server (« ▶ Run », « 3 implementations »): (char position, the
    /// lens as the server sent it, its title and command once known), moved like the inlay hints.
    pub lenses: Vec<(usize, serde_json::Value, Option<(String, serde_json::Value)>)>,
    pub lenses_asked: Option<u64>,
    /// A lens clicked (its index in `lenses`): the app runs it.
    pub lens_click: Option<usize>,
    /// The snippet being filled: Tab goes to its next place, Shift+Tab back.
    pub snippet: Option<SnippetSession>,
    /// What Claude wrote for an inline edit (Ctrl+I), already in the text: kept or undone.
    pub proposal: Option<Proposal>,
    /// Lines of the inline edit being asked (Ctrl+I): the editor says where they are on the screen.
    pub ai_lines: Option<(usize, usize)>,
    /// Where the proposal (or the lines asked) is on the screen: x of the text, top and bottom of
    /// its lines in view; set by the editor.
    pub proposal_screen: Option<(f32, f32, f32)>,
    /// Alt+Shift+→: the selections before each widening and after it, so that Alt+Shift+← goes back.
    expand_stack: Vec<(Vec<Sel>, Vec<Sel>)>,
    /// Depth of the brackets at the start of each line (for their colors): (version, depths).
    /// Depth of the brackets at the start of the first lines (those shown up to now), for the
    /// syntax named: cut at the first line changed.
    bracket_depths: (String, Vec<u32>),
}

pub const NO_PANE: u8 = u8::MAX;

/// An inline edit of Claude put in the text: chars `start..end` replaced `old`; the request
/// (asked again by ↻). Kept by any other change of the text (`version` is the text with it).
#[derive(Clone, Debug, PartialEq)]
pub struct Proposal {
    pub start: usize,
    pub end: usize,
    pub old: String,
    pub request: String,
    pub version: u64,
}

/// A snippet inserted with places to fill (`$1`, `$2`… then `$0`): their char ranges in the text,
/// moved by the edits (a place grows with what is typed in it), and the one being filled.
#[derive(Clone, Debug, PartialEq)]
pub struct SnippetSession {
    pub stops: Vec<Vec<(usize, usize)>>,
    pub cur: usize,
}

/// What a tab shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum View {
    #[default]
    Text,
    /// The image file at `path`.
    Image,
    /// Rendered Markdown of the document with this uid (updated while it is edited).
    Preview(u64),
    /// An integrated terminal (its session id), in a tab.
    Terminal(u64),
    /// The guide of Florm (assets/guide.md).
    Help,
    /// The welcome page (logo, start actions, recent projects).
    Welcome,
    /// The pull requests of GitHub.
    PullRequests,
    /// Conversation with Claude Code, and the review of its changes.
    Claude,
    /// The Git view: branch, commit, graph of the commits and their diffs.
    Git,
    /// The preferences.
    Settings,
    /// The history of lines, of a file, a search in the commits or the reflog.
    History,
    /// A screen of an extension (its key in `ExtUi::views`).
    Ext(u64),
}

/// Files shown as images rather than text.
pub fn is_image(path: &Path) -> bool {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "svg")
}

/// A merge conflict block: lines of its markers (`<<<<<<<`, optional `|||||||`, `=======`, `>>>>>>>`).
#[derive(Clone, Debug, PartialEq)]
pub struct Conflict {
    pub start: usize,
    pub base: Option<usize>,
    pub mid: usize,
    pub end: usize,
    /// Labels after the markers ("HEAD", "feature/x").
    pub ours: String,
    pub theirs: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Resolution {
    Ours,
    Theirs,
    Both,
}

/// Conflict blocks of a text given as lines.
pub fn find_conflicts<'a>(lines: impl Iterator<Item = std::borrow::Cow<'a, str>>) -> Vec<Conflict> {
    let mut out = Vec::new();
    let mut cur: Option<(usize, Option<usize>, Option<usize>, String)> = None;
    for (i, l) in lines.enumerate() {
        let l = l.trim_end_matches(['\n', '\r']);
        if let Some(label) = l.strip_prefix("<<<<<<<") {
            cur = Some((i, None, None, label.trim().to_string()));
        } else if let Some((s, base, mid, ours)) = cur.as_mut() {
            if l.starts_with("|||||||") && mid.is_none() {
                *base = Some(i);
            } else if l.starts_with("=======") && mid.is_none() {
                *mid = Some(i);
            } else if let Some(label) = l.strip_prefix(">>>>>>>") {
                if let Some(m) = *mid {
                    out.push(Conflict { start: *s, base: *base, mid: m, end: i, ours: ours.clone(), theirs: label.trim().to_string() });
                }
                cur = None;
            }
        }
    }
    out
}

fn char_class(c: char) -> u8 {
    if c.is_whitespace() {
        0
    } else if c.is_alphanumeric() || c == '_' {
        1
    } else {
        2
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// What the bracket colors skip: strings, and comments to the end of the line.
struct BracketRules {
    comment: &'static str,
    single_quote_strings: bool,
}

impl BracketRules {
    fn of(syntax: &str) -> Self {
        let s = syntax.to_lowercase();
        let hash = ["python", "shell", "bash", "yaml", "toml", "ruby", "perl", "makefile", "dockerfile", "r"].iter().any(|k| s.contains(k));
        let comment = if hash { "#" } else if s.contains("sql") || s.contains("lua") || s.contains("haskell") { "--" } else { "//" };
        // in Rust and the C family a ' is a char or a lifetime, not a string
        let single_quote_strings = ["python", "javascript", "typescript", "shell", "bash", "sql", "php", "ruby", "yaml", "toml"].iter().any(|k| s.contains(k));
        BracketRules { comment, single_quote_strings }
    }
}

/// The depth after `chars` (one line) starting at `depth`; `out` gets each bracket of it with
/// its level (char index, level), strings and comments skipped.
fn scan_brackets(chars: impl Iterator<Item = char>, mut depth: u32, rules: &BracketRules, mut out: Option<&mut Vec<(usize, u32)>>) -> u32 {
    let cs: Vec<char> = chars.collect();
    let comment: Vec<char> = rules.comment.chars().collect();
    let mut quote: Option<char> = None;
    let mut i = 0;
    while i < cs.len() {
        let c = cs[i];
        if let Some(q) = quote {
            if c == '\\' {
                i += 2;
                continue;
            }
            if c == q {
                quote = None;
            }
        } else if c == '"' || c == '`' || (c == '\'' && rules.single_quote_strings) {
            quote = Some(c);
        } else if cs[i..].starts_with(&comment) {
            break;
        } else if matches!(c, '(' | '[' | '{') {
            if let Some(o) = out.as_deref_mut() {
                o.push((i, depth));
            }
            depth += 1;
        } else if matches!(c, ')' | ']' | '}') {
            depth = depth.saturating_sub(1);
            if let Some(o) = out.as_deref_mut() {
                o.push((i, depth));
            }
        }
        i += 1;
    }
    depth
}

/// The words of an identifier: "parseHTTPRequest_id" → parse, HTTP, Request, id.
fn ident_words(s: &str) -> Vec<String> {
    let cs: Vec<char> = s.chars().collect();
    let mut words = Vec::new();
    let mut cur = String::new();
    for (i, &c) in cs.iter().enumerate() {
        if !c.is_alphanumeric() {
            if !cur.is_empty() {
                words.push(std::mem::take(&mut cur));
            }
            continue;
        }
        let prev = i.checked_sub(1).map(|j| cs[j]);
        let next = cs.get(i + 1).copied();
        let boundary = c.is_uppercase()
            && prev.is_some_and(|p| p.is_lowercase() || p.is_ascii_digit() || (p.is_uppercase() && next.is_some_and(|n| n.is_lowercase())));
        if boundary && !cur.is_empty() {
            words.push(std::mem::take(&mut cur));
        }
        cur.push(c);
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    words
}

/// Each identifier of `s` changed with `f` (its words), the rest kept: punctuation, and the
/// spaces unless `join_spaces` (words separated by spaces make one identifier then).
fn per_ident(s: &str, join_spaces: bool, f: impl Fn(Vec<String>) -> String) -> String {
    let mut out = String::new();
    let mut ident = String::new();
    for c in s.chars().chain(std::iter::once('\u{0}')) {
        if c.is_alphanumeric() || c == '_' || c == '-' || (join_spaces && c == ' ' && !ident.trim().is_empty()) {
            ident.push(c);
            continue;
        }
        if !ident.is_empty() {
            // spaces after the last word stay after it
            let trail = ident.len() - ident.trim_end().len();
            let words = ident_words(&ident);
            out.push_str(&if words.is_empty() { ident.clone() } else { f(words) });
            out.push_str(&" ".repeat(trail));
            ident.clear();
        }
        if c != '\u{0}' {
            out.push(c);
        }
    }
    out
}

fn capitalized(w: &str) -> String {
    let mut c = w.chars();
    c.next().map(|f| f.to_uppercase().chain(c.flat_map(char::to_lowercase)).collect()).unwrap_or_default()
}

/// "parseHTTPRequest" → "parse_http_request".
pub fn snake_case(s: &str) -> String {
    per_ident(s, true, |w| w.iter().map(|x| x.to_lowercase()).collect::<Vec<_>>().join("_"))
}

/// "parse_http_request" → "parseHttpRequest".
pub fn camel_case(s: &str) -> String {
    per_ident(s, true, |w| w.iter().enumerate().map(|(i, x)| if i == 0 { x.to_lowercase() } else { capitalized(x) }).collect())
}

/// "le nom du champ" → "Le Nom Du Champ"; an identifier: "parse_http" → "Parse Http".
pub fn title_case(s: &str) -> String {
    per_ident(s, false, |w| w.iter().map(|x| capitalized(x)).collect::<Vec<_>>().join(" "))
}

fn pair_of(c: char) -> Option<char> {
    match c {
        '(' => Some(')'),
        '[' => Some(']'),
        '{' => Some('}'),
        '"' => Some('"'),
        '\'' => Some('\''),
        '`' => Some('`'),
        _ => None,
    }
}

/// HTML elements that never have a closing tag.
const VOID_HTML: &[&str] =
    &["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr"];

fn is_tag_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | ':' | '.' | '-')
}

/// Name of the tag at the start of `s` (after its '<'), if it is one.
fn tag_name(s: &str) -> Option<&str> {
    let first = s.chars().next()?;
    if !(first.is_alphabetic() || first == '_') {
        return None;
    }
    let end = s.find(|c: char| !is_tag_char(c)).unwrap_or(s.len());
    Some(&s[..end])
}

/// End (byte index after '>') of the tag starting at `s[0] == '<'`, quotes respected,
/// and whether it ends with "/>". None: the tag is not finished.
fn tag_end(s: &str) -> Option<(usize, bool)> {
    let mut quote = None;
    let mut prev = '<';
    for (i, c) in s.char_indices().skip(1) {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '>' => return Some((i + 1, prev == '/')),
            None => {}
        }
        prev = c;
    }
    None
}

/// The opening tag `text` ends inside (`<field name="x"`), if any: its name.
fn open_tag_before(text: &str) -> Option<&str> {
    // a few candidates: a '<' may sit inside an attribute value
    for (i, _) in text.rmatch_indices('<').take(20) {
        let rest = &text[i..];
        let Some(name) = tag_name(&rest[1..]) else { continue };
        if tag_end(rest).is_some() {
            return None;
        }
        // a quote left open: this '<' is in an attribute value (or the cursor is)
        let mut quote = None;
        for c in rest.chars() {
            match quote {
                Some(q) if c == q => quote = None,
                Some(_) => {}
                None if c == '"' || c == '\'' => quote = Some(c),
                None => {}
            }
        }
        if quote.is_some() {
            continue;
        }
        // `<br/` then '>': self-closing
        return (!rest.ends_with('/')).then_some(name);
    }
    None
}

/// The innermost element still open at the end of `text`.
fn unclosed_tag(text: &str, html: bool) -> Option<String> {
    let mut stack: Vec<&str> = Vec::new();
    let mut i = 0;
    while let Some(off) = text[i..].find('<') {
        let at = i + off;
        let rest = &text[at..];
        let skip_to = |end: &str| rest.find(end).map(|e| at + e + end.len());
        let next = if rest.starts_with("<!--") {
            skip_to("-->")
        } else if rest.starts_with("<![CDATA[") {
            skip_to("]]>")
        } else if rest.starts_with("<?") {
            skip_to("?>")
        } else if rest.starts_with("<!") {
            skip_to(">")
        } else if let Some(close) = rest.strip_prefix("</") {
            if let Some(name) = tag_name(close) {
                if let Some(k) = stack.iter().rposition(|n| *n == name) {
                    stack.truncate(k);
                }
            }
            skip_to(">")
        } else if let Some(name) = tag_name(&rest[1..]) {
            match tag_end(rest) {
                Some((e, self_closing)) => {
                    if !self_closing && !(html && VOID_HTML.contains(&name.to_ascii_lowercase().as_str())) {
                        stack.push(name);
                    }
                    Some(at + e)
                }
                None => None,
            }
        } else {
            Some(at + 1)
        };
        match next {
            Some(n) => i = n,
            None => break,
        }
    }
    stack.last().map(|s| s.to_string())
}

/// `map_pos` where a position at an insertion stays before the text inserted.
/// The matches of `re` in `rope` (chars), the empty ones left out, at most 100 000.
pub fn find_in(rope: &Rope, re: &regex::Regex) -> Vec<(usize, usize)> {
    let text = rope.to_string();
    let mut out = Vec::new();
    for m in re.find_iter(&text) {
        if m.start() == m.end() {
            continue;
        }
        out.push((rope.byte_to_char(m.start()), rope.byte_to_char(m.end())));
        if out.len() >= 100_000 {
            break;
        }
    }
    out
}

/// Bytes that two texts share at their start and at their end: (prefix, suffix), on char
/// boundaries, never overlapping. A rope and its earlier clone share the chunks the edits did not
/// touch: those are skipped by address, so this is cheap even on a large text.
pub fn common_ends(a: &Rope, b: &Rope) -> (usize, usize) {
    /// Bytes the two chunk sequences share, walking them in order.
    fn shared<'a>(mut ia: impl Iterator<Item = &'a str>, mut ib: impl Iterator<Item = &'a str>, rev: bool) -> usize {
        let (mut ca, mut cb): (&[u8], &[u8]) = (&[], &[]);
        let mut n = 0;
        loop {
            if ca.is_empty() {
                match ia.next() {
                    Some(c) => ca = c.as_bytes(),
                    None => return n,
                }
                continue;
            }
            if cb.is_empty() {
                match ib.next() {
                    Some(c) => cb = c.as_bytes(),
                    None => return n,
                }
                continue;
            }
            // the same chunk (shared by the clones): skipped whole
            if std::ptr::eq(ca, cb) {
                n += ca.len();
                (ca, cb) = (&[], &[]);
                continue;
            }
            let k = ca.len().min(cb.len());
            let (xa, xb) = if rev { (&ca[ca.len() - k..], &cb[cb.len() - k..]) } else { (&ca[..k], &cb[..k]) };
            let same = if rev { xa.iter().rev().zip(xb.iter().rev()).take_while(|(x, y)| x == y).count() } else { xa.iter().zip(xb).take_while(|(x, y)| x == y).count() };
            n += same;
            if same < k {
                return n;
            }
            if rev {
                (ca, cb) = (&ca[..ca.len() - k], &cb[..cb.len() - k]);
            } else {
                (ca, cb) = (&ca[k..], &cb[k..]);
            }
        }
    }
    let (la, lb) = (a.len_bytes(), b.len_bytes());
    let mut p = shared(a.chunks(), b.chunks(), false);
    let mut s = shared(a.chunks_at_byte(la).0.reversed(), b.chunks_at_byte(lb).0.reversed(), true).min(la.min(lb) - p);
    let cont = |r: &Rope, i: usize| i < r.len_bytes() && r.byte(i) & 0xC0 == 0x80;
    while p > 0 && (cont(a, p) || cont(b, p)) {
        p -= 1;
    }
    while s > 0 && (cont(a, la - s) || cont(b, lb - s)) {
        s -= 1;
    }
    (p, s)
}

fn map_pos_left(pos: usize, spans: &[(usize, usize, usize)]) -> usize {
    let mut d: isize = 0;
    for &(s, e, n) in spans {
        if pos > e || (pos == e && e > s) {
            d += n as isize - (e - s) as isize;
        } else if pos > s {
            return (s as isize + d) as usize;
        } else {
            break;
        }
    }
    (pos as isize + d) as usize
}

fn map_pos(pos: usize, spans: &[(usize, usize, usize)]) -> usize {
    let mut d: isize = 0;
    for &(s, e, n) in spans {
        if pos >= e {
            d += n as isize - (e - s) as isize;
        } else if pos > s {
            return (s as isize + d) as usize + n;
        } else {
            break;
        }
    }
    (pos as isize + d) as usize
}

/// Lines (0-based, inclusive) of a "go to line and select" request: "42", "10-20" (or "10..20",
/// "10 20"), "42:7" (column ignored); empty means the current line. Clamped to the file.
pub fn parse_line_range(spec: &str, nlines: usize, current: usize) -> Option<(usize, usize)> {
    let spec = spec.trim();
    if spec.is_empty() {
        return Some((current, current));
    }
    let n = nlines.max(1);
    let one = |s: &str| s.trim().split(':').next()?.trim().parse::<usize>().ok().map(|l| l.clamp(1, n) - 1);
    let parts: Vec<&str> = spec.split(['-', ' ']).flat_map(|p| p.split("..")).filter(|p| !p.trim().is_empty()).collect();
    match parts.as_slice() {
        [a] => one(a).map(|l| (l, l)),
        [a, b] => {
            let (a, b) = (one(a)?, one(b)?);
            Some((a.min(b), a.max(b)))
        }
        _ => None,
    }
}

/// Adapts a replacement to the case of the text it replaces: chat→chien, Chat→Chien, CHAT→CHIEN.
pub fn preserve_case(matched: &str, repl: &str) -> String {
    let letters: Vec<char> = matched.chars().filter(|c| c.is_alphabetic()).collect();
    if letters.is_empty() {
        return repl.to_string();
    }
    if letters.len() > 1 && letters.iter().all(|c| c.is_uppercase()) {
        return repl.to_uppercase();
    }
    if letters.iter().all(|c| c.is_lowercase()) {
        return repl.to_lowercase();
    }
    if letters[0].is_uppercase() && letters[1..].iter().all(|c| c.is_lowercase()) {
        let mut it = repl.chars();
        return match it.next() {
            Some(f) => f.to_uppercase().chain(it.flat_map(|c| c.to_lowercase())).collect(),
            None => String::new(),
        };
    }
    repl.to_string()
}

/// Replacements (char start, char end, new text) for the matches of `re` inside `scope` (char range).
pub fn replacements(
    rope: &Rope,
    re: &regex::Regex,
    repl: &str,
    regex_mode: bool,
    preserve: bool,
    scope: Option<(usize, usize)>,
) -> Vec<(usize, usize, String)> {
    let text = rope.to_string();
    let mut out = Vec::new();
    for caps in re.captures_iter(&text) {
        let m = caps.get(0).unwrap();
        if m.start() == m.end() {
            continue;
        }
        let (a, b) = (rope.byte_to_char(m.start()), rope.byte_to_char(m.end()));
        if scope.is_some_and(|(s, e)| a < s || b > e) {
            continue;
        }
        out.push((a, b, crate::search::expand_replacement(&caps, repl, regex_mode, preserve)));
    }
    out
}

pub fn build_regex(query: &str, case: bool, regex: bool, whole: bool) -> Result<regex::Regex, String> {
    let pat = if regex { query.to_string() } else { regex::escape(query) };
    let pat = if whole { format!(r"\b(?:{pat})\b") } else { pat };
    regex::RegexBuilder::new(&pat)
        .case_insensitive(!case)
        .multi_line(true)
        .build()
        .map_err(|e| e.to_string())
}

impl Document {
    /// The problems found by the linters (in Florm or external).
    pub fn set_lint_diagnostics(&mut self, v: Vec<Diagnostic>) {
        self.lint_diagnostics = v;
        self.merge_diagnostics();
    }

    /// The problems sent by the language server.
    /// The problems found by the linters (not the language server).
    pub fn lint_diagnostics(&self) -> &[Diagnostic] {
        &self.lint_diagnostics
    }

    pub fn set_lsp_diagnostics(&mut self, v: Vec<Diagnostic>) {
        self.lsp_diagnostics = v;
        self.merge_diagnostics();
    }

    fn merge_diagnostics(&mut self) {
        let mut all: Vec<Diagnostic> = self.lint_diagnostics.iter().chain(&self.lsp_diagnostics).cloned().collect();
        all.sort_by_key(|d| (d.line, d.col));
        self.diagnostics = all;
    }

    pub fn new(uid: u64, tab_size: usize, use_spaces: bool) -> Self {
        let cid = next_content_id();
        Document {
            uid,
            rope: Rope::new(),
            path: None,
            title_override: None,
            read_only: false,
            sels: vec![Sel::cursor(0)],
            primary: 0,
            version: 0,
            content_id: cid,
            saved_content: cid,
            undo: Vec::new(),
            redo: Vec::new(),
            last_edit: None,
            last_change: Instant::now(),
            syntax: "Plain Text".into(),
            highlight: HlCache::default(),
            diagnostics: Vec::new(),
            lint_diagnostics: Vec::new(),
            lsp_diagnostics: Vec::new(),
            lint_version: 0,
            analyzed: false,
            spelling: Vec::new(),
            spell_version: u64::MAX,
            git_marks: HashMap::new(),
            git_base: None,
            hunks: Vec::new(),
            diff_version: u64::MAX,
            peek: None,
            request_inline_diff: false,
            hover_word: None,
            claude_pick: None,
            test_pick: None,
            conflict_pick: None,
            hover_info: None,
            hover_defs: None,
            wraps: Default::default(),
            goto_request: None,
            quick_fix_request: false,
            blame: None,
            blame_lines: None,
            blame_open: None,
            blame_commit: None,
            blame_hover: None,
            mtime: None,
            disk_change: None,
            crlf: false,
            encoding: Encoding::Utf8,
            tab_size: tab_size.max(1),
            use_spaces,
            scroll_to_cursor: false,
            center_cursor: false,
            scroll_request: None,
            scroll_y: 0.0,
            view_h: 600.0,
            page_lines: 30,
            drag: None,
            max_cols: 0,
            max_cols_version: u64::MAX,
            vcol_marks: Default::default(),
            flash: None,
            pane: NO_PANE,
            symbols_cache: None,
            folds: Vec::new(),
            hidden_cache: Default::default(),
            bookmarks: Vec::new(),
            review: Default::default(),
            review_seq: 0,
            breakpoints: Vec::new(),
            bp_conds: Vec::new(),
            bp_condition_request: None,
            breakpoints_changed: false,
            breakpoints_loaded: false,
            find_scope: None,
            conflicts_cache: None,
            had_conflicts: false,
            view: View::Text,
            zoom: 0.0,
            caret_screen: None,
            ghost: None,
            inlays: Vec::new(),
            inlays_asked: None,
            semantic: Vec::new(),
            semantic_asked: None,
            lenses: Vec::new(),
            lenses_asked: None,
            lens_click: None,
            snippet: None,
            proposal: None,
            ai_lines: None,
            proposal_screen: None,
            expand_stack: Vec::new(),
            bracket_depths: (String::new(), Vec::new()),
        }
    }

    pub fn from_text(uid: u64, text: &str, tab_size: usize, use_spaces: bool) -> Self {
        let mut d = Self::new(uid, tab_size, use_spaces);
        d.rope = Rope::from_str(text);
        d
    }

    pub fn open(uid: u64, path: &Path, tab_size: usize, use_spaces: bool, hl: &Highlighting) -> Result<Self, String> {
        let mut d = Self::new(uid, tab_size, use_spaces);
        d.path = Some(path.to_path_buf());
        if is_image(path) && path.exists() {
            d.view = View::Image;
            d.read_only = true;
            return Ok(d);
        }
        if path.exists() {
            d.fill(Self::read(path)?);
        }
        let first: String = d.rope.line(0).chars().take(200).collect();
        d.syntax = hl.detect(Some(path), &first);
        Ok(d)
    }

    /// The text of the file `path`, read (can run on a thread: a big file read there does not hold
    /// up the window, see `Document::opened`).
    pub fn read(path: &Path) -> Result<Loaded, String> {
        let (text, encoding) = read_text(path)?;
        let crlf = text.contains("\r\n");
        let rope = if crlf { Rope::from_str(&text.replace("\r\n", "\n")) } else { Rope::from_str(&text) };
        Ok(Loaded { rope, encoding, crlf, mtime: std::fs::metadata(path).and_then(|m| m.modified()).ok() })
    }

    /// The document of `path`, from its text read by `Document::read`.
    pub fn opened(uid: u64, path: &Path, loaded: Loaded, tab_size: usize, use_spaces: bool, hl: &Highlighting) -> Self {
        let mut d = Self::new(uid, tab_size, use_spaces);
        d.path = Some(path.to_path_buf());
        d.fill(loaded);
        let first: String = d.rope.line(0).chars().take(200).collect();
        d.syntax = hl.detect(Some(path), &first);
        d
    }

    fn fill(&mut self, l: Loaded) {
        self.encoding = l.encoding;
        self.crlf = l.crlf;
        self.rope = l.rope;
        self.mtime = l.mtime;
        self.detect_indent();
    }

    /// Follow the file's own indentation style when it is obvious.
    fn detect_indent(&mut self) {
        let (mut tabs, mut spaces) = (0, 0);
        for line in self.rope.lines().take(2000) {
            match line.chars().next() {
                Some('\t') => tabs += 1,
                Some(' ') => spaces += 1,
                _ => {}
            }
        }
        if tabs > spaces * 2 {
            self.use_spaces = false;
        } else if spaces > tabs * 2 {
            self.use_spaces = true;
        }
    }

    pub fn title(&self) -> String {
        if let Some(t) = &self.title_override {
            return t.clone();
        }
        self.path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| t!("sans titre", "untitled").into())
    }

    pub fn is_dirty(&self) -> bool {
        !self.read_only && self.content_id != self.saved_content
    }

    pub fn is_pristine_empty(&self) -> bool {
        // a view tab (Claude, Docker…) is not an empty document
        self.view == View::Text && self.path.is_none() && !self.is_dirty() && self.rope.len_chars() == 0
    }

    pub fn save(&mut self, trim_trailing: bool, final_newline: bool) -> Result<(), String> {
        let path = self.path.clone().ok_or(t!("aucun chemin", "no path"))?;
        if trim_trailing {
            self.trim_trailing_whitespace();
        }
        if final_newline && self.rope.len_chars() > 0 && self.rope.char(self.rope.len_chars() - 1) != '\n' {
            // the cursors stay where they were (one at the end must not go onto the new line)
            let (end, sels, primary) = (self.rope.len_chars(), self.sels.clone(), self.primary);
            self.replace_keep(EditKind::Other, vec![(end, end, "\n".to_string())]);
            self.sels = sels;
            self.primary = primary;
        }
        let mut text = self.rope.to_string();
        if self.crlf {
            text = text.replace('\n', "\r\n");
        }
        let bytes = self.encoding.encode(&text)?;
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        write_atomic(&path, &bytes).map_err(|e| format!("{}: {e}", path.display()))?;
        self.saved_content = self.content_id;
        self.mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        self.disk_change = None;
        Ok(())
    }

    /// Replaces the whole text (formatter): one undo step, the cursor stays on its line and
    /// column. Returns false when nothing changed.
    pub fn replace_all(&mut self, text: &str) -> bool {
        if text == self.rope.to_string() {
            return false;
        }
        let head = self.primary_sel().head;
        let line = self.rope.char_to_line(head);
        let col = head - self.rope.line_to_char(line);
        self.checkpoint(EditKind::Other);
        let len = self.rope.len_chars();
        self.apply(&mut [(0, len, text.to_string())]);
        self.normalize();
        self.sels = vec![Sel::cursor(self.pos_of(line, col))];
        self.primary = 0;
        self.scroll_to_cursor = true;
        true
    }

    /// Saves in UTF-8 from now on (the document becomes modified).
    pub fn convert_to_utf8(&mut self) {
        if self.encoding != Encoding::Utf8 {
            self.encoding = Encoding::Utf8;
            self.saved_content = u64::MAX;
        }
    }

    pub fn reload_from_disk(&mut self) -> Result<(), String> {
        let path = self.path.clone().ok_or(t!("aucun chemin", "no path"))?;
        let (text, encoding) = read_text(&path)?;
        self.encoding = encoding;
        self.crlf = text.contains("\r\n");
        let text = text.replace("\r\n", "\n");
        if text != self.rope.to_string() {
            self.checkpoint(EditKind::Other);
            let len = self.rope.len_chars();
            let mut e = vec![(0, len, text)];
            self.apply(&mut e);
            self.normalize();
        }
        self.saved_content = self.content_id;
        self.mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        self.disk_change = None;
        Ok(())
    }

    // ------------------------------------------------------------------ helpers

    pub fn len(&self) -> usize {
        self.rope.len_chars()
    }

    pub fn char_at(&self, p: usize) -> Option<char> {
        (p < self.rope.len_chars()).then(|| self.rope.char(p))
    }

    pub fn slice(&self, a: usize, b: usize) -> String {
        self.rope.slice(a..b).to_string()
    }

    pub fn line_len(&self, line: usize) -> usize {
        let l = self.rope.line(line);
        let n = l.len_chars();
        if n > 0 && l.char(n - 1) == '\n' {
            n - 1
        } else {
            n
        }
    }

    pub fn line_text(&self, line: usize) -> String {
        let s = self.rope.line_to_char(line);
        self.slice(s, s + self.line_len(line))
    }

    /// Start of the next line (or end of buffer).
    pub fn line_end_incl(&self, line: usize) -> usize {
        if line + 1 < self.rope.len_lines() {
            self.rope.line_to_char(line + 1)
        } else {
            self.len()
        }
    }

    pub fn indent_len(&self, line: usize) -> usize {
        self.rope.line(line).chars().take(self.line_len(line)).take_while(|c| *c == ' ' || *c == '\t').count()
    }

    pub fn line_col(&self, pos: usize) -> (usize, usize) {
        let line = self.rope.char_to_line(pos);
        (line, pos - self.rope.line_to_char(line))
    }

    pub fn pos_of(&self, line: usize, col: usize) -> usize {
        let line = line.min(self.rope.len_lines() - 1);
        self.rope.line_to_char(line) + col.min(self.line_len(line))
    }

    /// Visual column (tabs expanded) of `col` in `line`.
    pub fn vcol(&self, line: usize, col: usize) -> usize {
        let hints = self.inlays_on(line);
        if !hints.is_empty() {
            return self.vcol_with(line, col, hints);
        }
        self.text_vcol(line, col)
    }

    /// Visual column of the text alone, without the inlay hints (tab stops).
    pub fn text_vcol(&self, line: usize, col: usize) -> usize {
        let ts = self.tab_size;
        // on a long line, from the mark before `col`
        let (from, mut v) = if col > VCOL_STEP {
            self.with_vcol_marks(line, MarksTo::Char(col), |m| {
                let k = (col / VCOL_STEP).min(m.len() - 1);
                (k * VCOL_STEP, m[k])
            })
        } else {
            (0, 0)
        };
        for c in self.rope.line(line).chars_at(from).take(col - from) {
            v = if c == '\t' { (v / ts + 1) * ts } else { v + 1 };
        }
        v
    }

    /// The inlay hints drawn inside line `line` (before one of its chars): none on a line cut by
    /// the soft wrap, whose rows are measured on the text alone. Those at its end are drawn after it,
    /// out of the columns (`eol_inlays`).
    pub fn inlays_on(&self, line: usize) -> &[(usize, String)] {
        if self.inlays.is_empty() || line >= self.rope.len_lines() || self.wraps.of(line).is_some() {
            return &[];
        }
        let start = self.rope.line_to_char(line);
        let end = start + self.line_len(line);
        let a = self.inlays.partition_point(|h| h.0 < start);
        let b = self.inlays.partition_point(|h| h.0 < end);
        &self.inlays[a..b]
    }

    /// The semantic tokens of line `line`, as (start column, end column, kind).
    pub fn semantic_on(&self, line: usize) -> Vec<(usize, usize, u8)> {
        if self.semantic.is_empty() || line >= self.rope.len_lines() {
            return Vec::new();
        }
        let start = self.rope.line_to_char(line);
        let end = start + self.line_len(line);
        let a = self.semantic.partition_point(|t| t.0 < start);
        self.semantic[a..].iter().take_while(|t| t.0 < end).map(|&(s, e, k)| (s - start, e.min(end) - start, k)).collect()
    }

    /// The inlay hints at the end of line `line` (after its last char).
    pub fn eol_inlays(&self, line: usize) -> impl Iterator<Item = &str> {
        let end = if line < self.rope.len_lines() { Some(self.rope.line_to_char(line) + self.line_len(line)) } else { None };
        let a = end.map_or(self.inlays.len(), |e| self.inlays.partition_point(|h| h.0 < e));
        self.inlays[a..].iter().take_while(move |h| Some(h.0) == end).map(|h| h.1.as_str())
    }

    /// Width in columns of the inlay hints before char `col` of the line (`hints` sorted).
    fn hints_at(hints: &[(usize, String)], start: usize, col: usize) -> usize {
        hints.iter().filter(|h| h.0 == start + col).map(|h| h.1.chars().count()).sum()
    }

    /// `vcol` of a line with inlay hints: each hint takes its columns before the char at its
    /// position (the tab stops are those of the text alone).
    fn vcol_with(&self, line: usize, col: usize, hints: &[(usize, String)]) -> usize {
        let ts = self.tab_size.max(1);
        let start = self.rope.line_to_char(line);
        let (mut t, mut extra) = (0, 0);
        for (i, c) in self.rope.line(line).chars().take(col).enumerate() {
            extra += Self::hints_at(hints, start, i);
            t = if c == '\t' { (t / ts + 1) * ts } else { t + 1 };
        }
        t + extra + Self::hints_at(hints, start, col)
    }

    /// `f` given the visual columns of `line` at chars 0, `VCOL_STEP`, 2 × `VCOL_STEP`… (counted
    /// once per version of the text).
    fn with_vcol_marks<R>(&self, line: usize, to: MarksTo, f: impl FnOnce(&[usize]) -> R) -> R {
        let mut cache = self.vcol_marks.borrow_mut();
        let cache = &mut *cache;
        if cache.text.as_ref().is_none_or(|(v, _)| *v != self.version) {
            // the text changed: the marks before the change stay, those of the lines after move
            match cache.text.take() {
                Some((_, old)) => {
                    let (p, s) = common_ends(&old, &self.rope);
                    let first = self.rope.byte_to_line(p);
                    let keep = (self.rope.byte_to_char(p) - self.rope.line_to_char(first)) / VCOL_STEP + 1;
                    let old_last = old.byte_to_line(old.len_bytes() - s);
                    let delta = self.rope.len_lines() as isize - old.len_lines() as isize;
                    let lines = std::mem::take(&mut cache.lines);
                    for (l, (mut m, done)) in lines {
                        if l < first {
                            cache.lines.insert(l, (m, done));
                        } else if l == first {
                            m.truncate(keep);
                            cache.lines.insert(l, (m, false));
                        } else if l > old_last {
                            cache.lines.insert((l as isize + delta) as usize, (m, done));
                        }
                    }
                }
                None => cache.lines.clear(),
            }
            cache.text = Some((self.version, self.rope.clone()));
        }
        let ts = self.tab_size;
        let (marks, done) = cache.lines.entry(line).or_insert_with(|| (vec![0], false));
        let enough = |m: &[usize]| match to {
            MarksTo::Char(c) => m.len() > c / VCOL_STEP,
            MarksTo::Vcol(t) => m.last().is_some_and(|&v| v > t),
        };
        if !*done && !enough(marks) {
            // counted on from the last mark
            let mut i = (marks.len() - 1) * VCOL_STEP;
            let mut v = *marks.last().unwrap_or(&0);
            let mut chars = self.rope.line(line).chars_at(i.min(self.rope.line(line).len_chars()));
            loop {
                let Some(c) = chars.next() else {
                    *done = true;
                    break;
                };
                v = if c == '\t' { (v / ts + 1) * ts } else { v + 1 };
                i += 1;
                if i % VCOL_STEP == 0 {
                    marks.push(v);
                    if enough(marks) {
                        break;
                    }
                }
            }
        }
        f(marks)
    }

    /// Whether line `line` takes more than `cols` visual columns: counted only up to there (a line
    /// of a minified file has millions of chars).
    pub fn wider_than(&self, line: usize, cols: usize) -> bool {
        let ts = self.tab_size;
        // at least one column per char, at most a tab's
        let n = self.line_len(line);
        if n > cols || n * ts.max(1) <= cols {
            return n > cols;
        }
        self.vcol(line, n) > cols
    }

    /// Char column whose visual position contains `target`.
    pub fn col_at_vcol(&self, line: usize, target: usize) -> usize {
        let ts = self.tab_size;
        let len = self.line_len(line);
        let hints = self.inlays_on(line);
        if !hints.is_empty() {
            // a click on a hint: the char after it
            let start = self.rope.line_to_char(line);
            let (mut t, mut extra) = (0, 0);
            for (i, c) in self.rope.line(line).chars().take(len).enumerate() {
                extra += Self::hints_at(hints, start, i);
                if target < t + extra {
                    return i;
                }
                let nt = if c == '\t' { (t / ts.max(1) + 1) * ts.max(1) } else { t + 1 };
                if nt + extra > target {
                    return i;
                }
                t = nt;
            }
            return len;
        }
        let (from, mut v) = if target > VCOL_STEP && len > VCOL_STEP {
            self.with_vcol_marks(line, MarksTo::Vcol(target), |m| {
                let k = m.partition_point(|&mv| mv <= target).saturating_sub(1);
                (k * VCOL_STEP, m[k])
            })
        } else {
            (0, 0)
        };
        for (i, c) in self.rope.line(line).chars_at(from).take(len.saturating_sub(from)).enumerate() {
            let nv = if c == '\t' { (v / ts + 1) * ts } else { v + 1 };
            if nv > target {
                return from + i;
            }
            v = nv;
        }
        len
    }

    /// The length of the longest line (the width to scroll to). While typing in a long file only
    /// the lines of the cursors are measured (only they can have grown): all of them once typing
    /// stops.
    pub fn update_max_cols(&mut self) {
        if self.max_cols_version == self.version {
            return;
        }
        let typing = self.last_change.elapsed() < Duration::from_millis(500);
        if typing && self.max_cols_version != u64::MAX && self.rope.len_lines() > 5_000 {
            for s in &self.sels {
                let l = self.rope.char_to_line(s.head.min(self.rope.len_chars()));
                self.max_cols = self.max_cols.max(self.rope.line(l).len_chars());
            }
            return;
        }
        self.max_cols = self.rope.lines().map(|l| l.len_chars()).max().unwrap_or(0);
        self.max_cols_version = self.version;
    }

    pub fn primary_sel(&self) -> Sel {
        self.sels[self.primary.min(self.sels.len() - 1)]
    }

    pub fn indent_unit(&self) -> String {
        if self.use_spaces {
            " ".repeat(self.tab_size)
        } else {
            "\t".into()
        }
    }

    /// The identifier at `pos`, None outside of a word.
    pub fn symbol_at(&self, pos: usize) -> Option<(usize, usize)> {
        let (ws, we) = self.word_at(pos);
        (we > ws).then_some((ws, we))
    }

    pub fn word_at(&self, pos: usize) -> (usize, usize) {
        let here = self.char_at(pos).is_some_and(is_word);
        let before = pos > 0 && self.char_at(pos - 1).is_some_and(is_word);
        if !here && !before {
            return (pos, pos);
        }
        let (mut s, mut e) = (pos, pos);
        while s > 0 && is_word(self.rope.char(s - 1)) {
            s -= 1;
        }
        while e < self.len() && is_word(self.rope.char(e)) {
            e += 1;
        }
        (s, e)
    }

    fn word_right(&self, pos: usize) -> usize {
        let len = self.len();
        let mut p = pos;
        if self.char_at(p) == Some('\n') {
            return p + 1;
        }
        while p < len && matches!(self.rope.char(p), ' ' | '\t') {
            p += 1;
        }
        if p < len && self.rope.char(p) != '\n' {
            let cls = char_class(self.rope.char(p));
            while p < len && self.rope.char(p) != '\n' && char_class(self.rope.char(p)) == cls {
                p += 1;
            }
        }
        p
    }

    fn word_left(&self, pos: usize) -> usize {
        let mut p = pos;
        if p > 0 && self.rope.char(p - 1) == '\n' {
            return p - 1;
        }
        while p > 0 && matches!(self.rope.char(p - 1), ' ' | '\t') {
            p -= 1;
        }
        if p > 0 && self.rope.char(p - 1) != '\n' {
            let cls = char_class(self.rope.char(p - 1));
            while p > 0 && self.rope.char(p - 1) != '\n' && char_class(self.rope.char(p - 1)) == cls {
                p -= 1;
            }
        }
        p
    }

    pub fn matching_bracket(&self, pos: usize) -> Option<(usize, usize)> {
        const LIMIT: usize = 50_000;
        let check = |p: usize| -> Option<(usize, usize)> {
            let c = self.char_at(p)?;
            let (open, close, fwd) = match c {
                '(' => ('(', ')', true),
                '[' => ('[', ']', true),
                '{' => ('{', '}', true),
                ')' => ('(', ')', false),
                ']' => ('[', ']', false),
                '}' => ('{', '}', false),
                _ => return None,
            };
            let mut depth = 0i32;
            if fwd {
                for (i, ch) in self.rope.chars_at(p).enumerate().take(LIMIT) {
                    if ch == open {
                        depth += 1;
                    } else if ch == close {
                        depth -= 1;
                        if depth == 0 {
                            return Some((p, p + i));
                        }
                    }
                }
            } else {
                let mut it = self.rope.chars_at(p + 1);
                let mut i = p + 1;
                while let Some(ch) = it.prev() {
                    i -= 1;
                    if p - i > LIMIT {
                        break;
                    }
                    if ch == close {
                        depth += 1;
                    } else if ch == open {
                        depth -= 1;
                        if depth == 0 {
                            return Some((p, i));
                        }
                    }
                }
            }
            None
        };
        check(pos).or_else(|| if pos > 0 { check(pos - 1) } else { None })
    }

    /// (first, last) line covered by each selection.
    fn line_spans(&self) -> Vec<(usize, usize)> {
        self.sels
            .iter()
            .map(|s| {
                let l0 = self.rope.char_to_line(s.start());
                let mut l1 = self.rope.char_to_line(s.end());
                if l1 > l0 && s.end() == self.rope.line_to_char(l1) {
                    l1 -= 1;
                }
                (l0, l1)
            })
            .collect()
    }

    fn selected_lines(&self) -> Vec<usize> {
        let mut set = BTreeSet::new();
        for (a, b) in self.line_spans() {
            set.extend(a..=b);
        }
        set.into_iter().collect()
    }

    // ------------------------------------------------------------------ core editing

    fn touch(&mut self, from_line: usize) {
        self.version += 1;
        self.hover_info = None;
        self.hover_defs = None;
        self.content_id = next_content_id();
        self.highlight.invalidate(from_line);
        self.bracket_depths.1.truncate(from_line + 1);
        self.scroll_to_cursor = true;
        self.last_change = Instant::now();
    }

    pub fn end_coalesce(&mut self) {
        self.last_edit = None;
    }

    fn checkpoint(&mut self, kind: EditKind) {
        let now = Instant::now();
        let merge = kind != EditKind::Other
            && matches!(self.last_edit, Some((k, t)) if k == kind && now.duration_since(t).as_millis() < 1500);
        if !merge {
            self.undo.push(Snapshot { rope: self.rope.clone(), sels: self.sels.clone(), content: self.content_id });
            if self.undo.len() > 2000 {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
        self.last_edit = Some((kind, now));
    }

    /// Applies sorted, non-overlapping replacements. Returns the new start of each one.
    fn apply(&mut self, edits: &mut [(usize, usize, String)]) -> Vec<usize> {
        let len = self.rope.len_chars();
        // the inlay hints and semantic tokens of the lines changed are dropped (asked again after a
        // pause), the others move
        if !self.inlays.is_empty() || !self.semantic.is_empty() || !self.lenses.is_empty() {
            let mut prev = 0;
            let changed: Vec<(usize, usize)> = edits
                .iter()
                .map(|(s, e, _)| {
                    let s = (*s).max(prev).min(len);
                    let e = (*e).max(s).min(len);
                    prev = e;
                    let (ls, le) = (self.rope.char_to_line(s), self.rope.char_to_line(e));
                    (self.rope.line_to_char(ls), self.rope.line_to_char(le) + self.line_len(le))
                })
                .collect();
            let spans: Vec<(usize, usize, usize)> = edits.iter().map(|(s, e, t)| (*s, *e, t.chars().count())).collect();
            let hit = |p: usize| changed.iter().any(|(a, b)| p >= *a && p <= *b);
            let kept: Vec<(usize, String)> = std::mem::take(&mut self.inlays).into_iter().filter(|(p, _)| !hit(*p)).map(|(p, t)| (map_pos(p, &spans), t)).collect();
            self.inlays = kept;
            let sem: Vec<(usize, usize, u8)> =
                std::mem::take(&mut self.semantic).into_iter().filter(|(a, b, _)| !hit(*a) && !hit(*b)).map(|(a, b, k)| (map_pos(a, &spans), map_pos(b, &spans), k)).collect();
            self.semantic = sem;
            let lenses: Vec<_> = std::mem::take(&mut self.lenses).into_iter().filter(|l| !hit(l.0)).map(|(p, v, c)| (map_pos(p, &spans), v, c)).collect();
            self.lenses = lenses;
        }
        let mut delta: isize = 0;
        let mut prev_end = 0;
        let mut starts = Vec::with_capacity(edits.len());
        let mut min_line = usize::MAX;
        for (s, e, t) in edits.iter_mut() {
            *s = (*s).max(prev_end).min(len);
            *e = (*e).max(*s).min(len);
            let s2 = (*s as isize + delta) as usize;
            let e2 = (*e as isize + delta) as usize;
            let n = t.chars().count();
            if e2 > s2 || n > 0 {
                min_line = min_line.min(self.rope.char_to_line(s2));
                // the syntax tree follows the edit (parsed again incrementally)
                if self.highlight.uses_tree() {
                    self.highlight.tree_edit(crate::syntax_tree::input_edit(&self.rope, s2, e2, t));
                }
                if e2 > s2 {
                    self.rope.remove(s2..e2);
                }
                if n > 0 {
                    self.rope.insert(s2, t);
                }
            }
            starts.push(s2);
            delta += n as isize - (*e - *s) as isize;
            prev_end = *e;
        }
        if min_line != usize::MAX {
            self.touch(min_line);
        }
        if !self.folds.is_empty() {
            let spans: Vec<(usize, usize, usize)> = edits.iter().map(|(s, e, t)| (*s, *e, t.chars().count())).collect();
            let len = self.rope.len_chars();
            let mut f: Vec<usize> = self
                .folds
                .iter()
                .map(|&p| self.rope.line_to_char(self.rope.char_to_line(map_pos(p, &spans).min(len))))
                .collect();
            f.sort_unstable();
            f.dedup();
            self.folds = f;
        }
        if let Some(sn) = self.snippet.as_mut() {
            let spans: Vec<(usize, usize, usize)> = edits.iter().map(|(s, e, t)| (*s, *e, t.chars().count())).collect();
            for r in sn.stops.iter_mut().flatten() {
                // the start stays before what is typed at it, the end goes after
                let (a, b) = (map_pos_left(r.0, &spans), map_pos(r.1, &spans));
                *r = (a, b.max(a));
            }
        }
        if !self.bp_conds.is_empty() {
            let spans: Vec<(usize, usize, usize)> = edits.iter().map(|(s, e, t)| (*s, *e, t.chars().count())).collect();
            let len = self.rope.len_chars();
            let mut c: Vec<(usize, String)> = std::mem::take(&mut self.bp_conds)
                .into_iter()
                .map(|(p, t)| (self.rope.line_to_char(self.rope.char_to_line(map_pos(p, &spans).min(len))), t))
                .collect();
            c.sort_by_key(|x| x.0);
            c.dedup_by_key(|x| x.0);
            self.bp_conds = c;
        }
        let [waiting, seen] = &mut self.review;
        for marks in [&mut self.bookmarks, &mut self.breakpoints, waiting, seen] {
            if marks.is_empty() {
                continue;
            }
            let spans: Vec<(usize, usize, usize)> = edits.iter().map(|(s, e, t)| (*s, *e, t.chars().count())).collect();
            let len = self.rope.len_chars();
            let mut b: Vec<usize> = marks.iter().map(|&p| self.rope.line_to_char(self.rope.char_to_line(map_pos(p, &spans).min(len)))).collect();
            b.sort_unstable();
            b.dedup();
            *marks = b;
        }
        starts
    }

    /// One edit per selection (sorted like `self.sels`); selections are replaced by the edits' results.
    pub fn edit(&mut self, kind: EditKind, items: Vec<Edit>) {
        if items.iter().all(|e| e.start == e.end && e.text.is_empty()) {
            self.sels = items.iter().map(|e| Sel::range(e.start + e.anchor, e.start + e.head)).collect();
            self.normalize();
            self.scroll_to_cursor = true;
            return;
        }
        self.checkpoint(kind);
        let mut edits: Vec<(usize, usize, String)> = items.iter().map(|e| (e.start, e.end, e.text.clone())).collect();
        let starts = self.apply(&mut edits);
        self.sels = items.iter().zip(starts).map(|(e, s)| Sel::range(s + e.anchor, s + e.head)).collect();
        self.normalize();
    }

    /// Arbitrary replacements; existing selections are mapped through them.
    pub fn replace_keep(&mut self, kind: EditKind, mut edits: Vec<(usize, usize, String)>) {
        if edits.is_empty() {
            return;
        }
        edits.sort_by_key(|e| (e.0, e.1));
        self.checkpoint(kind);
        let old = self.sels.clone();
        self.apply(&mut edits);
        let spans: Vec<(usize, usize, usize)> = edits.iter().map(|(s, e, t)| (*s, *e, t.chars().count())).collect();
        self.sels = old
            .iter()
            .map(|s| Sel { anchor: map_pos(s.anchor, &spans), head: map_pos(s.head, &spans), goal: None })
            .collect();
        self.normalize();
    }

    pub fn set_text(&mut self, text: &str) {
        self.folds.clear();
        let len = self.len();
        self.replace_keep(EditKind::Other, vec![(0, len, text.to_string())]);
    }

    /// Sort, clamp and merge overlapping selections.
    pub fn normalize(&mut self) {
        let len = self.rope.len_chars();
        let prim_head = self.sels.get(self.primary).or(self.sels.last()).map(|s| s.head).unwrap_or(0);
        let mut v = std::mem::take(&mut self.sels);
        for s in v.iter_mut() {
            s.anchor = s.anchor.min(len);
            s.head = s.head.min(len);
        }
        v.sort_by_key(|s| (s.start(), s.end()));
        let mut out: Vec<Sel> = Vec::with_capacity(v.len());
        for s in v {
            if let Some(last) = out.last_mut() {
                let overlap = s.start() < last.end()
                    || s.start() == last.start()
                    || (s.is_empty() && s.head == last.end())
                    || (last.is_empty() && last.head == s.start());
                if overlap {
                    let (start, end) = (last.start(), last.end().max(s.end()));
                    let forward = last.anchor <= last.head;
                    *last = if forward { Sel::range(start, end) } else { Sel::range(end, start) };
                    continue;
                }
            }
            out.push(s);
        }
        if out.is_empty() {
            out.push(Sel::cursor(0));
        }
        self.primary = out
            .iter()
            .position(|s| s.start() <= prim_head && prim_head <= s.end())
            .unwrap_or(out.len() - 1);
        self.sels = out;
        self.reveal_cursors();
    }

    pub fn undo(&mut self) {
        if let Some(s) = self.undo.pop() {
            self.redo.push(Snapshot { rope: self.rope.clone(), sels: self.sels.clone(), content: self.content_id });
            self.restore(s);
        }
    }

    pub fn redo(&mut self) {
        if let Some(s) = self.redo.pop() {
            self.undo.push(Snapshot { rope: self.rope.clone(), sels: self.sels.clone(), content: self.content_id });
            self.restore(s);
        }
    }

    fn restore(&mut self, s: Snapshot) {
        // only what differs is changed: the syntax tree is told (parsed again incrementally, not
        // from scratch) and the colors are kept above it
        let (p, x) = common_ends(&self.rope, &s.rope);
        let (old, new) = (self.rope.len_bytes() - x, s.rope.len_bytes() - x);
        let line = self.rope.byte_to_line(p);
        if self.highlight.uses_tree() {
            let text = s.rope.byte_slice(p..new).to_string();
            self.highlight.tree_edit(crate::syntax_tree::input_edit(&self.rope, self.rope.byte_to_char(p), self.rope.byte_to_char(old), &text));
        }
        self.rope = s.rope;
        self.sels = s.sels;
        self.touch(line);
        self.content_id = s.content;
        self.normalize();
        self.last_edit = None;
    }

    // ------------------------------------------------------------------ commands

    pub fn exec(&mut self, cmd: Cmd, auto_pair: bool) {
        use Cmd::*;
        if self.read_only && cmd.modifies() {
            return;
        }
        match cmd {
            Move(m, extend) => self.move_sels(m, extend),
            Backspace => self.backspace(auto_pair),
            Delete => self.delete_forward(),
            DeleteWordBack => self.delete_word(false),
            DeleteWordForward => self.delete_word(true),
            DeleteToLineStart => self.delete_to_line_start(),
            Newline => self.newline(),
            Tab => self.tab(),
            Indent => self.indent(),
            Unindent => self.unindent(),
            SelectAll => {
                self.sels = vec![Sel::range(0, self.len())];
                self.primary = 0;
            }
            SelectLine => self.select_line(),
            SelectNext => self.select_next(),
            SelectAllOccurrences => self.select_all_occurrences(),
            SplitLines => self.split_lines(),
            AddCursorAbove => self.add_cursor(false),
            AddCursorBelow => self.add_cursor(true),
            DuplicateLine => self.duplicate(),
            DeleteLine => self.delete_line(),
            MoveLineUp => self.move_lines(true),
            MoveLineDown => self.move_lines(false),
            ToggleComment => self.toggle_comment(),
            JoinLines => self.join_lines(),
            InsertLineAfter => self.insert_line(true),
            InsertLineBefore => self.insert_line(false),
            UpperCase => self.transform_words(str::to_uppercase),
            LowerCase => self.transform_words(str::to_lowercase),
            SnakeCase => self.transform_words(snake_case),
            CamelCase => self.transform_words(camel_case),
            TitleCase => self.transform_words(title_case),
            SortLines => self.sort_lines(),
            UniqueLines => self.unique_lines(),
            ExpandSelection => self.expand_selection(),
            ShrinkSelection => self.shrink_selection(),
            GotoBracket => self.goto_bracket(),
            GitNextChange => self.goto_change(true),
            GitPrevChange => self.goto_change(false),
            GitRevertChange => {
                let line = self.rope.char_to_line(self.primary_sel().head);
                if self.diff_version != self.version {
                    self.refresh_diff();
                }
                if let Some(i) = self.hunks.iter().position(|h| h.contains(line)) {
                    self.revert_hunk(i);
                }
            }
            GitRevertFile => {
                if let Some(base) = self.git_base.clone() {
                    self.set_text(&base);
                    self.refresh_diff();
                }
            }
            Undo => self.undo(),
            Redo => self.redo(),
            _ => {}
        }
        self.scroll_to_cursor = true;
    }

    pub fn move_sels(&mut self, m: Motion, extend: bool) {
        let len = self.len();
        let nlines = self.rope.len_lines();
        let hidden = if self.folds.is_empty() { Vec::new() } else { self.hidden_ranges() };
        let page = self.page_lines.max(1) as isize;
        let new: Vec<Sel> = self
            .sels
            .iter()
            .map(|s| {
                let (pos, goal) = match m {
                    Motion::Left if !extend && !s.is_empty() => (s.start(), None),
                    Motion::Right if !extend && !s.is_empty() => (s.end(), None),
                    Motion::Left => (s.head.saturating_sub(1), None),
                    Motion::Right => ((s.head + 1).min(len), None),
                    // one row of the screen: inside a wrapped line, or to the next / previous line
                    // (`goal`: the column on the screen, the same as the visual one without wrap)
                    Motion::Up | Motion::Down if !self.wraps.is_empty() => {
                        let (line, col) = self.line_col(s.head);
                        let (k, x) = self.wraps.place(line, self.vcol(line, col));
                        let goal = s.goal.unwrap_or(x);
                        let down = matches!(m, Motion::Down);
                        let mut target = if down && k + 1 < self.wraps.rows(line) {
                            Some((line, k + 1))
                        } else if !down && k > 0 {
                            Some((line, k - 1))
                        } else {
                            let mut nl = line as isize + if down { 1 } else { -1 };
                            if let Some(&(s, e)) = hidden.iter().find(|(s, e)| (*s as isize..=*e as isize).contains(&nl)) {
                                nl = if down { e as isize + 1 } else { s as isize - 1 };
                            }
                            (nl >= 0 && (nl as usize) < nlines).then(|| (nl as usize, if down { 0 } else { self.wraps.rows(nl as usize) - 1 }))
                        };
                        match target.take() {
                            Some((tl, tk)) => {
                                let v = self.wraps.unplace(tl, tk, goal);
                                (self.pos_of(tl, self.col_at_vcol(tl, v)), Some(goal))
                            }
                            None => (if down { len } else { 0 }, Some(goal)),
                        }
                    }
                    Motion::Up | Motion::Down | Motion::PageUp | Motion::PageDown => {
                        let (line, col) = self.line_col(s.head);
                        let goal = s.goal.unwrap_or_else(|| self.vcol(line, col));
                        let delta = match m {
                            Motion::Up => -1,
                            Motion::Down => 1,
                            Motion::PageUp => -page,
                            _ => page,
                        };
                        let mut nl = line as isize + delta;
                        // jump over folded blocks
                        if let Some(&(s, e)) = hidden.iter().find(|(s, e)| (*s as isize..=*e as isize).contains(&nl)) {
                            nl = if delta < 0 { s as isize - 1 } else if e + 1 < nlines { e as isize + 1 } else { s as isize - 1 };
                        }
                        if nl < 0 {
                            (0, Some(goal))
                        } else if nl as usize >= nlines {
                            (len, Some(goal))
                        } else {
                            let nl = nl as usize;
                            (self.pos_of(nl, self.col_at_vcol(nl, goal)), Some(goal))
                        }
                    }
                    Motion::WordLeft => (self.word_left(s.head), None),
                    Motion::WordRight => (self.word_right(s.head), None),
                    Motion::Home => {
                        let (line, col) = self.line_col(s.head);
                        let ls = self.rope.line_to_char(line);
                        let ind = self.indent_len(line);
                        (if col == ind { ls } else { ls + ind }, None)
                    }
                    Motion::End => {
                        let line = self.rope.char_to_line(s.head);
                        (self.rope.line_to_char(line) + self.line_len(line), None)
                    }
                    Motion::DocStart => (0, None),
                    Motion::DocEnd => (len, None),
                };
                if extend {
                    Sel { anchor: s.anchor, head: pos, goal }
                } else {
                    Sel { anchor: pos, head: pos, goal }
                }
            })
            .collect();
        self.sels = new;
        self.normalize();
        self.scroll_to_cursor = true;
        self.last_edit = None;
    }

    pub fn insert_text(&mut self, text: &str, auto_pair: bool) {
        if self.read_only {
            return;
        }
        let text = text.replace("\r\n", "\n");
        let mut it = text.chars();
        let single = match (it.next(), it.next()) {
            (Some(c), None) => Some(c),
            _ => None,
        };
        let items: Vec<Edit> = self
            .sels
            .iter()
            .map(|s| {
                if let (Some(c), true) = (single, auto_pair) {
                    if let Some(e) = self.close_tag_edit(c, s) {
                        return e;
                    }
                    let next = self.char_at(s.head);
                    let prev = if s.start() > 0 { self.char_at(s.start() - 1) } else { None };
                    if s.is_empty() && matches!(c, ')' | ']' | '}' | '"' | '\'' | '`') && next == Some(c) {
                        return Edit::stay(s.head, 1);
                    }
                    if let Some(close) = pair_of(c) {
                        if !s.is_empty() {
                            let inner = self.slice(s.start(), s.end());
                            let n = inner.chars().count();
                            return Edit {
                                start: s.start(),
                                end: s.end(),
                                text: format!("{c}{inner}{close}"),
                                anchor: 1,
                                head: 1 + n,
                            };
                        }
                        let is_quote = c == close;
                        let next_ok = next.map_or(true, |n| n.is_whitespace() || ")]};,:".contains(n));
                        let prev_ok = !is_quote || prev.map_or(true, |p| !is_word(p) && p != c);
                        if next_ok && prev_ok {
                            return Edit { start: s.head, end: s.head, text: format!("{c}{close}"), anchor: 1, head: 1 };
                        }
                    }
                }
                Edit::insert(s.start(), s.end(), text.clone())
            })
            .collect();
        self.edit(EditKind::Insert, items);
    }

    /// XML / HTML: `>` ending an opening tag adds its closing tag after the cursor, `</` completes
    /// the closing tag of the innermost open element.
    fn close_tag_edit(&self, c: char, s: &Sel) -> Option<Edit> {
        let html = self.syntax.starts_with("HTML");
        if !s.is_empty() || !(html || self.syntax == "XML") {
            return None;
        }
        let h = s.head;
        match c {
            '>' => {
                let before = self.slice(h.saturating_sub(4000), h);
                let name = open_tag_before(&before)?;
                if html && VOID_HTML.contains(&name.to_ascii_lowercase().as_str()) {
                    return None;
                }
                let close = format!("</{name}>");
                let n = close.chars().count();
                if self.slice(h, (h + n).min(self.len())) == close {
                    return None;
                }
                Some(Edit { start: h, end: h, text: format!(">{close}"), anchor: 1, head: 1 })
            }
            '/' if h > 0 && self.char_at(h - 1) == Some('<') => {
                let before = self.slice(h.saturating_sub(200_000), h - 1);
                let name = unclosed_tag(&before, html)?;
                Some(Edit::insert(h, h, format!("/{name}>")))
            }
            _ => None,
        }
    }

    fn newline(&mut self) {
        let unit = self.indent_unit();
        let items: Vec<Edit> = self
            .sels
            .iter()
            .map(|s| {
                let (line, col) = self.line_col(s.start());
                let indent: String = self
                    .rope
                    .line(line)
                    .chars()
                    .take(col)
                    .take_while(|c| *c == ' ' || *c == '\t')
                    .collect();
                let prev = if col > 0 { self.char_at(s.start() - 1) } else { None };
                let next = self.char_at(s.end());
                let opens = matches!(prev, Some(':' | '{' | '(' | '['));
                let between = matches!((prev, next), (Some('{'), Some('}')) | (Some('('), Some(')')) | (Some('['), Some(']')));
                if between {
                    let t = format!("\n{indent}{unit}\n{indent}");
                    let off = 1 + indent.chars().count() + unit.chars().count();
                    Edit { start: s.start(), end: s.end(), text: t, anchor: off, head: off }
                } else if opens {
                    Edit::insert(s.start(), s.end(), format!("\n{indent}{unit}"))
                } else {
                    Edit::insert(s.start(), s.end(), format!("\n{indent}"))
                }
            })
            .collect();
        self.edit(EditKind::Other, items);
    }

    fn backspace(&mut self, auto_pair: bool) {
        let items: Vec<Edit> = self
            .sels
            .iter()
            .map(|s| {
                if !s.is_empty() {
                    return Edit::delete(s.start(), s.end());
                }
                let h = s.head;
                if h == 0 {
                    return Edit::stay(h, 0);
                }
                if auto_pair {
                    if let (Some(p), Some(n)) = (self.char_at(h - 1), self.char_at(h)) {
                        if pair_of(p) == Some(n) {
                            return Edit::delete(h - 1, h + 1);
                        }
                    }
                }
                let (_, col) = self.line_col(h);
                if self.use_spaces && col > 0 && self.slice(h - col, h).chars().all(|c| c == ' ') {
                    let rem = col % self.tab_size;
                    let n = if rem == 0 { self.tab_size } else { rem };
                    return Edit::delete(h - n.min(col), h);
                }
                Edit::delete(h - 1, h)
            })
            .collect();
        self.edit(EditKind::Delete, items);
    }

    fn delete_forward(&mut self) {
        let len = self.len();
        let items: Vec<Edit> = self
            .sels
            .iter()
            .map(|s| {
                if !s.is_empty() {
                    Edit::delete(s.start(), s.end())
                } else {
                    Edit::delete(s.head, (s.head + 1).min(len))
                }
            })
            .collect();
        self.edit(EditKind::Delete, items);
    }

    /// Cmd+⌫ on macOS: deletes back to the start of the line (the line break at its start).
    fn delete_to_line_start(&mut self) {
        let items: Vec<Edit> = self
            .sels
            .iter()
            .map(|s| {
                if !s.is_empty() {
                    return Edit::delete(s.start(), s.end());
                }
                let ls = self.rope.line_to_char(self.rope.char_to_line(s.head));
                Edit::delete(if ls == s.head { ls.saturating_sub(1) } else { ls }, s.head)
            })
            .collect();
        self.edit(EditKind::Other, items);
    }

    fn delete_word(&mut self, forward: bool) {
        let items: Vec<Edit> = self
            .sels
            .iter()
            .map(|s| {
                if !s.is_empty() {
                    Edit::delete(s.start(), s.end())
                } else if forward {
                    Edit::delete(s.head, self.word_right(s.head))
                } else {
                    Edit::delete(self.word_left(s.head), s.head)
                }
            })
            .collect();
        self.edit(EditKind::Other, items);
    }

    fn tab(&mut self) {
        let multi_line = self.sels.iter().any(|s| self.rope.char_to_line(s.start()) != self.rope.char_to_line(s.end()));
        if multi_line {
            return self.indent();
        }
        let items: Vec<Edit> = self
            .sels
            .iter()
            .map(|s| {
                let t = if self.use_spaces {
                    let (l, c) = self.line_col(s.start());
                    " ".repeat(self.tab_size - self.text_vcol(l, c) % self.tab_size)
                } else {
                    "\t".to_string()
                };
                Edit::insert(s.start(), s.end(), t)
            })
            .collect();
        self.edit(EditKind::Insert, items);
    }

    fn indent(&mut self) {
        let unit = self.indent_unit();
        let edits = self
            .selected_lines()
            .into_iter()
            .filter(|&l| self.line_len(l) > 0)
            .map(|l| {
                let s = self.rope.line_to_char(l);
                (s, s, unit.clone())
            })
            .collect();
        self.replace_keep(EditKind::Other, edits);
    }

    fn unindent(&mut self) {
        let edits = self
            .selected_lines()
            .into_iter()
            .filter_map(|l| {
                let s = self.rope.line_to_char(l);
                let n = if self.char_at(s) == Some('\t') {
                    1
                } else {
                    self.rope.line(l).chars().take(self.tab_size).take_while(|c| *c == ' ').count()
                };
                (n > 0).then(|| (s, s + n, String::new()))
            })
            .collect();
        self.replace_keep(EditKind::Other, edits);
    }

    fn select_line(&mut self) {
        let sels: Vec<Sel> = self
            .sels
            .iter()
            .map(|s| {
                let l0 = self.rope.char_to_line(s.start());
                let l1 = self.rope.char_to_line(s.end());
                Sel::range(self.rope.line_to_char(l0), self.line_end_incl(l1))
            })
            .collect();
        self.sels = sels;
        self.normalize();
    }

    fn select_next(&mut self) {
        if self.sels.iter().any(|s| s.is_empty()) {
            let sels: Vec<Sel> = self
                .sels
                .iter()
                .map(|s| {
                    if s.is_empty() {
                        let (a, b) = self.word_at(s.head);
                        Sel::range(a, b)
                    } else {
                        *s
                    }
                })
                .collect();
            self.sels = sels;
            self.normalize();
            return;
        }
        let prim = self.primary_sel();
        let needle = self.slice(prim.start(), prim.end());
        if needle.is_empty() {
            return;
        }
        let text = self.rope.to_string();
        let from_b = self.rope.char_to_byte(prim.end());
        let mut search_from = from_b;
        let mut wrapped = false;
        loop {
            let hit = match text[search_from..].find(&needle) {
                Some(i) => i + search_from,
                None => {
                    if wrapped {
                        return;
                    }
                    wrapped = true;
                    search_from = 0;
                    continue;
                }
            };
            if wrapped && hit >= from_b {
                return;
            }
            let cs = self.rope.byte_to_char(hit);
            if self.sels.iter().any(|s| s.start() == cs) {
                search_from = hit + needle.len();
                continue;
            }
            let ce = cs + needle.chars().count();
            self.sels.push(Sel::range(cs, ce));
            self.primary = self.sels.len() - 1;
            self.normalize();
            return;
        }
    }

    fn select_all_occurrences(&mut self) {
        let prim = self.primary_sel();
        let (a, b) = if prim.is_empty() { self.word_at(prim.head) } else { (prim.start(), prim.end()) };
        if a == b {
            return;
        }
        let needle = self.slice(a, b);
        let text = self.rope.to_string();
        let n = needle.chars().count();
        let sels: Vec<Sel> = text
            .match_indices(&needle)
            .map(|(i, _)| {
                let cs = self.rope.byte_to_char(i);
                Sel::range(cs, cs + n)
            })
            .collect();
        if !sels.is_empty() {
            self.sels = sels;
            self.primary = 0;
            self.normalize();
        }
    }

    fn split_lines(&mut self) {
        let mut out = Vec::new();
        for s in &self.sels {
            let l0 = self.rope.char_to_line(s.start());
            let l1 = self.rope.char_to_line(s.end());
            if s.is_empty() || l0 == l1 {
                out.push(*s);
                continue;
            }
            for l in l0..=l1 {
                let ls = self.rope.line_to_char(l);
                let a = if l == l0 { s.start() } else { ls };
                let b = if l == l1 { s.end() } else { ls + self.line_len(l) };
                if l == l1 && b == ls {
                    continue;
                }
                out.push(Sel::range(a, b));
            }
        }
        self.sels = out;
        self.primary = self.sels.len() - 1;
        self.normalize();
    }

    fn add_cursor(&mut self, down: bool) {
        let s = if down { *self.sels.last().unwrap() } else { self.sels[0] };
        let (line, col) = self.line_col(s.head);
        let goal = s.goal.unwrap_or_else(|| self.vcol(line, col));
        let nl = if down {
            line + 1
        } else {
            match line.checked_sub(1) {
                Some(l) => l,
                None => return,
            }
        };
        if nl >= self.rope.len_lines() {
            return;
        }
        let p = self.pos_of(nl, self.col_at_vcol(nl, goal));
        self.sels.push(Sel { anchor: p, head: p, goal: Some(goal) });
        self.primary = self.sels.len() - 1;
        self.normalize();
    }

    fn duplicate(&mut self) {
        let mut edits: Vec<(usize, usize, String)> = Vec::new();
        for s in &self.sels {
            if s.is_empty() {
                let l = self.rope.char_to_line(s.head);
                let ls = self.rope.line_to_char(l);
                if edits.last().is_some_and(|e| e.0 == ls) {
                    continue;
                }
                edits.push((ls, ls, format!("{}\n", self.line_text(l))));
            } else {
                edits.push((s.start(), s.start(), self.slice(s.start(), s.end())));
            }
        }
        self.replace_keep(EditKind::Other, edits);
    }

    fn delete_line(&mut self) {
        let len = self.len();
        let nl = self.rope.len_lines();
        let mut ranges: Vec<(usize, usize)> = self
            .line_spans()
            .into_iter()
            .map(|(l0, l1)| {
                let e = self.line_end_incl(l1);
                let mut s = self.rope.line_to_char(l0);
                if l1 + 1 >= nl && l0 > 0 && e == len {
                    s -= 1; // last line: also remove the preceding newline
                }
                (s, e)
            })
            .collect();
        ranges.sort();
        let mut merged: Vec<(usize, usize)> = Vec::new();
        for r in ranges {
            match merged.last_mut() {
                Some(last) if r.0 <= last.1 => last.1 = last.1.max(r.1),
                _ => merged.push(r),
            }
        }
        self.replace_keep(EditKind::Other, merged.into_iter().map(|(s, e)| (s, e, String::new())).collect());
    }

    fn move_lines(&mut self, up: bool) {
        let spans = self.line_spans();
        let first = spans.iter().map(|s| s.0).min().unwrap_or(0);
        let last = spans.iter().map(|s| s.1).max().unwrap_or(0);
        let nlines = self.rope.len_lines();
        if (up && first == 0) || (!up && last + 1 >= nlines) {
            return;
        }
        let (a, b) = if up { (first - 1, last) } else { (first, last + 1) };
        let mut lines: Vec<String> = (a..=b).map(|l| self.line_text(l)).collect();
        let shift: isize = if up {
            let x = lines.remove(0);
            let n = x.chars().count() as isize + 1;
            lines.push(x);
            -n
        } else {
            let x = lines.pop().unwrap();
            let n = x.chars().count() as isize + 1;
            lines.insert(0, x);
            n
        };
        let start = self.rope.line_to_char(a);
        let end = self.rope.line_to_char(b) + self.line_len(b);
        let new_sels: Vec<Sel> = self
            .sels
            .iter()
            .map(|s| Sel {
                anchor: (s.anchor as isize + shift) as usize,
                head: (s.head as isize + shift) as usize,
                goal: s.goal,
            })
            .collect();
        self.checkpoint(EditKind::Other);
        let mut e = vec![(start, end, lines.join("\n"))];
        self.apply(&mut e);
        self.sels = new_sels;
        self.normalize();
    }

    /// How a line is commented in this file: (start, end); None when the language is not known
    /// (no "#" guessed: it would break the code of a language commented otherwise).
    pub fn comment_tokens(&self) -> Option<(&'static str, Option<&'static str>)> {
        let path = self.path.as_deref();
        let ext = path.and_then(|p| p.extension()).and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
        let name = path.and_then(|p| p.file_name()).and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
        Some(match ext.as_str() {
            "rs" | "js" | "mjs" | "cjs" | "jsx" | "ts" | "tsx" | "mts" | "cts" | "c" | "h" | "cpp" | "hpp" | "cc" | "cxx" | "hh" | "m" | "java"
            | "go" | "cs" | "swift" | "kt" | "kts" | "scss" | "less" | "php" | "dart" | "scala" | "jsonc" | "json5" | "zig" | "proto"
            | "groovy" | "gradle" | "v" | "sv" | "glsl" | "hlsl" | "wgsl" | "sol" | "fs" | "fsx" | "odin" | "gleam" => ("//", None),
            "css" => ("/*", Some("*/")),
            "html" | "htm" | "xml" | "svg" | "xsd" | "xsl" | "xslt" | "vue" | "svelte" | "astro" | "md" | "markdown" | "rng" | "xaml"
            | "csproj" => ("<!--", Some("-->")),
            "sql" | "lua" | "hs" | "elm" | "ada" | "adb" | "ads" => ("--", None),
            "ml" | "mli" => ("(*", Some("*)")),
            "clj" | "cljs" | "cljc" | "edn" | "lisp" | "el" | "scm" | "rkt" | "asm" | "s" | "ini" => (";", None),
            "f90" | "f95" | "f03" | "f08" => ("!", None),
            "bat" | "cmd" => ("REM", None),
            "tex" | "sty" | "erl" | "hrl" | "m4" => ("%", None),
            "vim" => ("\"", None),
            "py" | "pyi" | "pyw" | "sh" | "bash" | "zsh" | "fish" | "ps1" | "psm1" | "rb" | "rake" | "gemspec" | "pl" | "pm" | "r" | "toml"
            | "yaml" | "yml" | "conf" | "cfg" | "nim" | "ex" | "exs" | "jl" | "tf" | "tfvars" | "hcl" | "cmake" | "mk" | "pyx" | "pxd"
            | "coffee" | "cr" | "nix" | "env" | "properties" | "gitignore" | "dockerignore" | "awk" | "tcl" | "graphql" | "gql" => ("#", None),
            _ if matches!(name.as_str(), "makefile" | "gnumakefile" | "dockerfile" | "containerfile" | "cmakelists.txt" | "gemfile" | "rakefile" | "pipfile" | "procfile" | ".gitignore" | ".dockerignore" | ".env" | ".bashrc" | ".zshrc" | ".profile")
                || name.starts_with("dockerfile")
                || name.starts_with(".env") => ("#", None),
            _ => match self.syntax.as_str() {
                "Rust" | "JavaScript" | "TypeScript" | "C" | "C++" | "Java" | "Go" | "C#" | "Objective-C" | "Scala" => ("//", None),
                "HTML" | "XML" | "Markdown" => ("<!--", Some("-->")),
                "Python" | "Ruby" | "Perl" | "Bourne Again Shell (bash)" | "Shell-Unix-Generic" | "YAML" | "TOML" | "Makefile" | "R" => ("#", None),
                "SQL" | "Lua" | "Haskell" => ("--", None),
                _ => return None,
            },
        })
    }

    fn toggle_comment(&mut self) {
        let Some((open, close)) = self.comment_tokens() else { return };
        let lines: Vec<usize> =
            self.selected_lines().into_iter().filter(|&l| !self.line_text(l).trim().is_empty()).collect();
        if lines.is_empty() {
            return;
        }
        let all_commented = lines.iter().all(|&l| self.line_text(l).trim_start().starts_with(open));
        let min_indent = lines.iter().map(|&l| self.indent_len(l)).min().unwrap_or(0);
        let mut edits = Vec::new();
        for &l in &lines {
            let text = self.line_text(l);
            let chars: Vec<char> = text.chars().collect();
            let ls = self.rope.line_to_char(l);
            if all_commented {
                let ind = self.indent_len(l);
                let mut n = open.chars().count();
                if chars.get(ind + n) == Some(&' ') {
                    n += 1;
                }
                edits.push((ls + ind, ls + ind + n, String::new()));
                if let Some(c) = close {
                    let t = text.trim_end();
                    if t.ends_with(c) {
                        let tlen = t.chars().count();
                        let mut cl = c.chars().count();
                        let mut st = tlen - cl;
                        if st > ind + n && chars.get(st - 1) == Some(&' ') {
                            st -= 1;
                            cl += 1;
                        }
                        if st >= ind + n {
                            edits.push((ls + st, ls + st + cl, String::new()));
                        }
                    }
                }
            } else {
                edits.push((ls + min_indent, ls + min_indent, format!("{open} ")));
                if let Some(c) = close {
                    let tlen = text.trim_end().chars().count();
                    edits.push((ls + tlen, ls + tlen, format!(" {c}")));
                }
            }
        }
        self.replace_keep(EditKind::Other, edits);
    }

    fn join_lines(&mut self) {
        let nl = self.rope.len_lines();
        let mut edits = Vec::new();
        let mut done = BTreeSet::new();
        for (l0, l1) in self.line_spans() {
            let l1 = if l1 == l0 { l0 + 1 } else { l1 };
            for l in l0..l1 {
                if l + 1 >= nl || !done.insert(l) {
                    continue;
                }
                let ls = self.rope.line_to_char(l);
                let trimmed = self.line_text(l).trim_end().chars().count();
                let next_start = self.rope.line_to_char(l + 1) + self.indent_len(l + 1);
                let sep = if trimmed == 0 || self.line_len(l + 1) == 0 { "" } else { " " };
                edits.push((ls + trimmed, next_start, sep.to_string()));
            }
        }
        self.replace_keep(EditKind::Other, edits);
    }

    fn insert_line(&mut self, after: bool) {
        let mut seen = BTreeSet::new();
        let items: Vec<Edit> = self
            .sels
            .iter()
            .filter(|s| seen.insert(self.rope.char_to_line(s.head)))
            .map(|s| {
                let l = self.rope.char_to_line(s.head);
                let ls = self.rope.line_to_char(l);
                let ind: String = self.line_text(l).chars().take(self.indent_len(l)).collect();
                if after {
                    let le = ls + self.line_len(l);
                    Edit::insert(le, le, format!("\n{ind}"))
                } else {
                    let k = ind.chars().count();
                    Edit { start: ls, end: ls, text: format!("{ind}\n"), anchor: k, head: k }
                }
            })
            .collect();
        self.edit(EditKind::Other, items);
    }

    /// Changes the selected text (or the word at each cursor) with `f`: case conversions.
    fn transform_words(&mut self, f: impl Fn(&str) -> String) {
        let items: Vec<Edit> = self
            .sels
            .iter()
            .map(|s| {
                let (a, b) = if s.is_empty() { self.word_at(s.head) } else { (s.start(), s.end()) };
                let t = f(&self.slice(a, b));
                let n = t.chars().count();
                Edit { start: a, end: b, text: t, anchor: 0, head: n }
            })
            .collect();
        self.edit(EditKind::Other, items);
    }

    /// Removes the lines seen before in the selection (the whole file without one), the first
    /// of each kept in its place.
    fn unique_lines(&mut self) {
        let nl = self.rope.len_lines();
        let spans: Vec<(usize, usize)> = if self.sels.iter().all(|s| s.is_empty()) {
            let last = if nl > 1 && self.line_len(nl - 1) == 0 { nl - 2 } else { nl - 1 };
            vec![(0, last)]
        } else {
            self.sels.iter().zip(self.line_spans()).filter(|(s, _)| !s.is_empty()).map(|(_, sp)| sp).collect()
        };
        let edits = spans
            .into_iter()
            .map(|(l0, l1)| {
                let mut seen = std::collections::HashSet::new();
                let lines: Vec<String> = (l0..=l1).map(|l| self.line_text(l)).filter(|t| seen.insert(t.clone())).collect();
                let s = self.rope.line_to_char(l0);
                let e = self.rope.line_to_char(l1) + self.line_len(l1);
                (s, e, lines.join("\n"))
            })
            .collect();
        self.replace_keep(EditKind::Other, edits);
    }

    /// Computes the depth of the brackets at the start of each line up to `upto` (the last one
    /// shown), from the first line changed since (not for very large files: no colors there).
    pub fn ensure_bracket_depths(&mut self, upto: usize) {
        if self.bracket_depths.0 != self.syntax {
            self.bracket_depths = (self.syntax.clone(), Vec::new());
        }
        if self.len() > 2_000_000 {
            self.bracket_depths.1.clear();
            return;
        }
        let upto = upto.min(self.rope.len_lines().saturating_sub(1));
        let depths = &mut self.bracket_depths.1;
        if depths.len() > upto {
            return;
        }
        let rules = BracketRules::of(&self.syntax);
        if depths.is_empty() {
            depths.push(0);
        }
        while depths.len() <= upto {
            let i = depths.len() - 1;
            let d = scan_brackets(self.rope.line(i).chars(), depths[i], &rules, None);
            depths.push(d);
        }
    }

    /// The brackets of line `l` and their level (0, 1, 2…): (char index in the line, level).
    /// Empty before `ensure_bracket_depths`, or for a very large file.
    pub fn bracket_levels(&self, l: usize) -> Vec<(usize, u32)> {
        let Some(d0) = self.bracket_depths.1.get(l).copied() else { return Vec::new() };
        // not on a very long line (a minified file), like the syntax colors: read again each frame
        if self.rope.line(l).len_bytes() > 10_000 {
            return Vec::new();
        }
        let mut out = Vec::new();
        scan_brackets(self.rope.line(l).chars(), d0, &BracketRules::of(&self.syntax), Some(&mut out));
        out
    }

    /// Alt+Shift+→: each selection grows to the next unit around it: the word, the inside of
    /// the string, the string with its quotes, the inside of the brackets, with the brackets, the
    /// line, the block of the same indentation, the whole text.
    fn expand_selection(&mut self) {
        let before = self.sels.clone();
        let new: Vec<Sel> = before.iter().map(|s| self.expanded(s.start(), s.end()).map_or(*s, |(a, b)| Sel::range(a, b))).collect();
        if new == before {
            return;
        }
        self.sels = new.clone();
        self.normalize();
        self.expand_stack.push((before, self.sels.clone()));
    }

    /// Alt+Shift+←: back to the selections before the last widening (if nothing moved since).
    fn shrink_selection(&mut self) {
        match self.expand_stack.pop() {
            Some((before, after)) if after == self.sels => {
                self.sels = before;
                self.primary = self.primary.min(self.sels.len().saturating_sub(1));
            }
            _ => self.expand_stack.clear(),
        }
    }

    /// The smallest unit strictly larger than `a..b` (see `expand_selection`): the next syntax
    /// node when the language has a tree (word, argument, call, statement, function…), else the
    /// word, the string, the brackets, the block.
    fn expanded(&self, a: usize, b: usize) -> Option<(usize, usize)> {
        if let Some(tree) = self.highlight.tree().filter(|t| t.root_node().end_byte() == self.rope.len_bytes()) {
            let (ba, bb) = (self.rope.char_to_byte(a), self.rope.char_to_byte(b));
            if let Some((x, y)) = crate::syntax_tree::grow(tree, ba, bb) {
                return Some((self.rope.byte_to_char(x), self.rope.byte_to_char(y)));
            }
        }
        let mut cands: Vec<(usize, usize)> = Vec::new();
        let (ws, we) = self.word_at(a);
        if ws <= a && we >= b {
            cands.push((ws, we));
        }
        // the string of the line around it (quotes paired from the start of the line)
        let line = self.rope.char_to_line(a);
        let ls = self.rope.line_to_char(line);
        let text: Vec<char> = self.line_text(line).chars().collect();
        if self.rope.char_to_line(b) == line {
            for q in ['"', '\'', '`'] {
                let mut open: Option<usize> = None;
                let mut k = 0;
                while k < text.len() {
                    if text[k] == '\\' {
                        k += 2;
                        continue;
                    }
                    if text[k] == q {
                        match open.take() {
                            None => open = Some(k),
                            Some(o) => {
                                let (qa, qb) = (ls + o, ls + k + 1);
                                if qa <= a && qb >= b {
                                    cands.push((qa + 1, qb - 1));
                                    cands.push((qa, qb));
                                }
                            }
                        }
                    }
                    k += 1;
                }
            }
        }
        // the brackets around it, each level: inside, then with them
        let mut from = a;
        for _ in 0..64 {
            let Some(open) = self.enclosing_open(from) else { break };
            let Some((_, close)) = self.matching_bracket(open) else { break };
            if close + 1 < b {
                break;
            }
            cands.push((open + 1, close));
            cands.push((open, close + 1));
            if open == 0 {
                break;
            }
            from = open;
        }
        // the lines: without their indentation, whole, then the block of the same indentation
        let (l0, l1) = (line, self.rope.char_to_line(b.max(a + 1) - 1).max(line));
        let start = self.rope.line_to_char(l0);
        let indent = self.line_text(l0).chars().take_while(|c| c.is_whitespace()).count();
        let end = self.rope.line_to_char(l1) + self.line_len(l1);
        cands.push((start + indent, end));
        cands.push((start, end));
        let depth = |l: usize| {
            let t = self.line_text(l);
            (!t.trim().is_empty()).then(|| t.chars().take_while(|c| c.is_whitespace()).count())
        };
        if let Some(d) = depth(l0) {
            let nl = self.rope.len_lines();
            let (mut top, mut bot) = (l0, l1);
            while top > 0 && depth(top - 1).is_none_or(|x| x >= d) {
                top -= 1;
            }
            while bot + 1 < nl && depth(bot + 1).is_none_or(|x| x >= d) {
                bot += 1;
            }
            cands.push((self.rope.line_to_char(top), self.rope.line_to_char(bot) + self.line_len(bot)));
        }
        cands.push((0, self.len()));
        cands.into_iter().filter(|&(x, y)| x <= a && y >= b && (x, y) != (a, b) && x <= y).min_by_key(|&(x, y)| y - x)
    }

    /// The opening bracket of the pair around `pos` (before it), if any.
    fn enclosing_open(&self, pos: usize) -> Option<usize> {
        const LIMIT: usize = 50_000;
        let mut depth = [0i32; 3];
        let mut it = self.rope.chars_at(pos);
        let mut i = pos;
        while let Some(ch) = it.prev() {
            i -= 1;
            if pos - i > LIMIT {
                return None;
            }
            let k = match ch {
                '(' | ')' => 0,
                '[' | ']' => 1,
                '{' | '}' => 2,
                _ => continue,
            };
            if matches!(ch, ')' | ']' | '}') {
                depth[k] += 1;
            } else if depth[k] == 0 {
                return Some(i);
            } else {
                depth[k] -= 1;
            }
        }
        None
    }

    fn sort_lines(&mut self) {
        let nl = self.rope.len_lines();
        let spans: Vec<(usize, usize)> = if self.sels.iter().all(|s| s.is_empty()) {
            let last = if nl > 1 && self.line_len(nl - 1) == 0 { nl - 2 } else { nl - 1 };
            vec![(0, last)]
        } else {
            self.sels.iter().zip(self.line_spans()).filter(|(s, _)| !s.is_empty()).map(|(_, sp)| sp).collect()
        };
        let edits = spans
            .into_iter()
            .map(|(l0, l1)| {
                let mut lines: Vec<String> = (l0..=l1).map(|l| self.line_text(l)).collect();
                lines.sort();
                let s = self.rope.line_to_char(l0);
                let e = self.rope.line_to_char(l1) + self.line_len(l1);
                (s, e, lines.join("\n"))
            })
            .collect();
        self.replace_keep(EditKind::Other, edits);
    }

    fn goto_bracket(&mut self) {
        let h = self.primary_sel().head;
        if let Some((_, b)) = self.matching_bracket(h) {
            self.sels = vec![Sel::cursor(b)];
            self.primary = 0;
        }
    }

    fn trim_trailing_whitespace(&mut self) {
        let edits: Vec<(usize, usize, String)> = (0..self.rope.len_lines())
            .filter_map(|l| {
                let t = self.line_text(l);
                // only spaces and tabs: ropey also ends lines at a form feed, a lone \r or
                // U+2028, which must stay
                let trimmed = t.trim_end_matches([' ', '\t']).chars().count();
                let full = t.chars().count();
                let ls = self.rope.line_to_char(l);
                (trimmed < full).then(|| (ls + trimmed, ls + full, String::new()))
            })
            .collect();
        self.replace_keep(EditKind::Other, edits);
    }

    // ------------------------------------------------------------------ git diff

    /// A key of the HEAD version of the file (`git_base`): the blame of the gutter is read again
    /// when it changes (after a commit), not at each edit.
    pub fn base_key(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.git_base.hash(&mut h);
        h.finish()
    }

    /// The hunks as (new_start, new_end, old_start, old count), for `committed_line_in`.
    pub fn hunk_spans(&self) -> Vec<(usize, usize, usize, usize)> {
        self.hunks.iter().map(|h| (h.new_start, h.new_end, h.old_start, h.old_lines.len())).collect()
    }

    pub fn refresh_diff(&mut self) {
        let hunks = match &self.git_base {
            Some(base) => diff::compute(base, &self.rope.to_string()),
            None => Vec::new(),
        };
        self.set_hunks(hunks, self.version);
    }

    /// The diff against HEAD computed (off the UI thread too) for `version` of the text.
    pub fn set_hunks(&mut self, hunks: Vec<diff::Hunk>, version: u64) {
        self.hunks = hunks;
        self.git_marks = diff::marks(&self.hunks);
        self.diff_version = version;
        if let Some(l) = self.peek {
            if !self.hunks.iter().any(|h| h.contains(l)) {
                self.peek = None;
            }
        }
    }

    /// Appends `# noqa: CODE` to `line` (or adds the codes to an existing `# noqa:`).
    pub fn add_noqa(&mut self, line: usize, codes: &[String]) {
        let text = self.line_text(line);
        let missing: Vec<&String> = codes.iter().filter(|c| !text.contains(c.as_str())).collect();
        if missing.is_empty() || (text.contains("# noqa") && !text.contains("# noqa:")) {
            return; // nothing to add, or a bare "# noqa" already ignores everything
        }
        let list = missing.iter().map(|c| c.as_str()).collect::<Vec<_>>().join(", ");
        let tail = if text.contains("# noqa:") { format!(", {list}") } else { format!("  # noqa: {list}") };
        let end = self.rope.line_to_char(line) + text.trim_end().chars().count();
        let line_end = self.rope.line_to_char(line) + self.line_len(line);
        self.replace_keep(EditKind::Other, vec![(end, line_end, tail)]);
    }

    /// Line in HEAD corresponding to buffer line `l` (None for a line added since HEAD).
    pub fn head_line(&self, l: usize) -> Option<usize> {
        let mut delta: isize = 0;
        for h in &self.hunks {
            // lines deleted just above `l` count too: in HEAD, they came before it
            if h.new_end <= l {
                delta += h.new_lines.len() as isize - h.old_lines.len() as isize;
            } else if l >= h.new_start && l < h.new_end {
                if h.old_lines.is_empty() {
                    return None;
                }
                return Some(h.old_start + (l - h.new_start).min(h.old_lines.len() - 1));
            } else {
                break;
            }
        }
        Some((l as isize - delta).max(0) as usize)
    }

    /// Puts back the HEAD version of one hunk (undoable).
    pub fn revert_hunk(&mut self, i: usize) {
        let Some(h) = self.hunks.get(i).cloned() else { return };
        let (nl, len) = (self.rope.len_lines(), self.len());
        let at = |l: usize| if l < nl { self.rope.line_to_char(l) } else { len };
        let (s, e) = (at(h.new_start), at(h.new_end));
        self.replace_keep(EditKind::Other, vec![(s, e, h.old_lines.concat())]);
        self.peek = None;
        self.refresh_diff();
    }

    pub fn goto_change(&mut self, forward: bool) {
        if self.diff_version != self.version {
            self.refresh_diff();
        }
        let line = self.rope.char_to_line(self.primary_sel().head);
        let h = if forward {
            self.hunks.iter().find(|h| h.mark_lines().start > line).or(self.hunks.first())
        } else {
            self.hunks.iter().rev().find(|h| h.mark_lines().start < line).or(self.hunks.last())
        };
        let Some(l) = h.map(|h| h.mark_lines().start) else { return };
        self.goto_line(l, 0);
        self.peek = Some(l);
    }

    // ------------------------------------------------------------------ merge conflicts

    pub fn conflicts(&mut self) -> Vec<Conflict> {
        if self.rope.len_bytes() > 8_000_000 {
            return Vec::new();
        }
        if self.conflicts_cache.as_ref().map(|c| c.0) != Some(self.version) {
            let c = find_conflicts(self.rope.lines().map(std::borrow::Cow::from));
            self.had_conflicts |= !c.is_empty();
            self.conflicts_cache = Some((self.version, c));
        }
        self.conflicts_cache.as_ref().unwrap().1.clone()
    }

    /// Replaces conflict block `c` by the chosen side(s), in one undoable edit.
    pub fn resolve_conflict(&mut self, c: &Conflict, how: Resolution) {
        let text = |a: usize, b: usize| -> String { (a..b).map(|l| self.rope.line(l).to_string()).collect() };
        let ours = text(c.start + 1, c.base.unwrap_or(c.mid));
        let theirs = text(c.mid + 1, c.end);
        let new = match how {
            Resolution::Ours => ours,
            Resolution::Theirs => theirs,
            Resolution::Both => ours + &theirs,
        };
        let a = self.rope.line_to_char(c.start);
        let b = self.rope.line_to_char((c.end + 1).min(self.rope.len_lines())).max(self.line_end_incl(c.end));
        self.replace_range(a, b, &new);
        let p = a.min(self.len());
        self.sels = vec![Sel::cursor(p)];
        self.primary = 0;
        self.scroll_to_cursor = true;
    }

    // ------------------------------------------------------------------ folding

    fn is_markdown(&self) -> bool {
        self.syntax == "Markdown" || self.syntax == "MultiMarkdown"
    }

    /// Lines of the block that can be folded under `line`: (first hidden, last hidden).
    pub fn fold_range(&self, line: usize) -> Option<(usize, usize)> {
        let n = self.rope.len_lines();
        let get = |i: usize| self.line_text(i);
        let end = if self.is_markdown() {
            crate::symbols::heading_end_with(n, line, get)
        } else {
            crate::symbols::block_end_with(n, line, self.tab_size, get)
        }?;
        (end > line).then_some((line + 1, end))
    }

    /// Cheap test for the gutter: the next non-blank line is indented deeper (or a Markdown heading).
    pub fn can_fold(&self, line: usize) -> bool {
        let head = self.line_text(line);
        if head.trim().is_empty() {
            return false;
        }
        if self.is_markdown() {
            return crate::symbols::heading_level(&head).is_some() && self.fold_range(line).is_some();
        }
        let ind = crate::symbols::indent_of(&head, self.tab_size);
        let n = self.rope.len_lines();
        (line + 1..n.min(line + 200))
            .map(|i| self.line_text(i))
            .find(|l| !l.trim().is_empty())
            .is_some_and(|l| crate::symbols::indent_of(&l, self.tab_size) > ind)
    }

    /// The lines in a change of Claude: true, it waits for a look.
    pub fn set_review_lines(&mut self, lines: &[(usize, bool)]) {
        let n = self.rope.len_lines();
        let at = |waits: bool| lines.iter().filter(|(l, w)| *w == waits && *l < n).map(|(l, _)| self.rope.line_to_char(*l)).collect();
        self.review = [at(true), at(false)];
    }

    pub fn review_lines(&self) -> HashMap<usize, bool> {
        let len = self.rope.len_chars();
        let [waiting, seen] = &self.review;
        let on = |v: &'_ Vec<usize>, waits: bool| v.iter().map(|&p| (self.rope.char_to_line(p.min(len)), waits)).collect::<Vec<_>>();
        on(seen, false).into_iter().chain(on(waiting, true)).collect()
    }

    pub fn bookmark_lines(&self) -> Vec<usize> {
        let len = self.len();
        let mut v: Vec<usize> = self.bookmarks.iter().map(|&p| self.rope.char_to_line(p.min(len))).collect();
        v.dedup();
        v
    }

    pub fn set_bookmark_lines(&mut self, lines: &[usize]) {
        let n = self.rope.len_lines();
        self.bookmarks = lines.iter().filter(|&&l| l < n).map(|&l| self.rope.line_to_char(l)).collect();
        self.bookmarks.sort_unstable();
        self.bookmarks.dedup();
    }

    pub fn breakpoint_lines(&self) -> Vec<usize> {
        let len = self.len();
        let mut v: Vec<usize> = self.breakpoints.iter().map(|&p| self.rope.char_to_line(p.min(len))).collect();
        v.dedup();
        v
    }

    pub fn set_breakpoint_lines(&mut self, lines: &[usize]) {
        let n = self.rope.len_lines();
        self.breakpoints = lines.iter().filter(|&&l| l < n).map(|&l| self.rope.line_to_char(l)).collect();
        self.breakpoints.sort_unstable();
        self.breakpoints.dedup();
    }

    /// The conditions of the breakpoints: line → condition (only lines with a breakpoint).
    pub fn breakpoint_conditions(&self) -> std::collections::HashMap<usize, String> {
        let lines = self.breakpoint_lines();
        let len = self.len();
        self.bp_conds.iter().map(|(p, c)| (self.rope.char_to_line((*p).min(len)), c.clone())).filter(|(l, _)| lines.contains(l)).collect()
    }

    /// The condition of the breakpoint of `line` (one is put there if needed); empty: a plain breakpoint.
    pub fn set_breakpoint_condition(&mut self, line: usize, cond: &str) {
        if line >= self.rope.len_lines() {
            return;
        }
        let at = self.rope.line_to_char(line);
        self.bp_conds.retain(|(p, _)| *p != at);
        if !cond.trim().is_empty() {
            self.bp_conds.push((at, cond.trim().to_string()));
            self.bp_conds.sort_by_key(|x| x.0);
        }
        if !self.breakpoint_lines().contains(&line) {
            let mut lines = self.breakpoint_lines();
            lines.push(line);
            lines.sort_unstable();
            self.set_breakpoint_lines(&lines);
        }
        self.breakpoints_changed = true;
    }

    /// Conditions given back (a file opened again).
    pub fn set_breakpoint_conditions(&mut self, conds: &std::collections::HashMap<usize, String>) {
        let n = self.rope.len_lines();
        self.bp_conds = conds.iter().filter(|(l, _)| **l < n).map(|(l, c)| (self.rope.line_to_char(*l), c.clone())).collect();
        self.bp_conds.sort_by_key(|x| x.0);
    }

    /// Puts or takes away the breakpoint of `line`; true when there is one now.
    pub fn toggle_breakpoint(&mut self, line: usize) -> bool {
        let mut lines = self.breakpoint_lines();
        let on = match lines.iter().position(|&l| l == line) {
            Some(i) => {
                lines.remove(i);
                // its condition goes with it
                let at = self.rope.line_to_char(line);
                self.bp_conds.retain(|(p, _)| *p != at);
                false
            }
            None => {
                lines.push(line);
                true
            }
        };
        lines.sort_unstable();
        self.set_breakpoint_lines(&lines);
        self.breakpoints_changed = true;
        on
    }

    /// Adds or removes the bookmark of the cursor line; true when it is now bookmarked.
    pub fn toggle_bookmark(&mut self) -> bool {
        let line = self.rope.char_to_line(self.primary_sel().head);
        let mut lines = self.bookmark_lines();
        let on = match lines.iter().position(|&l| l == line) {
            Some(i) => {
                lines.remove(i);
                false
            }
            None => {
                lines.push(line);
                true
            }
        };
        lines.sort_unstable();
        self.set_bookmark_lines(&lines);
        on
    }

    /// Moves the cursor to the next (or previous) bookmark, around the end of the file.
    pub fn goto_bookmark(&mut self, forward: bool) -> bool {
        let lines = self.bookmark_lines();
        let cur = self.rope.char_to_line(self.primary_sel().head);
        let target = if forward {
            lines.iter().find(|&&l| l > cur).or(lines.first())
        } else {
            lines.iter().rev().find(|&&l| l < cur).or(lines.last())
        };
        match target.copied() {
            Some(l) => {
                let ind = self.indent_len(l);
                self.goto_line(l, ind);
                true
            }
            None => false,
        }
    }

    pub fn fold_lines(&self) -> Vec<usize> {
        let len = self.len();
        self.folds.iter().map(|&p| self.rope.char_to_line(p.min(len))).collect()
    }

    pub fn is_folded(&self, line: usize) -> bool {
        self.fold_lines().contains(&line)
    }

    /// Hidden line ranges (inclusive), sorted and merged.
    pub fn hidden_ranges(&self) -> Vec<(usize, usize)> {
        if self.folds.is_empty() {
            return Vec::new();
        }
        if let Some((v, f, t, r)) = &*self.hidden_cache.borrow() {
            if *v == self.version && *f == self.folds && *t == self.tab_size {
                return r.clone();
            }
        }
        let out = self.hidden_ranges_now();
        *self.hidden_cache.borrow_mut() = Some((self.version, self.folds.clone(), self.tab_size, out.clone()));
        out
    }

    fn hidden_ranges_now(&self) -> Vec<(usize, usize)> {
        let mut v: Vec<(usize, usize)> = self.fold_lines().into_iter().filter_map(|l| self.fold_range(l)).collect();
        v.sort();
        let mut out: Vec<(usize, usize)> = Vec::new();
        for (s, e) in v {
            match out.last_mut() {
                Some(last) if s <= last.1 + 1 => last.1 = last.1.max(e),
                _ => out.push((s, e)),
            }
        }
        out
    }

    pub fn fold(&mut self, line: usize) -> bool {
        if self.fold_range(line).is_none() || self.is_folded(line) {
            return false;
        }
        self.folds.push(self.rope.line_to_char(line));
        self.folds.sort_unstable();
        // the cursors must stay visible: move those inside the block to its first line
        let (s, e) = self.fold_range(line).unwrap();
        let head = self.rope.line_to_char(line) + self.line_len(line);
        let rope = &self.rope;
        for sel in self.sels.iter_mut() {
            if (s..=e).contains(&rope.char_to_line(sel.head)) {
                *sel = Sel::cursor(head);
            }
        }
        self.normalize();
        true
    }

    pub fn unfold(&mut self, line: usize) -> bool {
        let before = self.folds.len();
        let lines = self.fold_lines();
        let keep: Vec<usize> = self.folds.iter().zip(lines).filter(|(_, l)| *l != line).map(|(p, _)| *p).collect();
        self.folds = keep;
        self.folds.len() != before
    }

    pub fn toggle_fold(&mut self, line: usize) {
        if !self.unfold(line) {
            self.fold(line);
        }
    }

    /// Folds the block containing the cursor (its own block when the line opens one).
    pub fn fold_at_cursor(&mut self) {
        let line = self.rope.char_to_line(self.primary_sel().head);
        let header = (0..=line).rev().take(5000).find(|&l| {
            !self.is_folded(l) && self.fold_range(l).is_some_and(|(s, e)| l == line || (s..=e).contains(&line))
        });
        if let Some(h) = header {
            self.fold(h);
        }
    }

    /// Unfolds the folds on the cursor line (or containing it).
    pub fn unfold_at_cursor(&mut self) {
        let line = self.rope.char_to_line(self.primary_sel().head);
        let lines = self.fold_lines();
        let hit: Vec<usize> = lines
            .into_iter()
            .filter(|&l| l == line || self.fold_range(l).is_some_and(|(s, e)| (s..=e).contains(&line)))
            .collect();
        for l in hit {
            self.unfold(l);
        }
    }

    /// Folds every class / function block (or the top-level blocks when no symbol is known).
    pub fn fold_all(&mut self) {
        let mut lines: Vec<usize> = self.symbols().iter().filter(|s| s.end > s.line).map(|s| s.line).collect();
        if lines.is_empty() {
            lines = (0..self.rope.len_lines()).filter(|&l| self.indent_len(l) == 0 && self.can_fold(l)).collect();
        }
        for l in lines {
            let p = self.rope.line_to_char(l);
            if !self.folds.contains(&p) {
                self.folds.push(p);
            }
        }
        self.folds.sort_unstable();
        // cursors inside a folded block go to its first visible line
        let hidden = self.hidden_ranges();
        let sels: Vec<Sel> = self
            .sels
            .iter()
            .map(|sel| {
                let l = self.rope.char_to_line(sel.head);
                match hidden.iter().find(|(s, e)| (*s..=*e).contains(&l)) {
                    Some(&(s, _)) => Sel::cursor(self.rope.line_to_char(s - 1) + self.line_len(s - 1)),
                    None => *sel,
                }
            })
            .collect();
        self.sels = sels;
        self.normalize();
    }

    pub fn unfold_all(&mut self) {
        self.folds.clear();
    }

    /// A cursor moved into a folded block (search, go to line…): open the block.
    pub fn reveal_cursors(&mut self) {
        if self.folds.is_empty() {
            return;
        }
        let heads: Vec<usize> = self.sels.iter().map(|s| self.rope.char_to_line(s.head)).collect();
        // the usual case, at each frame: no cursor hidden
        if !self.hidden_ranges().iter().any(|&(s, e)| heads.iter().any(|h| (s..=e).contains(h))) {
            return;
        }
        let lines = self.fold_lines();
        let open: Vec<usize> = lines
            .into_iter()
            .filter(|&l| self.fold_range(l).is_some_and(|(s, e)| heads.iter().any(|h| (s..=e).contains(h))))
            .collect();
        for l in open {
            self.unfold(l);
        }
    }

    /// Selects whole lines `a..=b` (with their line break) and shows them.
    /// Inserted snippet `e` at `base`: its first place selected (each place of the same number a
    /// cursor), and Tab goes on to the next ones when it has some.
    pub fn start_snippet(&mut self, base: usize, e: &crate::templates::Expanded) {
        let stops: Vec<Vec<(usize, usize)>> = e.stops.iter().map(|s| s.iter().map(|(a, b)| (base + a, base + b)).collect()).collect();
        self.snippet = Some(SnippetSession { stops, cur: 0 });
        self.select_snippet_stop();
        if !e.has_steps() {
            self.snippet = None;
        }
    }

    fn select_snippet_stop(&mut self) {
        let Some(sn) = &self.snippet else { return };
        let len = self.rope.len_chars();
        let sels: Vec<Sel> = sn.stops[sn.cur].iter().map(|&(a, b)| Sel::range(a.min(len), b.min(len))).collect();
        let last = sn.cur + 1 >= sn.stops.len();
        if !sels.is_empty() {
            self.sels = sels;
            self.primary = 0;
            self.normalize();
            self.scroll_to_cursor = true;
        }
        if last {
            // the last place: the snippet is done
            self.snippet = None;
        }
    }

    /// Tab (or Shift+Tab: `back`) while a snippet is filled: its next (previous) place. False when
    /// there is none, or the cursor left the place being filled (the snippet is then over).
    pub fn snippet_step(&mut self, back: bool) -> bool {
        let Some(sn) = &self.snippet else { return false };
        let head = self.primary_sel().head;
        if !sn.stops[sn.cur].iter().any(|&(a, b)| head >= a && head <= b) {
            self.snippet = None;
            return false;
        }
        let cur = if back { sn.cur.saturating_sub(1) } else { sn.cur + 1 };
        if let Some(sn) = self.snippet.as_mut() {
            sn.cur = cur.min(sn.stops.len() - 1);
        }
        self.select_snippet_stop();
        true
    }

    pub fn select_lines(&mut self, a: usize, b: usize) {
        let last = self.rope.len_lines().saturating_sub(1);
        let (a, b) = (a.min(last), b.min(last));
        self.goto_line(a, 0);
        self.sels = vec![Sel::range(self.rope.line_to_char(a), self.line_end_incl(b))];
        self.primary = 0;
        self.scroll_to_cursor = true;
        self.center_cursor = true;
    }

    /// Classes, functions… of the text (recomputed when it changed).
    pub fn symbols(&mut self) -> &[crate::symbols::Symbol] {
        if self.rope.len_bytes() > 4_000_000 {
            return &[];
        }
        let stale = self.symbols_cache.as_ref().map_or(true, |(v, s, _)| *v != self.version || *s != self.syntax);
        if stale {
            let syms = crate::symbols::extract(&self.rope.to_string(), &self.syntax, self.tab_size);
            self.symbols_cache = Some((self.version, self.syntax.clone(), syms));
        }
        &self.symbols_cache.as_ref().unwrap().2
    }

    /// `symbols` for what is drawn at each frame (breadcrumbs, sticky scroll): while typing the
    /// last ones are kept, computed again once typing pauses (`SYMBOLS_PAUSE`).
    pub fn symbols_lazy(&mut self) -> &[crate::symbols::Symbol] {
        let typing = self.last_change.elapsed() < SYMBOLS_PAUSE;
        if typing && self.rope.len_bytes() <= 4_000_000 && self.symbols_cache.as_ref().is_some_and(|(_, s, _)| *s == self.syntax) {
            return &self.symbols_cache.as_ref().unwrap().2;
        }
        self.symbols()
    }

    /// Time left before `symbols_lazy` computes them again (None: they are up to date).
    pub fn symbols_wait(&self) -> Option<Duration> {
        let fresh = self.symbols_cache.as_ref().is_some_and(|(v, s, _)| *v == self.version && *s == self.syntax);
        (!fresh).then(|| SYMBOLS_PAUSE.saturating_sub(self.last_change.elapsed())).filter(|d| !d.is_zero())
    }

    pub fn goto_line(&mut self, line: usize, col: usize) {
        let p = self.pos_of(line, col);
        self.sels = vec![Sel::cursor(p)];
        self.primary = 0;
        self.scroll_to_cursor = true;
        self.center_cursor = true;
        self.reveal_cursors();
    }

    // ------------------------------------------------------------------ clipboard

    /// Returns the text and whether it is a whole-line copy (no selection).
    pub fn copy_text(&self) -> (String, bool) {
        if self.sels.iter().all(|s| s.is_empty()) {
            let mut out = String::new();
            let mut last = usize::MAX;
            for s in &self.sels {
                let l = self.rope.char_to_line(s.head);
                if l == last {
                    continue;
                }
                last = l;
                out += &self.line_text(l);
                out.push('\n');
            }
            (out, true)
        } else {
            let parts: Vec<String> =
                self.sels.iter().filter(|s| !s.is_empty()).map(|s| self.slice(s.start(), s.end())).collect();
            (parts.join("\n"), false)
        }
    }

    pub fn cut(&mut self) -> (String, bool) {
        let (t, linewise) = self.copy_text();
        if !self.read_only {
            if linewise {
                self.delete_line();
            } else {
                let items = self.sels.iter().map(|s| Edit::delete(s.start(), s.end())).collect();
                self.edit(EditKind::Other, items);
            }
        }
        (t, linewise)
    }

    pub fn paste(&mut self, text: &str, linewise: bool) {
        if self.read_only {
            return;
        }
        let text = text.replace("\r\n", "\n");
        if linewise && self.sels.iter().all(|s| s.is_empty()) {
            let mut edits = Vec::new();
            let mut last = usize::MAX;
            for s in &self.sels {
                let l = self.rope.char_to_line(s.head);
                if l != last {
                    last = l;
                    let ls = self.rope.line_to_char(l);
                    edits.push((ls, ls, text.clone()));
                }
            }
            self.replace_keep(EditKind::Other, edits);
            return;
        }
        let parts: Vec<&str> = text.strip_suffix('\n').unwrap_or(&text).split('\n').collect();
        let n = self.sels.len();
        let items = self
            .sels
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let t = if n > 1 && parts.len() == n { parts[i].to_string() } else { text.clone() };
                Edit::insert(s.start(), s.end(), t)
            })
            .collect();
        self.edit(EditKind::Other, items);
    }

    // ------------------------------------------------------------------ search

    pub fn replace_range(&mut self, a: usize, b: usize, text: &str) {
        let n = text.chars().count();
        self.sels = vec![Sel::range(a, b)];
        self.primary = 0;
        self.edit(EditKind::Other, vec![Edit { start: a, end: b, text: text.to_string(), anchor: 0, head: n }]);
    }
}

/// `Document::committed_line` on hunk spans (the editor keeps them while it borrows the document).
pub fn committed_line_in(spans: &[(usize, usize, usize, usize)], l: usize) -> Option<usize> {
    let mut old = l;
    for &(new_start, new_end, old_start, old_len) in spans {
        if l < new_start {
            break;
        }
        if l < new_end {
            return None;
        }
        old = old_start + old_len + (l - new_end);
    }
    Some(old)
}

/// What another program did to the file of a document with unsaved changes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DiskChange {
    Changed,
    Deleted,
}

/// Writes `bytes` to `path` through a temporary file renamed over it: a crash or a full disk in
/// the middle leaves the old file whole. A symbolic link stays a link (its target is written),
/// the permissions are kept; a file with hard links or of another owner (the rename would
/// change it) is written in place, like when no temporary file can be made beside it.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let target = if path.exists() { crate::os::canon(path) } else { path.to_path_buf() };
    let meta = std::fs::metadata(&target).ok();
    #[cfg(unix)]
    if meta.as_ref().is_some_and(|m| std::os::unix::fs::MetadataExt::nlink(m) > 1) {
        return std::fs::write(&target, bytes);
    }
    let (Some(dir), Some(name)) = (target.parent(), target.file_name()) else { return std::fs::write(&target, bytes) };
    let tmp = dir.join(format!(".{}.florm-{}.tmp", name.to_string_lossy(), std::process::id()));
    let Ok(mut f) = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp) else { return std::fs::write(&target, bytes) };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let mine = f.metadata().ok();
        let other_owner = matches!((&meta, &mine), (Some(m), Some(t)) if m.uid() != t.uid() || m.gid() != t.gid());
        if other_owner {
            drop(f);
            let _ = std::fs::remove_file(&tmp);
            return std::fs::write(&target, bytes);
        }
    }
    let written = f.write_all(bytes).and_then(|_| f.sync_all());
    drop(f);
    if let Err(e) = written {
        // the old file is untouched
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    if let Some(m) = &meta {
        let _ = std::fs::set_permissions(&tmp, m.permissions());
    }
    if std::fs::rename(&tmp, &target).is_err() {
        // Windows: the file held open by another program
        let _ = std::fs::remove_file(&tmp);
        return std::fs::write(&target, bytes);
    }
    Ok(())
}

/// Encoding of a text file. Files that are not valid UTF-8 are read as Windows-1252 (latin-1
/// and its extensions, the usual case) and written back in it, byte for byte: replacing the
/// invalid bytes, as before, lost the accents of the whole file at the first save.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Encoding {
    Utf8,
    Windows1252,
}

/// Characters of the bytes 0x80..=0x9F in Windows-1252 (the five unassigned bytes keep their
/// C1 control code point, as in browsers: every byte comes back unchanged).
const CP1252_HIGH: [char; 32] = [
    '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™',
    'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
];

impl Encoding {
    pub fn label(self) -> &'static str {
        match self {
            Encoding::Utf8 => "UTF-8",
            Encoding::Windows1252 => "Windows-1252",
        }
    }

    fn decode(self, bytes: &[u8]) -> String {
        match self {
            Encoding::Utf8 => String::from_utf8_lossy(bytes).into_owned(),
            Encoding::Windows1252 => bytes.iter().map(|&b| if (0x80..0xa0).contains(&b) { CP1252_HIGH[(b - 0x80) as usize] } else { b as char }).collect(),
        }
    }

    /// Bytes to write; an error names the first character the encoding cannot hold.
    pub fn encode(self, text: &str) -> Result<Vec<u8>, String> {
        match self {
            Encoding::Utf8 => Ok(text.as_bytes().to_vec()),
            Encoding::Windows1252 => text
                .chars()
                .enumerate()
                .map(|(i, c)| match c as u32 {
                    n if n < 0x80 || (0xa0..=0xff).contains(&n) => Ok(n as u8),
                    _ => CP1252_HIGH.iter().position(|h| *h == c).map(|k| 0x80 + k as u8).ok_or_else(|| {
                        let line = text.chars().take(i).filter(|c| *c == '\n').count() + 1;
                        tf!("« {c} » (ligne {line}) n'existe pas en Windows-1252, l'encodage du fichier : clic sur « Windows-1252 » dans la barre d'état pour l'enregistrer en UTF-8", "“{c}” (line {line}) does not exist in Windows-1252, the encoding of the file: click “Windows-1252” in the status bar to save it in UTF-8")
                    }),
                })
                .collect(),
        }
    }
}

/// A file's text read by `Document::read`.
pub struct Loaded {
    rope: Rope,
    encoding: Encoding,
    crlf: bool,
    mtime: Option<std::time::SystemTime>,
}

fn read_text(path: &Path) -> Result<(String, Encoding), String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if bytes.iter().take(8192).any(|b| *b == 0) {
        return Err(tf!("{} : fichier binaire", "{}: binary file", path.display()));
    }
    Ok(match String::from_utf8(bytes) {
        Ok(s) => (s, Encoding::Utf8),
        Err(e) => (Encoding::Windows1252.decode(e.as_bytes()), Encoding::Windows1252),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visual_columns_of_long_lines_stay_right_after_edits() {
        // tabs here and there in long lines: the columns as counted from the start of the line
        let line: String = (0..5000).map(|k| if k % 97 == 0 { '\t' } else { 'x' }).collect();
        let mut d = Document::from_text(1, &format!("{line}\nshort\n{line}\n"), 4, true);
        let naive = |d: &Document, l: usize, col: usize| {
            d.rope.line(l).chars().take(col).fold(0, |v, c| if c == '\t' { (v / 4 + 1) * 4 } else { v + 1 })
        };
        let check = |d: &Document| {
            for l in [0, 2.min(d.rope.len_lines() - 1)] {
                let n = d.line_len(l);
                for col in [0, 1500, 3000, n.saturating_sub(1), n] {
                    let col = col.min(n);
                    assert_eq!(d.text_vcol(l, col), naive(d, l, col), "line {l}, col {col}");
                }
            }
        };
        check(&d);
        // typed at the end, in the middle (a tab), a line added above, then undone
        for (at, text) in [(4990, "yy"), (2000, "\t\t"), (0, "new\n"), (d.rope.len_chars() - 10, "\tz")] {
            d.sels = vec![Sel::cursor(at.min(d.rope.len_chars()))];
            d.insert_text(text, false);
            check(&d);
        }
        d.undo();
        check(&d);
    }

    #[test]
    fn common_ends_of_two_texts() {
        let big: String = (0..20_000).map(|k| format!("ligne {k} é\n")).collect();
        let a = Rope::from_str(&big);
        let mut b = a.clone();
        b.insert(50_000, "X");
        let p = a.char_to_byte(50_000);
        assert_eq!(common_ends(&a, &b), (p, a.len_bytes() - p));
        assert_eq!(common_ends(&a, &a.clone()), (a.len_bytes(), 0));
        // not overlapping: "aa" → "aaa"
        assert_eq!(common_ends(&Rope::from_str("aa"), &Rope::from_str("aaa")), (2, 0));
        // on char boundaries: "é" (c3 a9) and "è" (c3 a8) share their first byte only
        assert_eq!(common_ends(&Rope::from_str("aé"), &Rope::from_str("aè")), (1, 0));
        assert_eq!(common_ends(&Rope::from_str("éa"), &Rope::from_str("èa")), (0, 1));
        // texts made apart (no chunk shared)
        let c = Rope::from_str(&big.replacen("ligne 9999 ", "LIGNE 9999 ", 1));
        let q = big.find("ligne 9999 ").unwrap();
        assert_eq!(common_ends(&a, &c), (q, a.len_bytes() - q - 5));
    }

    #[test]
    fn undo_tells_the_syntax_tree_only_what_differs() {
        let text: String = (0..200).map(|k| format!("x{k} = {k}\n")).collect();
        let mut d = Document::from_text(1, &text, 4, true);
        d.path = Some("a.py".into());
        d.sels = vec![Sel::cursor(d.rope.line_to_char(100))];
        d.insert_text("y = 1\n", false);
        d.undo();
        assert_eq!(d.rope.to_string(), text);
        d.redo();
        assert_eq!(d.rope.line(100).to_string(), "y = 1\n");
    }

    #[test]
    fn breakpoint_conditions_follow_the_lines() {
        let mut d = Document::from_text(1, "a\nb\nc\n", 4, true);
        d.set_breakpoint_condition(2, "x > 3");
        assert_eq!(d.breakpoint_lines(), vec![2], "a breakpoint put with its condition");
        assert!(std::mem::take(&mut d.breakpoints_changed));
        // a line inserted above: the breakpoint and its condition go down
        d.sels = vec![Sel::cursor(0)];
        d.insert_text("new\n", false);
        assert_eq!(d.breakpoint_conditions().get(&3).map(String::as_str), Some("x > 3"));
        // empty: a plain breakpoint; taken away: its condition goes with it
        d.set_breakpoint_condition(3, "log: {x}");
        d.set_breakpoint_condition(3, " ");
        assert!(d.breakpoint_conditions().is_empty() && d.breakpoint_lines() == vec![3]);
        d.set_breakpoint_condition(3, "y");
        d.toggle_breakpoint(3);
        d.toggle_breakpoint(3);
        assert!(d.breakpoint_conditions().is_empty());
    }

    #[test]
    fn a_snippet_is_filled_place_after_place() {
        let mut d = Document::from_text(1, "\n", 4, true);
        let e = crate::templates::expand("class ${1:Name}:\n    _name = '$1'\n    ${2:pass}$0", "", &Default::default());
        d.edit(EditKind::Other, vec![Edit { start: 0, end: 0, text: e.text.clone(), anchor: 6, head: 10 }]);
        d.start_snippet(0, &e);
        // the two places of $1 selected: typing writes in both
        assert_eq!(d.sels.len(), 2);
        d.insert_text("Partner", false);
        assert_eq!(d.rope.to_string(), "class Partner:\n    _name = 'Partner'\n    pass\n");
        // Tab: $2 selected; Shift+Tab back to $1, its text grown
        assert!(d.snippet_step(false));
        assert_eq!(d.sels.len(), 1);
        assert_eq!(d.slice(d.sels[0].start(), d.sels[0].end()), "pass");
        assert!(d.snippet_step(true));
        assert_eq!(d.slice(d.sels[0].start(), d.sels[0].end()), "Partner");
        // to the end: $0, and the snippet is over (Tab indents again)
        assert!(d.snippet_step(false) && d.snippet_step(false));
        assert!(d.snippet.is_none());
        assert!(!d.snippet_step(false));
        assert_eq!(d.primary_sel().head, d.len() - 1);
        // the cursor gone elsewhere: Tab is no longer the snippet's
        let e = crate::templates::expand("f(${1:a}, ${2:b})", "", &Default::default());
        let mut d = Document::from_text(1, "x\n", 4, true);
        d.edit(EditKind::Other, vec![Edit { start: 0, end: 0, text: e.text.clone(), anchor: 2, head: 3 }]);
        d.start_snippet(0, &e);
        d.sels = vec![Sel::cursor(d.len())];
        assert!(!d.snippet_step(false) && d.snippet.is_none());
    }

    #[test]
    fn inlay_hints_take_their_columns() {
        let mut d = Document::from_text(1, "let x = f(1);\nb\tc\n", 4, true);
        // ": u8" after x, "a: " before 1, one at the end of the first line
        d.inlays = vec![(5, ": u8".into()), (10, "a: ".into()), (13, " -> ()".into()), (14, "n: ".into())];
        assert_eq!(d.vcol(0, 5), 9, "a hint before its char");
        assert_eq!(d.vcol(0, 4), 4);
        assert_eq!(d.vcol(0, 13), 20, "the hint at the end of the line is drawn after it");
        assert_eq!(d.eol_inlays(0).collect::<Vec<_>>(), [" -> ()"]);
        // a click on a hint gives the char after it; the text after it is shifted
        assert_eq!(d.col_at_vcol(0, 6), 5);
        assert_eq!(d.col_at_vcol(0, 10), 6);
        assert_eq!(d.col_at_vcol(0, 16), 10);
        assert_eq!(d.col_at_vcol(0, 17), 10);
        assert_eq!(d.col_at_vcol(0, 18), 11);
        // the tab stops are those of the text alone
        assert_eq!(d.vcol(1, 1), 3 + 1);
        assert_eq!(d.vcol(1, 2), 3 + 4);
        assert_eq!(d.text_vcol(0, 13), 13);
        // typing on the first line drops its hints, those of the next line move
        d.sels = vec![Sel::cursor(0)];
        d.insert_text("z", false);
        assert_eq!(d.inlays, vec![(15, "n: ".to_string())]);
        assert_eq!(d.vcol(0, 5), 5);
    }

    /// On long lines `vcol` and `col_at_vcol` start from kept marks: the same answers as counting
    /// from the start of the line, also after an edit.
    #[test]
    fn visual_columns_of_long_lines() {
        let naive_vcol = |d: &Document, l: usize, col: usize| {
            let mut v = 0;
            for c in d.rope.line(l).chars().take(col) {
                v = if c == '\t' { (v / d.tab_size + 1) * d.tab_size } else { v + 1 };
            }
            v
        };
        let naive_col = |d: &Document, l: usize, target: usize| {
            let (len, mut v) = (d.line_len(l), 0);
            for (i, c) in d.rope.line(l).chars().take(len).enumerate() {
                let nv = if c == '\t' { (v / d.tab_size + 1) * d.tab_size } else { v + 1 };
                if nv > target {
                    return i;
                }
                v = nv;
            }
            len
        };
        let line: String = (0..900).map(|i| if i % 7 == 0 { "\tab" } else { "é x " }).collect();
        let mut d = Document::from_text(1, &format!("short\n{line}\n{line}"), 4, true);
        for round in 0..2 {
            for l in 0..3 {
                for col in (0..d.line_len(l) + 3).step_by(97) {
                    assert_eq!(d.vcol(l, col), naive_vcol(&d, l, col), "vcol line {l} col {col} round {round}");
                }
                let width = naive_vcol(&d, l, d.line_len(l));
                for target in (0..width + 20).step_by(89) {
                    assert_eq!(d.col_at_vcol(l, target), naive_col(&d, l, target), "col line {l} at {target} round {round}");
                }
                assert!(!d.wider_than(l, width) && (width == 0 || d.wider_than(l, width - 1)));
            }
            // an edit near the start of the long line moves everything after it
            d.goto_line(1, 0);
            d.insert_text("\t\tzz", false);
        }
    }

    #[test]
    fn bookmarks_follow_the_edits() {
        let mut d = Document::from_text(1, "a\nb\nc\nd\n", 4, true);
        d.goto_line(2, 0);
        assert!(d.toggle_bookmark());
        d.goto_line(0, 0);
        d.toggle_bookmark();
        assert_eq!(d.bookmark_lines(), [0, 2]);
        // a line inserted above "c" moves its bookmark down
        d.goto_line(1, 0);
        d.insert_text("x\n", false);
        assert_eq!(d.bookmark_lines(), [0, 3]);
        d.goto_line(1, 0);
        assert!(d.goto_bookmark(true));
        assert_eq!(d.rope.char_to_line(d.primary_sel().head), 3);
        assert!(d.goto_bookmark(true)); // around the end
        assert_eq!(d.rope.char_to_line(d.primary_sel().head), 0);
        assert!(d.goto_bookmark(false));
        assert_eq!(d.rope.char_to_line(d.primary_sel().head), 3);
        assert!(!d.toggle_bookmark());
        assert_eq!(d.bookmark_lines(), [0]);
    }

    #[test]
    fn symbol_at_identifiers() {
        let d = Document::from_text(1, "    parent = 'shop.cart'\n    x = self.env.get(\"main\")\n", 4, true);
        let at = |line: usize, col: usize| d.symbol_at(d.pos_of(line, col)).map(|(a, b)| d.slice(a, b));
        assert_eq!(at(0, 20).as_deref(), Some("cart"));
        assert_eq!(at(0, 6).as_deref(), Some("parent"));
        assert_eq!(at(1, 13).as_deref(), Some("env"));
        assert_eq!(at(0, 1), None);
    }

    #[test]
    fn replace_all_keeps_cursor_and_undoes_at_once() {
        let mut d = Document::from_text(1, "a=1\nbb=2\n", 4, true);
        d.goto_line(1, 2);
        assert!(d.replace_all("a = 1\nbb = 2\n"));
        assert_eq!(d.rope.char_to_line(d.primary_sel().head), 1);
        assert!(!d.replace_all("a = 1\nbb = 2\n"));
        d.undo();
        assert_eq!(d.rope.to_string(), "a=1\nbb=2\n");
    }

    #[test]
    fn windows_1252_round_trip() {
        let all: Vec<u8> = (1..=255u8).collect();
        let text = Encoding::Windows1252.decode(&all);
        assert_eq!(Encoding::Windows1252.encode(&text).unwrap(), all);
        assert_eq!(Encoding::Windows1252.decode(b"caf\xe9 \x80"), "café €");
        let err = Encoding::Windows1252.encode("a\nb ✓").unwrap_err();
        assert!(err.contains("ligne 2"), "{err}");
    }

    /// Saving adds the final newline without moving the cursor onto it, and trims only spaces and
    /// tabs (a form feed, which ropey takes for a line end, stays).
    #[test]
    fn saving_keeps_the_cursor_and_the_form_feeds() {
        let p = std::env::temp_dir().join(format!("florm_save_nl_{}.py", std::process::id()));
        let mut d = Document::from_text(1, "a = 1  \n\x0c\nb = 2", 4, true);
        d.path = Some(p.clone());
        let end = d.len();
        d.sels = vec![Sel::cursor(end)];
        d.save(true, true).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "a = 1\n\x0c\nb = 2\n");
        // at the end of the text (2 spaces trimmed before it), not after the new \n
        assert_eq!((end, d.primary_sel().head), (15, d.len() - 1));
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn latin1_file_saved_unchanged() {
        let p = std::env::temp_dir().join(format!("florm_enc_{}.txt", std::process::id()));
        std::fs::write(&p, b"Cr\xe9\xe9 le \x93test\x94\n").unwrap();
        let hl = crate::highlight::Highlighting::new("Florm Encre", Path::new("/nonexistent"));
        let mut d = Document::open(1, &p, 4, true, &hl).unwrap();
        assert_eq!(d.encoding, Encoding::Windows1252);
        assert_eq!(d.rope.to_string(), "Créé le “test”\n");
        d.save(false, false).unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"Cr\xe9\xe9 le \x93test\x94\n");
        let _ = std::fs::remove_file(&p);
    }

    #[cfg(unix)]
    #[test]
    fn atomic_save_keeps_links_and_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("florm_atomic_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (real, link) = (dir.join("run.sh"), dir.join("link.sh"));
        std::fs::write(&real, "old").unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        write_atomic(&link, b"new").unwrap();
        assert!(link.symlink_metadata().unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "new");
        assert_eq!(std::fs::metadata(&real).unwrap().permissions().mode() & 0o777, 0o755);
        // no temporary file left beside it; a new file is created
        write_atomic(&dir.join("new.txt"), b"x").unwrap();
        let mut names: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        assert_eq!(names, ["link.sh", "new.txt", "run.sh"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn doc(text: &str) -> Document {
        Document::from_text(1, text, 4, true)
    }

    #[test]
    fn brackets_get_their_level() {
        let mut d = doc("f(a[0], \"(\") {\n    g()\n}\n");
        d.syntax = "Rust".into();
        d.ensure_bracket_depths(usize::MAX);
        // the ( in the string is skipped
        assert_eq!(d.bracket_levels(0), [(1, 0), (3, 1), (5, 1), (11, 0), (13, 0)]);
        assert_eq!(d.bracket_levels(1), [(5, 1), (6, 1)]);
        assert_eq!(d.bracket_levels(2), [(0, 0)]);
    }

    #[test]
    fn case_conversions() {
        assert_eq!(snake_case("parseHTTPRequest"), "parse_http_request");
        assert_eq!(snake_case("my-var, otherOne"), "my_var, other_one");
        assert_eq!(camel_case("parse_http_request"), "parseHttpRequest");
        assert_eq!(camel_case("Some Words"), "someWords");
        assert_eq!(snake_case("Nom du champ"), "nom_du_champ");
        assert_eq!(title_case("le nom du champ"), "Le Nom Du Champ");
        assert_eq!(title_case("partner_id"), "Partner Id");
    }

    #[test]
    fn unique_lines_keep_the_first() {
        let mut d = doc("b\na\nb\nc\na\n");
        d.exec(Cmd::UniqueLines, false);
        assert_eq!(d.rope.to_string(), "b\na\nc\n");
    }

    #[test]
    fn selection_grows_and_shrinks() {
        let mut d = doc("f(a, \"hello world\")\n");
        cursors(&mut d, &[7]);
        let sel = |d: &Document| d.slice(d.sels[0].start(), d.sels[0].end());
        d.exec(Cmd::ExpandSelection, false);
        assert_eq!(sel(&d), "hello");
        d.exec(Cmd::ExpandSelection, false);
        assert_eq!(sel(&d), "hello world");
        d.exec(Cmd::ExpandSelection, false);
        assert_eq!(sel(&d), "\"hello world\"");
        d.exec(Cmd::ExpandSelection, false);
        assert_eq!(sel(&d), "a, \"hello world\"");
        d.exec(Cmd::ExpandSelection, false);
        assert_eq!(sel(&d), "(a, \"hello world\")");
        d.exec(Cmd::ShrinkSelection, false);
        assert_eq!(sel(&d), "a, \"hello world\"");
    }

    fn cursors(d: &mut Document, pos: &[usize]) {
        d.sels = pos.iter().map(|&p| Sel::cursor(p)).collect();
        d.normalize();
    }

    #[test]
    fn multi_cursor_typing_and_backspace() {
        let mut d = doc("aa\nbb\ncc");
        cursors(&mut d, &[0, 3, 6]);
        d.insert_text("x", true);
        assert_eq!(d.rope.to_string(), "xaa\nxbb\nxcc");
        d.exec(Cmd::Backspace, true);
        assert_eq!(d.rope.to_string(), "aa\nbb\ncc");
        assert_eq!(d.sels.len(), 3);
    }

    #[test]
    fn auto_pair_and_skip_closer() {
        let mut d = doc("");
        d.insert_text("(", true);
        assert_eq!(d.rope.to_string(), "()");
        d.insert_text(")", true);
        assert_eq!(d.rope.to_string(), "()");
        assert_eq!(d.sels[0].head, 2);
    }

    #[test]
    fn delete_to_line_start() {
        let mut d = doc("ab\ncd ef");
        cursors(&mut d, &[6]);
        d.exec(Cmd::DeleteToLineStart, true);
        assert_eq!(d.rope.to_string(), "ab\nef");
        d.exec(Cmd::DeleteToLineStart, true);
        assert_eq!(d.rope.to_string(), "abef");
    }

    #[test]
    fn xml_tags_close_themselves() {
        let typed = |syntax: &str, text: &str, keys: &str| {
            let mut d = doc(text);
            d.syntax = syntax.into();
            cursors(&mut d, &[text.chars().count()]);
            for k in keys.chars() {
                d.insert_text(&k.to_string(), true);
            }
            let mut s = d.rope.to_string();
            s.insert(s.char_indices().nth(d.sels[0].head).map_or(s.len(), |(i, _)| i), '|');
            s
        };
        assert_eq!(typed("XML", "<field name=\"x\"", ">"), "<field name=\"x\">|</field>");
        assert_eq!(typed("XML", "<t t-if=\"a > b\"", ">"), "<t t-if=\"a > b\">|</t>");
        assert_eq!(typed("XML", "<t t-if=\"a <b\"", ">"), "<t t-if=\"a <b\">|</t>");
        // not a tag to close
        assert_eq!(typed("XML", "<field name=\"x\"/", ">"), "<field name=\"x\"/>|");
        assert_eq!(typed("XML", "<?xml version=\"1.0\"?", ">"), "<?xml version=\"1.0\"?>|");
        assert_eq!(typed("XML", "<!-- a --", ">"), "<!-- a -->|");
        assert_eq!(typed("XML", "<!DOCTYPE html", ">"), "<!DOCTYPE html>|");
        assert_eq!(typed("XML", "a ", ">"), "a >|");
        assert_eq!(typed("XML", "<a href=\"x", ">"), "<a href=\"x>|");
        assert_eq!(typed("HTML", "<br", ">"), "<br>|");
        assert_eq!(typed("HTML", "<div", ">"), "<div>|</div>");
        assert_eq!(typed("Python", "<div", ">"), "<div>|");
        // </ completes the innermost open element
        let view = "<?xml version=\"1.0\"?>\n<data>\n<record id=\"a\">\n<field name=\"x\"/>\n<!-- <b> -->\n<p><br></p>\n";
        assert_eq!(typed("XML", view, "</"), format!("{view}</record>|"));
        assert_eq!(typed("HTML", "<div><br>", "</"), "<div><br></div>|");
        assert_eq!(typed("XML", "<a></a>", "</"), "<a></a></|");
        // one step to undo
        let mut d = doc("<a");
        d.syntax = "XML".into();
        cursors(&mut d, &[2]);
        d.insert_text(">", true);
        d.undo();
        assert_eq!(d.rope.to_string(), "<a");
        // with several cursors, and not without auto-pairs
        let mut d = doc("<a\n<b");
        d.syntax = "XML".into();
        cursors(&mut d, &[2, 5]);
        d.insert_text(">", true);
        assert_eq!(d.rope.to_string(), "<a></a>\n<b></b>");
        d.insert_text("x", true);
        assert_eq!(d.rope.to_string(), "<a>x</a>\n<b>x</b>");
        let mut d = doc("<a");
        d.syntax = "XML".into();
        cursors(&mut d, &[2]);
        d.insert_text(">", false);
        assert_eq!(d.rope.to_string(), "<a>");
    }

    #[test]
    fn select_next_occurrence() {
        let mut d = doc("foo bar foo baz foo");
        cursors(&mut d, &[1]);
        d.exec(Cmd::SelectNext, true); // expands to word
        d.exec(Cmd::SelectNext, true);
        d.exec(Cmd::SelectNext, true);
        assert_eq!(d.sels.len(), 3);
        d.insert_text("qux", true);
        assert_eq!(d.rope.to_string(), "qux bar qux baz qux");
    }

    #[test]
    fn move_and_duplicate_lines() {
        let mut d = doc("one\ntwo\nthree");
        cursors(&mut d, &[5]);
        d.exec(Cmd::MoveLineUp, true);
        assert_eq!(d.rope.to_string(), "two\none\nthree");
        assert_eq!(d.sels[0].head, 1);
        d.exec(Cmd::MoveLineDown, true);
        d.exec(Cmd::MoveLineDown, true);
        assert_eq!(d.rope.to_string(), "one\nthree\ntwo");
        d.exec(Cmd::DuplicateLine, true);
        assert_eq!(d.rope.to_string(), "one\nthree\ntwo\ntwo");
        d.exec(Cmd::DeleteLine, true);
        assert_eq!(d.rope.to_string(), "one\nthree\ntwo");
    }

    #[test]
    fn toggle_comment_python() {
        let mut d = doc("    a = 1\n    b = 2\n");
        d.path = Some("x.py".into());
        d.sels = vec![Sel::range(0, 15)];
        d.exec(Cmd::ToggleComment, true);
        assert_eq!(d.rope.to_string(), "    # a = 1\n    # b = 2\n");
        d.exec(Cmd::ToggleComment, true);
        assert_eq!(d.rope.to_string(), "    a = 1\n    b = 2\n");
    }

    #[test]
    fn toggle_comment_xml() {
        let mut d = doc("<a/>");
        d.path = Some("x.xml".into());
        d.exec(Cmd::ToggleComment, true);
        assert_eq!(d.rope.to_string(), "<!-- <a/> -->");
        d.exec(Cmd::ToggleComment, true);
        assert_eq!(d.rope.to_string(), "<a/>");
    }

    #[test]
    fn paste_distributes_lines_over_cursors() {
        let mut d = doc("a\nb\nc");
        cursors(&mut d, &[1, 3, 5]);
        d.paste("1\n2\n3", false);
        assert_eq!(d.rope.to_string(), "a1\nb2\nc3");
    }

    #[test]
    fn undo_redo_and_dirty() {
        let mut d = doc("abc");
        cursors(&mut d, &[3]);
        assert!(!d.is_dirty());
        d.insert_text("d", true);
        assert!(d.is_dirty());
        d.undo();
        assert_eq!(d.rope.to_string(), "abc");
        assert!(!d.is_dirty());
        d.redo();
        assert_eq!(d.rope.to_string(), "abcd");
    }

    #[test]
    fn newline_indents_after_colon() {
        let mut d = doc("def f():");
        cursors(&mut d, &[8]);
        d.exec(Cmd::Newline, true);
        assert_eq!(d.rope.to_string(), "def f():\n    ");
    }

    #[test]
    fn split_selection_and_column_cursors() {
        let mut d = doc("ab\ncd\nef");
        d.sels = vec![Sel::range(0, 8)];
        d.exec(Cmd::SplitLines, true);
        assert_eq!(d.sels.len(), 3);
        cursors(&mut d, &[1]);
        d.exec(Cmd::AddCursorBelow, true);
        d.exec(Cmd::AddCursorBelow, true);
        d.insert_text("-", true);
        assert_eq!(d.rope.to_string(), "a-b\nc-d\ne-f");
    }

    #[test]
    fn revert_git_hunks() {
        let base = "a\nb\nc\nd";
        let mut d = doc("a\nB\nc\nnew\nd");
        d.git_base = Some(base.into());
        d.refresh_diff();
        assert_eq!(d.hunks.len(), 2);
        assert_eq!(d.git_marks.get(&1), Some(&GitMark::Modified));
        assert_eq!(d.git_marks.get(&3), Some(&GitMark::Added));
        assert_eq!(d.head_line(0), Some(0));
        assert_eq!(d.head_line(1), Some(1)); // modified line: same place in HEAD
        assert_eq!(d.head_line(3), None); // added line
        assert_eq!(d.head_line(4), Some(3)); // shifted by the added line
        // lines deleted just above: the line after them in HEAD, not the first deleted one
        let mut del = doc("a\nd");
        del.git_base = Some(base.into());
        del.refresh_diff();
        assert_eq!(del.head_line(0), Some(0));
        assert_eq!(del.head_line(1), Some(3));
        // for the blame: a changed line is not committed, the others are HEAD's lines
        assert_eq!(committed_line_in(&d.hunk_spans(), 1), None);
        assert_eq!(committed_line_in(&d.hunk_spans(), 4), Some(3));
        assert_eq!(committed_line_in(&del.hunk_spans(), 1), Some(3));
        d.revert_hunk(1);
        assert_eq!(d.rope.to_string(), "a\nB\nc\nd");
        d.revert_hunk(0);
        assert_eq!(d.rope.to_string(), base);
        assert!(d.hunks.is_empty());
        d.undo();
        assert_eq!(d.rope.to_string(), "a\nB\nc\nd");
        // deletion at the end of the file
        let mut d = doc("a\n");
        d.git_base = Some("a\nb\n".into());
        d.refresh_diff();
        d.revert_hunk(0);
        assert_eq!(d.rope.to_string(), "a\nb\n");
    }

    #[test]
    fn noqa_comments() {
        let mut d = doc("import os\nx = 1  # noqa: E501\n");
        d.add_noqa(0, &["F401".to_string()]);
        d.add_noqa(1, &["E225".to_string(), "E501".to_string()]);
        assert_eq!(d.rope.to_string(), "import os  # noqa: F401\nx = 1  # noqa: E501, E225\n");
    }

    #[test]
    fn brackets_match() {
        let d = doc("f(a[1], {b})");
        assert_eq!(d.matching_bracket(1), Some((1, 11)));
        assert_eq!(d.matching_bracket(12), Some((11, 1)));
    }

    #[test]
    fn folding_follows_edits_and_moves() {
        let mut d = doc("class A:\n    def f(self):\n        x = 1\n        y = 2\n\n    def g(self):\n        pass\nz = 3\n");
        assert!(d.can_fold(0) && d.can_fold(1) && !d.can_fold(2));
        assert_eq!(d.fold_range(1), Some((2, 3)));
        assert_eq!(d.fold_range(0), Some((1, 6)));
        assert!(d.fold(1));
        assert_eq!(d.hidden_ranges(), vec![(2, 3)]);
        // moving down from the folded line jumps over the block
        let p = d.rope.line_to_char(1);
        cursors(&mut d, &[p]);
        d.move_sels(Motion::Down, false);
        assert_eq!(d.rope.char_to_line(d.primary_sel().head), 4);
        d.move_sels(Motion::Up, false);
        assert_eq!(d.rope.char_to_line(d.primary_sel().head), 1);
        // a line inserted above shifts the fold
        cursors(&mut d, &[0]);
        d.insert_text("import os\n", false);
        assert_eq!(d.fold_lines(), vec![2]);
        assert_eq!(d.hidden_ranges(), vec![(3, 4)]);
        // going to a hidden line opens the block
        d.goto_line(3, 0);
        assert!(d.folds.is_empty());
        d.fold_all();
        assert_eq!(d.hidden_ranges(), vec![(2, 7)]);
        d.unfold_all();
        assert!(d.hidden_ranges().is_empty());
    }

    #[test]
    fn preserve_case_and_scoped_replacements() {
        assert_eq!(preserve_case("chat", "Chien"), "chien");
        assert_eq!(preserve_case("Chat", "chien"), "Chien");
        assert_eq!(preserve_case("CHAT", "chien"), "CHIEN");
        assert_eq!(preserve_case("cHaT", "chien"), "chien");
        assert_eq!(preserve_case("_x1", "y"), "y");
        let d = doc("chat Chat CHAT\nchat\n");
        let re = build_regex("chat", false, false, false).unwrap();
        let r = replacements(&d.rope, &re, "chien", false, true, None);
        let v: Vec<&str> = r.iter().map(|x| x.2.as_str()).collect();
        assert_eq!(v, ["chien", "Chien", "CHIEN", "chien"]);
        // only inside the first line
        assert_eq!(replacements(&d.rope, &re, "x", false, false, Some((0, 14))).len(), 3);
        let re = build_regex(r"(\w)hat", false, true, false).unwrap();
        assert_eq!(replacements(&d.rope, &re, "${1}ien", true, false, Some((5, 9)))[0].2, "Cien");
    }

    #[test]
    fn merge_conflicts() {
        let src = "a\n<<<<<<< HEAD\nmine\n=======\ntheirs\n>>>>>>> feature\nb\n<<<<<<< ours\nx\n||||||| base\nold\n=======\ny\n>>>>>>> other\n";
        let mut d = doc(src);
        let c = d.conflicts();
        assert_eq!(c.len(), 2);
        assert_eq!((c[0].start, c[0].mid, c[0].end, c[0].ours.as_str(), c[0].theirs.as_str()), (1, 3, 5, "HEAD", "feature"));
        assert_eq!(c[1].base, Some(9));
        d.resolve_conflict(&c[1], Resolution::Both);
        assert_eq!(d.rope.to_string(), "a\n<<<<<<< HEAD\nmine\n=======\ntheirs\n>>>>>>> feature\nb\nx\ny\n");
        let c = d.conflicts();
        d.resolve_conflict(&c[0], Resolution::Theirs);
        assert_eq!(d.rope.to_string(), "a\ntheirs\nb\nx\ny\n");
        assert!(d.conflicts().is_empty());
        d.undo();
        let first = d.conflicts()[0].clone();
        d.resolve_conflict(&first, Resolution::Ours);
        assert_eq!(d.rope.to_string(), "a\nmine\nb\nx\ny\n");
    }

    #[test]
    fn line_ranges() {
        assert_eq!(parse_line_range("", 100, 7), Some((7, 7)));
        assert_eq!(parse_line_range("42", 100, 0), Some((41, 41)));
        assert_eq!(parse_line_range(" 20-10 ", 100, 0), Some((9, 19)));
        assert_eq!(parse_line_range("10..12", 100, 0), Some((9, 11)));
        assert_eq!(parse_line_range("5:3", 100, 0), Some((4, 4)));
        assert_eq!(parse_line_range("999", 100, 0), Some((99, 99)));
        assert_eq!(parse_line_range("abc", 100, 0), None);
        let mut d = doc("a\nbb\nccc\nd");
        d.select_lines(1, 2);
        assert_eq!(d.slice(d.primary_sel().start(), d.primary_sel().end()), "bb\nccc\n");
    }
}
