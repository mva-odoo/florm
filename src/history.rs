//! Commit graph: `git log` parsed into rows with lanes, drawn like Git Graph.

use crate::menu::RightMenu;
use crate::git;
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, Ui};
use std::path::Path;

#[derive(Clone, Debug)]
pub struct Commit {
    pub hash: String,
    pub parents: Vec<String>,
    pub author: String,
    pub date: String,
    pub refs: Vec<String>,
    pub subject: String,
}

/// Lanes touched by one row, in lane indices.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub col: usize,
    /// Lanes ending on this commit's dot (children above pointing to it).
    pub merge_in: Vec<usize>,
    /// Lanes going straight through the row.
    pub pass: Vec<usize>,
    /// Lanes leaving the dot towards the parents.
    pub out: Vec<usize>,
}

pub struct Graph {
    pub commits: Vec<Commit>,
    pub rows: Vec<Row>,
    pub lanes: usize,
    /// Local branch names (to tell them from remote refs in the commit labels).
    pub local: Vec<String>,
    /// A rebase is stopped in the repository (e.g. a commit split left unfinished).
    pub rebasing: bool,
}

#[derive(Clone, Debug)]
pub struct Details {
    pub author: String,
    pub date: String,
    pub message: String,
    /// (status letter, path, lines added / removed — None for binary files)
    pub files: Vec<(char, String, Option<(Option<u32>, Option<u32>)>)>,
}

fn free_slot(lanes: &mut Vec<Option<String>>, except: usize) -> usize {
    match lanes.iter().enumerate().position(|(i, l)| l.is_none() && i != except) {
        Some(i) => i,
        None => {
            lanes.push(None);
            lanes.len() - 1
        }
    }
}

pub fn layout(commits: &[Commit]) -> (Vec<Row>, usize) {
    let mut lanes: Vec<Option<String>> = Vec::new();
    let mut rows = Vec::with_capacity(commits.len());
    let mut max = 0;
    for c in commits {
        let incoming: Vec<usize> =
            lanes.iter().enumerate().filter(|(_, l)| l.as_deref() == Some(c.hash.as_str())).map(|(i, _)| i).collect();
        let col = match incoming.first() {
            Some(&i) => i,
            None => free_slot(&mut lanes, usize::MAX),
        };
        for &i in &incoming {
            lanes[i] = None;
        }
        let pass: Vec<usize> = lanes.iter().enumerate().filter(|(_, l)| l.is_some()).map(|(i, _)| i).collect();
        let mut out = Vec::new();
        for (k, p) in c.parents.iter().enumerate() {
            // The first parent keeps this lane (several lanes may then wait for the same
            // commit and converge on it, like Git Graph). Merged parents join an existing lane.
            if k == 0 && lanes[col].is_none() {
                lanes[col] = Some(p.clone());
                out.push(col);
                continue;
            }
            if let Some(j) = lanes.iter().position(|l| l.as_deref() == Some(p.as_str())) {
                out.push(j);
                continue;
            }
            let slot = free_slot(&mut lanes, col);
            lanes[slot] = Some(p.clone());
            out.push(slot);
        }
        while lanes.last().is_some_and(|l| l.is_none()) {
            lanes.pop();
        }
        max = max.max(lanes.len()).max(col + 1);
        rows.push(Row { col, merge_in: incoming, pass, out });
    }
    (rows, max)
}

pub fn load(repo: &Path, all: bool, limit: usize) -> Result<Graph, String> {
    let n = limit.to_string();
    let mut args = vec![
        "log",
        "--topo-order",
        "--date=format:%Y-%m-%d %H:%M",
        "--format=%H%x1f%P%x1f%an%x1f%ad%x1f%D%x1f%s",
        "-n",
        &n,
    ];
    if all {
        args.push("--all");
    }
    let out = git::stdout(repo, &args)?;
    let commits: Vec<Commit> = out
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\x1f').collect();
            if f.len() < 6 {
                return None;
            }
            Some(Commit {
                hash: f[0].to_string(),
                parents: f[1].split_whitespace().map(String::from).collect(),
                author: f[2].to_string(),
                date: f[3].to_string(),
                refs: f[4].split(", ").filter(|r| !r.is_empty()).map(String::from).collect(),
                subject: f[5].to_string(),
            })
        })
        .collect();
    let (rows, lanes) = layout(&commits);
    let local = git::stdout(repo, &["for-each-ref", "--format=%(refname:short)", "refs/heads"])
        .map(|s| s.lines().map(String::from).collect())
        .unwrap_or_default();
    Ok(Graph { commits, rows, lanes, local, rebasing: git::rebase_in_progress(repo) })
}

pub fn details(repo: &Path, hash: &str) -> Result<Details, String> {
    let head = git::stdout(repo, &["show", "-s", "--date=format:%Y-%m-%d %H:%M", "--format=%an <%ae>%x1f%ad%x1f%B", hash])?;
    let mut f = head.splitn(3, '\x1f');
    let author = f.next().unwrap_or("").to_string();
    let date = f.next().unwrap_or("").to_string();
    let message = f.next().unwrap_or("").trim().to_string();
    let q = ["-c", "core.quotePath=false"];
    let mut names = git::stdout(repo, &[&q[..], &["diff-tree", "-r", "--root", "--no-commit-id", "--no-renames", "--name-status", hash]].concat())?;
    let mut stats = git::numstat(repo, &[&q[..], &["diff-tree", "-r", "--root", "--no-commit-id", "--no-renames", "--numstat", hash]].concat());
    if names.trim().is_empty() {
        // merge commit: changes brought by the merge, against the first parent
        let parent = format!("{hash}^1");
        names = git::stdout(repo, &[&q[..], &["diff", "--no-renames", "--name-status", &parent, hash]].concat()).unwrap_or_default();
        stats = git::numstat(repo, &[&q[..], &["diff", "--no-renames", "--numstat", &parent, hash]].concat());
    }
    let files = names
        .lines()
        .filter_map(|l| {
            let mut parts = l.split('\t');
            let st = parts.next()?.chars().next()?;
            let path = parts.last()?.to_string();
            let s = stats.get(&path).copied();
            Some((st, path, s))
        })
        .collect();
    Ok(Details { author, date, message, files })
}

/// Files that differ between two commits / branches (`git diff a b`), with their +/- lines.
pub fn compare(repo: &Path, a: &str, b: &str) -> Result<Details, String> {
    let q = ["-c", "core.quotePath=false"];
    let names = git::stdout(repo, &[&q[..], &["diff", "--no-renames", "--name-status", a, b]].concat())?;
    let stats = git::numstat(repo, &[&q[..], &["diff", "--no-renames", "--numstat", a, b]].concat());
    let files = names
        .lines()
        .filter_map(|l| {
            let mut parts = l.split('\t');
            let st = parts.next()?.chars().next()?;
            let path = parts.last()?.to_string();
            let s = stats.get(&path).copied();
            Some((st, path, s))
        })
        .collect();
    let count = git::stdout(repo, &["rev-list", "--left-right", "--count", &format!("{a}...{b}")]).unwrap_or_default();
    let mut it = count.split_whitespace();
    let message = match (it.next(), it.next()) {
        (Some(l), Some(r)) => tf!("{r} commit(s) dans la deuxième qui ne sont pas dans la première, {l} dans l'autre sens", "{r} commit(s) in the second that are not in the first, {l} the other way"),
        _ => String::new(),
    };
    Ok(Details { author: String::new(), date: String::new(), message, files })
}

const LANE_COLORS: [Color32; 8] = [
    Color32::from_rgb(0x8a, 0x87, 0x7d),
    Color32::from_rgb(0x7f, 0xa8, 0xc4),
    Color32::from_rgb(0x8f, 0xb0, 0x7a),
    Color32::from_rgb(0xb0, 0x9d, 0xd2),
    Color32::from_rgb(0xd0, 0x80, 0x74),
    Color32::from_rgb(0x56, 0xb6, 0xc2),
    Color32::from_rgb(0xd1, 0x9a, 0x66),
    Color32::from_rgb(0xab, 0xb2, 0xbf),
];

pub fn lane_color(l: usize) -> Color32 {
    LANE_COLORS[l % LANE_COLORS.len()]
}

pub const LANE_W: f32 = 14.0;
const MAX_DRAWN_LANES: usize = 24;

/// Paints one row of the graph in `rect` (graph column only).
pub fn paint_row(ui: &Ui, rect: Rect, row: &Row, with_lines: bool) {
    let p = ui.painter();
    let x = |l: usize| rect.left() + LANE_W * l.min(MAX_DRAWN_LANES) as f32 + LANE_W / 2.0;
    let (top, mid, bottom) = (rect.top(), rect.center().y, rect.bottom());
    if with_lines {
        let line = |a: Pos2, b: Pos2, l: usize| {
            p.line_segment([a, b], Stroke::new(2.0_f32, lane_color(l)));
        };
        for &l in &row.pass {
            line(Pos2::new(x(l), top), Pos2::new(x(l), bottom), l);
        }
        for &l in &row.merge_in {
            line(Pos2::new(x(l), top), Pos2::new(x(row.col), mid), l);
        }
        for &l in &row.out {
            let c = if l == row.col { row.col } else { l };
            line(Pos2::new(x(row.col), mid), Pos2::new(x(l), bottom), c);
        }
    }
    p.circle(Pos2::new(x(row.col), mid), 4.0, lane_color(row.col), Stroke::new(1.5_f32, ui.visuals().panel_fill));
}

/// `text` on one line, ended with "…" when it is wider than `max_w`.
pub fn elided(ui: &Ui, text: &str, font: FontId, color: egui::Color32, max_w: f32) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::single_section(text.to_string(), egui::TextFormat::simple(font, color));
    job.wrap = egui::text::TextWrapping { max_width: max_w.max(10.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    ui.fonts_mut(|f| f.layout_job(job))
}

/// Height of a row of the commit list.
pub const ROW_H: f32 = 25.0;

/// « mercredi 16 décembre » for a date `2026-12-16 13:33` (the year when it is not `now`'s).
pub fn day_name(date: &str, now: &str) -> String {
    let n = |r: std::ops::Range<usize>| date.get(r).and_then(|t| t.parse::<i64>().ok());
    let (Some(y), Some(m), Some(d)) = (n(0..4), n(5..7), n(8..10)) else { return date.to_string() };
    if !(1..=12).contains(&m) {
        return date.to_string();
    }
    // Sakamoto's day of the week
    let yy = if m < 3 { y - 1 } else { y };
    let w = (yy + yy / 4 - yy / 100 + yy / 400 + [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4][m as usize - 1] + d).rem_euclid(7) as usize;
    let day = [t!("dimanche", "Sunday"), t!("lundi", "Monday"), t!("mardi", "Tuesday"), t!("mercredi", "Wednesday"), t!("jeudi", "Thursday"), t!("vendredi", "Friday"), t!("samedi", "Saturday")][w];
    let month = [
        t!("janvier", "January"), t!("février", "February"), t!("mars", "March"), t!("avril", "April"), t!("mai", "May"), t!("juin", "June"),
        t!("juillet", "July"), t!("août", "August"), t!("septembre", "September"), t!("octobre", "October"), t!("novembre", "November"), t!("décembre", "December"),
    ][m as usize - 1];
    let year = if now.starts_with(&date[..4]) { String::new() } else { format!(" {y}") };
    tf!("{day} {d} {month}{year}", "{day}, {month} {d}{year}")
}

/// What a subject says: its kind (`[FIX]`, `feat:`), its zone, the rest.
pub fn subject_parts(subject: &str) -> (Option<&str>, Option<&str>, &str) {
    const KINDS: [&str; 11] = ["feat", "fix", "refactor", "perf", "docs", "test", "tests", "chore", "ci", "build", "style"];
    let (kind, rest) = match subject.strip_prefix('[').and_then(|s| s.split_once(']')) {
        Some((k, r)) if !k.is_empty() && k.len() <= 10 => (Some(k), r.trim_start()),
        _ => match subject.split_once(':') {
            Some((head, r)) if r.starts_with(' ') => {
                let (k, scope) = head.trim_end_matches('!').split_once('(').map_or((head.trim_end_matches('!'), None), |(k, s)| (k, s.strip_suffix(')')));
                if !KINDS.contains(&k) {
                    (None, subject)
                } else if scope.is_some() {
                    return (Some(k), scope, r.trim_start());
                } else {
                    (Some(k), r.trim_start())
                }
            }
            _ => (None, subject),
        },
    };
    match rest.split_once(':') {
        Some((z, m)) if m.starts_with(' ') && z.trim_end().chars().count() <= 32 => (kind, Some(z.trim_end()), m.trim_start()),
        _ => (kind, None, rest),
    }
}

/// A subject as it was written: its kind in color, its zone in bold.
pub fn subject_job(subject: &str, size: f32, rest_font: FontId, fg: Color32, weak: Color32) -> egui::text::LayoutJob {
    let (kind, zone, rest) = subject_parts(subject);
    let color = match kind.unwrap_or("").to_lowercase().as_str() {
        "add" | "feat" => crate::highlight::green(),
        "imp" | "perf" => crate::highlight::blue(),
        "fix" => crate::highlight::yellow(),
        _ => weak,
    };
    let rest_at = subject.len() - rest.len();
    let zone_at = zone.map_or(rest_at, |z| z.as_ptr() as usize - subject.as_ptr() as usize);
    let bold = crate::icons::semibold(size);
    let mut job = egui::text::LayoutJob::default();
    for (text, font, color) in [(&subject[..zone_at], bold.clone(), color), (&subject[zone_at..rest_at], bold, fg), (rest, rest_font, fg)] {
        if !text.is_empty() {
            job.append(text, 0.0, egui::TextFormat::simple(font, color));
        }
    }
    job
}

/// The date of a row, short: `16 déc. 13:33`, or `29/02/2024` when the year is not `now`'s.
pub fn short_date(date: &str, now: &str) -> String {
    let n = |r: std::ops::Range<usize>| date.get(r).and_then(|t| t.parse::<usize>().ok());
    let (Some(y), Some(m @ 1..=12), Some(d)) = (n(0..4), n(5..7), n(8..10)) else { return date.to_string() };
    if !now.starts_with(&date[..4]) {
        return tf!("{d:02}/{m:02}/{y}", "{y}-{m:02}-{d:02}");
    }
    let month = [
        t!("janv.", "Jan"), t!("févr.", "Feb"), t!("mars", "Mar"), t!("avr.", "Apr"), t!("mai", "May"), t!("juin", "Jun"),
        t!("juil.", "Jul"), t!("août", "Aug"), t!("sept.", "Sep"), t!("oct.", "Oct"), t!("nov.", "Nov"), t!("déc.", "Dec"),
    ][m - 1];
    let hour = date.get(11..).unwrap_or("");
    tf!("{d} {month} {hour}", "{month} {d} {hour}")
}

/// The title of a section of a list.
pub fn section_ui(ui: &mut Ui, text: &str) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 35.0), Sense::hover());
    ui.painter().text(Pos2::new(rect.left() + 16.0, rect.bottom() - 14.0), Align2::LEFT_CENTER, text, crate::icons::semibold(13.0), ui.visuals().weak_text_color());
}

