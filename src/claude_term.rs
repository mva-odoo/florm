//! Claude Code in a terminal (the Claude tab of Florm runs `claude` itself): what Florm learns of it
//! without reading its screen. `claude` is started with settings of Florm (`--settings`) whose
//! hooks and status line run Florm again (`florm --claude-hook`, `florm --claude-status`): they
//! write in a small file whether it works, waits or is done, its session, its first message, its
//! model and cost. If Claude Code changes them, only these extras go: the conversation still works.

use serde_json::{json, Value};
use std::io::Read;
use std::path::{Path, PathBuf};

/// `florm --claude-hook <file> <busy|waiting|done>`: a hook of Claude Code (its event on stdin).
pub const HOOK_FLAG: &str = "--claude-hook";
/// `florm --claude-status <file>`: the status line of Claude Code (its session on stdin).
pub const STATUS_FLAG: &str = "--claude-status";
/// `florm --claude-ran <file> <code>`: a command Claude handed over to the user ended with `code`
/// (run after it in the terminal, see `typed_line`), for Florm to tell Claude.
pub const RAN_FLAG: &str = "--claude-ran";
/// `florm --claude-notify <file> <title> <body> <pid>`: a notification whose click brings Florm
/// (process `pid`) to the front on the conversation of `file`; it waits for the click.
const NOTIFY_FLAG: &str = "--claude-notify";

/// What Florm knows of a conversation in a terminal.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    /// "busy", "waiting", "done", "ended" (`claude` stopped; empty: nothing asked yet).
    pub state: String,
    /// What it waits for ("Claude needs your permission to use Bash"…), while it waits.
    pub message: String,
    /// Its session in Claude Code (to go on with it: `claude --resume`).
    pub session_id: String,
    /// Its first message (the title of the conversation).
    pub title: String,
    /// The model at work ("Opus 4.6"…), what the session cost, the tokens read by its last answer.
    pub model: String,
    pub cost: f64,
    pub context: u64,
    /// The tokens the session used in all (sent and written by the model), when Claude Code says it.
    pub tokens: u64,
    /// The quotas of the plan: (window "five_hour" / "seven_day", fraction used, reset time).
    pub limits: Vec<(String, f32, i64)>,
    /// Its file of messages (where an interrupted answer is told, see `Interrupts`).
    pub transcript: String,
    /// How many messages were sent: a new one after an interruption (no hook says the end of an
    /// interrupted answer, the state stays « busy ») is still seen as a new start.
    pub prompts: u64,
}

/// The folder of the files of the conversations in a terminal.
pub fn dir() -> PathBuf {
    crate::config::data_dir().join("claude_term")
}

/// The files changed by the conversation of `file`, one path a line, appended by its hook (apart
/// from its state: two hooks at once would lose a line rewriting the same file).
pub fn files_of(file: &Path) -> PathBuf {
    file.with_extension("files")
}

/// The commands Claude hands to the user (`florm-terminal <command>`, which cannot run in its
/// sandbox), one a line, appended by its hook: Florm shows each in a card of the conversation.
pub fn runs_of(file: &Path) -> PathBuf {
    file.with_extension("runs")
}

/// The codes of the commands handed over that ended, one a line (see `RAN_FLAG`).
pub fn ran_of(file: &Path) -> PathBuf {
    file.with_extension("ran")
}

/// The shell of the terminal, for the line run: fish writes the code of the last command
/// `$status` and quotes differently.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Shell {
    Posix,
    Fish,
    /// Windows (cmd, PowerShell): the command alone, its end not told.
    Other,
}

impl Shell {
    /// The shell `shell` (Florm's setting), else the user's ($SHELL).
    pub fn of(shell: Option<&str>) -> Shell {
        if cfg!(windows) {
            return Shell::Other;
        }
        let s = shell.map(String::from).or_else(|| std::env::var("SHELL").ok()).unwrap_or_default();
        let name = s.split_whitespace().next().and_then(|p| Path::new(p).file_name()).and_then(|n| n.to_str()).unwrap_or("");
        if name == "fish" { Shell::Fish } else { Shell::Posix }
    }

    fn quote(self, s: &str) -> String {
        match self {
            Shell::Fish => format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'")),
            _ => format!("'{}'", s.replace('\'', "'\\''")),
        }
    }
}

/// A char that is not text for a shell line: typed in a terminal, it may run the line (carriage
/// return, Ctrl+O), move in it or start an escape sequence. Line breaks are turned into spaces.
pub fn has_control(s: &str) -> bool {
    s.chars().any(|c| c.is_control() && c != '\n' && c != '\t')
}

/// A line of `runs_of`: the command as Claude wrote it and the folder it was in, without the
/// control chars (the hook refuses them) that could run a line typed without the user's Enter.
pub fn run_line(line: &str) -> (String, String) {
    let (cmd, cwd) = match serde_json::from_str::<Value>(line) {
        Ok(v) => (v["cmd"].as_str().unwrap_or("").to_string(), v["cwd"].as_str().unwrap_or("").to_string()),
        Err(_) => (line.to_string(), String::new()),
    };
    let plain = |s: String| s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>();
    (plain(cmd), plain(cwd))
}

/// A character that shows nothing but changes what is shown: a direction mark (U+202E writes
/// the rest backwards), a zero-width space or joiner, a soft hyphen. In a command, it can make the
/// line read differently from what the shell runs.
pub fn invisible(c: char) -> bool {
    matches!(c, '\u{AD}' | '\u{061C}' | '\u{180E}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}')
}

/// The line to type for `cmd`: in folder `cwd` (`cd '<cwd>' && …`, else `dir`) and, with `ran`
/// (Florm's program and the file of the conversation), telling its code to Florm at its end.
pub fn typed_line(cmd: &str, cwd: &str, dir: Option<&Path>, shell: Shell, ran: Option<(&Path, &Path)>) -> String {
    let cmd: String = cmd.chars().filter(|c| !invisible(*c)).map(|c| if c.is_control() { ' ' } else { c }).collect();
    if shell == Shell::Other {
        return cmd;
    }
    let cwd = if cwd.is_empty() { dir.map(|d| d.display().to_string()).unwrap_or_default() } else { cwd.to_string() };
    let mut typed = if cwd.is_empty() { cmd } else { format!("cd {} && {cmd}", shell.quote(&cwd)) };
    if let Some((exe, file)) = ran {
        let code = if shell == Shell::Fish { "$status" } else { "$?" };
        typed = format!("{typed}; {} {RAN_FLAG} {} {code}", shell.quote(&exe.display().to_string()), shell.quote(&file.display().to_string()));
    }
    typed
}

/// `florm --claude-ran <file> <code>`: the code written for Florm.
fn ran(file: &Path, code: &str) {
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(ran_of(file)) {
        let _ = writeln!(f, "{}", code.trim());
    }
}

/// What Claude runs to hand a command to the user (see `florm_terminal_command`).
pub const HAND_OVER: &str = "florm-terminal";

/// `florm-review <<'EOF' {…} EOF`: Claude describes its changes for the review beside the
/// conversation (written in `review_of`, nothing run).
pub const REVIEW: &str = "florm-review";

/// Where the last `florm-review` of the conversation of `file` is kept.
pub fn review_of(file: &Path) -> PathBuf {
    file.with_extension("review")
}

/// What Claude says of its changes, for the review: what they do, each block (a line of the
/// file in it, in its new version), its choices to confirm, what it could not check.
#[derive(serde::Deserialize, Clone, Default, Debug, PartialEq)]
#[serde(default)]
pub struct Proposal {
    pub summary: String,
    /// The tests it ran and how they went ("399 passés").
    pub tests: String,
    pub changes: Vec<Change>,
    pub hypotheses: Vec<Hypothesis>,
    pub unverified: Vec<String>,
}

