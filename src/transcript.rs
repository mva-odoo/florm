//! A conversation of Claude Code read from its file of messages (`transcript_path`, one JSON
//! object a line, appended while it works): what Florm draws in place of the terminal. The file
//! is read from where it was left at each look (`Transcript::poll`).

use serde_json::Value;
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// The most of a file read the first time (its end): older messages are left out.
const FIRST_READ: u64 = 8 << 20;

/// One thing of the conversation, in its order.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    /// A message of the user.
    User(String),
    /// Claude's text (markdown).
    Text(String),
    /// Tools that only look (read, search, list…), one after the other: shown as one line.
    Looked { reads: usize, searches: usize, others: usize, what: Vec<String> },
    /// A file changed: its path, the lines of its diff (' ', '+', '-' first), what it added
    /// and took away, and whether it was made (Write of a new file).
    Edit { path: String, lines: Vec<String>, added: usize, removed: usize, created: bool },
    /// A command run (Bash): its description, the command, the end of its output, failed or not
    /// (None: running).
    Command { desc: String, cmd: String, output: String, failed: Option<bool> },
    /// A sub-agent at work: what it was asked, done or not (None: working).
    Agent { desc: String, failed: Option<bool> },
    /// One of Claude Code's commands typed by the user (`/compact`, `/model sonnet`).
    Slash(String),
    /// What such a command printed.
    Output(String),
    /// Something Claude Code tells (the conversation summed up, an error of the API…), and
    /// whether it is an error.
    Note(String, bool),
    /// The end of a turn and how long it took (milliseconds).
    TurnEnd(u64),
}

/// What a turn changed (from a message of the user to the next one).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TurnSum {
    pub files: usize,
    pub added: usize,
    pub removed: usize,
}

#[derive(Default)]
pub struct Transcript {
    pub path: PathBuf,
    read: u64,
    /// A line not ended yet (being written).
    rest: String,
    pub items: Vec<Item>,
    /// Item of each tool call waiting for its result.
    calls: HashMap<String, usize>,
    /// Grows at each change (to redraw, to scroll down).
    pub version: u64,
    /// Claude's list of tasks, as it last wrote it (TodoWrite): (text, "pending" / "in_progress" /
    /// "completed").
    pub todos: Vec<(String, String)>,
    /// Its mode of permissions ("default", "acceptEdits", "plan", "auto"…), as it last told it.
    pub mode: String,
    /// How many answers were interrupted (Échap): Claude Code says it in the file only.
    pub interrupts: u64,
}

impl Transcript {
    pub fn new(path: PathBuf) -> Transcript {
        Transcript { path, ..Default::default() }
    }

    /// Reads what was added to the file since the last look. True if something changed.
    pub fn poll(&mut self) -> bool {
        let Ok(mut f) = std::fs::File::open(&self.path) else { return false };
        let len = f.metadata().map(|m| m.len()).unwrap_or(0);
        if len < self.read {
            // made again (another session in the same file): read from the start
            *self = Transcript::new(std::mem::take(&mut self.path));
        }
        if len == self.read {
            return false;
        }
        let from = if self.read == 0 { len.saturating_sub(FIRST_READ) } else { self.read };
        let mut buf = Vec::new();
        if f.seek(SeekFrom::Start(from)).is_err() || f.take(len - from).read_to_end(&mut buf).is_err() {
            return false;
        }
        let text = String::from_utf8_lossy(&buf);
        let mut text = std::mem::take(&mut self.rest) + &text;
        // started in the middle of the file: its first line is cut
        if self.read == 0 && from > 0 {
            text = text.split_once('\n').map_or(String::new(), |(_, t)| t.to_string());
        }
        self.read = len;
        let ended = text.ends_with('\n');
        let mut lines: Vec<&str> = text.lines().collect();
        if !ended {
            self.rest = lines.pop().unwrap_or("").to_string();
        }
        let before = (self.items.len(), self.version);
        for l in lines {
            if let Ok(v) = serde_json::from_str::<Value>(l) {
                self.add(&v);
            }
        }
        let changed = before != (self.items.len(), self.version);
        if changed {
            self.version += 1;
        }
        changed
    }

    fn push(&mut self, item: Item) {
        self.items.push(item);
        self.version += 1;
    }