/// Where the graph starts in a row.
const GRAPH_X: f32 = 10.0;

/// A commit of the list: the graph (when there are branches), its message as written, then at the
/// right its branches and tags, its author and its date.
pub fn row_ui(ui: &mut Ui, c: &Commit, row: &Row, graph_w: f32, now: &str, selected: bool, with_lines: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW_H), Sense::click());
    let v = ui.visuals().clone();
    if selected || resp.hovered() {
        ui.painter().rect_filled(rect, 0.0, if selected { v.widgets.hovered.weak_bg_fill } else { v.widgets.hovered.weak_bg_fill.gamma_multiply(0.5) });
    }
    if graph_w > 0.0 {
        paint_row(ui, Rect::from_min_size(rect.min + egui::vec2(GRAPH_X, 0.0), egui::vec2(graph_w, ROW_H)), row, with_lines);
    }
    let (font, small, fg, weak, cy) = (FontId::proportional(13.0), FontId::proportional(12.0), v.text_color(), v.weak_text_color(), rect.center().y);
    let put = |ui: &Ui, x: f32, g: std::sync::Arc<egui::Galley>| {
        ui.painter().galley(Pos2::new(x.round(), (cy - g.size().y / 2.0).round()), g, fg);
    };
    // the date and the author in columns, so that they are read down the list
    let date = elided(ui, &short_date(&c.date, now), small.clone(), weak, 90.0);
    let mut right = rect.right() - 12.0;
    put(ui, right - date.size().x, date);
    let author_w = (rect.width() * 0.16).clamp(70.0, 110.0);
    right -= 92.0 + author_w;
    put(ui, right, elided(ui, &c.author, small.clone(), weak, author_w - 6.0));
    right -= 10.0;
    if !c.refs.is_empty() {
        let names: Vec<&str> = c.refs.iter().map(|r| r.strip_prefix("HEAD -> ").or_else(|| r.strip_prefix("tag: ")).unwrap_or(r)).collect();
        let g = elided(ui, &names.join(", "), small, crate::highlight::green(), (rect.width() * 0.2).max(60.0));
        right -= g.size().x;
        put(ui, right, g);
        right -= 10.0;
    }
    let x = rect.left() + 16.0 + graph_w;
    if right > x + 10.0 {
        let mut job = subject_job(&c.subject, 13.0, font, fg, weak);
        job.wrap = egui::text::TextWrapping { max_width: right - x, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
        let g = ui.fonts_mut(|f| f.layout_job(job));
        put(ui, x, g);
    }
    resp.on_hover_text(format!("{}\n{} · {} · {}", c.subject, &c.hash[..c.hash.len().min(8)], c.author, c.date))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_commit_says_its_kind_and_its_day() {
        assert_eq!(subject_parts("[FIX] Diffs : le bouton ne cache plus rien"), (Some("FIX"), Some("Diffs"), "le bouton ne cache plus rien"));
        assert_eq!(subject_parts("feat(api)!: new route"), (Some("feat"), Some("api"), "new route"));
        assert_eq!(subject_parts("fix: a crash"), (Some("fix"), None, "a crash"));
        assert_eq!(subject_parts("Merge branch 'x'"), (None, None, "Merge branch 'x'"));
        let day = day_name("2026-12-16 13:33", "2026-12-22 10:00");
        assert!(day.contains("mercredi") || day.contains("Wednesday"), "{day}");
        assert!(day_name("2024-02-29 10:00", "2026-12-22 10:00").ends_with("2024"));
        assert_eq!(day_name("", ""), "");
        for s in ["[FIX] Diffs : le bouton", "[IMP] account, sale: x", "feat(api)!: new route", "fix: a crash", "Merge branch 'x'", "é : à", ""] {
            assert_eq!(subject_job(s, 13.0, FontId::proportional(13.0), Color32::WHITE, Color32::GRAY).text, s);
        }
        assert!(short_date("2026-12-16 13:33", "2026").ends_with("13:33"));
        assert!(short_date("2024-02-29 10:00", "2026").contains("2024"));
    }

    #[test]
    fn the_common_indentation_is_taken_off() {
        let lines = parse_diff("diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,3 +1,3 @@\n         keep\n-        old\n+            new\n \n");
        assert_eq!(common_indent(&lines), 8);
        assert_eq!(dedented("+            new", 8), "+    new");
        assert_eq!(dedented("-        old", 8), "-old");
    }

    #[test]
    fn without_a_hunk_or_a_file() {
        let d = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n@@ -9 +9 @@\n-c\n+d\ndiff --git a/y b/y\n--- a/y\n+++ b/y\n@@ -1 +1 @@\n-e\n+f";
        assert_eq!(without(d, 3, false), "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -9 +9 @@\n-c\n+d\ndiff --git a/y b/y\n--- a/y\n+++ b/y\n@@ -1 +1 @@\n-e\n+f");
        assert_eq!(without(d, 0, true), "diff --git a/y b/y\n--- a/y\n+++ b/y\n@@ -1 +1 @@\n-e\n+f");
        // the only hunk of y: the file goes
        assert_eq!(without(d, 12, false), "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n@@ -9 +9 @@\n-c\n+d");
        assert_eq!(without(&without(d, 0, true), 0, true), "(aucune différence)");
    }

    fn c(h: &str, parents: &[&str]) -> Commit {
        Commit {
            hash: h.into(),
            parents: parents.iter().map(|s| s.to_string()).collect(),
            author: String::new(),
            date: String::new(),
            refs: Vec::new(),
            subject: String::new(),
        }
    }

    #[test]
    fn lanes_for_branch_and_merge() {
        // m merges b into a; a and b both come from root r.
        let commits = vec![c("m", &["a", "b"]), c("b", &["r"]), c("a", &["r"]), c("r", &[])];
        let (rows, lanes) = layout(&commits);
        assert_eq!(lanes, 2);
        assert_eq!(rows[0], Row { col: 0, merge_in: vec![], pass: vec![], out: vec![0, 1] });
        assert_eq!(rows[1].col, 1); // b on the second lane
        assert_eq!(rows[1].pass, vec![0]);
        assert_eq!(rows[2].col, 0); // a continues the first lane
        assert_eq!(rows[2].out, vec![0]);
        assert_eq!((rows[3].col, rows[3].merge_in.clone()), (0, vec![0, 1])); // both lanes converge on r
    }
}

/// One line of a unified diff, with its line numbers before / after.
pub struct DiffLine {
    pub kind: DiffKind,
    pub old: Option<usize>,
    pub new: Option<usize>,
    pub text: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DiffKind {
    Context,
    Added,
    Removed,
    Hunk,
    Meta,
}

pub fn parse_diff(text: &str) -> Vec<DiffLine> {
    let (mut old, mut new, mut in_hunk) = (0usize, 0usize, false);
    let num = |s: &str| s.split(',').next().and_then(|n| n.trim_start_matches(['-', '+']).parse::<usize>().ok()).unwrap_or(1);
    text.lines()
        .map(|l| {
            let (kind, o, n) = if l.starts_with("@@") {
                let mut parts = l.split_whitespace().skip(1);
                old = parts.next().map(num).unwrap_or(1);
                new = parts.next().map(num).unwrap_or(1);
                in_hunk = true;
                (DiffKind::Hunk, None, None)
            } else if l.starts_with("diff --git") || l.starts_with("commit ") {
                in_hunk = false;
                (DiffKind::Meta, None, None)
            } else if !in_hunk {
                (DiffKind::Meta, None, None)
            } else if l.starts_with('+') {
                new += 1;
                (DiffKind::Added, None, Some(new - 1))
            } else if l.starts_with('-') {
                old += 1;
                (DiffKind::Removed, Some(old - 1), None)
            } else if l.starts_with('\\') {
                (DiffKind::Meta, None, None)
            } else {
                old += 1;
                new += 1;
                (DiffKind::Context, Some(old - 1), Some(new - 1))
            };
            DiffLine { kind, old: o, new: n, text: l.replace('\t', "    ") }
        })
        .collect()
}

/// What a button of a diff does (on a hunk, or on the header of a file).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DiffAct {
    Open,
    Stage,
    Unstage,
    /// Remove the change from the working tree (asks for confirmation).
    Discard,
    /// Undo, in the working tree, what a commit changed.
    Revert,
}

/// A button of a diff: label, tooltip, action.
pub type DiffButton<'a> = (&'a str, &'a str, DiffAct);

/// What was clicked in a diff: a line (double click), a button of the hunk starting at a line,
/// or a button of the header of the file starting at a line (stacked view).
#[derive(Clone, Copy)]
pub enum DiffClick {
    Line(usize),
    Hunk(usize, DiffAct),
    File(usize, DiffAct),
    /// A button of the hunk starting at a line, for the lines chosen in it (`selected_lines`).
    Lines(usize, DiffAct),
}

/// The lines chosen in a hunk of a stacked diff (click, Shift+click, Ctrl+click), to stage,
/// unstage or discard only them.
/// Text chosen with the mouse in a diff (dragged over), copied by Ctrl+C or its menu: each end
/// is (row of the view, character of its line); `side`: the right side of a side-by-side diff.
#[derive(Clone, Copy, Default)]
struct TextSel {
    /// The rows it belongs to: other rows (a file folded, another diff) start with nothing chosen.
    key: u64,
    side: u8,
    a: (usize, usize),
    b: (usize, usize),
    dragging: bool,
}

impl TextSel {
    fn range(&self) -> Option<((usize, usize), (usize, usize))> {
        (self.a != self.b).then(|| if self.a <= self.b { (self.a, self.b) } else { (self.b, self.a) })
    }
}