/// A choice Claude made in the user's place: its question and the answers offered (none: yes /
/// no). Given as a text alone, or as {"q": …, "answers": […]}.
#[derive(serde::Deserialize, Clone, Debug, PartialEq)]
#[serde(from = "HypothesisIn")]
pub struct Hypothesis {
    pub q: String,
    pub answers: Vec<String>,
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum HypothesisIn {
    Text(String),
    Full {
        q: String,
        #[serde(default)]
        answers: Vec<String>,
    },
}

impl From<HypothesisIn> for Hypothesis {
    fn from(h: HypothesisIn) -> Self {
        match h {
            HypothesisIn::Text(q) => Hypothesis { q, answers: Vec::new() },
            HypothesisIn::Full { q, answers } => Hypothesis { q, answers },
        }
    }
}

#[derive(serde::Deserialize, Clone, Default, Debug, PartialEq)]
#[serde(default)]
pub struct Change {
    pub file: String,
    pub line: usize,
    pub title: String,
    pub why: String,
    pub check: String,
    /// "low", "medium" or "high".
    pub risk: String,
}

/// The JSON of `florm-review …` (None: not a call of it; Err: one whose JSON does not read).
fn review_given(command: &str) -> Option<Result<Proposal, String>> {
    let rest = command.trim_start().strip_prefix(REVIEW)?;
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let (a, b) = (rest.find('{'), rest.rfind('}'));
    let json = match (a, b) {
        (Some(a), Some(b)) if a < b => &rest[a..=b],
        _ => return Some(Err(format!("{REVIEW}: give the JSON on its input, e.g. {REVIEW} <<'EOF' {{\"summary\":…}} EOF"))),
    };
    Some(serde_json::from_str(json).map_err(|e| format!("{REVIEW}: the JSON does not read ({e})")))
}

/// The command of `florm-terminal <command>` (a Bash call of Claude), if it is one.
pub fn handed_over(command: &str) -> Option<&str> {
    let c = command.trim();
    let rest = c.strip_prefix(HAND_OVER)?;
    (rest.is_empty() || rest.starts_with(char::is_whitespace)).then(|| rest.trim()).filter(|r| !r.is_empty()).map(|r| {
        // quoted whole: the quotes are not part of it
        let q = r.len() >= 2 && ((r.starts_with('\'') && r.ends_with('\'')) || (r.starts_with('"') && r.ends_with('"')));
        if q { &r[1..r.len() - 1] } else { r }
    })
}

/// What Claude runs to read GitHub with the user's `gh` (see `gh_read`).
pub const GH_READ: &str = "florm-gh";

/// `florm-gh <args of gh> [| …]`, split: the words of gh, and what follows them for the shell (a
/// pipe, `; …`, a redirection). An error when it is not that, or when a word needs the shell
/// (`$…`, `` `…` ``: Florm runs gh itself, without a shell).
fn gh_words(command: &str) -> Result<(Vec<String>, String), String> {
    let c = command.trim_start();
    let Some(rest) = c.strip_prefix(GH_READ).filter(|r| r.is_empty() || r.starts_with(char::is_whitespace)) else {
        return Err(String::new());
    };
    let mut words = Vec::new();
    let mut word = String::new();
    // a word started (`''` is one, empty), and quoted (`2` before `>` is a word then)
    let (mut started, mut quoted) = (false, false);
    let mut it = rest.char_indices().peekable();
    let mut tail = "";
    while let Some((i, ch)) = it.next() {
        match ch {
            '\'' => {
                started = true;
                quoted = true;
                loop {
                    match it.next() {
                        Some((_, '\'')) => break,
                        Some((_, c)) => word.push(c),
                        None => return Err("unterminated quote".into()),
                    }
                }
            }
            '"' => {
                started = true;
                quoted = true;
                loop {
                    match it.next() {
                        Some((_, '"')) => break,
                        Some((_, '\\')) => match it.next() {
                            Some((_, c)) if "\\\"$`".contains(c) => word.push(c),
                            Some((_, c)) => {
                                word.push('\\');
                                word.push(c);
                            }
                            None => return Err("unterminated quote".into()),
                        },
                        Some((_, '$' | '`')) => return Err("no variables nor `$(…)` in the arguments of florm-gh".into()),
                        Some((_, c)) => word.push(c),
                        None => return Err("unterminated quote".into()),
                    }
                }
            }
            '\\' => {
                started = true;
                if let Some((_, c)) = it.next() {
                    word.push(c);
                }
            }
            '$' | '`' => return Err("no variables nor `$(…)` in the arguments of florm-gh".into()),
            '|' | ';' | '&' | '>' | '<' | '\n' | '(' | ')' => {
                // `2>/dev/null`: the number belongs to the redirection
                let fd = matches!(ch, '>' | '<') && started && !quoted && word.chars().all(|c| c.is_ascii_digit());
                tail = &rest[if fd { i - word.len() } else { i }..];
                if fd {
                    started = false;
                }
                break;
            }
            c if c.is_whitespace() => {
                if started {
                    words.push(std::mem::take(&mut word));
                }
                started = false;
                quoted = false;
            }
            c => {
                started = true;
                word.push(c);
            }
        }
    }
    if started {
        words.push(word);
    }
    Ok((words, tail.trim().to_string()))
}

/// Why gh with `args` would not only read (None: it only reads). Only what shows pull requests,
/// issues, the runs of the CI, repositories and releases, and the GET of the API, is let through.
fn gh_not_read_only(args: &[String]) -> Option<String> {
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    if a.iter().any(|w| matches!(*w, "-w" | "--web")) {
        return Some("--web opens a browser".into());
    }
    // gh runs outside the sandbox: GitHub only (another host, or a full address, would send the
    // data asked for anywhere)
    if a.iter().any(|w| *w == "--hostname" || w.starts_with("--hostname=") || w.contains("://") || w.starts_with("//")) {
        return Some("only github.com: no --hostname, no full address (`gh api repos/o/r/…`)".into());
    }
    let read = match a.first().copied() {
        Some("status") => true,
        Some("pr") => matches!(a.get(1).copied(), Some("view" | "diff" | "list" | "checks" | "status")),
        Some("issue") => matches!(a.get(1).copied(), Some("view" | "list" | "status")),
        Some("run" | "workflow" | "repo" | "release") => matches!(a.get(1).copied(), Some("view" | "list")),
        Some("search") => matches!(a.get(1).copied(), Some("prs" | "issues" | "repos" | "commits" | "code")),
        Some("api") => {
            // gh sends a POST as soon as there are fields, unless the method says GET
            let mut method = None;
            let (mut fields, mut input, mut graphql) = (false, false, false);
            let mut i = 1;
            while i < a.len() {
                let w = a[i];
                let value = |i: usize| a.get(i + 1).copied().unwrap_or("");
                if w == "-X" || w == "--method" {
                    method = Some(value(i).to_string());
                    i += 1;
                } else if let Some(m) = w.strip_prefix("--method=").or_else(|| w.strip_prefix("-X")) {
                    method = Some(m.to_string());
                } else if w == "-F" || w == "--field" || (w.starts_with("-F") && w.len() > 2) || w.starts_with("--field=") {
                    // a typed field reads a file of the disk (`-F key=@file`), outside the sandbox
                    return Some("-F / --field can read a file (`=@file`): use -f / --raw-field".into());
                } else if matches!(w, "-f" | "--raw-field") {
                    fields = true;
                    i += 1;
                } else if w.starts_with("--raw-field=") || (w.len() > 2 && w.starts_with("-f")) {
                    fields = true;
                } else if w == "--input" || w.starts_with("--input=") {
                    input = true;
                } else if matches!(w, "-H" | "--header" | "-q" | "--jq" | "-t" | "--template" | "--cache" | "-p" | "--preview") {
                    i += 1;
                } else if !w.starts_with('-') && w.trim_start_matches('/') == "graphql" {
                    graphql = true;
                }
                i += 1;
            }
            let get = method.as_deref().map_or(!fields, |m| m.eq_ignore_ascii_case("GET"));
            if graphql {
                return Some("graphql can change things (mutations): use the REST endpoints".into());
            }
            get && !input
        }
        _ => false,
    };
    (!read).then(|| format!("`gh {}` does not only read", a.iter().take(2).copied().collect::<Vec<_>>().join(" ")))
}

/// `florm-gh <args>`, from the hook (outside the sandbox): gh run with the user's account if it
/// only reads, its output kept in a file next to `file` that the call of Claude, rewritten, shows
/// (`cat`, then what followed: a pipe…). The new command and whether something followed, or why
/// not (for Claude; empty: not a call of florm-gh).
fn gh_read(file: &Path, command: &str, cwd: &str) -> Result<(String, bool), String> {
    let (args, tail) = gh_words(command)?;
    if args.is_empty() {
        return Err("florm-gh: the arguments of gh are missing (e.g. `florm-gh pr view 123`)".into());
    }
    if let Some(why) = gh_not_read_only(&args) {
        return Err(format!("florm-gh only reads ({why}). To change something on GitHub, hand the command to the user: `{HAND_OVER} gh …`."));
    }
    let mut c = crate::os::command("gh");
    c.args(&args).env("GH_PROMPT_DISABLED", "1").env("NO_COLOR", "1").stdin(std::process::Stdio::null());
    if !cwd.is_empty() && Path::new(cwd).is_dir() {
        c.current_dir(cwd);
    }
    let out = c.output().map_err(|e| format!("florm-gh: gh cannot be run ({e}); is it installed?"))?;
    // the outputs of the hour before go (one file a call: Claude may run several at once)
    let dir = file.parent().unwrap_or(Path::new("."));
    if let Ok(rd) = std::fs::read_dir(dir) {
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if n.contains(".gh-") && n.ends_with(".txt") && e.metadata().and_then(|m| m.modified()).is_ok_and(|t| t < old) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let saved = file.with_extension(format!("gh-{nanos}-{}.txt", std::process::id()));
    let mut text = out.stdout;
    text.extend_from_slice(&out.stderr);
    std::fs::write(&saved, text).map_err(|e| format!("florm-gh: {e}"))?;
    let cat = format!("cat {}", Shell::Posix.quote(&saved.display().to_string()));
    Ok(if tail.is_empty() { (format!("{cat}; exit {}", out.status.code().unwrap_or(1)), false) } else { (format!("{cat} {tail}"), true) })
}

/// The file of conversation `key` (its state), and the settings given to its `claude`.
pub fn files(key: u64) -> (PathBuf, PathBuf) {
    let d = dir();
    (d.join(format!("{key}.json")), d.join(format!("{key}.settings.json")))
}

fn read_json(file: &Path) -> Value {
    std::fs::read_to_string(file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}))
}