    /// One line of the file.
    fn add(&mut self, v: &Value) {
        if v["isSidechain"] == true || v["isMeta"] == true {
            return;
        }
        let content = &v["message"]["content"];
        match v["type"].as_str() {
            Some("system") => match v["subtype"].as_str() {
                Some("turn_duration") => self.push(Item::TurnEnd(v["durationMs"].as_u64().unwrap_or(0))),
                Some("compact_boundary") => self.push(Item::Note(crate::t!("Conversation résumée (/compact) : Claude repart de ce résumé", "Conversation summed up (/compact): Claude goes on from this summary").into(), false)),
                Some("api_error") => {
                    let e = &v["error"];
                    let msg = e["formatted"].as_str().or(e["message"].as_str()).unwrap_or("API error");
                    self.push(Item::Note(msg.to_string(), true));
                }
                Some("local_command") => self.user_text(v["content"].as_str().unwrap_or("")),
                _ => {}
            },
            Some("permission-mode") => {
                self.mode = v["permissionMode"].as_str().unwrap_or("").to_string();
                self.version += 1;
            }
            Some("user") => {
                if let Some(s) = content.as_str() {
                    self.user_text(s);
                    return;
                }
                for b in content.as_array().into_iter().flatten() {
                    match b["type"].as_str() {
                        Some("text") => self.user_text(b["text"].as_str().unwrap_or("")),
                        Some("tool_result") => self.result(b, &v["toolUseResult"]),
                        _ => {}
                    }
                }
            }
            Some("assistant") => {
                for b in content.as_array().into_iter().flatten() {
                    match b["type"].as_str() {
                        Some("text") => {
                            let t = b["text"].as_str().unwrap_or("").trim();
                            if !t.is_empty() {
                                self.push(Item::Text(t.to_string()));
                            }
                        }
                        Some("tool_use") => self.call(b),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    fn user_text(&mut self, s: &str) {
        let s = s.trim();
        // a command of Claude Code typed by the user, and what it printed
        if let Some(name) = between(s, "<command-name>", "</command-name>") {
            let args = between(s, "<command-args>", "</command-args>").unwrap_or("").trim();
            let line = if args.is_empty() { name.trim().to_string() } else { format!("{} {args}", name.trim()) };
            if !matches!(self.items.last(), Some(Item::Slash(l)) if *l == line) {
                self.push(Item::Slash(line));
            }
            return;
        }
        if let Some(out) = between(s, "<local-command-stdout>", "</local-command-stdout>").or_else(|| between(s, "<local-command-stderr>", "</local-command-stderr>")) {
            let out = without_ansi(out);
            if !out.trim().is_empty() {
                self.push(Item::Output(out.trim_end().to_string()));
            }
            return;
        }
        // an answer stopped (Échap, ■ Interrompre)
        if s.starts_with("[Request interrupted") {
            self.interrupts += 1;
            self.push(Item::Note(crate::t!("Interrompu", "Interrupted").to_string(), false));
            return;
        }
        // what Claude Code adds itself (reminders, notices of tasks): not the user's words
        const ADDED: [&str; 6] = ["<system-reminder>", "<local-command-caveat>", "<task-notification>", "<command-message>", "<user-memory-input>", "<bash-"];
        if s.is_empty() || ADDED.iter().any(|t| s.starts_with(t)) || s.starts_with("[Request interrupted") || s.starts_with("Caveat:") {
            return;
        }
        self.push(Item::User(s.to_string()));
    }

    fn call(&mut self, b: &Value) {
        let id = b["id"].as_str().unwrap_or("").to_string();
        let input = &b["input"];
        let s = |k: &str| input[k].as_str().unwrap_or("").to_string();
        let name = b["name"].as_str().unwrap_or("");
        match name {
            "Bash" => {
                self.push(Item::Command { desc: s("description"), cmd: s("command"), output: String::new(), failed: None });
                self.calls.insert(id, self.items.len() - 1);
            }
            "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => {
                let path = input["file_path"].as_str().or(input["notebook_path"].as_str()).unwrap_or("").to_string();
                // the diff comes with the result; until then, what was asked
                let (lines, added, removed) = match name {
                    "Edit" => asked_diff(&s("old_string"), &s("new_string")),
                    "Write" => asked_diff("", &s("content")),
                    _ => (Vec::new(), 0, 0),
                };
                self.push(Item::Edit { path, lines, added, removed, created: false });
                self.calls.insert(id, self.items.len() - 1);
            }
            "Task" | "Agent" => {
                self.push(Item::Agent { desc: s("description"), failed: None });
                self.calls.insert(id, self.items.len() - 1);
            }
            "TodoWrite" => {
                self.todos = input["todos"].as_array().into_iter().flatten().map(|t| {
                    let status = t["status"].as_str().unwrap_or("pending").to_string();
                    let text = if status == "in_progress" { t["activeForm"].as_str().or(t["content"].as_str()) } else { t["content"].as_str() };
                    (text.unwrap_or("").to_string(), status)
                }).collect();
                self.version += 1;
            }
            "TaskCreate" | "TaskUpdate" | "ExitPlanMode" | "EnterPlanMode" | "ToolSearch" => {}
            _ => {
                let (reads, searches) = match name {
                    "Read" | "NotebookRead" => (1, 0),
                    "Grep" | "Glob" | "WebSearch" | "LS" => (0, 1),
                    _ => (0, 0),
                };
                let what = match name {
                    "Read" => file_name(&s("file_path")),
                    "Grep" | "Glob" => s("pattern"),
                    "WebFetch" => s("url"),
                    "WebSearch" => s("query"),
                    _ => name.trim_start_matches("mcp__").replace("__", " · "),
                };
                if let Some(Item::Looked { reads: r, searches: f, others: o, what: w }) = self.items.last_mut() {
                    *r += reads;
                    *f += searches;
                    *o += usize::from(reads + searches == 0);
                    if !what.is_empty() && !w.contains(&what) {
                        w.push(what);
                    }
                    self.version += 1;
                } else {
                    self.push(Item::Looked { reads, searches, others: usize::from(reads + searches == 0), what: if what.is_empty() { vec![] } else { vec![what] } });
                }
            }
        }
    }

    fn result(&mut self, b: &Value, full: &Value) {
        let Some(&k) = b["tool_use_id"].as_str().and_then(|id| self.calls.get(id)) else { return };
        let failed = b["is_error"] == true;
        match &mut self.items[k] {
            Item::Command { output, failed: f, .. } => {
                let text = match &b["content"] {
                    Value::String(s) => s.clone(),
                    Value::Array(a) => a.iter().filter_map(|x| x["text"].as_str()).collect::<Vec<_>>().join("\n"),
                    _ => String::new(),
                };
                *output = tail(&text, 6);
                *f = Some(failed);
            }
            Item::Agent { failed: f, .. } => *f = Some(failed),
            Item::Edit { lines, added, removed, created, .. } => {
                if let Some(hunks) = full["structuredPatch"].as_array().filter(|h| !h.is_empty()) {
                    *lines = Vec::new();
                    for h in hunks {
                        if !lines.is_empty() {
                            lines.push("⋯".into());
                        }
                        lines.extend(h["lines"].as_array().into_iter().flatten().filter_map(|l| l.as_str()).map(str::to_string));
                    }
                    *added = lines.iter().filter(|l| l.starts_with('+')).count();
                    *removed = lines.iter().filter(|l| l.starts_with('-')).count();
                }
                *created = full["type"] == "create";
                if failed {
                    // refused or failed: nothing was changed
                    *lines = Vec::new();
                    *added = 0;
                    *removed = 0;
                }
            }
            _ => {}
        }
        self.version += 1;
    }

    /// What the turn ending at item `end` (excluded) changed, from the user's message before it.
    pub fn turn_sum(&self, end: usize) -> TurnSum {
        let start = self.items[..end].iter().rposition(|i| matches!(i, Item::User(_) | Item::TurnEnd(_))).map_or(0, |k| k + 1);
        let mut files: Vec<&str> = Vec::new();
        let mut sum = TurnSum::default();
        for i in &self.items[start..end] {
            if let Item::Edit { path, added, removed, .. } = i {
                if !files.contains(&path.as_str()) && added + removed > 0 {
                    files.push(path);
                }
                sum.added += added;
                sum.removed += removed;
            }
        }
        sum.files = files.len();
        sum
    }
}

/// The text between `open` and `close` in `s`.
fn between<'a>(s: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let from = s.find(open)? + open.len();
    let to = s[from..].find(close)? + from;
    Some(&s[from..to])
}

/// `s` without its escape sequences of colors (ESC [ … letter).
fn without_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for d in chars.by_ref() {
                    if d.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// The diff of an edit as asked (before its result gives the real one).
fn asked_diff(old: &str, new: &str) -> (Vec<String>, usize, usize) {
    let mut lines: Vec<String> = old.lines().map(|l| format!("-{l}")).collect();
    let removed = lines.len();
    lines.extend(new.lines().map(|l| format!("+{l}")));
    let added = lines.len() - removed;
    (lines, added, removed)
}

fn file_name(p: &str) -> String {
    Path::new(p).file_name().map_or(p.to_string(), |n| n.to_string_lossy().into_owned())
}

/// The last `n` lines of `text`, not blank.
fn tail(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.trim_end().lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An answer stopped (Échap) is counted and said in the conversation, not as a message of the user.
    #[test]
    fn an_interruption_is_counted() {
        let dir = std::env::temp_dir().join(format!("florm-transcript-int-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("s.jsonl");
        let lines = [
            r#"{"type":"user","message":{"role":"user","content":"long travail"}}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"text","text":"[Request interrupted by user]"}]}}"#,
        ];
        std::fs::write(&f, lines.join("\n") + "\n").unwrap();
        let mut t = Transcript::new(f);
        t.poll();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(t.interrupts, 1);
        assert!(matches!(t.items.last(), Some(Item::Note(_, false))), "{:?}", t.items);
        assert_eq!(t.items.iter().filter(|i| matches!(i, Item::User(_))).count(), 1);
    }

    #[test]
    fn a_session_file_gives_its_messages_tools_and_changes() {
        let lines = [
            r#"{"type":"user","message":{"role":"user","content":"corrige le diff"}}"#,
            r#"{"type":"user","isMeta":true,"message":{"role":"user","content":"caché"}}"#,
            r#"{"type":"user","message":{"role":"user","content":"<system-reminder>ajouté par Claude Code</system-reminder>"}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"…"}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Je regarde."}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"a","name":"Read","input":{"file_path":"/p/src/panes.rs"}}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"b","name":"Grep","input":{"pattern":"diff_view"}}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"c","name":"Edit","input":{"file_path":"/p/a.rs","old_string":"x","new_string":"y"}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"c","content":"ok"}]},"toolUseResult":{"structuredPatch":[{"lines":[" a","-x","+y","+z"]}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t","name":"TodoWrite","input":{"todos":[{"content":"Lire","activeForm":"Lecture","status":"completed"},{"content":"Tester","activeForm":"Tests en cours","status":"in_progress"}]}}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"d","name":"Bash","input":{"command":"cargo test","description":"Tests"}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"d","content":"a\nb\ntest result: ok","is_error":false}]}}"#,
        ];
        let dir = std::env::temp_dir().join(format!("florm-transcript-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("s.jsonl");
        // the last line not ended yet: read once it is
        std::fs::write(&f, lines.join("\n")).unwrap();
        let mut t = Transcript::new(f.clone());
        assert!(t.poll());
        assert_eq!(t.items.len(), 5, "{:?}", t.items);
        assert_eq!(t.items[0], Item::User("corrige le diff".into()));
        assert_eq!(t.items[1], Item::Text("Je regarde.".into()));
        assert_eq!(t.items[2], Item::Looked { reads: 1, searches: 1, others: 0, what: vec!["panes.rs".into(), "diff_view".into()] });
        assert!(matches!(&t.items[3], Item::Edit { added: 2, removed: 1, lines, .. } if lines.len() == 4));
        assert!(matches!(&t.items[4], Item::Command { failed: None, .. }));
        std::fs::write(&f, lines.join("\n") + "\n").unwrap();
        assert!(t.poll());
        assert!(matches!(&t.items[4], Item::Command { failed: Some(false), output, .. } if output.ends_with("test result: ok")));
        assert_eq!(t.turn_sum(5), TurnSum { files: 1, added: 2, removed: 1 });
        assert_eq!(t.todos, [("Lire".to_string(), "completed".to_string()), ("Tests en cours".to_string(), "in_progress".to_string())]);
        assert!(!t.poll());
        // a command, its output, the end of the turn
        let more = [
            r#"{"type":"user","message":{"content":"<command-name>/model</command-name>\n<command-message>model</command-message>\n<command-args>sonnet</command-args>"}}"#,
            r#"{"type":"user","message":{"content":"<local-command-stdout>Set model to \u001b[1mSonnet\u001b[22m</local-command-stdout>"}}"#,
            r#"{"type":"system","subtype":"turn_duration","durationMs":216000}"#,
        ];
        std::fs::write(&f, lines.join("\n") + "\n" + &more.join("\n") + "\n").unwrap();
        assert!(t.poll());
        assert_eq!(t.items[5..], [Item::Slash("/model sonnet".into()), Item::Output("Set model to Sonnet".into()), Item::TurnEnd(216000)]);
        let _ = std::fs::remove_dir_all(dir);
    }
}