/// The line of row `row` on side `side` (a header, a gap or a note: none).
fn stack_line(row: StackRow, side: u8) -> Option<usize> {
    match row {
        StackRow::Line(i) => Some(i),
        StackRow::Pair(l, r) => if side == 0 { l } else { r },
        _ => None,
    }
}

/// The text chosen by `sel` in `rows`: the code lines without their mark (+, −, space).
fn chosen_text(lines: &[DiffLine], rows: &[StackRow], sel: &TextSel) -> String {
    let Some((lo, hi)) = sel.range() else { return String::new() };
    let mut out: Vec<String> = Vec::new();
    for r in lo.0..=hi.0.min(rows.len().saturating_sub(1)) {
        let Some(i) = stack_line(rows[r], sel.side) else { continue };
        let l = &lines[i];
        let code = matches!(l.kind, DiffKind::Context | DiffKind::Added | DiffKind::Removed);
        if !code && lo.0 != hi.0 {
            continue;
        }
        let chars: Vec<char> = l.text.chars().collect();
        let start = if r == lo.0 { lo.1 } else { 0 }.max(code as usize).min(chars.len());
        let end = if r == hi.0 { hi.1 } else { chars.len() }.min(chars.len()).max(start);
        out.push(chars[start..end].iter().collect());
    }
    out.join("\n")
}

#[derive(Clone, Default)]
struct LineSel {
    /// The diff it belongs to: another diff starts with nothing chosen.
    key: u64,
    /// The "@@" line of the hunk.
    hunk: usize,
    lines: std::collections::BTreeSet<usize>,
    /// The line Shift+click extends from.
    anchor: usize,
}

impl LineSel {
    /// A click on `ids` (the changed lines of a row, one hunk).
    fn click(&mut self, lines: &[DiffLine], ids: &[usize], shift: bool, toggle: bool) {
        let Some(&first) = ids.first() else { return };
        let Some(h) = hunk_of(lines, first) else { return };
        let fresh = h != self.hunk || self.lines.is_empty();
        if fresh {
            self.lines.clear();
            self.hunk = h;
        }
        if shift && !fresh {
            let (a, b) = (self.anchor.min(first), self.anchor.max(*ids.last().unwrap_or(&first)));
            self.lines = (a..=b).filter(|&k| is_change(lines, k)).collect();
        } else if toggle {
            if ids.iter().all(|i| self.lines.contains(i)) {
                for i in ids {
                    self.lines.remove(i);
                }
            } else {
                self.lines.extend(ids);
            }
            self.anchor = first;
        } else if !fresh && self.lines.len() == ids.len() && ids.iter().all(|i| self.lines.contains(i)) {
            self.lines.clear();
        } else {
            self.lines = ids.iter().copied().collect();
            self.anchor = first;
        }
    }
}

fn is_change(lines: &[DiffLine], i: usize) -> bool {
    lines.get(i).is_some_and(|l| matches!(l.kind, DiffKind::Added | DiffKind::Removed))
}

/// The "@@" line of the hunk holding line `i`.
fn hunk_of(lines: &[DiffLine], i: usize) -> Option<usize> {
    (0..=i).rev().take_while(|&k| !lines[k].text.starts_with("diff --git")).find(|&k| lines[k].kind == DiffKind::Hunk)
}

/// The lines chosen in the stacked diff `id` (in the hunk its `DiffClick::Lines` names).
pub fn selected_lines(ctx: &egui::Context, id: &str) -> std::collections::BTreeSet<usize> {
    ctx.data(|d| d.get_temp::<LineSel>(egui::Id::unique(id).with("line_sel"))).map(|s| s.lines).unwrap_or_default()
}

/// The label of a hunk button acting on `n` chosen lines.
fn lines_label(act: DiffAct, n: usize) -> (String, String) {
    match act {
        DiffAct::Stage => (tf!("+ Indexer {n} ligne(s)", "+ Stage {n} line(s)"), t!("Ajouter seulement les lignes choisies au prochain commit", "Add only the chosen lines to the next commit").into()),
        DiffAct::Unstage => (tf!("− Désindexer {n} ligne(s)", "− Unstage {n} line(s)"), t!("Retirer seulement les lignes choisies du prochain commit", "Take only the chosen lines out of the next commit").into()),
        DiffAct::Discard | DiffAct::Revert => (tf!("↺ Annuler {n} ligne(s)", "↺ Discard {n} line(s)"), t!("Défaire seulement les lignes choisies dans le fichier", "Undo only the chosen lines in the file").into()),
        DiffAct::Open => (t!("Ouvrir", "Open").into(), String::new()),
    }
}

/// A file of a diff with several files.
pub struct DiffFile {
    /// Index of its "diff --git" line.
    pub start: usize,
    pub path: String,
    /// 'A' new, 'D' deleted, 'R' renamed, 'M' modified.
    pub status: char,
    pub adds: usize,
    pub dels: usize,
}

pub fn diff_files(lines: &[DiffLine]) -> Vec<DiffFile> {
    let mut files: Vec<DiffFile> = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        if let Some(rest) = l.text.strip_prefix("diff --git ") {
            let path = rest.split_once(" b/").map_or(rest, |(_, b)| b).to_string();
            files.push(DiffFile { start: i, path, status: 'M', adds: 0, dels: 0 });
            continue;
        }
        let Some(f) = files.last_mut() else { continue };
        match l.kind {
            DiffKind::Added => f.adds += 1,
            DiffKind::Removed => f.dels += 1,
            DiffKind::Meta if l.text.starts_with("new file mode") || l.text == "--- /dev/null" => f.status = 'A',
            DiffKind::Meta if l.text.starts_with("deleted file mode") => f.status = 'D',
            DiffKind::Meta if l.text.starts_with("rename from") => f.status = 'R',
            _ => {}
        }
    }
    files
}

/// Lines of a file section that are only git's bookkeeping (shown in the file header instead).
fn is_file_header(text: &str) -> bool {
    ["diff --git", "index ", "--- ", "+++ ", "new file mode", "deleted file mode", "old mode", "new mode", "similarity index", "rename from", "rename to"]
        .iter()
        .any(|p| text.starts_with(p))
}

/// Move in a stacked diff (arrow keys of the graph view).
#[derive(Clone, Copy)]
pub enum FileJump {
    Next,
    Prev,
    /// To the file with this index in `files`.
    To(usize),
    PageDown,
    PageUp,
    /// To line `lines[i]` (its note under it when it has one), a third down the view.
    Line(usize),
}

#[derive(Clone, Copy)]
enum StackRow {
    Header(usize),
    Line(usize),
    /// Side by side: a line of the old file beside a line of the new one.
    Pair(Option<usize>, Option<usize>),
    /// What is shown under line `i` (comments of a pull request…).
    Note(usize),
}

/// Height of the row of a file.
pub const HEADER_H: f32 = 32.0;

/// Blocks shown under some lines of a stacked diff, like the comments on GitHub.
pub struct Notes<'a> {
    /// Indexes (in the diff lines) of the lines with a block under them.
    pub at: &'a std::collections::HashSet<usize>,
    /// Draws the block of a line.
    pub show: &'a mut dyn FnMut(&mut Ui, usize),
}

/// The search in a diff (Ctrl+F), kept per view.
#[derive(Clone, Default)]
struct DiffFind {
    open: bool,
    query: String,
    /// The match shown (index in the matches).
    current: usize,
    focus: bool,
}

/// Asks the diff shown to open its search (Ctrl+F in a view that is not an editor).
pub fn open_diff_find(ctx: &egui::Context) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique("diff_find_request"), true));
}

/// The lines found by the search, and the one shown.
#[derive(Default)]
pub struct Found {
    lines: std::collections::HashSet<usize>,
    current: Option<usize>,
}

/// A line found by the search: tinted, the one shown framed.
fn tint_found(p: &egui::Painter, rect: Rect, found: &Found, i: usize) {
    if found.lines.contains(&i) {
        let y = crate::highlight::yellow();
        p.rect_filled(rect, 0.0, y.gamma_multiply(0.16));
        if found.current == Some(i) {
            p.rect_stroke(rect.shrink(0.5), 0.0, Stroke::new(1.5_f32, y), egui::StrokeKind::Inside);
        }
    }
}

/// The bar of the search of a diff (Ctrl+F): the text, the count, ↑ ↓ (Enter, Shift+Enter) and ×.
/// The diff goes to the match shown (its file unfolded).
fn find_bar(ui: &mut Ui, id: &str, lines: &[DiffLine], files: &[DiffFile], collapsed: &mut std::collections::HashSet<usize>, jump: &mut Option<FileJump>) -> Found {
    let key = egui::Id::unique(id).with("find");
    let mut st: DiffFind = ui.ctx().data(|d| d.get_temp(key)).unwrap_or_default();
    if ui.ctx().data_mut(|d| d.remove_temp::<bool>(egui::Id::unique("diff_find_request"))).is_some() {
        st.open = true;
        st.focus = true;
    }
    if !st.open {
        return Found::default();
    }
    let q = st.query.to_lowercase();
    let matches: Vec<usize> = if q.is_empty() {
        Vec::new()
    } else {
        (0..lines.len()).filter(|&i| lines[i].kind != DiffKind::Hunk && !is_file_header(&lines[i].text) && lines[i].text.to_lowercase().contains(&q)).collect()
    };
    let mut go: Option<isize> = None;
    let mut close = false;
    ui.horizontal(|ui| {
        let r = ui.add(egui::TextEdit::singleline(&mut st.query).desired_width(240.0).hint_text(t!("Rechercher dans le diff", "Find in the diff")));
        if std::mem::take(&mut st.focus) {
            r.request_focus();
        }
        if r.changed() {
            st.current = 0;
            go = Some(0);
        }
        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            go = Some(if ui.input(|i| i.modifiers.shift) { -1 } else { 1 });
            r.request_focus();
        }
        if r.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            close = true;
        }
        let count = if matches.is_empty() { t!("aucun", "none").to_string() } else { format!("{}/{}", st.current.min(matches.len() - 1) + 1, matches.len()) };
        ui.label(egui::RichText::new(count).small().weak());
        if ui.small_button("↑").on_hover_text(t!("Précédent (Maj+Entrée)", "Previous (Shift+Enter)")).clicked() {
            go = Some(-1);
        }
        if ui.small_button("↓").on_hover_text(t!("Suivant (Entrée)", "Next (Enter)")).clicked() {
            go = Some(1);
        }
        if crate::icons::icon_button(ui, crate::icons::Glyph::Close, t!("Fermer (Échap)", "Close (Escape)")).clicked() {
            close = true;
        }
    });
    if close {
        ui.ctx().data_mut(|d| d.insert_temp(key, DiffFind::default()));
        return Found::default();
    }
    if let (Some(step), false) = (go, matches.is_empty()) {
        let n = matches.len() as isize;
        st.current = (st.current as isize + step).rem_euclid(n) as usize;
        let i = matches[st.current];
        if let Some(f) = files.iter().rev().find(|f| f.start <= i) {
            collapsed.remove(&f.start);
        }
        *jump = Some(FileJump::Line(i));
    }
    let current = matches.get(st.current.min(matches.len().saturating_sub(1))).copied();
    let found = Found { lines: matches.into_iter().collect(), current };
    ui.ctx().data_mut(|d| d.insert_temp(key, st));
    found
}