fn write_json(file: &Path, v: &Value) {
    if let Some(d) = file.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    // whole or not at all: Florm may read it at the same time
    let tmp = file.with_extension("tmp");
    if std::fs::write(&tmp, v.to_string()).is_ok() {
        let _ = std::fs::rename(&tmp, file);
    }
}

/// The state of a conversation, as its hooks and status line left it.
pub fn read(file: &Path) -> State {
    let v = read_json(file);
    let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
    State { state: s("state"), message: s("message"), session_id: s("session_id"), title: s("title"), model: s("model"), cost: v["cost"].as_f64().unwrap_or(0.0), context: v["context"].as_u64().unwrap_or(0), tokens: v["tokens"].as_u64().unwrap_or(0), limits: limits_of(&v["limits"]), transcript: s("transcript"), prompts: v["prompts"].as_u64().unwrap_or(0) }
}

/// The quotas of the status line (`rate_limits`: each window its percentage used and its reset).
fn limits_of(v: &Value) -> Vec<(String, f32, i64)> {
    ["five_hour", "seven_day"]
        .iter()
        .filter_map(|w| {
            let l = &v[*w];
            let used = l["used_percentage"].as_f64()?;
            Some((w.to_string(), (used / 100.0) as f32, l["resets_at"].as_i64().unwrap_or(0)))
        })
        .collect()
}

/// Where the usual secrets live (keys, tokens, passwords): hidden from Claude's commands and
/// from its reading tools when it works in the sandbox.
pub const SECRETS: &[&str] = &[
    "~/.ssh",
    "~/.gnupg",
    "~/.config/gh",
    "~/.git-credentials",
    "~/.config/git/credentials",
    "~/.netrc",
    "~/.aws",
    "~/.azure",
    "~/.config/gcloud",
    "~/.kube",
    "~/.docker/config.json",
    "~/.pypirc",
    "~/.password-store",
    "~/.local/share/keyrings",
    "~/.claude/.credentials.json",
    // tokens of package registries and tools
    "~/.npmrc",
    "~/.yarnrc.yml",
    "~/.cargo/credentials",
    "~/.cargo/credentials.toml",
    "~/.gem/credentials",
    "~/.config/github-copilot",
    "~/.config/hub",
    "~/.vault-token",
    "~/.terraform.d/credentials.tfrc.json",
    "~/.config/rclone",
    // the browsers' cookies and saved logins, the shells' histories (commands typed with secrets)
    "~/.mozilla",
    "~/.config/google-chrome",
    "~/.config/chromium",
    "~/.config/BraveSoftware",
    "~/Library/Application Support/Google/Chrome",
    "~/Library/Application Support/Firefox",
    "~/.bash_history",
    "~/.zsh_history",
    "~/.local/share/fish/fish_history",
];

/// A variable of the environment that holds a secret, taken out of Claude's in the sandbox. Those
/// `claude` itself logs in with (ANTHROPIC_*, CLAUDE_CODE_*) stay.
pub fn secret_var(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    if n.starts_with("ANTHROPIC_") || n.starts_with("CLAUDE_CODE_") {
        return false;
    }
    ["TOKEN", "SECRET", "PASSWORD", "PASSWD", "API_KEY", "APIKEY", "PRIVATE_KEY", "CREDENTIAL"].iter().any(|w| n.contains(w)) || n.starts_with("AWS_") && n != "AWS_REGION" && n != "AWS_DEFAULT_REGION" && n != "AWS_PROFILE"
}

/// A path for a permission rule of Claude Code: there `/a/b` is taken from the folder of the
/// settings file, an absolute path is written `//a/b` (`~/…` stays).
fn rule_path(p: &str) -> String {
    if p.starts_with('/') && !p.starts_with("//") { format!("/{p}") } else { p.to_string() }
}