/// Every file of a diff one under the other, like the "Files changed" page of a GitHub pull
/// request: a header per file (status, path, +/−, `file_buttons`, click to fold), then its hunks
/// (with `hunk_buttons` on each "@@" line).
#[allow(clippy::too_many_arguments)]
pub fn stacked_diff_view(
    ui: &mut Ui,
    lines: &[DiffLine],
    files: &[DiffFile],
    collapsed: &mut std::collections::HashSet<usize>,
    id: &str,
    hunk_buttons: &[DiffButton],
    file_buttons: &[DiffButton],
    mut jump: Option<FileJump>,
    mut notes: Option<Notes>,
) -> Option<DiffClick> {
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    let (row_h, cw) = ui.fonts_mut(|f| (f.row_height(&font) + 2.0, crate::editor_view::char_width(f, &font)));
    let row_h = row_h.max(24.0);
    // Ctrl+F: the search in the diff (its bar on top, the lines found tinted)
    let found = find_bar(ui, id, lines, files, collapsed, &mut jump);
    let place = ui.available_rect_before_wrap();
    // previous / next file: from the last one reached, or from the top of the view once scrolled
    let at_id = egui::Id::unique(id).with("at_file");
    let diff = diff_key(lines, ());
    if ui.rect_contains_pointer(place) && ui.input(|i| i.smooth_scroll_delta != egui::Vec2::ZERO) {
        ui.ctx().data_mut(|d| d.remove::<(u64, usize)>(at_id));
    }
    if let Some(j @ (FileJump::Next | FileJump::Prev)) = jump {
        let get = |id| ui.ctx().data(|d| d.get_temp::<(u64, usize)>(id)).filter(|a| a.0 == diff).map(|a| a.1);
        let k = match (j, get(at_id), get(at_id.with("top"))) {
            (FileJump::Next, Some(k), _) | (FileJump::Next, None, Some(k)) => k + 1,
            (FileJump::Next, ..) => usize::from(files.first().is_some_and(|f| !collapsed.contains(&f.start))),
            (_, Some(k), _) => k.saturating_sub(1),
            (_, None, top) => top.unwrap_or(0),
        };
        jump = files.get(k).map(|f| {
            collapsed.remove(&f.start);
            FileJump::To(k)
        });
    }
    if let Some(FileJump::To(k)) = jump {
        ui.ctx().data_mut(|d| d.insert_temp(at_id, (diff, k)));
    }
    let side = side_by_side();
    let side_mode = side;
    // rows: lines before the first file (messages), then each file; built again only when the
    // diff, the files folded, the notes or the layout change (not at each frame)
    let mut folded: Vec<usize> = collapsed.iter().copied().collect();
    folded.sort_unstable();
    let mut noted: Vec<usize> = notes.as_ref().map(|n| n.at.iter().copied().collect()).unwrap_or_default();
    noted.sort_unstable();
    let key = diff_key(lines, (files.len(), side, folded, noted));
    let cache_id = egui::Id::unique(id).with("stack_rows");
    let cached = ui.ctx().data(|d| d.get_temp::<(u64, std::sync::Arc<Vec<StackRow>>, usize, usize)>(cache_id)).filter(|c| c.0 == key);
    let (rows, max_len, side_len) = match cached {
        Some((_, rows, m, s)) => (rows, m, s),
        None => {
            let mut rows: Vec<StackRow> = Vec::new();
            let first = files.first().map_or(lines.len(), |f| f.start);
            rows.extend((0..first).filter(|&i| !lines[i].text.trim().is_empty()).map(StackRow::Line));
            for (k, f) in files.iter().enumerate() {
                rows.push(StackRow::Header(k));
                if collapsed.contains(&f.start) {
                    continue;
                }
                let end = files.get(k + 1).map_or(lines.len(), |n| n.start);
                let mut in_hunk = false;
                let shown: Vec<usize> = (f.start + 1..end)
                    .filter(|&i| {
                        in_hunk |= lines[i].kind == DiffKind::Hunk;
                        in_hunk || !is_file_header(&lines[i].text)
                    })
                    .collect();
                let has_note = |i: usize| notes.as_ref().is_some_and(|n| n.at.contains(&i));
                if side {
                    for row in side_rows(lines, shown) {
                        match row {
                            SideRow::Full(i) => rows.push(StackRow::Line(i)),
                            SideRow::Pair(l, r) => rows.push(StackRow::Pair(l, r)),
                        }
                        // the notes of both sides under the pair (once for a context line)
                        let (l, r) = match row {
                            SideRow::Full(i) => (Some(i), None),
                            SideRow::Pair(l, r) => (l, r.filter(|r| Some(*r) != l)),
                        };
                        rows.extend([l, r].into_iter().flatten().filter(|&i| has_note(i)).map(StackRow::Note));
                    }
                } else {
                    for i in shown {
                        rows.push(StackRow::Line(i));
                        if has_note(i) {
                            rows.push(StackRow::Note(i));
                        }
                    }
                }
            }
            let rows = std::sync::Arc::new(rows);
            let (m, s) = (max_len_of(lines), side_len_of(lines));
            ui.ctx().data_mut(|d| d.insert_temp(cache_id, (key, rows.clone(), m, s)));
            (rows, m, s)
        }
    };
    // the height of a block is the one it took at the last frame
    let note_id = |i: usize| egui::Id::unique(id).with(("note", i));
    let heights: Vec<f32> = rows
        .iter()
        .map(|row| match row {
            StackRow::Note(i) => ui.ctx().data(|d| d.get_temp::<f32>(note_id(*i))).unwrap_or(120.0),
            StackRow::Header(_) => HEADER_H,
            _ => row_h,
        })
        .collect();
    let mut tops = Vec::with_capacity(rows.len() + 1);
    let mut y = 0.0;
    for h in &heights {
        tops.push(y);
        y += h;
    }
    let total = y;
    let most = files.iter().map(|f| f.adds + f.dels).max().unwrap_or(1).max(15);
    let nums_w = cw * 12.0;
    let half = side_width(side_len, cw, place.width());
    // nothing to scroll sideways while every file is folded
    let all_folded = rows.iter().all(|r| matches!(r, StackRow::Header(_)));
    let width = if all_folded { 0.0 } else if side { 2.0 * half } else { nums_w + (max_len as f32 + 4.0) * cw };
    let v = ui.visuals().clone();
    let (weak, fg, light) = (v.weak_text_color(), v.text_color(), !v.dark_mode);
    let mut click = None;
    // lines can be chosen when the hunks have buttons that change files
    let selectable = hunk_buttons.iter().any(|b| matches!(b.2, DiffAct::Stage | DiffAct::Unstage | DiffAct::Discard | DiffAct::Revert));
    let sel_id = egui::Id::unique(id).with("line_sel");
    let sel_key = diff_key(lines, ());
    let mut sel = ui.ctx().data(|d| d.get_temp::<LineSel>(sel_id)).filter(|s| selectable && s.key == sel_key).unwrap_or(LineSel { key: sel_key, ..Default::default() });
    let mods = ui.input(|i| i.modifiers);
    let sel_fill = v.selection.bg_fill.gamma_multiply(0.45);
    let sel_tip = t!(
        "Clic : choisir la ligne (Maj+clic : jusqu'ici, Ctrl+clic : une de plus), puis le bouton du bloc · Double-clic : ouvrir le fichier",
        "Click: choose the line (Shift+click: up to here, Ctrl+click: one more), then the button of the block · Double-click: open the file"
    );
    let open_tip = t!("Double-clic : ouvrir le fichier à cette ligne", "Double-click: open the file at this line");
    let tsel_id = egui::Id::unique(id).with("text_sel");
    let mut tsel = ui.ctx().data(|d| d.get_temp::<TextSel>(tsel_id)).filter(|t| t.key == key).unwrap_or(TextSel { key, ..Default::default() });
    let chosen = tsel.range();
    let mut copy_now = false;
    let mut press_on_text = false;
    let mut clicked_row = false;
    let mut area = egui::ScrollArea::both().id_salt(id).auto_shrink([false, false]);
    if let Some(j) = jump {
        let sid = ui.make_persistent_id(id);
        let st = egui::scroll_area::State::load(ui.ctx(), sid);
        let top = st.map_or(0.0, |s| s.clamped_offset().y);
        let view_h = ui.available_height();
        let header_rows: Vec<(usize, usize)> =
            rows.iter().enumerate().filter_map(|(r, row)| if let StackRow::Header(k) = row { Some((r, *k)) } else { None }).collect();
        let target = match j {
            FileJump::Next | FileJump::Prev => None, // a file by now
            FileJump::To(k) => header_rows.iter().find(|(_, f)| *f == k).map(|(r, _)| tops[*r]),
            FileJump::PageDown => Some(top + view_h * 0.9),
            FileJump::PageUp => Some((top - view_h * 0.9).max(0.0)),
            FileJump::Line(i) => rows
                .iter()
                .position(|row| match row {
                    StackRow::Line(l) => *l == i,
                    StackRow::Pair(l, r) => *l == Some(i) || *r == Some(i),
                    _ => false,
                })
                .map(|r| (tops[r] - view_h / 3.0).max(0.0)),
        };
        if let Some(y) = target {
            area = area.vertical_scroll_offset(y.max(0.0));
        }
    }
    ui.spacing_mut().item_spacing.y = 0.0;
    area.show_viewport(ui, |ui, viewport| {
        let w = width.max(ui.available_width());
        let origin = ui.min_rect().min;
        ui.allocate_space(egui::vec2(w, total));
        let visible = ui.clip_rect();
        // where the text of a side starts, and the (row, character) under a point
        let text_left = |side: u8| origin.x + if side_mode { half * side as f32 + cw * 7.0 } else { nums_w };
        let at_point = |pos: Pos2, side: u8| {
            let r = tops.partition_point(|t| *t <= pos.y - origin.y).saturating_sub(1).min(rows.len().saturating_sub(1));
            let col = ((pos.x - text_left(side)) / cw).round().max(0.0) as usize;
            (r, col)
        };
        // the chosen text of row `r` on its side: from the character `a` to `b` of its line
        let paint_chosen = |ui: &Ui, r: usize, rect: Rect| {
            let Some((lo, hi)) = chosen else { return };
            if r < lo.0 || r > hi.0 {
                return;
            }
            let Some(i) = stack_line(rows[r], tsel.side) else { return };
            let len = lines[i].text.chars().count();
            let a = if r == lo.0 { lo.1.min(len) } else { 0 };
            let b = if r == hi.0 { hi.1.min(len) } else { len + 1 };
            let x = text_left(tsel.side);
            let band = Rect::from_min_max(Pos2::new(x + a as f32 * cw, rect.top()), Pos2::new(x + b.max(a) as f32 * cw, rect.bottom()));
            ui.painter().rect_filled(band, 0.0, v.selection.bg_fill.gamma_multiply(0.7));
        };
        let first = tops.partition_point(|t| *t <= viewport.min.y).saturating_sub(1);
        let top = rows.iter().take(first + 1).rev().find_map(|r| if let StackRow::Header(k) = r { Some(*k) } else { None });
        ui.ctx().data_mut(|d| match top.filter(|_| viewport.min.y > 0.0) {
            Some(k) => {
                d.insert_temp(at_id.with("top"), (diff, k));
            }
            None => d.remove::<(u64, usize)>(at_id.with("top")),
        });
        for r in first..rows.len() {
            if tops[r] > viewport.max.y {
                break;
            }
            let rect = Rect::from_min_size(origin + egui::vec2(0.0, tops[r]), egui::vec2(w, heights[r]));
            if let StackRow::Note(i) = rows[r] {
                // the block, in the visible width (it does not scroll sideways with the code)
                let Some(n) = notes.as_mut() else { continue };
                let inner = Rect::from_min_size(Pos2::new(visible.left() + nums_w * 0.5, rect.top()), egui::vec2((visible.width() - nums_w * 0.5 - 12.0).max(200.0), 10_000.0));
                let used = ui
                    .scope_builder(egui::UiBuilder::new().max_rect(inner).id_salt(note_id(i)), |ui| {
                        ui.add_space(4.0);
                        (n.show)(ui, i);
                        ui.add_space(6.0);
                    })
                    .response
                    .rect
                    .height();
                if (used - heights[r]).abs() > 0.5 {
                    ui.ctx().data_mut(|d| d.insert_temp(note_id(i), used));
                    ui.ctx().request_repaint();
                }
                continue;
            }
            let code_row = matches!(rows[r], StackRow::Line(_) | StackRow::Pair(..));
            let resp = ui.interact(rect, egui::Id::unique(id).with(("row", r)), if code_row { Sense::click_and_drag() } else { Sense::click() });
            if code_row {
                // a press there starts choosing text (dragged), a click lets it go
                press_on_text |= resp.drag_started();
                clicked_row |= resp.clicked();
                if resp.hovered() && ui.input(|i| i.pointer.hover_pos()).is_some_and(|p| p.x >= text_left(if side_mode && p.x >= origin.x + half { 1 } else { 0 })) {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
                }
                if chosen.is_some() {
                    resp.right_menu(|ui| {
                        if ui.button(t!("Copier", "Copy")).clicked() {
                            copy_now = true;
                            ui.close();
                        }
                    });
                }
            }
            let p = ui.painter();
            match rows[r] {
                StackRow::Note(_) => {}
                StackRow::Pair(l, rt) => {
                    paint_pair(ui, rect, half, lines, l, rt, &font, cw);
                    for i in [l, rt].into_iter().flatten() {
                        tint_found(ui.painter(), rect, &found, i);
                    }
                    paint_chosen(ui, r, rect);
                    for (side, i) in [(0.0, l), (1.0, rt)] {
                        if i.is_some_and(|i| sel.lines.contains(&i)) {
                            let r = Rect::from_min_size(Pos2::new(rect.left() + half * side, rect.top()), egui::vec2(half, rect.height()));
                            ui.painter().rect_filled(r, 0.0, sel_fill);
                        }
                    }
                    if resp.hovered() {
                        ui.painter().rect_stroke(rect, 0.0, Stroke::new(1.0_f32, weak.gamma_multiply(0.4)), egui::StrokeKind::Middle);
                    }
                    let ids: Vec<usize> = [l, rt].into_iter().flatten().filter(|&i| is_change(lines, i)).collect();
                    let resp = resp.on_hover_text_at_pointer(if selectable && !ids.is_empty() { sel_tip } else { open_tip });
                    if selectable && resp.clicked() {
                        sel.click(lines, &ids, mods.shift, mods.command);
                    }
                    if resp.double_clicked() {
                        click = rt.or(l).map(DiffClick::Line);
                    }
                }
                StackRow::Header(k) => {
                    let f = &files[k];
                    // the header stays in the visible part when the diff is scrolled sideways
                    let bar = Rect::from_min_max(Pos2::new(visible.left(), rect.top()), Pos2::new(visible.right(), rect.bottom()));
                    let folded = collapsed.contains(&f.start);
                    let hovered = ui.rect_contains_pointer(bar);
                    if hovered || !folded {
                        p.rect_filled(bar, 0.0, if hovered { v.widgets.hovered.weak_bg_fill } else { v.faint_bg_color });
                    }
                    p.hline(bar.x_range(), bar.top() + 0.5, v.widgets.noninteractive.bg_stroke);
                    let cy = bar.center().y;
                    crate::icons::paint_chevron(p, Pos2::new(bar.left() + 10.0, cy), !folded, weak);
                    let color = match f.status {
                        'A' => crate::highlight::green(),
                        'D' => crate::highlight::red(),
                        'R' => crate::highlight::blue(),
                        _ => weak,
                    };
                    crate::icons::paint_line(p, Pos2::new(bar.left() + 28.0, cy), "file", 14.0, color);
                    // at the right (clear of the scroll bar): what changed, as a bar when there is room
                    let mut right = bar.right() - 14.0;
                    for (sign, n, color) in [('−', f.dels, crate::highlight::red()), ('+', f.adds, crate::highlight::green())] {
                        if n > 0 {
                            p.text(Pos2::new(right, cy), Align2::RIGHT_CENTER, format!("{sign}{n}"), FontId::monospace(12.0), color);
                        }
                        right -= 46.0;
                    }
                    if bar.width() > 620.0 {
                        right -= 100.0;
                        let n = f.adds + f.dels;
                        let w = (n as f32 / most as f32 * 100.0).max(if n > 0 { 2.0 } else { 0.0 }).round();
                        p.rect_filled(Rect::from_min_size(Pos2::new(right, cy - 3.0), egui::vec2(w, 6.0)), 0.0, weak);
                        right -= 10.0;
                    }
                    // its actions: on the file under the pointer and on the open ones
                    let (mut picked, mut on_button) = (None, false);
                    if hovered || !folded {
                        let area = Rect::from_min_max(Pos2::new(bar.left() + 42.0, bar.top() + 4.0), Pos2::new(right, bar.bottom() - 4.0));
                        (picked, on_button) = right_buttons(ui, area, file_buttons);
                        right -= buttons_width(ui, file_buttons) + 8.0;
                    }
                    let name = elided(ui, &f.path, FontId::proportional(13.0), fg, right - bar.left() - 42.0);
                    let cut = name.elided;
                    ui.painter().galley(Pos2::new(bar.left() + 42.0, (cy - name.size().y / 2.0).round()), name, fg);
                    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                    let resp = if cut { resp.on_hover_text(&f.path) } else { resp };
                    if let Some(act) = picked {
                        click = Some(DiffClick::File(f.start, act));
                    }
                    if resp.clicked() && !on_button {
                        if folded {
                            collapsed.remove(&f.start);
                        } else {
                            collapsed.insert(f.start);
                        }
                    }
                }
                StackRow::Line(i) => {
                    let l = &lines[i];
                    let (bg, color) = line_colors(l.kind, light, weak, fg);
                    if let Some(bg) = bg {
                        p.rect_filled(rect, 0.0, bg);
                    }
                    if sel.lines.contains(&i) {
                        p.rect_filled(rect, 0.0, sel_fill);
                    }
                    if resp.hovered() && l.kind != DiffKind::Hunk {
                        p.rect_stroke(rect, 0.0, Stroke::new(1.0_f32, weak.gamma_multiply(0.4)), egui::StrokeKind::Middle);
                    }
                    let y = rect.center().y;
                    let n = |v: Option<usize>| v.map(|v| v.to_string()).unwrap_or_default();
                    if !side {
                        p.text(Pos2::new(rect.left() + cw * 5.0, y), Align2::RIGHT_CENTER, n(l.old), font.clone(), weak);
                        p.text(Pos2::new(rect.left() + cw * 10.5, y), Align2::RIGHT_CENTER, n(l.new), font.clone(), weak);
                    }
                    let text_x = if side { cw * 7.0 } else { nums_w };
                    let hunk = l.kind == DiffKind::Hunk && !hunk_buttons.is_empty();
                    // lines chosen in this hunk: its buttons act on them only
                    let n = if hunk && sel.hunk == i { sel.lines.len() } else { 0 };
                    let labels: Vec<(String, String)> = if n > 0 { hunk_buttons.iter().map(|b| lines_label(b.2, n)).collect() } else { Vec::new() };
                    let chosen_buttons: Vec<DiffButton> = labels.iter().zip(hunk_buttons).map(|((l, t), b)| (l.as_str(), t.as_str(), b.2)).collect();
                    let buttons = if n > 0 { &chosen_buttons[..] } else { hunk_buttons };
                    let right = rect.right().min(visible.right()) - 6.0;
                    let area = Rect::from_min_max(Pos2::new(rect.left().max(right - 420.0), rect.top() + 1.0), Pos2::new(right, rect.bottom() - 1.0));
                    let text_p = if hunk { before_buttons(ui, area, buttons) } else { p.clone() };
                    text_p.text(Pos2::new(rect.left() + text_x, y), Align2::LEFT_CENTER, &l.text, font.clone(), color);
                    tint_found(p, rect, &found, i);
                    paint_chosen(ui, r, rect);
                    if hunk {
                        if let (Some(act), _) = right_buttons(ui, area, buttons) {
                            click = Some(if n > 0 { DiffClick::Lines(i, act) } else { DiffClick::Hunk(i, act) });
                        }
                    } else if l.kind != DiffKind::Hunk {
                        let change = selectable && is_change(lines, i);
                        let resp = resp.on_hover_text_at_pointer(if change { sel_tip } else { open_tip });
                        if change && resp.clicked() {
                            sel.click(lines, &[i], mods.shift, mods.command);
                        }
                        if resp.double_clicked() {
                            click = Some(DiffClick::Line(i));
                        }
                    }
                }
            }
        }
        // choosing text: from where the button was pressed to the pointer, the view scrolled
        // when it goes past its top or bottom
        if press_on_text {
            if let Some(start) = ui.input(|i| i.pointer.press_origin()) {
                let side = if side_mode && start.x >= origin.x + half { 1 } else { 0 };
                let a = at_point(start, side);
                tsel = TextSel { key, side, a, b: a, dragging: true };
            }
        } else if clicked_row {
            tsel = TextSel { key, ..Default::default() };
        }
        if tsel.dragging {
            if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                tsel.b = at_point(pos, tsel.side);
                let past = if pos.y > visible.bottom() { pos.y - visible.bottom() } else if pos.y < visible.top() { pos.y - visible.top() } else { 0.0 };
                if past != 0.0 {
                    ui.scroll_with_delta(egui::vec2(0.0, -past.clamp(-40.0, 40.0)));
                }
                ui.ctx().request_repaint();
            }
            if !ui.input(|i| i.pointer.primary_down()) {
                tsel.dragging = false;
            }
        }
    });
    // Ctrl+C (when no field has the keyboard: the editor behind keeps it, unseen) or « Copier »
    // of its menu
    let free = ui.memory(|m| m.focused().is_none_or(|f| f == crate::editor_view::editor_id()));
    let ctrl_c = free && ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy)));
    if (copy_now || ctrl_c) && tsel.range().is_some() {
        let text = chosen_text(lines, &rows, &tsel);
        if !text.is_empty() {
            ui.ctx().copy_text(text);
        }
    }
    ui.ctx().data_mut(|d| d.insert_temp(tsel_id, tsel));
    if selectable {
        ui.ctx().data_mut(|d| d.insert_temp(sel_id, sel));
    }
    if !all_folded {
        side_toggle(ui, place);
    }
    click
}

/// Diffs shown side by side (old on the left, new on the right) instead of one under the other;
/// for every diff of Florm, changed by the button of the diffs (kept in the settings).
pub static SIDE_BY_SIDE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn side_by_side() -> bool {
    SIDE_BY_SIDE.load(std::sync::atomic::Ordering::Relaxed)
}

/// A row of a side-by-side diff: a line across both sides ("@@", meta), or a line of the old
/// file beside a line of the new one (a removed line beside the added line that replaces it).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SideRow {
    Full(usize),
    Pair(Option<usize>, Option<usize>),
}

/// The lines `idx` of a diff as side-by-side rows: each run of removed lines beside the run of
/// added lines that follows it, context lines on both sides.
pub fn side_rows(lines: &[DiffLine], idx: impl IntoIterator<Item = usize>) -> Vec<SideRow> {
    fn flush(out: &mut Vec<SideRow>, dels: &mut Vec<usize>, adds: &mut Vec<usize>) {
        for k in 0..dels.len().max(adds.len()) {
            out.push(SideRow::Pair(dels.get(k).copied(), adds.get(k).copied()));
        }
        dels.clear();
        adds.clear();
    }
    let (mut out, mut dels, mut adds) = (Vec::new(), Vec::new(), Vec::new());
    for i in idx {
        match lines[i].kind {
            DiffKind::Removed => {
                if !adds.is_empty() {
                    flush(&mut out, &mut dels, &mut adds);
                }
                dels.push(i);
            }
            DiffKind::Added => adds.push(i),
            DiffKind::Context => {
                flush(&mut out, &mut dels, &mut adds);
                out.push(SideRow::Pair(Some(i), Some(i)));
            }
            DiffKind::Hunk | DiffKind::Meta => {
                flush(&mut out, &mut dels, &mut adds);
                out.push(SideRow::Full(i));
            }
        }
    }
    flush(&mut out, &mut dels, &mut adds);
    out
}

/// Background and text colors of a diff line.
pub fn line_colors(kind: DiffKind, light: bool, weak: Color32, fg: Color32) -> (Option<Color32>, Color32) {
    match kind {
        DiffKind::Added if light => (Some(Color32::from_rgba_unmultiplied(0x2e, 0xa0, 0x43, 34)), crate::highlight::green()),
        DiffKind::Removed if light => (Some(Color32::from_rgba_unmultiplied(0xd0, 0x3a, 0x4c, 34)), crate::highlight::red()),
        DiffKind::Added => (Some(Color32::from_rgba_unmultiplied(0xa9, 0xc7, 0x95, 30)), Color32::from_rgb(0xc9, 0xdf, 0xba)),
        DiffKind::Removed => (Some(Color32::from_rgba_unmultiplied(0xe5, 0x8f, 0x82, 30)), Color32::from_rgb(0xf0, 0xb8, 0xae)),
        DiffKind::Hunk => (Some(Color32::from_rgba_unmultiplied(0x9c, 0xc3, 0xdd, 16)), crate::highlight::blue()),
        DiffKind::Meta => (None, weak),
        DiffKind::Context => (None, fg),
    }
}