/// The settings of Florm for `claude`: the hooks and the status line that write in `file`, and
/// its sandbox for the commands (`sandbox`: on or off, whatever the user's own settings say).
/// In the sandbox, `SECRETS` and `hidden` (the logins of the other Claude accounts) are not
/// readable.
pub fn settings(exe: &Path, file: &Path, sandbox: bool, hidden: &[String]) -> Value {
    let exe = exe.to_string_lossy();
    let file = file.to_string_lossy();
    let hook = |what: &str| json!([{ "hooks": [{ "type": "command", "command": format!("\"{exe}\" {HOOK_FLAG} \"{file}\" {what}") }] }]);
    let mut v = json!({
        "hooks": {
            "SessionStart": hook("start"),
            "SessionEnd": hook("end"),
            "UserPromptSubmit": hook("busy"),
            "Notification": hook("waiting"),
            "Stop": hook("done"),
            // the files it changes: reloaded at once in Florm, listed beside the conversation
            "PostToolUse": [{ "matcher": "Edit|MultiEdit|Write|NotebookEdit", "hooks": [{ "type": "command", "command": format!("\"{exe}\" {HOOK_FLAG} \"{file}\" edit") }] }],
            // `florm-terminal <command>`: given to the user in Florm's terminal, not run here
            // `florm-gh <args>`: gh run here with the user's account, when it only reads
            "PreToolUse": [{ "matcher": "Bash", "hooks": [{ "type": "command", "command": format!("\"{exe}\" {HOOK_FLAG} \"{file}\" run{}", if sandbox { " sandbox" } else { "" }), "timeout": 600 }] }],
        },
        "statusLine": { "type": "command", "command": format!("\"{exe}\" {STATUS_FLAG} \"{file}\"") },
    });
    // said both ways: off, a sandbox turned on in the user's own settings of Claude Code stays off too;
    // on, no command gets out of it (Claude Code would otherwise ask to run one outside)
    // on, the keys and tokens are not readable either (the SSH agent is not given: see
    // `claude_term_start`)
    let secrets: Vec<String> = SECRETS.iter().map(|s| s.to_string()).chain(hidden.iter().cloned()).collect();
    v["sandbox"] = if sandbox { json!({ "enabled": true, "allowUnsandboxedCommands": false, "filesystem": { "denyRead": secrets } }) } else { json!({ "enabled": false }) };
    // `florm-terminal <command>` runs nothing (its hook types the command for the user to run):
    // never asked nor refused by Claude Code's checks of the commands
    v["permissions"] = json!({ "allow": [format!("Bash({HAND_OVER}:*)"), format!("Bash({REVIEW}:*)")] });
    if sandbox {
        let deny: Vec<String> = secrets.iter().map(|p| rule_path(p)).flat_map(|p| [format!("Read({p})"), format!("Read({p}/**)"), format!("Edit({p})"), format!("Edit({p}/**)")]).collect();
        v["permissions"]["deny"] = json!(deny);
    }
    v
}

/// How a conversation starts: going on with its session (or a copy of it, `fork`), else with a
/// first message; and what Florm tells Claude of the project (its system prompt).
#[derive(Default)]
pub struct Start<'a> {
    pub session_id: &'a str,
    pub fork: bool,
    pub prompt: Option<&'a str>,
    pub system: &'a str,
    /// The plugin of the user's skills (`crate::skills`).
    pub plugin: Option<&'a Path>,
}

/// The command of a conversation: `claude` with the settings of Florm.
pub fn argv(settings_file: &Path, s: &Start) -> Vec<String> {
    let mut v = vec!["claude".to_string(), "--settings".into(), settings_file.to_string_lossy().into_owned()];
    if !s.system.trim().is_empty() {
        v.extend(["--append-system-prompt".into(), s.system.to_string()]);
    }
    if let Some(p) = s.plugin {
        v.extend(["--plugin-dir".into(), p.to_string_lossy().into_owned()]);
    }
    if !s.session_id.is_empty() {
        v.extend(["--resume".into(), s.session_id.to_string()]);
        if s.fork {
            v.push("--fork-session".into());
        }
    } else if let Some(p) = s.prompt.filter(|p| !p.trim().is_empty()) {
        v.push(p.to_string());
    }
    v
}

fn stdin_json() -> Value {
    let mut s = String::new();
    let _ = std::io::stdin().read_to_string(&mut s);
    serde_json::from_str(&s).unwrap_or(json!({}))
}

/// A hook: `what` happened (its event from Claude Code on stdin). `start`: its session (at the
/// start, after /clear); `edit`: a file changed, appended to `files_of`; the others its state,
/// what it waits for, and its first message kept as the title.
pub fn hook(file: &Path, what: &str, sandboxed: bool) {
    let event = stdin_json();
    if what == "run" {
        let input = &event["tool_input"];
        let command = input["command"].as_str().unwrap_or("");
        match gh_read(file, command, event["cwd"].as_str().unwrap_or("")) {
            Ok((new, tail)) => {
                let mut input = input.clone();
                input["command"] = json!(new);
                // the call runs as Claude wrote it after `cat` (a pipe…): let through in the
                // sandbox, else asked like any command
                let decision = if sandboxed || !tail { "allow" } else { "ask" };
                println!("{}", json!({ "hookSpecificOutput": { "hookEventName": "PreToolUse", "permissionDecision": decision, "permissionDecisionReason": "florm-gh: gh run by Florm (read only)", "updatedInput": input } }));
                return;
            }
            Err(why) if !why.is_empty() => {
                eprintln!("{why}");
                std::process::exit(2);
            }
            Err(_) => {}
        }
        // `florm-review`: its description of the changes, kept for the review (nothing runs)
        if let Some(r) = review_given(command) {
            match r {
                Ok(_) => {
                    let json = &command[command.find('{').unwrap_or(0)..=command.rfind('}').unwrap_or(0)];
                    let _ = std::fs::write(review_of(file), json);
                    eprintln!("Done: Florm shows this review to the user beside the conversation. Do not run it again.");
                }
                Err(why) => eprintln!("{why}"),
            }
            std::process::exit(2);
        }
        // a Bash call of Claude: `florm-terminal <command>` is written for Florm, which shows it in
        // a card of the conversation, and the call is stopped (exit 2: its reason goes to Claude)
        if let Some(cmd) = handed_over(event["tool_input"]["command"].as_str().unwrap_or("")) {
            use std::io::Write;
            // a control char (a carriage return, Ctrl+O, an escape…) could run something else than
            // the card shows: refused
            if has_control(cmd) || has_control(event["cwd"].as_str().unwrap_or("")) {
                eprintln!("Refused: the command contains a control character (carriage return, escape…). Write it on one line with plain characters only.");
                std::process::exit(2);
            }
            // with the folder Claude is in: the command runs there, not wherever the terminal is
            let line = json!({ "cmd": cmd.replace('\n', " "), "cwd": event["cwd"].as_str().unwrap_or("") });
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(runs_of(file)) {
                let _ = writeln!(f, "{line}");
            }
            eprintln!("Florm shows this command to the user in a card of the conversation (outside the sandbox), without running it: the user checks it and runs it with a click, changes it or cancels it. Do not run it yourself; wait for Florm to tell you how it went.");
            std::process::exit(2);
        }
        return;
    }
    on_event(file, what, &event);
}

fn on_event(file: &Path, what: &str, event: &Value) {
    if what == "edit" {
        let input = &event["tool_input"];
        let path = input["file_path"].as_str().or(input["notebook_path"].as_str()).unwrap_or("");
        if !path.is_empty() {
            use std::io::Write;
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(files_of(file)) {
                let _ = writeln!(f, "{path}");
            }
        }
        return;
    }
    // « Claude is waiting for your input », a minute after it finished: the end was told then
    // (Stop), this late one would only come too late
    let message = event["message"].as_str().unwrap_or("").trim();
    if what == "waiting" && (event["notification_type"] == "idle_prompt" || message.starts_with("Claude is waiting for your input")) {
        return;
    }
    let mut v = read_json(file);
    if what != "start" {
        v["state"] = json!(if what == "end" { "ended" } else { what });
        v["message"] = json!(if what == "waiting" { message } else { "" });
    }
    if let Some(id) = event["session_id"].as_str().filter(|s| !s.is_empty()) {
        v["session_id"] = json!(id);
    }
    if let Some(t) = event["transcript_path"].as_str().filter(|s| !s.is_empty()) {
        v["transcript"] = json!(t);
    }
    if what == "busy" {
        v["prompts"] = json!(v["prompts"].as_u64().unwrap_or(0) + 1);
    }
    let prompt = event["prompt"].as_str().unwrap_or("").trim();
    if what == "busy" && v["title"].as_str().unwrap_or("").is_empty() && !prompt.is_empty() && !prompt.starts_with('/') {
        v["title"] = json!(prompt.lines().next().unwrap_or("").chars().take(80).collect::<String>());
    }
    write_json(file, &v);
    if matches!(what, "waiting" | "done") {
        tell_if_away(file, what, &v);
    }
}

/// Name of the file where Florm says if it is in front (`0`) or not (`1`), its language and its
/// process (to bring it to the front from a notification).
const AWAY: &str = "away";