/// What changed inside a line replaced by another: (first char, end char) of `a` and of `b`
/// once their common start and end are put aside; None when nothing is in common.
fn changed_chars(a: &str, b: &str) -> Option<((usize, usize), (usize, usize))> {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let pre = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let suf = a[pre..].iter().rev().zip(b[pre..].iter().rev()).take_while(|(x, y)| x == y).count();
    // only the indentation in common: the whole line changed
    if a[..pre].iter().all(|c| c.is_whitespace()) && suf == 0 {
        return None;
    }
    Some(((pre, a.len() - suf), (pre, b.len() - suf)))
}

/// Width of one side of a side-by-side diff: half the view, or more for long lines (then the
/// view scrolls sideways).
/// Width of each side of a side-by-side diff whose longest code line has `max_len` characters.
fn side_width(max_len: usize, cw: f32, avail: f32) -> f32 {
    (avail / 2.0).max(cw * (max_len as f32 + 9.0))
}

/// The longest line of a diff (characters).
fn max_len_of(lines: &[DiffLine]) -> usize {
    lines.iter().map(|l| l.text.chars().count()).max().unwrap_or(0)
}

/// The longest line of code of a diff (characters), for `side_width`.
fn side_len_of(lines: &[DiffLine]) -> usize {
    lines.iter().filter(|l| matches!(l.kind, DiffKind::Context | DiffKind::Added | DiffKind::Removed)).map(|l| l.text.chars().count()).max().unwrap_or(0)
}

/// Key of a diff for the caches of its views (where its lines are, how many, the first and last
/// ones), with what else the cache depends on.
/// The indentation (spaces or tabs after the + / − / space of the diff) that every changed or
/// context line has, blank lines aside.
fn common_indent(lines: &[DiffLine]) -> usize {
    lines
        .iter()
        .filter(|l| matches!(l.kind, DiffKind::Context | DiffKind::Added | DiffKind::Removed))
        .filter_map(|l| {
            let body = l.text.get(1..).unwrap_or("");
            let n = body.bytes().take_while(|b| *b == b' ' || *b == b'\t').count();
            (n < body.len()).then_some(n)
        })
        .min()
        .unwrap_or(0)
}

/// `text` (a diff line: its + / − / space, then the code) without `n` bytes of indentation.
fn dedented(text: &str, n: usize) -> std::borrow::Cow<'_, str> {
    let (sign, body) = text.split_at(text.len().min(1));
    let cut = body.bytes().take(n).take_while(|b| *b == b' ' || *b == b'\t').count();
    std::borrow::Cow::Owned(format!("{sign}{}", &body[cut..]))
}

fn diff_key(lines: &[DiffLine], extra: impl std::hash::Hash) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (lines.as_ptr() as usize, lines.len()).hash(&mut h);
    lines.first().map(|l| &l.text).hash(&mut h);
    lines.last().map(|l| &l.text).hash(&mut h);
    extra.hash(&mut h);
    h.finish()
}

/// Draws a pair of a side-by-side diff in `rect` (both sides, `half` wide each).
#[allow(clippy::too_many_arguments)]
fn paint_pair(ui: &Ui, rect: Rect, half: f32, lines: &[DiffLine], left: Option<usize>, right: Option<usize>, font: &FontId, cw: f32) {
    let v = ui.visuals();
    let (weak, fg, light) = (v.weak_text_color(), v.text_color(), !v.dark_mode);
    let clip = ui.clip_rect();
    // the words that changed in a replaced line, on a stronger background
    let changed = match (left, right) {
        (Some(l), Some(r)) if l != r => changed_chars(&lines[l].text, &lines[r].text),
        _ => None,
    };
    for (side, idx) in [(0, left), (1, right)] {
        let r = Rect::from_min_size(Pos2::new(rect.left() + half * side as f32, rect.top()), egui::vec2(half, rect.height()));
        let p = ui.painter().with_clip_rect(r.intersect(clip));
        let Some(i) = idx else {
            // nothing on this side: a hatched blank
            p.rect_filled(r, 0.0, v.faint_bg_color);
            let step = 8.0;
            let mut x = r.left() - r.height();
            while x < r.right() {
                p.line_segment([Pos2::new(x, r.bottom()), Pos2::new(x + r.height(), r.top())], Stroke::new(1.0_f32, v.widgets.noninteractive.bg_stroke.color));
                x += step;
            }
            continue;
        };
        let l = &lines[i];
        let (bg, color) = line_colors(l.kind, light, weak, fg);
        if let Some(bg) = bg {
            p.rect_filled(r, 0.0, bg);
        }
        if let Some((a, b)) = changed {
            let (s, e) = if side == 0 { a } else { b };
            if e > s {
                let x0 = r.left() + cw * (7.0 + s as f32);
                let mark = Rect::from_min_max(Pos2::new(x0, r.top() + 1.0), Pos2::new(x0 + cw * (e - s) as f32, r.bottom() - 1.0));
                p.rect_filled(mark, 2.0, bg.map_or(Color32::TRANSPARENT, |c| c.gamma_multiply(2.6)));
            }
        }
        let y = r.center().y;
        let num = if side == 0 { l.old } else { l.new };
        p.text(Pos2::new(r.left() + cw * 5.5, y), Align2::RIGHT_CENTER, num.map(|n| n.to_string()).unwrap_or_default(), font.clone(), weak);
        p.text(Pos2::new(r.left() + cw * 7.0, y), Align2::LEFT_CENTER, &l.text, font.clone(), color);
    }
    // the line between the two sides
    let x = rect.left() + half;
    ui.painter().with_clip_rect(clip).line_segment([Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())], Stroke::new(1.0_f32, v.widgets.noninteractive.bg_stroke.color.gamma_multiply(2.0)));
}

/// The button that switches every diff between one column and side by side, at the bottom
/// right of `area` (the place of the diff).
fn side_toggle(ui: &mut Ui, area: Rect) {
    // only under the pointer: at rest it covered the end of the code lines
    if !ui.rect_contains_pointer(area) {
        return;
    }
    let on = side_by_side();
    let (label, tip) = if on {
        (t!("≡ Une colonne", "≡ One column"), t!("Les lignes enlevées au-dessus des lignes ajoutées, pour tous les diffs", "The removed lines above the added lines, for every diff"))
    } else {
        (t!("◫ Côte à côte", "◫ Side by side"), t!("L'ancienne version à gauche, la nouvelle à droite, pour tous les diffs", "The old version on the left, the new one on the right, for every diff"))
    };
    let r = Rect::from_min_max(area.right_bottom() - egui::vec2(400.0, 34.0), area.right_bottom() - egui::vec2(22.0, 10.0));
    let fill = ui.visuals().window_fill;
    let b = egui::Button::new(egui::RichText::new(label).size(12.5)).fill(fill).stroke(ui.visuals().window_stroke);
    let clicked = ui
        .scope_builder(egui::UiBuilder::new().max_rect(r).layout(egui::Layout::right_to_left(egui::Align::Center)), |ui| ui.add(b).on_hover_text(tip).clicked())
        .inner;
    if clicked {
        SIDE_BY_SIDE.store(!on, std::sync::atomic::Ordering::Relaxed);
        ui.ctx().request_repaint();
    }
}

/// The actions of a line of a diff (a file, a block), at the right of `area`: plain faint text,
/// lit under the pointer, never higher than the line. The one clicked, and whether one is hovered.
fn right_buttons(ui: &mut Ui, area: Rect, buttons: &[DiffButton]) -> (Option<DiffAct>, bool) {
    let (mut clicked, mut hovered) = (None, false);
    ui.scope_builder(egui::UiBuilder::new().max_rect(area).layout(egui::Layout::right_to_left(egui::Align::Center)), |ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        for (label, tip, act) in buttons.iter().rev() {
            let g = ui.painter().layout_no_wrap(label.to_string(), BUTTON_FONT, Color32::PLACEHOLDER);
            let (rect, r) = ui.allocate_exact_size(egui::vec2(g.size().x + BUTTON_PAD * 2.0, area.height()), Sense::click());
            let v = ui.visuals();
            let color = if r.hovered() { v.strong_text_color() } else { v.weak_text_color() };
            if r.hovered() {
                ui.painter().rect_filled(rect, 4.0, v.widgets.hovered.weak_bg_fill);
            }
            ui.painter().galley(Pos2::new(rect.left() + BUTTON_PAD, (rect.center().y - g.size().y / 2.0).round()), g, color);
            r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, *label));
            let r = r.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(*tip);
            hovered |= r.hovered();
            if r.clicked() {
                clicked = Some(*act);
            }
        }
    });
    (clicked, hovered)
}

const BUTTON_FONT: FontId = FontId::proportional(12.5);
const BUTTON_PAD: f32 = 8.0;

fn buttons_width(ui: &Ui, buttons: &[DiffButton]) -> f32 {
    buttons.iter().map(|b| ui.painter().layout_no_wrap(b.0.to_string(), BUTTON_FONT, Color32::PLACEHOLDER).size().x + BUTTON_PAD * 2.0).sum()
}

/// The painter of a line, stopped before its `buttons`: its text does not run under them.
fn before_buttons(ui: &Ui, area: Rect, buttons: &[DiffButton]) -> egui::Painter {
    let mut clip = ui.clip_rect();
    clip.max.x = clip.max.x.min(area.right() - buttons_width(ui, buttons) - 8.0);
    ui.painter().with_clip_rect(clip)
}

/// Commit message body for display: the lines of a paragraph (hard-wrapped at ~72 columns by
/// git habit) are joined so the text fills the width; blank lines, list items and indented
/// lines are kept.
pub fn reflow(body: &str) -> String {
    let mut out = String::new();
    let mut prev_text = false;
    for line in body.lines() {
        let t = line.trim_start();
        let item = t.starts_with(['-', '*', '+', '•']) || t.split_once(['.', ')']).is_some_and(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
        if prev_text && !t.is_empty() && !item && t.len() == line.len() {
            out.push(' ');
        } else if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(line.trim_end());
        prev_text = !t.is_empty();
    }
    out
}

/// Unified diff with green / red line backgrounds and old / new line numbers. `hunk_buttons`
/// (label, tooltip) are shown on every "@@" line; double-clicking a line reports it.
pub fn diff_view(ui: &mut Ui, lines: &[DiffLine], id: &str, hunk_buttons: &[DiffButton]) -> Option<DiffClick> {
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    let (row_h, cw) = ui.fonts_mut(|f| (f.row_height(&font) + 2.0, crate::editor_view::char_width(f, &font)));
    let row_h = if hunk_buttons.is_empty() { row_h } else { row_h.max(22.0) };
    let area = ui.available_rect_before_wrap();
    // a narrow panel (the changes at the right of Claude): one column of line numbers, the
    // indentation common to the lines taken off, never side by side
    let compact = area.width() < 640.0;
    let side = side_by_side() && !compact;
    let dedent = if compact { common_indent(lines) } else { 0 };
    // built again only when the diff or the layout change (not at each frame)
    let key = diff_key(lines, side);
    let cache_id = egui::Id::unique(id).with("diff_rows");
    let cached = ui.ctx().data(|d| d.get_temp::<(u64, std::sync::Arc<Vec<SideRow>>, usize, usize)>(cache_id)).filter(|c| c.0 == key);
    let (rows, max_len, side_len) = match cached {
        Some((_, rows, m, s)) => (rows, m, s),
        None => {
            let rows = std::sync::Arc::new(if side { side_rows(lines, 0..lines.len()) } else { (0..lines.len()).map(SideRow::Full).collect() });
            let (m, s) = (max_len_of(lines), side_len_of(lines));
            ui.ctx().data_mut(|d| d.insert_temp(cache_id, (key, rows.clone(), m, s)));
            (rows, m, s)
        }
    };
    let nums_w = if compact { cw * 6.0 } else { cw * 12.0 };
    let half = side_width(side_len, cw, area.width());
    let width = if side { 2.0 * half } else { nums_w + (max_len.saturating_sub(dedent) as f32 + 4.0) * cw };
    let weak = ui.visuals().weak_text_color();
    let fg = ui.visuals().text_color();
    let light = !ui.visuals().dark_mode;
    let mut click = None;
    ui.spacing_mut().item_spacing.y = 0.0;
    egui::ScrollArea::both().id_salt(id).auto_shrink([false, false]).show_rows(ui, row_h, rows.len(), |ui, range| {
        let visible_right = ui.clip_rect().right();
        for row in &rows[range] {
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(width.max(ui.available_width()), row_h), Sense::click());
            let i = match *row {
                SideRow::Pair(l, r) => {
                    paint_pair(ui, rect, half, lines, l, r, &font, cw);
                    if resp.hovered() {
                        ui.painter().rect_stroke(rect, 0.0, Stroke::new(1.0_f32, weak.gamma_multiply(0.4)), egui::StrokeKind::Middle);
                    }
                    if resp.on_hover_text_at_pointer(t!("Double-clic : ouvrir le fichier à cette ligne", "Double-click: open the file at this line")).double_clicked() {
                        click = r.or(l).map(DiffClick::Line);
                    }
                    continue;
                }
                SideRow::Full(i) => i,
            };
            let l = &lines[i];
            let p = ui.painter();
            let (bg, color) = line_colors(l.kind, light, weak, fg);
            if let Some(bg) = bg {
                p.rect_filled(rect, 0.0, bg);
            }
            if resp.hovered() && l.kind != DiffKind::Hunk {
                p.rect_stroke(rect, 0.0, Stroke::new(1.0_f32, weak.gamma_multiply(0.4)), egui::StrokeKind::Middle);
            }
            let y = rect.center().y;
            let n = |v: Option<usize>| v.map(|v| v.to_string()).unwrap_or_default();
            if compact {
                p.text(Pos2::new(rect.left() + cw * 4.5, y), Align2::RIGHT_CENTER, n(l.new.or(l.old)), font.clone(), weak);
            } else if !side {
                p.text(Pos2::new(rect.left() + cw * 5.0, y), Align2::RIGHT_CENTER, n(l.old), font.clone(), weak);
                p.text(Pos2::new(rect.left() + cw * 10.5, y), Align2::RIGHT_CENTER, n(l.new), font.clone(), weak);
            }
            let text_x = if side { cw * 7.0 } else { nums_w };
            let text = if dedent > 0 && matches!(l.kind, DiffKind::Context | DiffKind::Added | DiffKind::Removed) { dedented(&l.text, dedent) } else { std::borrow::Cow::Borrowed(l.text.as_str()) };
            let hunk = l.kind == DiffKind::Hunk && !hunk_buttons.is_empty();
            // buttons on the right of the visible area
            let right = rect.right().min(visible_right) - 6.0;
            let area = Rect::from_min_max(Pos2::new(rect.left().max(right - 420.0), rect.top() + 1.0), Pos2::new(right, rect.bottom() - 1.0));
            let text_p = if hunk { before_buttons(ui, area, hunk_buttons) } else { p.clone() };
            text_p.text(Pos2::new(rect.left() + text_x, y), Align2::LEFT_CENTER, text, font.clone(), color);
            if hunk {
                if let (Some(act), _) = right_buttons(ui, area, hunk_buttons) {
                    click = Some(DiffClick::Hunk(i, act));
                }
            } else if resp.on_hover_text_at_pointer(t!("Double-clic : ouvrir le fichier à cette ligne", "Double-click: open the file at this line")).double_clicked() {
                click = Some(DiffClick::Line(i));
            }
        }
    });
    if !compact {
        side_toggle(ui, area);
    }
    click
}

/// Patch made of the file header and the single hunk starting at line `hunk` of `text`
/// (line numbers as in `parse_diff`), ready for `git apply`.
pub fn hunk_patch(text: &str, hunk: usize) -> Option<String> {
    // split('\n') keeps the '\r' of CRLF files, unlike lines()
    let lines: Vec<&str> = text.split('\n').collect();
    if !lines.get(hunk)?.starts_with("@@") {
        return None;
    }
    let start = (0..hunk).rev().find(|&i| lines[i].starts_with("diff --git"))?;
    let header_end = (start..hunk).find(|&i| lines[i].starts_with("@@")).unwrap_or(hunk);
    let end = (hunk + 1..lines.len())
        .find(|&i| lines[i].starts_with("@@") || lines[i].starts_with("diff --git"))
        .unwrap_or(lines.len());
    let body: Vec<&str> = lines[hunk..end].iter().copied().filter(|l| !l.is_empty()).collect();
    Some(format!("{}\n{}\n", lines[start..header_end].join("\n"), body.join("\n")))
}

/// Patch of only the lines `selected` of the hunk at line `hunk`, for `git apply` (`reverse`:
/// applied with -R, to unstage or discard them). The other changes of the hunk stay as they are:
/// applied forward, an added line not chosen is left out and a removed one kept as context;
/// applied in reverse, the other way round. None when no line of the hunk is chosen.
pub fn lines_patch(text: &str, hunk: usize, selected: &std::collections::BTreeSet<usize>, reverse: bool) -> Option<String> {
    let lines: Vec<&str> = text.split('\n').collect();
    if !lines.get(hunk)?.starts_with("@@") {
        return None;
    }
    let start = (0..hunk).rev().find(|&i| lines[i].starts_with("diff --git"))?;
    let header_end = (start..hunk).find(|&i| lines[i].starts_with("@@")).unwrap_or(hunk);
    let end = (hunk + 1..lines.len())
        .find(|&i| lines[i].starts_with("@@") || lines[i].starts_with("diff --git"))
        .unwrap_or(lines.len());
    let mut body = vec![lines[hunk].to_string()];
    let (mut chosen, mut kept_prev) = (false, true);
    for (i, l) in lines.iter().enumerate().take(end).skip(hunk + 1) {
        let Some(first) = l.bytes().next() else { continue };
        let keep = match first {
            b'+' | b'-' if selected.contains(&i) => {
                chosen = true;
                Some(l.to_string())
            }
            b'+' if reverse => Some(format!(" {}", &l[1..])),
            b'-' if !reverse => Some(format!(" {}", &l[1..])),
            b'+' | b'-' => None,
            // "\ No newline at end of file" follows the line it is about
            b'\\' => kept_prev.then(|| l.to_string()),
            _ => Some(l.to_string()),
        };
        if first != b'\\' {
            kept_prev = keep.is_some();
        }
        body.extend(keep);
    }
    chosen.then(|| format!("{}\n{}\n", lines[start..header_end].join("\n"), body.join("\n")))
}

/// The diff without the hunk at line `idx` (`whole_file`: without its file section), as shown
/// right after staging / discarding it, before git gives the new diff.
pub fn without(text: &str, idx: usize, whole_file: bool) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let Some(start) = (0..=idx.min(lines.len().saturating_sub(1))).rev().find(|&i| lines[i].starts_with("diff --git")) else {
        return text.to_string();
    };
    let end = (start + 1..lines.len()).find(|&i| lines[i].starts_with("diff --git")).unwrap_or(lines.len());
    let (a, b) = if whole_file || !lines.get(idx).is_some_and(|l| l.starts_with("@@")) {
        (start, end)
    } else {
        let hunk_end = (idx + 1..end).find(|&i| lines[i].starts_with("@@")).unwrap_or(end);
        // its last hunk: the file goes too
        let others = (start..end).filter(|&i| lines[i].starts_with("@@")).count() > 1;
        if others { (idx, hunk_end) } else { (start, end) }
    };
    let rest: Vec<&str> = lines[..a].iter().chain(&lines[b..]).copied().collect();
    let t = rest.join("\n");
    if t.trim().is_empty() { t!("(aucune différence)", "(no difference)").to_string() } else { t }
}

/// Patch of the whole file section containing line `idx`.
pub fn file_patch(text: &str, idx: usize) -> Option<String> {
    let lines: Vec<&str> = text.split('\n').collect();
    let start = (0..=idx.min(lines.len().checked_sub(1)?)).rev().find(|&i| lines[i].starts_with("diff --git"))?;
    let end = (start + 1..lines.len()).find(|&i| lines[i].starts_with("diff --git")).unwrap_or(lines.len());
    let body = lines[start..end].join("\n");
    Some(format!("{}\n", body.trim_end_matches('\n')))
}

/// File of the diff section containing line `idx` (new path, or the old one for a deletion).
pub fn file_at(text: &str, idx: usize) -> Option<String> {
    let mut path = None;
    for l in text.split('\n').take(idx + 1) {
        if let Some(rest) = l.strip_prefix("diff --git ") {
            path = rest.split_once(" b/").map(|(_, b)| b.to_string());
        } else if let Some(p) = l.strip_prefix("+++ b/") {
            path = Some(p.trim_end_matches(['\t', '\r']).to_string());
        }
    }
    path
}

/// Line (1-based) of the new file to show for diff line `idx`: its own, or the start of its hunk.
pub fn target_line(lines: &[DiffLine], idx: usize) -> usize {
    (0..=idx.min(lines.len().saturating_sub(1)))
        .rev()
        .find_map(|i| lines[i].new.or(lines[i].old).or_else(|| (lines[i].kind == DiffKind::Hunk).then(|| lines.get(i + 1).and_then(|n| n.new)).flatten()))
        .unwrap_or(1)
}