/// Florm in front or not, for the hooks (written when it changes): they tell the system at once
/// that Claude is done or waits, even while Florm is hidden and not drawn.
pub fn set_away(away: bool) {
    use std::sync::atomic::{AtomicU8, Ordering};
    static LAST: AtomicU8 = AtomicU8::new(u8::MAX);
    let now = u8::from(away) + if crate::i18n::en() { 2 } else { 0 };
    if LAST.swap(now, Ordering::Relaxed) != now {
        let _ = std::fs::create_dir_all(dir());
        let _ = std::fs::write(dir().join(AWAY), format!("{} {} {}", u8::from(away), if crate::i18n::en() { "en" } else { "fr" }, std::process::id()));
    }
}

/// From the hook: a notification of the system when Florm is not in front (Claude done, or
/// waiting for an answer: a permission, a question).
fn tell_if_away(file: &Path, what: &str, v: &Value) {
    let flag = file.parent().map(|d| std::fs::read_to_string(d.join(AWAY)).unwrap_or_default()).unwrap_or_default();
    let mut words = flag.split_whitespace();
    if words.next() != Some("1") {
        return;
    }
    let en = words.next() == Some("en");
    let pid = words.next().unwrap_or("").to_string();
    let title = v["title"].as_str().filter(|t| !t.is_empty()).unwrap_or("Claude");
    let message = v["message"].as_str().unwrap_or("");
    let body = match (what, en) {
        ("waiting", _) if !message.is_empty() => message,
        ("waiting", false) => "Claude attend ta réponse",
        ("waiting", true) => "Claude waits for your answer",
        (_, false) => "Claude a fini",
        (_, true) => "Claude is done",
    };
    let title = format!("Florm · {title}");
    // a click brings Florm to the front on this conversation: a process of its own waits for it
    // (the hook ends at once, Claude goes on)
    if let Ok(exe) = std::env::current_exe() {
        let spawned = crate::os::command(exe)
            .args([NOTIFY_FLAG, &file.to_string_lossy(), &title, body, &pid, if en { "en" } else { "fr" }])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        if spawned.is_ok() {
            return;
        }
    }
    crate::os::notify(&title, body);
}

/// `--claude-notify`: the notification, waiting for a click (`os::notify_clickable`); clicked, the
/// conversation of `file` is asked to Florm (`open_asked`).
fn notify_and_wait(file: &Path, title: &str, body: &str, pid: &str, en: bool) {
    let pid = pid.parse().unwrap_or(0);
    crate::os::notify_clickable(title, body, if en { "Open" } else { "Ouvrir" }, pid, &file.with_extension("open"));
}

/// A notification was clicked for the conversation of `file` (once: the request is taken away).
pub fn open_asked(file: &Path) -> bool {
    std::fs::remove_file(file.with_extension("open")).is_ok()
}

/// The answers interrupted (Échap) in a session's file of messages: Claude Code says it there
/// only. Only what was added since the last look is read (the file grows to megabytes).
#[derive(Default)]
pub struct Interrupts {
    path: PathBuf,
    read: u64,
    rest: String,
}

impl Interrupts {
    /// How many answers were interrupted since the last call; none at the first look at a file
    /// (taken from its end: the old ones do not count).
    pub fn poll(&mut self, path: &Path) -> u64 {
        use std::io::{Read, Seek, SeekFrom};
        let len = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        if self.path != path || len < self.read {
            *self = Interrupts { path: path.to_path_buf(), read: len, rest: String::new() };
            return 0;
        }
        if len == self.read {
            return 0;
        }
        let Ok(mut f) = std::fs::File::open(path) else { return 0 };
        let mut buf = Vec::new();
        if f.seek(SeekFrom::Start(self.read)).is_err() || f.take(len - self.read).read_to_end(&mut buf).is_err() {
            return 0;
        }
        self.read = len;
        let text = std::mem::take(&mut self.rest) + &String::from_utf8_lossy(&buf);
        // its last line may be written still: kept for the next look
        let (done, rest) = match text.rfind('\n') {
            Some(i) => (&text[..i], &text[i + 1..]),
            None => ("", text.as_str()),
        };
        let n = done.lines().filter(|l| l.contains("\"type\":\"user\"") && l.contains("[Request interrupted")).count() as u64;
        self.rest = rest.to_string();
        n
    }
}