#[cfg(test)]
mod diff_tests {
    /// Stages, unstages and discards some lines of a hunk with `git apply`, as the Git view does.
    #[test]
    fn lines_patch_stages_only_the_chosen_lines() {
        let dir = std::env::temp_dir().join(format!("florm_lines_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str], input: Option<&str>| crate::git::run_with(&dir, args, &[], input).unwrap();
        git(&["init", "-q"], None);
        std::fs::write(dir.join("f.txt"), "a\nb\nc\nd\ne\n").unwrap();
        git(&["add", "f.txt"], None);
        git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "1"], None);
        // b → B and d → D, in one hunk
        std::fs::write(dir.join("f.txt"), "a\nB\nc\nD\ne\n").unwrap();
        let diff = git(&["diff"], None);
        let at = |text: &str, line: &str| text.split('\n').position(|l| l == line).unwrap();
        let hunk = at(&diff, diff.split('\n').find(|l| l.starts_with("@@")).unwrap());
        // stage only b → B
        let chosen = [at(&diff, "-b"), at(&diff, "+B")].into_iter().collect();
        let patch = lines_patch(&diff, hunk, &chosen, false).unwrap();
        git(&["apply", "--cached", "--recount", "-"], Some(&patch));
        assert_eq!(git(&["show", ":f.txt"], None), "a\nB\nc\nd\ne");
        // unstage it again
        let staged = git(&["diff", "--cached"], None);
        let hunk = at(&staged, staged.split('\n').find(|l| l.starts_with("@@")).unwrap());
        let chosen = [at(&staged, "+B")].into_iter().collect();
        let patch = lines_patch(&staged, hunk, &chosen, true).unwrap();
        git(&["apply", "--cached", "-R", "--recount", "-"], Some(&patch));
        // only the + line was chosen: the index lost B but kept no b either (b was the - line)
        assert_eq!(git(&["show", ":f.txt"], None), "a\nc\nd\ne");
        git(&["reset", "-q"], None);
        // discard only d → D in the file
        let diff = git(&["diff"], None);
        let hunk = at(&diff, diff.split('\n').find(|l| l.starts_with("@@")).unwrap());
        let chosen = [at(&diff, "-d"), at(&diff, "+D")].into_iter().collect();
        let patch = lines_patch(&diff, hunk, &chosen, true).unwrap();
        git(&["apply", "-R", "--recount", "-"], Some(&patch));
        assert_eq!(std::fs::read_to_string(dir.join("f.txt")).unwrap(), "a\nB\nc\nd\ne\n");
        // nothing chosen in the hunk: no patch
        assert!(lines_patch(&diff, hunk, &Default::default(), false).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    use super::*;

    /// Ctrl+F in a diff: the bar opens, a word typed counts its lines (« 1/2 »), Enter goes to the
    /// next one.
    #[test]
    fn the_search_of_a_diff() {
        let text = "diff --git a/a.py b/a.py\n--- a/a.py\n+++ b/a.py\n@@ -1,2 +1,2 @@\n-x = foo\n+x = bar\ndiff --git a/b.py b/b.py\n--- a/b.py\n+++ b/b.py\n@@ -1 +1 @@\n+y = Foo()\n";
        let lines = parse_diff(text);
        let files = diff_files(&lines);
        let ctx = egui::Context::default();
        let mut collapsed = std::collections::HashSet::new();
        let mut frame = |events: Vec<egui::Event>| {
            let out = crate::run_ui(&ctx, egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1000.0, 700.0))), events, ..Default::default() }, |ui| {
                stacked_diff_view(ui, &lines, &files, &mut collapsed, "find_test", &[], &[], None, None);
            });
            let mut texts = Vec::new();
            fn walk(s: &egui::Shape, out: &mut Vec<String>) {
                match s {
                    egui::Shape::Text(t) => out.push(t.galley.text().to_string()),
                    egui::Shape::Vec(v) => v.iter().for_each(|x| walk(x, out)),
                    _ => {}
                }
            }
            out.shapes.iter().for_each(|c| walk(&c.shape, &mut texts));
            texts
        };
        assert!(!frame(Vec::new()).iter().any(|t| t == "aucun"), "closed at first");
        open_diff_find(&ctx);
        frame(Vec::new());
        frame(Vec::new());
        let t = frame(vec![egui::Event::Text("foo".into())]);
        let t = if t.iter().any(|x| x == "1/2") { t } else { frame(Vec::new()) };
        assert!(t.iter().any(|x| x == "1/2"), "two lines with foo (any case): {t:?}");
        let enter = |pressed| egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed, repeat: false, modifiers: Default::default() };
        frame(vec![enter(true), enter(false)]);
        let t = frame(Vec::new());
        assert!(t.iter().any(|x| x == "2/2"), "{t:?}");
    }

    #[test]
    fn reflow_joins_paragraph_lines() {
        let body = "Une phrase coupée\nà 72 colonnes.\n\n- point un\n- point deux\n  suite indentée\n1. étape";
        assert_eq!(reflow(body), "Une phrase coupée à 72 colonnes.\n\n- point un\n- point deux\n  suite indentée\n1. étape");
    }

    #[test]
    fn line_numbers() {
        let d = parse_diff("diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -10,3 +10,3 @@ fn\n ctx\n-old\n+new\n ctx2\n");
        let k: Vec<DiffKind> = d.iter().map(|l| l.kind).collect();
        assert_eq!(k[..4], [DiffKind::Meta, DiffKind::Meta, DiffKind::Meta, DiffKind::Hunk]);
        assert_eq!((d[4].old, d[4].new), (Some(10), Some(10)));
        assert_eq!((d[5].kind, d[5].old), (DiffKind::Removed, Some(11)));
        assert_eq!((d[6].kind, d[6].new), (DiffKind::Added, Some(11)));
        assert_eq!((d[7].old, d[7].new), (Some(12), Some(12)));
    }

    #[test]
    fn files_of_a_diff() {
        let text = "diff --git a/x b/x\nindex 1..2 100644\n--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n-a\n+A\n b\ndiff --git a/n b/n\nnew file mode 100644\n--- /dev/null\n+++ b/n\n@@ -0,0 +1 @@\n+n\n";
        let lines = parse_diff(text);
        let f = diff_files(&lines);
        assert_eq!(f.iter().map(|f| (f.start, f.path.as_str(), f.status, f.adds, f.dels)).collect::<Vec<_>>(), [(0, "x", 'M', 1, 1), (8, "n", 'A', 1, 0)]);
        assert!(is_file_header("index 1..2 100644") && !is_file_header(" b"));
    }

    #[test]
    fn side_by_side_pairs_and_draws() {
        let text = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,4 +1,3 @@\n ctx\n-a = 1\n-b = 2\n+a = 10\n end\n+new\n";
        let lines = parse_diff(text);
        let rows = side_rows(&lines, 0..lines.len());
        use SideRow::*;
        assert_eq!(rows[3..], [Full(3), Pair(Some(4), Some(4)), Pair(Some(5), Some(7)), Pair(Some(6), None), Pair(Some(8), Some(8)), Pair(None, Some(9))]);
        // only "1" → "10" changed in "a = 1"; a line all different is not marked
        assert_eq!(changed_chars("a = 1", "a = 10"), Some(((5, 5), (5, 6))));
        assert_eq!(changed_chars("    foo", "    bar"), None);
        SIDE_BY_SIDE.store(true, std::sync::atomic::Ordering::Relaxed);
        let files = diff_files(&lines);
        let mut folded = std::collections::HashSet::new();
        let ctx = egui::Context::default();
        let _ = crate::run_ui(&ctx, Default::default(), |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                assert!(diff_view(ui, &lines, "d", &[]).is_none());
                assert!(stacked_diff_view(ui, &lines, &files, &mut folded, "s", &[], &[], None, None).is_none());
            });
        });
        SIDE_BY_SIDE.store(false, std::sync::atomic::Ordering::Relaxed);
    }

    #[test]
    fn stacked_view_draws_and_jumps() {
        let text = "diff --git a/x b/x\nindex 1..2 100644\n--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n-a\n+A\n b\ndiff --git a/n b/n\nnew file mode 100644\n--- /dev/null\n+++ b/n\n@@ -0,0 +1 @@\n+n\n";
        let lines = parse_diff(text);
        let files = diff_files(&lines);
        let mut folded = std::collections::HashSet::new();
        folded.insert(0);
        let ctx = egui::Context::default();
        for jump in [None, Some(FileJump::To(1)), Some(FileJump::Next), Some(FileJump::PageUp)] {
            let _ = crate::run_ui(&ctx, Default::default(), |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let click = stacked_diff_view(ui, &lines, &files, &mut folded, "t", &[("+", "", DiffAct::Stage)], &[("Ouvrir", "", DiffAct::Open)], jump, None);
                    assert!(click.is_none());
                });
            });
        }
        // the previous file opens as it is reached, the others stay folded
        let mut folded: std::collections::HashSet<usize> = files.iter().map(|f| f.start).collect();
        for (jump, open) in [(FileJump::Next, 0), (FileJump::Next, 1), (FileJump::Prev, 0)] {
            folded.extend(files.iter().map(|f| f.start));
            let _ = crate::run_ui(&ctx, Default::default(), |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    stacked_diff_view(ui, &lines, &files, &mut folded, "u", &[], &[], Some(jump), None);
                });
            });
            assert!(!folded.contains(&files[open].start) && folded.len() == 1, "{folded:?}");
        }
    }

    #[test]
    fn text_dragged_over_is_copied_without_the_marks() {
        let text = "diff --git a/x b/x\nindex 1..2 100644\n--- a/x\n+++ b/x\n@@ -1,3 +1,3 @@\n-alpha\n+ALPHA\n beta\n";
        let lines = parse_diff(text);
        let files = diff_files(&lines);
        let mut folded = std::collections::HashSet::new();
        let ctx = egui::Context::default();
        let frame = |folded: &mut std::collections::HashSet<usize>, events: Vec<egui::Event>| {
            let input = egui::RawInput { events, screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1000.0, 600.0))), ..Default::default() };
            let out = crate::run_ui(&ctx, input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    stacked_diff_view(ui, &lines, &files, folded, "copy", &[], &[], None, None);
                });
            });
            let mut texts: Vec<(String, Rect)> = Vec::new();
            fn walk(s: &egui::Shape, out: &mut Vec<(String, Rect)>) {
                match s {
                    egui::Shape::Text(t) => out.push((t.galley.text().to_string(), t.galley.rect.translate(t.pos.to_vec2()))),
                    egui::Shape::Vec(v) => v.iter().for_each(|x| walk(x, out)),
                    _ => {}
                }
            }
            out.shapes.iter().for_each(|c| walk(&c.shape, &mut texts));
            let copied = out.platform_output.commands.iter().find_map(|c| if let egui::OutputCommand::CopyText(t) = c { Some(t.clone()) } else { None });
            (texts, copied)
        };
        let (texts, _) = frame(&mut folded, Vec::new());
        let row = |t: &str| texts.iter().find(|(x, _)| x == t).map(|(_, r)| *r).unwrap_or_else(|| panic!("{t}: {texts:?}"));
        let (a, b) = (row("+ALPHA"), row(" beta"));
        // from the start of « ALPHA » (after its mark) to the end of « beta »
        let cw = a.width() / 6.0;
        let from = Pos2::new(a.left() + cw * 1.2, a.center().y);
        let to = Pos2::new(b.right() + 2.0, b.center().y);
        let press = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(&mut folded, vec![egui::Event::PointerMoved(from), press(from, true)]);
        for k in 1..=5 {
            let p = from + (to - from) * (k as f32 / 5.0);
            frame(&mut folded, vec![egui::Event::PointerMoved(p)]);
        }
        frame(&mut folded, vec![press(to, false)]);
        let (_, copied) = frame(&mut folded, vec![egui::Event::Copy]);
        assert_eq!(copied.as_deref(), Some("ALPHA\nbeta"));
        // a click lets it go: nothing more to copy
        frame(&mut folded, vec![egui::Event::PointerMoved(from), press(from, true)]);
        frame(&mut folded, vec![press(from, false)]);
        let (_, copied) = frame(&mut folded, vec![egui::Event::Copy]);
        assert!(copied.is_none());
    }

    #[test]
    fn patches_and_targets() {
        let text = "diff --git a/x b/x\nindex 1..2 100644\n--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n-a\n+A\n b\n@@ -10,2 +10,2 @@\n c\n-d\n+D\ndiff --git a/y b/y\n--- a/y\n+++ b/y\n@@ -1 +1 @@\n-q\n+Q\n";
        let second = hunk_patch(text, 8).unwrap();
        assert_eq!(second, "diff --git a/x b/x\nindex 1..2 100644\n--- a/x\n+++ b/x\n@@ -10,2 +10,2 @@\n c\n-d\n+D\n");
        assert!(hunk_patch(text, 5).is_none());
        assert_eq!(file_at(text, 9).as_deref(), Some("x"));
        assert_eq!(file_at(text, 16).as_deref(), Some("y"));
        assert!(file_patch(text, 16).unwrap().starts_with("diff --git a/y b/y\n"));
        assert!(!file_patch(text, 3).unwrap().contains("a/y"));
        let lines = parse_diff(text);
        assert_eq!(target_line(&lines, 9), 10);
        assert_eq!(target_line(&lines, 8), 10);
        assert_eq!(target_line(&lines, 6), 1);
    }

    #[test]
    fn hunk_actions_on_a_real_repo() {
        let repo = std::env::temp_dir().join(format!("florm_hunks_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&repo);
        std::fs::create_dir_all(&repo).unwrap();
        let g = |args: &[&str]| git::run(&repo, args).unwrap_or_else(|e| panic!("git {args:?}: {e}"));
        let apply = |patch: &str, flags: &[&str]| {
            let mut a = vec!["apply"];
            a.extend(flags);
            a.extend(["--recount", "-"]);
            git::run_with(&repo, &a, &[], Some(patch)).unwrap();
        };
        g(&["init", "-q"]);
        g(&["config", "user.name", "t"]);
        g(&["config", "user.email", "t@t"]);
        let base: Vec<String> = (0..30).map(|i| format!("l{i}")).collect();
        std::fs::write(repo.join("f.txt"), base.join("\n") + "\n").unwrap();
        g(&["add", "."]);
        g(&["commit", "-qm", "base"]);
        let mut v = base.clone();
        v[1] = "TOP".into();
        v[25] = "BOTTOM".into();
        std::fs::write(repo.join("f.txt"), v.join("\n") + "\n").unwrap();
        let hunks = |text: &str| -> Vec<usize> { text.split('\n').enumerate().filter(|(_, l)| l.starts_with("@@")).map(|(i, _)| i).collect() };

        // stage only the bottom block
        let diff = g(&["diff", "--", "f.txt"]);
        let h = hunks(&diff);
        assert_eq!(h.len(), 2);
        apply(&hunk_patch(&diff, h[1]).unwrap(), &["--cached"]);
        let staged = g(&["diff", "--cached"]);
        assert!(staged.contains("+BOTTOM") && !staged.contains("+TOP"));
        // unstage it again
        apply(&hunk_patch(&staged, hunks(&staged)[0]).unwrap(), &["--cached", "-R"]);
        assert!(g(&["diff", "--cached"]).is_empty());
        // discard the top block from the file
        let diff = g(&["diff", "--", "f.txt"]);
        apply(&hunk_patch(&diff, hunks(&diff)[0]).unwrap(), &["-R"]);
        let now = std::fs::read_to_string(repo.join("f.txt")).unwrap();
        assert!(!now.contains("TOP") && now.contains("BOTTOM"));

        // undo one block of a past commit in the current files
        g(&["commit", "-qam", "bottom"]);
        let show = g(&["show", "--format=", "HEAD", "--", "f.txt"]);
        let patch = hunk_patch(&show, hunks(&show)[0]).unwrap();
        apply(&patch, &["-R"]);
        assert_eq!(std::fs::read_to_string(repo.join("f.txt")).unwrap(), base.join("\n") + "\n");
        let _ = std::fs::remove_dir_all(&repo);
    }
}