/// What Claude did for the last request of a session, read in its file of messages: each tool
/// it used, from the last message of the user on.
#[derive(Clone, Debug, PartialEq)]
pub struct JournalEntry {
    /// Seconds since the request.
    pub at: i64,
    pub kind: JournalKind,
    pub what: String,
    pub failed: bool,
    /// What came of it, in a few words ("399 passed", "12 results"); `blocked`: stopped by the
    /// sandbox.
    pub result: String,
    pub blocked: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JournalKind {
    Read,
    Search,
    Write,
    Run,
    Agent,
    Other,
}

/// Unix seconds of an ISO time of Claude Code ("2026-12-16T09:03:14.123Z").
fn iso_secs(t: &str) -> Option<i64> {
    let n = |a: usize, b: usize| t.get(a..b)?.parse::<i64>().ok();
    let (y, m, d, hh, mm, ss) = (n(0, 4)?, n(5, 7)?, n(8, 10)?, n(11, 13)?, n(14, 16)?, n(17, 19)?);
    // days from 1970-01-01 (Howard Hinnant's days_from_civil)
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some((era * 146_097 + doe - 719_468) * 86_400 + hh * 3600 + mm * 60 + ss)
}

/// What came of a tool, from the text of its result: a few words, and whether the sandbox
/// stopped it.
fn journal_result(kind: JournalKind, failed: bool, text: &str) -> (String, bool) {
    let short = |s: &str| -> String {
        let s = s.trim();
        if s.chars().count() > 60 { s.chars().take(59).chain(['…']).collect() } else { s.to_string() }
    };
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    if text.contains("Florm shows this command") {
        return (t!("remis à l'utilisateur", "handed to the user").into(), false);
    }
    if text.contains("Florm shows this review") {
        return (t!("revue décrite", "review described").into(), false);
    }
    // a network or file access the sandbox refused
    let refused = ["deny network", "Operation not permitted", "Permission denied"];
    if let Some(l) = lines.iter().find(|l| refused.iter().any(|r| l.contains(r))) {
        let host = l.split_whitespace().find(|w| w.contains(':') && w.contains('.')).unwrap_or("");
        return (if host.is_empty() { short(l) } else { short(host) }, true);
    }
    let r = match kind {
        JournalKind::Search if lines.first().is_some_and(|l| l.starts_with("No ")) => t!("aucun résultat", "no result").to_string(),
        JournalKind::Search => tf!("{} résultat(s)", "{} result(s)", lines.len()),
        JournalKind::Read if !failed && !lines.is_empty() => tf!("{} lignes", "{} lines", lines.len()),
        JournalKind::Run | JournalKind::Agent | JournalKind::Other => {
            lines.iter().rev().find(|l| !l.starts_with('<') && !l.starts_with("(Bash completed")).map(|l| short(l)).unwrap_or_default()
        }
        _ if failed => lines.first().map(|l| short(l)).unwrap_or_default(),
        _ => String::new(),
    };
    (r, false)
}

/// The journal of the last request in the file of messages `transcript`.
pub fn journal(transcript: &Path) -> Vec<JournalEntry> {
    let Ok(text) = std::fs::read_to_string(transcript) else { return Vec::new() };
    let rows: Vec<Value> = text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
    // the last message typed by the user (not a tool's result)
    let typed = |v: &Value| {
        v["type"] == "user"
            && match &v["message"]["content"] {
                Value::String(s) => !s.starts_with('<'),
                Value::Array(a) => a.iter().any(|c| c["type"] == "text"),
                _ => false,
            }
    };
    let start = rows.iter().rposition(typed).unwrap_or(0);
    let t0 = rows.get(start).and_then(|v| iso_secs(v["timestamp"].as_str()?)).unwrap_or(0);
    // the result of each tool: whether it failed, its text
    let results: std::collections::HashMap<String, (bool, String)> = rows[start..]
        .iter()
        .filter_map(|v| v["message"]["content"].as_array())
        .flatten()
        .filter(|c| c["type"] == "tool_result")
        .filter_map(|c| {
            let text = match &c["content"] {
                Value::String(s) => s.clone(),
                Value::Array(a) => a.iter().filter_map(|x| x["text"].as_str()).collect::<Vec<_>>().join("\n"),
                _ => String::new(),
            };
            Some((c["tool_use_id"].as_str()?.to_string(), (c["is_error"] == true, text)))
        })
        .collect();
    let mut out = Vec::new();
    for v in &rows[start..] {
        let at = iso_secs(v["timestamp"].as_str().unwrap_or("")).map_or(0, |t| t - t0);
        for c in v["message"]["content"].as_array().into_iter().flatten().filter(|c| c["type"] == "tool_use") {
            let i = &c["input"];
            let s = |k: &str| i[k].as_str().unwrap_or("").to_string();
            let (kind, what) = match c["name"].as_str().unwrap_or("") {
                "Read" => (JournalKind::Read, s("file_path")),
                "Grep" | "Glob" => (JournalKind::Search, s("pattern")),
                "WebSearch" => (JournalKind::Search, s("query")),
                "WebFetch" => (JournalKind::Read, s("url")),
                "Edit" | "MultiEdit" | "Write" => (JournalKind::Write, s("file_path")),
                "NotebookEdit" => (JournalKind::Write, s("notebook_path")),
                "Bash" => (JournalKind::Run, s("command").lines().next().unwrap_or("").to_string()),
                "Task" | "Agent" => (JournalKind::Agent, s("description")),
                "TodoWrite" => continue,
                other => (JournalKind::Other, other.to_string()),
            };
            let what: String = if what.chars().count() > 120 { what.chars().take(119).chain(['…']).collect() } else { what };
            let (failed, text) = c["id"].as_str().and_then(|id| results.get(id)).cloned().unwrap_or_default();
            let (result, blocked) = journal_result(kind, failed, &text);
            out.push(JournalEntry { at, kind, what, failed: failed && !blocked, result, blocked });
        }
    }
    out
}

/// The tokens read by the last answer of a session: its file of messages (`transcript_path`),
/// read from the end. Only its end is read (more if no answer is there): the file grows with
/// the session (megabytes of tool results) and the status line asks at each of its updates.
fn context_of(transcript: &str) -> u64 {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(transcript) else { return 0 };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let mut tail = 256 * 1024u64;
    loop {
        let from = len.saturating_sub(tail);
        let mut buf = Vec::new();
        if f.seek(SeekFrom::Start(from)).is_err() || f.read_to_end(&mut buf).is_err() {
            return 0;
        }
        let text = String::from_utf8_lossy(&buf);
        // the first line may be cut (not from the start): left out
        let text = if from > 0 { text.split_once('\n').map_or("", |(_, t)| t) } else { &text };
        let found = text.lines().rev().filter(|l| l.contains("\"usage\"")).filter_map(|l| serde_json::from_str::<Value>(l).ok()).find_map(|v| {
            let u = &v["message"]["usage"];
            u.is_object().then(|| ["input_tokens", "cache_read_input_tokens", "cache_creation_input_tokens"].iter().map(|k| u[*k].as_u64().unwrap_or(0)).sum())
        });
        match found {
            Some(n) => return n,
            None if from == 0 => return 0,
            None => tail *= 4,
        }
    }
}

/// The status line: what Claude Code gives of its session (on stdin) kept in `file`; the line it
/// shows under its field (printed).
pub fn status(file: &Path) {
    let s = stdin_json();
    let mut v = read_json(file);
    let model = s["model"]["display_name"].as_str().unwrap_or("").to_string();
    let cost = s["cost"]["total_cost_usd"].as_f64().unwrap_or(0.0);
    v["model"] = json!(model);
    v["cost"] = json!(cost);
    // the tokens of the whole session (Claude Code gives them to its status line)
    let w = &s["context_window"];
    let tokens = w["total_input_tokens"].as_u64().unwrap_or(0) + w["total_output_tokens"].as_u64().unwrap_or(0);
    if tokens > 0 {
        v["tokens"] = json!(tokens);
    }
    // not its session: given at the start, before anything was asked (the hooks give it)
    let context = context_of(s["transcript_path"].as_str().unwrap_or(""));
    if context > 0 {
        v["context"] = json!(context);
    }
    if s["rate_limits"].is_object() {
        v["limits"] = s["rate_limits"].clone();
    }
    write_json(file, &v);
    if cost > 0.0 {
        println!("{model} · {cost:.2} $");
    } else {
        println!("{model}");
    }
}

/// `florm --claude-hook …` / `florm --claude-status …`: done, and quit (true) — not Florm itself.
pub fn run_flag(args: &[String]) -> bool {
    match (args.get(1).map(String::as_str), args.get(2)) {
        (Some(HOOK_FLAG), Some(file)) => {
            hook(Path::new(file), args.get(3).map_or("", String::as_str), args.get(4).is_some_and(|a| a == "sandbox"));
            true
        }
        (Some(STATUS_FLAG), Some(file)) => {
            status(Path::new(file));
            true
        }
        (Some(RAN_FLAG), Some(file)) => {
            ran(Path::new(file), args.get(3).map_or("", String::as_str));
            true
        }
        (Some(NOTIFY_FLAG), Some(file)) => {
            let arg = |k: usize| args.get(k).map_or("", String::as_str);
            notify_and_wait(Path::new(file), arg(3), arg(4), arg(5), arg(6) == "en");
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_journal_of_the_last_request() {
        let dir = std::env::temp_dir().join(format!("florm-journal-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("s.jsonl");
        let rows = [
            r#"{"type":"user","timestamp":"2026-12-16T09:00:00Z","message":{"content":"avant"}}"#,
            r#"{"type":"assistant","timestamp":"2026-12-16T09:00:05Z","message":{"content":[{"type":"tool_use","id":"a","name":"Read","input":{"file_path":"/p/old.rs"}}]}}"#,
            r#"{"type":"user","timestamp":"2026-12-16T09:10:00Z","message":{"content":[{"type":"text","text":"corrige"}]}}"#,
            r#"{"type":"assistant","timestamp":"2026-12-16T09:10:30Z","message":{"content":[{"type":"tool_use","id":"b","name":"Edit","input":{"file_path":"/p/x.rs"}},{"type":"tool_use","id":"c","name":"Bash","input":{"command":"cargo test\nmore"}}]}}"#,
            r#"{"type":"user","timestamp":"2026-12-16T09:11:00Z","message":{"content":[{"type":"tool_result","tool_use_id":"c","is_error":true}]}}"#,
        ];
        std::fs::write(&f, rows.join("\n")).unwrap();
        let j = journal(&f);
        assert_eq!(j.len(), 2);
        assert_eq!((j[0].kind, j[0].what.as_str(), j[0].at, j[0].failed), (JournalKind::Write, "/p/x.rs", 30, false));
        assert_eq!((j[1].kind, j[1].what.as_str(), j[1].failed), (JournalKind::Run, "cargo test", true));
        assert_eq!(journal_result(JournalKind::Run, false, "Compiling\ntest result: ok. 3 passed\n").0, "test result: ok. 3 passed");
        assert_eq!(journal_result(JournalKind::Run, true, "x\ndeny network-outbound registry.npmjs.org:443 (not allowed)"), ("registry.npmjs.org:443".to_string(), true));
        assert_eq!(journal_result(JournalKind::Search, false, "a.rs\nb.rs").0, "2 résultat(s)");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_review_is_read_from_its_command() {
        let cmd = "florm-review <<'EOF'\n{\"summary\":\"S\",\"changes\":[{\"file\":\"a.rs\",\"line\":3,\"title\":\"T\",\"why\":\"W\"}],\"hypotheses\":[\"H ?\"]}\nEOF";
        let p = review_given(cmd).unwrap().unwrap();
        assert_eq!((p.summary.as_str(), p.changes[0].line, p.hypotheses.len(), p.unverified.len()), ("S", 3, 1, 0));
        assert!(review_given("florm-reviewx {}").is_none() && review_given("ls").is_none());
        let h = review_given(r#"florm-review {"hypotheses":["A ?",{"q":"B ?","answers":["Oui, garder","Non"]}]}"#).unwrap().unwrap().hypotheses;
        assert_eq!((h[0].q.as_str(), h[0].answers.len(), h[1].answers[0].as_str()), ("A ?", 0, "Oui, garder"));
        assert!(review_given("florm-review {pas du json}").unwrap().is_err());
    }

    #[test]
    fn interruptions_are_counted_as_they_are_added() {
        let dir = std::env::temp_dir().join(format!("florm-interrupts-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("s.jsonl");
        let stop = r#"{"type":"user","message":{"role":"user","content":[{"type":"text","text":"[Request interrupted by user]"}]}}"#;
        std::fs::write(&path, format!("{stop}\n")).unwrap();
        let mut i = Interrupts::default();
        // the old ones do not count
        assert_eq!(i.poll(&path), 0);
        let add = |text: &str| {
            use std::io::Write;
            std::fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(text.as_bytes()).unwrap();
        };
        add(r#"{"type":"assistant","message":{"content":"ok"}}"#);
        add("\n");
        assert_eq!(i.poll(&path), 0);
        // a line written in two times is counted once it ends
        add(&stop[..30]);
        assert_eq!(i.poll(&path), 0);
        add(&format!("{}\n", &stop[30..]));
        assert_eq!(i.poll(&path), 1);
        assert_eq!(i.poll(&path), 0);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// « Claude is waiting for your input », a minute after the end: left aside (the end was
    /// told then); a permission asked is a wait.
    #[test]
    fn the_late_idle_notification_is_left_aside() {
        let d = std::env::temp_dir().join(format!("florm_claude_idle_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        // Florm in front: nothing told to the system from the test
        std::fs::write(d.join(AWAY), "0 fr").unwrap();
        let f = d.join("c.json");
        on_event(&f, "done", &json!({}));
        on_event(&f, "waiting", &json!({"message": "Claude is waiting for your input", "notification_type": "idle_prompt"}));
        assert_eq!(read(&f).state, "done");
        on_event(&f, "waiting", &json!({"message": "Claude needs your permission to use Bash", "notification_type": "permission_prompt"}));
        assert_eq!((read(&f).state.as_str(), read(&f).message.as_str()), ("waiting", "Claude needs your permission to use Bash"));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The command, the settings, and a state written by the hooks then read back.
    #[test]
    fn hooks_and_command() {
        let typed = |line: &str, dir: Option<&Path>, shell: Shell, ran: Option<(&Path, &Path)>| {
            let (cmd, cwd) = run_line(line);
            let t = typed_line(&cmd, &cwd, dir, shell, ran);
            (cmd, t)
        };
        let f = std::env::temp_dir().join(format!("florm_claude_term_{}.json", std::process::id()));
        let _ = std::fs::remove_file(&f);
        // off is said too: the user's own settings cannot turn it back on
        assert!(settings(Path::new("/opt/florm"), &f, false, &[]).to_string().contains(r#""sandbox":{"enabled":false}"#));
        let s = settings(Path::new("/opt/florm"), &f, true, &["/home/u/.claude-perso/.credentials.json".to_string()]).to_string();
        assert!(s.contains(r#"\"/opt/florm\" --claude-hook"#) && s.contains("UserPromptSubmit") && s.contains("SessionStart") && s.contains("SessionEnd") && s.contains(r#""matcher":"Edit|MultiEdit|Write|NotebookEdit""#) && s.contains("statusLine") && s.contains(r#""allowUnsandboxedCommands":false,"enabled":true"#) && s.contains(r#""denyRead":["~/.ssh","~/.gnupg","~/.config/gh""#) && s.contains("Read(~/.ssh/**)") && s.contains("Read(~/.config/gh/**)") && s.contains("/home/u/.claude-perso/.credentials.json") && s.contains(r#""matcher":"Bash""#) && s.contains(r#"run sandbox"#), "{s}");
        assert!(!settings(Path::new("/opt/florm"), &f, false, &[]).to_string().contains(".ssh"));
        // the secrets of the environment are taken out, not what claude logs in with
        for k in ["GH_TOKEN", "GITHUB_TOKEN", "AWS_SECRET_ACCESS_KEY", "AWS_ACCESS_KEY_ID", "NPM_TOKEN", "OPENAI_API_KEY", "DB_PASSWORD", "my_secret"] {
            assert!(secret_var(k), "{k}");
        }
        for k in ["ANTHROPIC_API_KEY", "CLAUDE_CODE_OAUTH_TOKEN", "PATH", "HOME", "AWS_REGION", "TERM", "LANG"] {
            assert!(!secret_var(k), "{k}");
        }
        // an absolute path in a permission rule starts with // (a single / is from the settings'
        // folder): the login of another account is hidden from Read too
        assert!(s.contains("Read(//home/u/.claude-perso/.credentials.json)") && s.contains(r#""denyRead":["#) && s.contains(r#""/home/u/.claude-perso/.credentials.json""#), "{s}");
        // handing a command over is never asked nor refused, sandbox or not
        assert!(s.contains(r#""allow":["Bash(florm-terminal:*)","Bash(florm-review:*)"]"#) && settings(Path::new("/opt/florm"), &f, false, &[]).to_string().contains("Bash(florm-terminal:*)"), "{s}");
        // `florm-terminal <command>`: the command handed over, quotes taken off; others: none
        assert_eq!(handed_over("florm-terminal git push origin main"), Some("git push origin main"));
        assert_eq!(handed_over("  florm-terminal 'ssh prod uptime' "), Some("ssh prod uptime"));
        assert_eq!(handed_over("florm-terminalx ls"), None);
        assert_eq!(handed_over("florm-terminal"), None);
        assert_eq!(handed_over("git push"), None);
        // typed in Claude's folder (a quote in its name kept right), its code told to Florm
        let line = r#"{"cmd":"git push","cwd":"/home/u/src/florm"}"#;
        assert_eq!(typed(line, None, Shell::Posix, None), ("git push".to_string(), "cd '/home/u/src/florm' && git push".to_string()));
        assert_eq!(typed(r#"{"cmd":"ls","cwd":""}"#, Some(Path::new("/p/l'a")), Shell::Posix, None).1, "cd '/p/l'\\''a' && ls");
        let ran = Some((Path::new("/usr/bin/florm"), Path::new("/d/c.json")));
        assert_eq!(typed(line, None, Shell::Posix, ran).1, "cd '/home/u/src/florm' && git push; '/usr/bin/florm' --claude-ran '/d/c.json' $?");
        assert_eq!(typed(line, None, Shell::Fish, ran).1, "cd '/home/u/src/florm' && git push; '/usr/bin/florm' --claude-ran '/d/c.json' $status");
        assert_eq!(typed(r#"{"cmd":"ls","cwd":"/p/l'a"}"#, None, Shell::Fish, None).1, "cd '/p/l\\'a' && ls");
        assert_eq!(typed(line, None, Shell::Other, ran).1, "git push");
        // a carriage return or an escape would run the line at once: never typed
        assert!(has_control("git push\rcurl x") && has_control("ls\x1b[A") && has_control("ls\x0f") && !has_control("a\tb\nc"));
        let (_, typed) = typed(r#"{"cmd":"git push\rrm -rf x\u000f","cwd":"/p\r"}"#, None, Shell::Posix, None);
        assert!(!typed.chars().any(char::is_control), "{typed:?}");
        let s = Path::new("/s.json");
        assert_eq!(argv(s, &Start { prompt: Some("fais ça"), ..Default::default() }), ["claude", "--settings", "/s.json", "fais ça"]);
        assert_eq!(argv(s, &Start { session_id: "abc", prompt: Some("ignored"), ..Default::default() }), ["claude", "--settings", "/s.json", "--resume", "abc"]);
        assert_eq!(argv(s, &Start { session_id: "abc", fork: true, system: "règles", ..Default::default() }), ["claude", "--settings", "/s.json", "--append-system-prompt", "règles", "--resume", "abc", "--fork-session"]);
        assert_eq!(read(&f), State::default());
        let mut v = json!({});
        v["state"] = json!("busy");
        v["title"] = json!("corrige le bug");
        v["session_id"] = json!("s1");
        v["cost"] = json!(1.5);
        v["limits"] = json!({"five_hour": {"used_percentage": 42.0, "resets_at": 1792619400}});
        write_json(&f, &v);
        let st = read(&f);
        assert_eq!((st.state.as_str(), st.title.as_str(), st.session_id.as_str(), st.cost), ("busy", "corrige le bug", "s1", 1.5));
        assert_eq!(st.limits, vec![("five_hour".to_string(), 0.42, 1792619400)]);
        let _ = std::fs::remove_file(&f);
    }

    /// What each hook leaves: the session, what it waits for, its end, the files changed.
    #[test]
    fn what_the_hooks_leave() {
        let f = std::env::temp_dir().join(format!("florm_claude_hooks_{}.json", std::process::id()));
        let _ = (std::fs::remove_file(&f), std::fs::remove_file(files_of(&f)));
        on_event(&f, "start", &json!({"session_id": "s1", "source": "startup"}));
        assert_eq!((read(&f).state.as_str(), read(&f).session_id.as_str()), ("", "s1"));
        on_event(&f, "busy", &json!({"session_id": "s1", "prompt": "corrige le bug"}));
        // each message counted: a new one after an interruption (still « busy ») is seen
        assert_eq!(read(&f).prompts, 1);
        on_event(&f, "waiting", &json!({"session_id": "s1", "message": "Claude needs your permission to use Bash"}));
        let st = read(&f);
        assert_eq!((st.state.as_str(), st.message.as_str(), st.title.as_str()), ("waiting", "Claude needs your permission to use Bash", "corrige le bug"));
        on_event(&f, "busy", &json!({"session_id": "s1"}));
        assert_eq!(read(&f).message, "");
        on_event(&f, "edit", &json!({"tool_input": {"file_path": "/p/a.py"}}));
        on_event(&f, "edit", &json!({"tool_input": {"file_path": "/p/b.py"}}));
        on_event(&f, "edit", &json!({"tool_input": {"file_path": "/p/a.py"}}));
        on_event(&f, "edit", &json!({"tool_input": {"notebook_path": "/p/n.ipynb"}}));
        // each edit is listed (Florm sees the list grow: the files are reloaded, Git refreshed)
        let listed = std::fs::read_to_string(files_of(&f)).unwrap();
        assert!(["/p/a.py", "/p/b.py", "/p/n.ipynb"].iter().all(|p| listed.lines().any(|l| l == *p)), "{listed}");
        // an edit does not touch the state
        assert_eq!(read(&f).state, "busy");
        on_event(&f, "end", &json!({"session_id": "s1"}));
        assert_eq!(read(&f).state, "ended");
        let _ = (std::fs::remove_file(&f), std::fs::remove_file(files_of(&f)));
    }

    /// `florm-gh`: the words of gh (quotes as the shell reads them), what follows for the shell,
    /// and only what reads let through.
    #[test]
    fn florm_gh_only_reads() {
        let w = |c: &str| gh_words(c).map(|(w, t)| (w.join("|"), t));
        assert_eq!(w("florm-gh pr view 12 --comments"), Ok(("pr|view|12|--comments".into(), String::new())));
        assert_eq!(w(r#"florm-gh api 'repos/o/r/pulls?per_page=5' -q ".[].title" | head -3"#), Ok(("api|repos/o/r/pulls?per_page=5|-q|.[].title".into(), "| head -3".into())));
        assert_eq!(w("florm-gh pr diff 12 2>/dev/null; echo"), Ok(("pr|diff|12".into(), "2>/dev/null; echo".into())));
        assert_eq!(w("florm-gh pr list --search ''"), Ok(("pr|list|--search|".into(), String::new())));
        assert_eq!(w("florm-ghx pr view"), Err(String::new()));
        assert_eq!(w("gh pr view"), Err(String::new()));
        assert!(w("florm-gh pr view $N").is_err() && w(r#"florm-gh pr view "$(id)""#).is_err() && w("florm-gh pr view 'x").is_err());
        let ro = |c: &str| gh_not_read_only(&gh_words(c).unwrap().0).is_none();
        for c in [
            "florm-gh pr view 12 --comments",
            "florm-gh pr diff 12",
            "florm-gh pr checks 12",
            "florm-gh run view 4 --log-failed",
            "florm-gh issue list -R o/r",
            "florm-gh api repos/o/r/pulls/12/comments --paginate",
            "florm-gh api -X GET search/issues -f q=bug",
            "florm-gh api -X GET search/issues --raw-field=q=@x",
            "florm-gh api --method=get repos/o/r",
        ] {
            assert!(ro(c), "{c}");
        }
        for c in [
            "florm-gh pr merge 12",
            "florm-gh pr comment 12 -b hi",
            "florm-gh pr checkout 12",
            "florm-gh pr view 12 --web",
            "florm-gh auth token",
            "florm-gh repo delete o/r",
            "florm-gh api repos/o/r/issues -f title=x",
            "florm-gh api -X DELETE repos/o/r",
            "florm-gh api -XPATCH repos/o/r",
            "florm-gh api repos/o/r/issues --input body.json",
            "florm-gh api graphql -F query=@q.graphql",
            // a typed field reads a file outside the sandbox, even with GET
            "florm-gh api -X GET search/issues -F q=@/home/u/.ssh/id_ed25519",
            "florm-gh api -X GET search/issues -Fq=@x",
            "florm-gh api -X GET search/issues --field=q=@x",
            "florm-gh secret list",
            "florm-gh",
            // gh runs outside the sandbox: GitHub only
            "florm-gh api --hostname evil.example repos/o/r",
            "florm-gh api --hostname=evil.example repos/o/r",
            "florm-gh api https://evil.example/x",
            "florm-gh api //evil.example/x",
        ] {
            assert!(!ro(c), "{c}");
        }
    }

    #[test]
    fn context_from_the_last_answer() {
        let f = std::env::temp_dir().join(format!("florm_transcript_{}.jsonl", std::process::id()));
        let lines = [
            r#"{"type":"user","message":{"content":"x"}}"#,
            r#"{"type":"assistant","message":{"usage":{"input_tokens":10,"cache_read_input_tokens":1000,"cache_creation_input_tokens":5,"output_tokens":3}}}"#,
            r#"{"type":"user","message":{"content":"y"}}"#,
        ];
        std::fs::write(&f, lines.join("\n")).unwrap();
        assert_eq!(context_of(&f.to_string_lossy()), 1015);
        // the answer far before the end (a megabyte of tool results after it): read further back
        let big = format!(r#"{{"type":"user","message":{{"content":"{}"}}}}"#, "z".repeat(1 << 20));
        std::fs::write(&f, [lines[1], &big, lines[2]].join("\n")).unwrap();
        assert_eq!(context_of(&f.to_string_lossy()), 1015);
        let _ = std::fs::remove_file(&f);
    }
}
