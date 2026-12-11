//! Linters: XML/JSON in-process, Python and JavaScript through external tools
//! (flake8 → ruff → pyflakes → ast, eslint → node --check), and for the other languages the
//! linters of `[linters]` in settings.toml or the ones Florm knows (shellcheck, yamllint…), any
//! command writing `file:line:col: message` lines.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Clone, Debug)]
pub struct Diagnostic {
    pub line: usize,
    pub col: usize,
    pub severity: Severity,
    pub message: String,
    pub source: String,
    /// Linter rule code (E501, F401, W0611…) when known.
    pub code: Option<String>,
}

pub fn lang_of(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_lowercase();
    Some(match ext.as_str() {
        "py" | "pyw" => "python",
        "js" | "mjs" | "cjs" | "jsx" | "ts" | "tsx" => "javascript",
        "xml" | "svg" | "xsd" | "xsl" | "xslt" | "csproj" | "plist" | "xaml" | "rng" | "kml" => "xml",
        "json" => "json",
        _ => return None,
    })
}

pub fn is_in_process(lang: &str) -> bool {
    matches!(lang, "xml" | "json")
}

pub fn lint_in_process(lang: &str, text: &str) -> Vec<Diagnostic> {
    match lang {
        "xml" => lint_xml(text),
        "json" => lint_json(text),
        _ => Vec::new(),
    }
}

/// Which Python linter to use and its extra arguments (from the settings).
#[derive(Clone, Debug, Default)]
pub struct LintConfig {
    /// "auto" (flake8 → ruff → pyflakes), or "flake8", "ruff", "pyflakes", "pylint".
    pub python_linter: String,
    pub python_args: Vec<String>,
    /// Codes not shown, per linter: (linter, codes).
    pub ignore: Vec<(String, Vec<String>)>,
    /// The folder is trusted: the configuration of the project may load code (flake8 plugins,
    /// eslint.config.js, the eslint of node_modules). Else flake8 ignores it and eslint does not run.
    pub trusted: bool,
    /// `[linters]` of the settings (added to the ones Florm knows, or replacing them).
    pub linters: HashMap<String, LinterCfg>,
    /// The line length of the first ruler: given to the Python linter when neither the project
    /// nor `python_args` set one (else flake8 warns past 79 while the ruler is at 120).
    pub line_length: Option<usize>,
}

/// A linter of `[linters.<name>]` in settings.toml: its command (the text of the file on its
/// standard input, `{file}` replaced by the path of the file; empty: the linter is off), the
/// extensions or whole names of its files, and a regex reading its lines when they are not
/// `file:line:col: message` (named groups `line`, `col`, `msg`, `severity`, `code`).
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize)]
#[cfg_attr(test, derive(serde::Serialize))]
#[serde(default)]
pub struct LinterCfg {
    pub cmd: String,
    pub ext: Vec<String>,
    pub pattern: String,
}

/// The linters Florm runs when they are installed: (name, files, command).
pub const KNOWN_LINTERS: &[(&str, &[&str], &str)] = &[
    ("shellcheck", &["sh", "bash"], "shellcheck -f gcc -"),
    ("yamllint", &["yml", "yaml"], "yamllint -f parsable -"),
    ("markdownlint", &["md", "markdown"], "markdownlint --stdin"),
    ("hadolint", &["Dockerfile", "Containerfile", "dockerfile"], "hadolint --no-color -"),
    ("luacheck", &["lua"], "luacheck --formatter plain --filename {file} -"),
    ("rubocop", &["rb", "rake", "gemspec", "Gemfile", "Rakefile"], "rubocop --format emacs --stdin {file}"),
    ("stylelint", &["css", "scss", "less"], "stylelint --formatter unix --stdin --stdin-filename {file}"),
];

/// `files` (extensions, or whole names) has the file `path`.
fn file_matches(files: &[impl AsRef<str>], path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    files.iter().map(|f| f.as_ref().trim().trim_start_matches('.')).any(|f| f == name || (!ext.is_empty() && f.eq_ignore_ascii_case(ext)))
}

/// The linters of the settings and the known ones for `path`: (name, command, pattern). A known
/// one is replaced by the entry of the settings with its name (an empty command turns it off).
pub fn generic_linters(path: &Path, cfg: &HashMap<String, LinterCfg>) -> Vec<(String, String, String)> {
    let mut out: Vec<(String, String, String)> = Vec::new();
    for (name, files, cmd) in KNOWN_LINTERS {
        if !cfg.contains_key(*name) && file_matches(files, path) {
            out.push((name.to_string(), cmd.to_string(), String::new()));
        }
    }
    let mut mine: Vec<(&String, &LinterCfg)> = cfg.iter().filter(|(_, c)| !c.cmd.trim().is_empty()).collect();
    mine.sort_by_key(|(n, _)| n.as_str());
    for (name, c) in mine {
        let files: Vec<&str> = if c.ext.is_empty() { KNOWN_LINTERS.iter().find(|(n, ..)| n == name).map(|(_, f, _)| f.to_vec()).unwrap_or_default() } else { c.ext.iter().map(String::as_str).collect() };
        if file_matches(&files, path) {
            out.push((name.clone(), c.cmd.clone(), c.pattern.clone()));
        }
    }
    // those of the language packs
    for l in crate::packs::linters_for(path) {
        if !out.iter().any(|(n, ..)| *n == l.0) {
            out.push(l);
        }
    }
    out
}

/// Runs the linters of `generic_linters` on `text` (those installed): their problems, and their
/// names. A command is split on spaces (quotes keep a part whole).
pub fn lint_generic(path: &Path, text: &str, root: Option<&Path>, linters: &[(String, String, String)]) -> (Vec<Diagnostic>, String) {
    let (mut all, mut names) = (Vec::new(), Vec::new());
    let cwd = root.or_else(|| path.parent()).unwrap_or(Path::new("."));
    for (name, cmd, pattern) in linters {
        let file = path.display().to_string();
        let argv: Vec<String> = split_command(cmd).into_iter().map(|a| a.replace("{file}", &file)).collect();
        let Some(prog) = argv.first().and_then(|p| crate::lsp::in_path(p).or_else(|| Path::new(p).is_file().then(|| PathBuf::from(p)))) else { continue };
        let Some(out) = run_with_stdin(&Runner::Bin(prog), &argv[1..], text, cwd) else { continue };
        let diags = if pattern.trim().is_empty() { parse_generic(&out, name) } else { parse_pattern(&out, pattern, name) };
        all.extend(diags);
        names.push(name.clone());
    }
    all.sort_by_key(|d| (d.line, d.col));
    (all, names.join(", "))
}

/// "a 'b c' d" -> ["a", "b c", "d"].
fn split_command(cmd: &str) -> Vec<String> {
    let (mut out, mut cur, mut quote) = (Vec::new(), String::new(), None);
    for ch in cmd.chars() {
        match (ch, quote) {
            ('"' | '\'', None) => quote = Some(ch),
            (c, Some(q)) if c == q => quote = None,
            (c, None) if c.is_whitespace() => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            (c, _) => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// The severity said in a message ("error:", "[warning]", "E:"…), and the message without it.
fn severity_word(msg: &str) -> (Severity, String) {
    let m = msg.trim();
    let lower = m.to_lowercase();
    for (word, sev) in [("error", Severity::Error), ("fatal", Severity::Error), ("warning", Severity::Warning), ("note", Severity::Warning), ("info", Severity::Warning), ("style", Severity::Warning)] {
        for form in [format!("{word}:"), format!("[{word}]")] {
            if lower.starts_with(&form) {
                return (sev, m[form.len()..].trim().to_string());
            }
        }
    }
    // rubocop: "C: ", "W: ", "E: ", "F: "
    match m.get(..3) {
        Some("E: " | "F: ") => (Severity::Error, m[3..].to_string()),
        Some("C: " | "W: " | "R: ") => (Severity::Warning, m[3..].to_string()),
        _ => {
            // stylelint (unix): the severity at the end, "[error]"
            let sev = if lower.ends_with("[error]") || lower.contains(" error:") { Severity::Error } else { Severity::Warning };
            (sev, m.to_string())
        }
    }
}

/// The code of a rule in a message: at its start ("DL3008 …", "(W211) …") or at its end
/// ("… [SC2086]", "… (document-start)").
fn rule_code(msg: &str) -> Option<String> {
    if let Some(c) = code_of(msg) {
        return Some(c);
    }
    let first = msg.split_whitespace().next()?;
    if first.starts_with('(') && first.ends_with(')') && first.len() > 2 {
        return Some(first[1..first.len() - 1].to_string());
    }
    // markdownlint: "MD022/blanks-around-headings"
    if let Some((head, _)) = first.split_once('/') {
        if code_of(head).is_some() {
            return Some(first.to_string());
        }
    }
    let last = msg.trim_end().trim_end_matches("[error]").trim_end_matches("[warning]").trim_end().split_whitespace().last()?;
    let inner = last.strip_prefix('[').and_then(|l| l.strip_suffix(']')).or_else(|| last.strip_prefix('(').and_then(|l| l.strip_suffix(')')))?;
    (!inner.is_empty() && inner.chars().all(|c| c.is_alphanumeric() || "-_/.".contains(c))).then(|| inner.to_string())
}

/// `file:line:col: message` lines, the column optional (`file:line message` too): the output
/// of most linters (gcc format, parsable, emacs, unix).
fn parse_generic(out: &str, source: &str) -> Vec<Diagnostic> {
    let re = regex::Regex::new(r"^(.*?):(\d+)(?::(\d+))?:?\s+(.*)$").unwrap();
    out.lines()
        .filter_map(|l| {
            let c = re.captures(l.trim_end())?;
            let line: usize = c[2].parse().ok()?;
            let col: usize = c.get(3).and_then(|m| m.as_str().parse().ok()).unwrap_or(1);
            let (severity, message) = severity_word(&c[4]);
            let code = rule_code(&message);
            Some(Diagnostic { line: line.saturating_sub(1), col: col.saturating_sub(1), severity, message, source: source.into(), code })
        })
        .collect()
}

/// The lines read by the regex of the settings (named groups `line`, `col`, `msg`, `severity`,
/// `code`). A wrong regex gives one problem saying so.
fn parse_pattern(out: &str, pattern: &str, source: &str) -> Vec<Diagnostic> {
    let re = match regex::Regex::new(pattern) {
        Ok(r) => r,
        Err(e) => {
            return vec![Diagnostic { line: 0, col: 0, severity: Severity::Error, message: tf!("[linters.{source}] pattern : {e}", "[linters.{source}] pattern: {e}"), source: source.into(), code: None }];
        }
    };
    out.lines()
        .filter_map(|l| {
            let c = re.captures(l)?;
            let line: usize = c.name("line")?.as_str().parse().ok()?;
            let col: usize = c.name("col").and_then(|m| m.as_str().parse().ok()).unwrap_or(1);
            let msg = c.name("msg").map_or(l, |m| m.as_str());
            let (word, message) = severity_word(msg);
            let severity = match c.name("severity").map(|m| m.as_str().to_lowercase()) {
                Some(s) if s.starts_with('e') || s.starts_with('f') => Severity::Error,
                Some(_) => Severity::Warning,
                None => word,
            };
            let code = c.name("code").map(|m| m.as_str().to_string()).or_else(|| rule_code(&message));
            Some(Diagnostic { line: line.saturating_sub(1), col: col.saturating_sub(1), severity, message, source: source.into(), code })
        })
        .collect()
}

/// The linters whose problems have a code that can be ignored: (name, example of codes).
pub const WITH_CODES: [(&str, &str); 4] = [
    ("flake8", "E501, W503, E2"),
    ("ruff", "E501, F401, I"),
    ("pylint", "C0114, missing-docstring"),
    ("eslint", "no-unused-vars, no-console"),
];

impl LintConfig {
    /// The problem has a code ignored for its linter: the code itself or a prefix of it ("E5"
    /// for E501), or the rule name pylint puts at the end of the message ("(unused-import)").
    fn ignores(&self, d: &Diagnostic) -> bool {
        let Some((_, codes)) = self.ignore.iter().find(|(n, _)| *n == d.source) else { return false };
        let code = d.code.as_deref().unwrap_or("").to_lowercase();
        let message = d.message.to_lowercase();
        codes.iter().map(|c| c.trim().to_lowercase()).filter(|c| !c.is_empty()).any(|c| {
            (!code.is_empty() && code.starts_with(&c)) || message.ends_with(&format!("({c})"))
        })
    }

    fn filter(&self, mut diags: Vec<Diagnostic>) -> Vec<Diagnostic> {
        diags.retain(|d| !self.ignores(d));
        diags
    }
}

/// Runs an external linter. Python gets the buffer on stdin (unsaved changes are checked);
/// JavaScript runs on the saved file. `None` when no linter applies.
pub fn lint_external(path: &Path, text: &str, root: Option<&Path>, cfg: &LintConfig) -> Option<(Vec<Diagnostic>, String)> {
    match lang_of(path) {
        Some("python") => Some(lint_python(path, text, root, cfg)),
        Some("javascript") => Some((cfg.filter(lint_js(path, root, cfg.trusted)), "eslint".into())),
        _ => {
            // the others: their configuration may load code (rubocop, stylelint): a trusted folder only
            let linters = generic_linters(path, &cfg.linters);
            (cfg.trusted && !linters.is_empty()).then(|| lint_generic(path, text, root, &linters))
        }
    }
}

fn diag_at(text: &str, byte: usize, severity: Severity, message: String, source: &str) -> Diagnostic {
    let mut b = byte.min(text.len());
    while !text.is_char_boundary(b) {
        b -= 1;
    }
    let before = &text[..b];
    let line = before.matches('\n').count();
    let col = before.rsplit('\n').next().unwrap_or("").chars().count();
    Diagnostic { line, col, severity, message, source: source.into() , code: None}
}

/// Well-formedness of an XML document. The problems are put where they are to be fixed (an
/// unclosed tag on its opening `<`, not on the closing tag of its parent), and the check goes on
/// after a badly nested tag to find the others; only a syntax error (a `<` or a quote that never
/// ends) stops it.
fn lint_xml(text: &str) -> Vec<Diagnostic> {
    use quick_xml::events::{BytesStart, Event};
    use quick_xml::reader::Reader;
    let mut r = Reader::from_str(text);
    // the closing tags are matched here, to go on after one is missing
    r.config_mut().check_end_names = false;
    r.config_mut().check_comments = true;
    let mut out = Vec::new();
    let err = |out: &mut Vec<Diagnostic>, at: usize, msg: String| out.push(diag_at(text, at, Severity::Error, msg, "xml"));
    let line_of = |at: usize| text[..at.min(text.len())].matches('\n').count() + 1;
    // a DTD may declare entities: then the unknown ones are not reported
    let mut doctype = false;
    let mut roots = 0;
    let mut stack: Vec<(String, usize)> = Vec::new();
    let attrs = |out: &mut Vec<Diagnostic>, e: &BytesStart, at: usize, doctype: bool| {
        use quick_xml::events::attributes::AttrError;
        for a in e.attributes() {
            match a {
                Ok(a) => {
                    if let Err(quick_xml::Error::EscapeError(x)) = a.unescape_value() {
                        if !(doctype && matches!(x, quick_xml::escape::EscapeError::UnrecognizedEntity(..))) {
                            let name = String::from_utf8_lossy(a.key.as_ref()).into_owned();
                            err(out, at, tf!("Attribut « {name} » : {}", "Attribute “{name}”: {}", escape_msg(&x)));
                        }
                    }
                }
                Err(x) => {
                    // positions are counted from the character after `<`
                    let (p, msg) = match x {
                        AttrError::ExpectedEq(p) => (p, t!("« = » attendu après le nom de l'attribut", "“=” expected after the attribute name").to_string()),
                        AttrError::ExpectedValue(p) => (p, t!("Valeur attendue après « = »", "Value expected after “=”").to_string()),
                        AttrError::UnquotedValue(p) => (p, t!("La valeur de l'attribut doit être entre guillemets", "The attribute value must be quoted").to_string()),
                        AttrError::ExpectedQuote(p, q) => (p, tf!("Guillemet fermant {} manquant", "Missing closing quote {}", q as char)),
                        AttrError::Duplicated(p, _) => (p, t!("Attribut en double", "Duplicated attribute").to_string()),
                    };
                    let mut p = at + 1 + p;
                    if matches!(x, AttrError::ExpectedEq(_)) {
                        // put on the name, not after it
                        let tag = &text.as_bytes()[at..p];
                        p -= tag.iter().rev().take_while(|b| !b.is_ascii_whitespace()).count();
                    }
                    err(out, p, msg);
                    break;
                }
            }
        }
    };
    loop {
        let before = r.buffer_position() as usize;
        match r.read_event() {
            Ok(ev @ (Event::Start(_) | Event::Empty(_))) => {
                let (Event::Start(e) | Event::Empty(e)) = &ev else { continue };
                if stack.is_empty() {
                    roots += 1;
                    if roots == 2 {
                        err(&mut out, before, t!("Un seul élément racine est permis", "Only one root element is allowed").into());
                    }
                }
                attrs(&mut out, e, before, doctype);
                if matches!(ev, Event::Start(_)) {
                    stack.push((String::from_utf8_lossy(e.name().as_ref()).into_owned(), before));
                }
            }
            Ok(Event::End(e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                match stack.iter().rposition(|(n, _)| *n == name) {
                    Some(i) => {
                        let closed_at = line_of(before);
                        for (n, p) in stack.drain(i + 1..) {
                            err(&mut out, p, tf!("Balise <{n}> non fermée (</{name}> ligne {closed_at} ferme d'abord <{name}>)", "Tag <{n}> not closed (</{name}> on line {closed_at} closes <{name}> first)"));
                        }
                        stack.pop();
                    }
                    None => match stack.last() {
                        Some((open, p)) => {
                            let l = line_of(*p);
                            err(&mut out, before, tf!("</{name}> ne ferme aucune balise ouverte (<{open}> ligne {l} attend </{open}>)", "</{name}> closes no open tag (<{open}> on line {l} expects </{open}>)"));
                        }
                        None => err(&mut out, before, tf!("</{name}> ne ferme aucune balise ouverte", "</{name}> closes no open tag")),
                    },
                }
            }
            Ok(Event::Text(e)) => {
                if stack.is_empty() && !e.iter().all(u8::is_ascii_whitespace) {
                    let skip = e.iter().take_while(|b| b.is_ascii_whitespace()).count();
                    err(&mut out, before + skip, t!("Texte en dehors de l'élément racine", "Text outside the root element").into());
                } else if let Err(quick_xml::Error::EscapeError(x)) = e.unescape() {
                    if !(doctype && matches!(x, quick_xml::escape::EscapeError::UnrecognizedEntity(..))) {
                        let at = match &x {
                            quick_xml::escape::EscapeError::UnrecognizedEntity(rg, _) | quick_xml::escape::EscapeError::UnterminatedEntity(rg) => before + rg.start,
                            _ => before,
                        };
                        err(&mut out, at, escape_msg(&x));
                    }
                }
            }
            Ok(Event::DocType(_)) => doctype = true,
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(e) => {
                use quick_xml::errors::{IllFormedError, SyntaxError};
                let msg = match &e {
                    quick_xml::Error::Syntax(SyntaxError::UnclosedTag) => t!("Balise non terminée : « > » introuvable (guillemet manquant ?)", "Tag not finished: no “>” found (missing quote?)").into(),
                    quick_xml::Error::Syntax(SyntaxError::UnclosedComment) => t!("Commentaire non fermé : « --> » introuvable", "Comment not closed: no “-->” found").into(),
                    quick_xml::Error::Syntax(SyntaxError::UnclosedCData) => t!("CDATA non fermé : « ]]> » introuvable", "CDATA not closed: no “]]>” found").into(),
                    quick_xml::Error::IllFormed(IllFormedError::DoubleHyphenInComment) => t!("« -- » interdit dans un commentaire", "“--” is not allowed in a comment").into(),
                    _ => format!("XML : {e}"),
                };
                err(&mut out, r.error_position() as usize, msg);
                // the rest of the document cannot be read: no "not closed" for what is still open
                stack.clear();
                break;
            }
        }
    }
    for (n, p) in stack {
        err(&mut out, p, tf!("Balise <{n}> non fermée (</{n}> manquant)", "Tag <{n}> not closed (missing </{n}>)"));
    }
    out.sort_by_key(|d| (d.line, d.col));
    out
}

fn escape_msg(e: &quick_xml::escape::EscapeError) -> String {
    use quick_xml::escape::EscapeError::*;
    match e {
        UnrecognizedEntity(_, name) => tf!("Entité inconnue « &{name}; » (« & » s'écrit &amp;)", "Unknown entity “&{name};” (write “&” as &amp;)"),
        UnterminatedEntity(_) => t!("« & » seul : à écrire &amp;", "Lone “&”: write it as &amp;").into(),
        InvalidCharRef(x) => tf!("Référence de caractère invalide : {x}", "Invalid character reference: {x}"),
    }
}

fn lint_json(text: &str) -> Vec<Diagnostic> {
    if text.trim().is_empty() {
        return Vec::new();
    }
    match serde_json::from_str::<serde_json::Value>(text) {
        Ok(_) => Vec::new(),
        Err(e) => vec![Diagnostic {
            line: e.line().saturating_sub(1),
            col: e.column().saturating_sub(1),
            severity: Severity::Error,
            message: format!("JSON : {e}"),
            source: "json".into(),
            code: None,
        }],
    }
}

/// Runs a tool; `None` if it could not be started (not installed).
fn run_tool(prog: &str, args: &[&str], dir: Option<&Path>) -> Option<String> {
    let mut c = crate::os::command(prog);
    c.args(args).stdin(Stdio::null());
    if let Some(d) = dir {
        c.current_dir(d);
    }
    let o = c.output().ok()?;
    Some(format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
}

/// Rule code at the start of a message: "E501 line too long" -> "E501".
fn code_of(msg: &str) -> Option<String> {
    let first = msg.split_whitespace().next()?.trim_end_matches(':');
    let letters = first.chars().take_while(|c| c.is_ascii_uppercase()).count();
    let digits = first.chars().skip(letters).take_while(|c| c.is_ascii_digit()).count();
    (letters >= 1 && letters <= 4 && digits >= 2 && letters + digits == first.len()).then(|| first.to_string())
}

fn classify(msg: &str, code: Option<&str>) -> Severity {
    let m = msg.trim_start();
    if m.contains("SyntaxError") || m.contains("invalid-syntax") || m.to_lowercase().starts_with("error") {
        return Severity::Error;
    }
    match code {
        // pyflakes / pycodestyle: syntax errors, undefined names, invalid statements
        Some(c) if c.starts_with("E9") || c.starts_with("F82") || c.starts_with("F63") || c.starts_with("F7") => Severity::Error,
        // pylint: E (error) and F (fatal) use 4 digits
        Some(c) if c.len() == 5 && (c.starts_with('E') || c.starts_with('F')) => Severity::Error,
        _ => Severity::Warning,
    }
}

/// Parses `path:line:col: message` lines (ruff, flake8, pyflakes, pylint template).
fn parse_colon_format(out: &str, source: &str) -> Vec<Diagnostic> {
    let re = regex::Regex::new(r"^(.*?):(\d+):(\d+):?\s*(.*)$").unwrap();
    out.lines()
        .filter_map(|l| {
            let c = re.captures(l)?;
            let line: usize = c[2].parse().ok()?;
            let col: usize = c[3].parse().ok()?;
            let message = c[4].trim().to_string();
            let code = code_of(&message);
            Some(Diagnostic {
                line: line.saturating_sub(1),
                col: col.saturating_sub(1),
                severity: classify(&message, code.as_deref()),
                message,
                source: source.into(),
                code,
            })
        })
        .collect()
}

/// `ruff check --output-format=json`: diagnostics with their code ("F821 Undefined name `x`",
/// like the text formats). `None` when the output is not JSON (ruff failed: its message is
/// then parsed as text).
fn parse_ruff_json(out: &str) -> Option<Vec<Diagnostic>> {
    let start = out.find('[')?;
    let mut items = serde_json::Deserializer::from_str(&out[start..]).into_iter::<serde_json::Value>();
    let list = items.next()?.ok()?;
    Some(
        list.as_array()?
            .iter()
            .filter_map(|v| {
                let loc = v.get("location")?;
                let line = loc.get("row")?.as_u64()? as usize;
                let col = loc.get("column")?.as_u64()? as usize;
                let text = v.get("message")?.as_str()?;
                let code = v.get("code").and_then(|c| c.as_str()).map(str::to_string);
                let message = match &code {
                    Some(c) => format!("{c} {text}"),
                    None => text.to_string(),
                };
                Some(Diagnostic {
                    line: line.saturating_sub(1),
                    col: col.saturating_sub(1),
                    severity: classify(&message, code.as_deref()),
                    message,
                    source: "ruff".into(),
                    code,
                })
            })
            .collect(),
    )
}

/// Syntax check on stdin when no linter is installed.
const PY_SYNTAX: &str = r#"
import ast, sys
src = sys.stdin.read()
try:
    ast.parse(src, sys.argv[1])
except SyntaxError as e:
    print(f"{sys.argv[1]}:{e.lineno or 1}:{e.offset or 1}: E999 SyntaxError: {e.msg}")
"#;

/// Private folder where Florm installs Python tools (`pip install --target`), so that
/// nothing is installed in the system Python.
pub fn tools_dir() -> PathBuf {
    crate::config::data_dir().join("pytools")
}

pub fn python() -> &'static str {
    static PY: OnceLock<&'static str> = OnceLock::new();
    if let Some(p) = PY.get() {
        return p;
    }
    // a real Python 3 (not the Microsoft Store's alias), else the one Florm downloaded; kept
    // once the shell's PATH is known (before, it may still change)
    let p: &'static str = match crate::runtimes::python_ready() {
        Some(p) => Box::leak(p.into_boxed_str()),
        None => "python3",
    };
    if crate::shell_env::settled() {
        let _ = PY.set(p);
    }
    p
}

#[derive(Clone)]
enum Runner {
    /// Executable found in PATH or in the tools folder.
    Bin(PathBuf),
    /// `python -m <module>` with the tools folder on PYTHONPATH.
    Module(&'static str),
}

fn runners() -> &'static Mutex<HashMap<String, Option<Runner>>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<Runner>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Forget which linters exist (after installing one).
pub fn reset_linter_cache() {
    runners().lock().unwrap().clear();
}

fn find_runner(name: &str) -> Option<Runner> {
    if let Some(r) = runners().lock().unwrap().get(name) {
        return r.clone();
    }
    let module: Option<&'static str> = match name {
        "flake8" => Some("flake8"),
        "pyflakes" => Some("pyflakes"),
        "pylint" => Some("pylint"),
        _ => None,
    };
    let tool_bin = tools_dir().join("bin").join(name);
    // in the PATH, or where Florm installs (its language packs)
    let r = if let Some(p) = crate::lsp::in_path(name) {
        Some(Runner::Bin(crate::shell_env::unshim(p)))
    } else if tool_bin.exists() && name == "ruff" {
        Some(Runner::Bin(tool_bin))
    } else {
        module.filter(|m| tools_dir().join(m).is_dir()).map(Runner::Module)
    };
    runners().lock().unwrap().insert(name.to_string(), r.clone());
    r
}

/// What ruff rewrites in a Python buffer.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Rewrite {
    /// `ruff format` (whole file, or the lines of `lines`).
    Format,
    /// `ruff check --fix`: the safe fixes (unused imports, import order…).
    Fix,
}

/// The buffer `text` rewritten by ruff as if it were `path` (the project's configuration
/// applies). `lines`: first and last line (1-based) to format, None for the whole file.
pub fn ruff_rewrite(path: &Path, text: &str, root: Option<&Path>, what: Rewrite, lines: Option<(usize, usize)>) -> Result<String, String> {
    let Some(Runner::Bin(ruff)) = find_runner("ruff") else {
        return Err(t!("ruff n'est pas installé : Préférences → Langages → Python → Installer (ou pip install ruff)", "ruff is not installed: Preferences → Languages → Python → Install (or pip install ruff)").into());
    };
    let cwd = root.or(path.parent()).unwrap_or(Path::new("."));
    let display = path.strip_prefix(cwd).unwrap_or(path).to_string_lossy().into_owned();
    let mut args: Vec<String> = match what {
        Rewrite::Format => vec!["format".into(), "--quiet".into()],
        Rewrite::Fix => vec!["check".into(), "--fix".into(), "--quiet".into(), "--no-cache".into()],
    };
    if let (Rewrite::Format, Some((a, b))) = (what, lines) {
        // the end of a ruff range is excluded: up to the start of the next line
        args.push(format!("--range={a}-{}", b + 1));
    }
    args.extend(["--stdin-filename".into(), display, "-".into()]);
    let mut child = crate::os::command(&ruff)
        .args(&args)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("ruff : {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let input = text.to_string();
        crate::os::spawn_named("lint", move || {
            let _ = stdin.write_all(input.as_bytes());
        });
    }
    let o = child.wait_with_output().map_err(|e| format!("ruff : {e}"))?;
    let out = String::from_utf8_lossy(&o.stdout).into_owned();
    // check --fix exits with 1 when problems remain: the fixed code is still on stdout
    let fine = o.status.success() || (what == Rewrite::Fix && o.status.code() == Some(1));
    if fine && (!out.is_empty() || text.is_empty()) {
        return Ok(out);
    }
    let err = String::from_utf8_lossy(&o.stderr);
    let first = err.lines().find(|l| !l.trim().is_empty()).unwrap_or(t!("échec", "failed"));
    Err(format!("ruff : {first}"))
}

/// Whether a Python linter ("flake8", "ruff", "pyflakes", "pylint") can run.
pub fn is_installed(name: &str) -> bool {
    find_runner(name).is_some()
}

/// Runs `python -m <module>` with the tools folder in `sys.path`, but not the folder the linter
/// runs in: `python -m` puts the current folder first, so a file of a cloned repository named like
/// a module the linter imports (json.py…) would run. `-I` (isolated mode) leaves it out, and
/// ignores PYTHONPATH: the tools folder is added by the code run with `-c`.
fn module_command(module: &str) -> std::process::Command {
    const BOOT: &str = "import sys, runpy; sys.path.insert(0, sys.argv[1]); m = sys.argv[2]; \
        sys.argv = [m] + sys.argv[3:]; runpy.run_module(m, run_name='__main__', alter_sys=True)";
    let mut c = crate::os::command(python());
    c.args(["-I", "-c", BOOT]).arg(tools_dir()).arg(module);
    c
}

/// The file pylint reads no configuration from. The configuration of a repository is not read
/// by pylint: its `init-hook` is Python code, run at each lint.
fn null_rcfile() -> &'static str {
    if cfg!(windows) {
        "NUL"
    } else {
        "/dev/null"
    }
}

fn run_with_stdin(runner: &Runner, args: &[String], input: &str, cwd: &Path) -> Option<String> {
    let mut c = match runner {
        Runner::Bin(p) => crate::os::command(p),
        Runner::Module(m) => module_command(m),
    };
    c.args(args).current_dir(cwd).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = c.spawn().ok()?;
    if let Some(mut stdin) = child.stdin.take() {
        let input = input.to_string();
        crate::os::spawn_named("lint", move || {
            let _ = stdin.write_all(input.as_bytes());
        });
    }
    let o = child.wait_with_output().ok()?;
    Some(format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
}

/// The flake8 arguments ruff understands too (the line length); the others would make it fail.
fn flake8_to_ruff(args: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let n = match a.strip_prefix("--max-line-length") {
            Some(rest) if rest.starts_with('=') => Some(rest[1..].to_string()),
            Some("") => it.next().cloned(),
            _ => None,
        };
        if let Some(n) = n.filter(|n| n.parse::<u32>().is_ok()) {
            out.push(format!("--line-length={n}"));
        }
    }
    out
}

/// The line length a Python project sets in `text`, a configuration file named `name`:
/// flake8 (`max-line-length`, in `[flake8]` of setup.cfg / tox.ini / .flake8), ruff
/// (`line-length`, at the top of ruff.toml or in `[tool.ruff]`), pylint (`max-line-length`), black.
fn line_length_in(name: &str, text: &str) -> Option<usize> {
    // the sections where the key counts ("" = the top of the file)
    let sections: &[&str] = match name {
        ".flake8" | "setup.cfg" | "tox.ini" => &["flake8", "pycodestyle"],
        "ruff.toml" | ".ruff.toml" => &["", "lint.pycodestyle", "pycodestyle"],
        "pyproject.toml" => &["tool.ruff", "tool.black", "tool.flake8", "tool.pylint.format"],
        ".pylintrc" | "pylintrc" => &["format", "FORMAT"],
        _ => return None,
    };
    let mut section = String::new();
    for line in text.lines() {
        let t = line.trim();
        if let Some(inner) = t.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
            section = inner.trim().to_string();
            continue;
        }
        if !sections.contains(&section.as_str()) {
            continue;
        }
        let Some((key, value)) = t.split_once(['=', ':']) else { continue };
        let key = key.trim().replace('_', "-");
        if key == "max-line-length" || key == "line-length" {
            if let Ok(n) = value.split('#').next().unwrap_or("").trim().trim_matches('"').parse::<usize>() {
                return Some(n);
            }
        }
    }
    None
}

/// The line length the configuration of the project in `root` sets, if any (read again at most
/// every 10 seconds: the ruler of every frame asks for it).
pub fn project_line_length(root: &Path) -> Option<usize> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, (std::time::Instant, Option<usize>)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some((at, n)) = cache.lock().unwrap().get(root) {
        if at.elapsed() < std::time::Duration::from_secs(10) {
            return *n;
        }
    }
    let n = [".flake8", "setup.cfg", "tox.ini", "ruff.toml", ".ruff.toml", "pyproject.toml", ".pylintrc", "pylintrc"]
        .iter()
        .find_map(|name| std::fs::read_to_string(root.join(name)).ok().and_then(|t| line_length_in(name, &t)));
    cache.lock().unwrap().insert(root.to_path_buf(), (std::time::Instant::now(), n));
    n
}

/// The arguments giving `n` as the line length to linter `name` (flake8, ruff, pylint).
fn line_length_args(name: &str, n: usize) -> Vec<String> {
    match name {
        "flake8" | "pylint" => vec![format!("--max-line-length={n}")],
        "ruff" => vec![format!("--line-length={n}")],
        _ => Vec::new(),
    }
}

/// Lints Python source `text` (the buffer) as if it were `path`. Runs in the project /
/// repository root so the project configuration (setup.cfg, .flake8, tox.ini,
/// pyproject.toml) applies. Returns the diagnostics and the linter used.
pub fn lint_python(path: &Path, text: &str, root: Option<&Path>, cfg: &LintConfig) -> (Vec<Diagnostic>, String) {
    let cwd = root.or(path.parent()).unwrap_or(Path::new("."));
    let display = path.strip_prefix(cwd).unwrap_or(path).to_string_lossy().into_owned();
    let wanted: Vec<&str> = match cfg.python_linter.as_str() {
        "" | "auto" => vec!["flake8", "ruff", "pyflakes"],
        other => vec![other],
    };
    let auto = wanted.len() > 1;
    // linters that ran but failed (broken install, invalid configuration…): shown on line 1
    let mut failed: Vec<Diagnostic> = Vec::new();
    for name in wanted {
        let Some(runner) = find_runner(name) else { continue };
        // the arguments are written for flake8: in automatic mode ruff only gets the line length
        let mut extra = if auto && name == "ruff" { flake8_to_ruff(&cfg.python_args) } else { cfg.python_args.clone() };
        // the line length: the arguments of the settings first, then the project's (flake8 does
        // not read it in an untrusted folder, --isolated: given here, a number is harmless),
        // else the ruler's
        let set_by_args = cfg.python_args.iter().any(|a| a.contains("line-length"));
        let length = match project_line_length(cwd) {
            _ if set_by_args => None,
            Some(n) if !cfg.trusted && name == "flake8" => Some(n),
            Some(_) => None,
            None => cfg.line_length,
        };
        if let Some(n) = length {
            extra.extend(line_length_args(name, n));
        }
        let extra = extra.into_iter();
        let args: Vec<String> = match name {
            // JSON: the rule code is always there (in preview mode, the text formats show the
            // rule name instead, e.g. "undefined-name:" for F821)
            "ruff" => ["check", "--output-format=json", "--no-cache", "--quiet", "--stdin-filename", &display]
                .iter()
                .map(|s| s.to_string())
                .chain(extra.clone())
                .chain(["-".to_string()])
                .collect(),
            "flake8" => ["--stdin-display-name".to_string(), display.clone()]
                .into_iter()
                // the configuration of an untrusted project could load its plugins (local-plugins)
                .chain((!cfg.trusted).then(|| "--isolated".to_string()))
                .chain(extra.clone())
                .chain(["-".to_string()])
                .collect(),
            "pyflakes" => vec!["-".to_string()],
            "pylint" => [
                "--from-stdin".to_string(),
                "--score=n".to_string(),
                format!("--rcfile={}", null_rcfile()),
                "--msg-template={path}:{line}:{column}: {msg_id} {msg} ({symbol})".to_string(),
            ]
            .into_iter()
            .chain(extra.clone())
            .chain([display.clone()])
            .collect(),
            _ => continue,
        };
        if let Some(out) = run_with_stdin(&runner, &args, text, cwd) {
            let json = if name == "ruff" { parse_ruff_json(&out) } else { None };
            let parsed = json.is_some();
            let mut diags = json.unwrap_or_else(|| parse_colon_format(&out, name));
            if diags.is_empty() && !parsed && !out.trim().is_empty() {
                // not a diagnostic: the linter failed, try the next one
                let last = out.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
                failed.push(Diagnostic {
                    line: 0,
                    col: 0,
                    severity: Severity::Warning,
                    message: tf!("{name} a échoué : {last}", "{name} failed: {last}"),
                    source: name.into(),
                    code: None,
                });
                continue;
            }
            if name == "pylint" {
                for d in &mut diags {
                    d.col += 1; // pylint columns are 0-based
                }
            }
            failed.extend(cfg.filter(diags));
            return (failed, name.to_string());
        }
    }
    // -I: the folder of the project is not on the path (an `ast.py` there would be imported)
    let args = vec!["-I".to_string(), "-c".to_string(), PY_SYNTAX.to_string(), display];
    let out = run_with_stdin(&Runner::Bin(PathBuf::from(python())), &args, text, cwd).unwrap_or_default();
    failed.extend(parse_colon_format(&out, "python"));
    (failed, "syntaxe".into())
}

/// Installs a linter into the private tools folder (`pip install --target`).
pub fn install_python_tool(name: &str) -> Result<String, String> {
    let dir = tools_dir();
    let _ = std::fs::create_dir_all(&dir);
    let out = crate::os::command(python())
        .args(["-m", "pip", "install", "--upgrade", "--quiet", "--target"])
        .arg(&dir)
        .arg(name)
        .current_dir(crate::os::safe_dir())
        .stdin(Stdio::null())
        .output()
        .map_err(|e| tf!("pip introuvable : {e}", "pip not found: {e}"))?;
    reset_linter_cache();
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    if out.status.success() {
        Ok(tf!("{name} installé dans {}", "{name} installed in {}", dir.display()))
    } else {
        Err(text)
    }
}

/// eslint runs the code of the project (its configuration, its own eslint): only in a trusted
/// folder; elsewhere, and without eslint, `node --check` (syntax only).
fn lint_js(path: &Path, root: Option<&Path>, trusted: bool) -> Vec<Diagnostic> {
    let p = path.to_string_lossy();
    let dir = root.or(path.parent());
    let mut candidates = Vec::new();
    if let Some(r) = root.filter(|_| trusted) {
        let local = r.join("node_modules").join(".bin").join("eslint");
        if local.exists() {
            candidates.push(local.to_string_lossy().into_owned());
        }
    }
    if trusted {
        candidates.push(crate::lsp::in_path("eslint").map(|p| p.display().to_string()).unwrap_or_else(|| "eslint".to_string()));
    }
    for eslint in candidates {
        let Some(out) = run_tool(&eslint, &["--format", "json", &p], dir) else { continue };
        if let Some(d) = parse_eslint_json(&out) {
            return d;
        }
        // eslint present but not configured: fall back to a syntax check.
        break;
    }
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    if matches!(ext, "js" | "mjs" | "cjs") {
        if let Some(out) = run_tool("node", &["--check", &p], dir) {
            return parse_node_check(&out);
        }
    }
    Vec::new()
}

fn parse_eslint_json(out: &str) -> Option<Vec<Diagnostic>> {
    let start = out.find('[')?;
    let v: serde_json::Value = serde_json::from_str(&out[start..]).ok()?;
    let mut diags = Vec::new();
    for file in v.as_array()? {
        for m in file["messages"].as_array().into_iter().flatten() {
            let rule = m["ruleId"].as_str().unwrap_or("");
            diags.push(Diagnostic {
                line: (m["line"].as_u64().unwrap_or(1) as usize).saturating_sub(1),
                col: (m["column"].as_u64().unwrap_or(1) as usize).saturating_sub(1),
                severity: if m["severity"].as_u64() == Some(2) { Severity::Error } else { Severity::Warning },
                message: if rule.is_empty() {
                    m["message"].as_str().unwrap_or("").to_string()
                } else {
                    format!("{} ({rule})", m["message"].as_str().unwrap_or(""))
                },
                source: "eslint".into(),
                code: (!rule.is_empty()).then(|| rule.to_string()),
            });
        }
    }
    Some(diags)
}

/// node --check prints `file:LINE`, the source line, a caret line, then the error.
fn parse_node_check(out: &str) -> Vec<Diagnostic> {
    let lines: Vec<&str> = out.lines().collect();
    let Some(i) = lines.iter().position(|l| l.rsplit_once(':').is_some_and(|(_, n)| n.parse::<usize>().is_ok()))
    else {
        return Vec::new();
    };
    let line: usize = lines[i].rsplit_once(':').unwrap().1.parse().unwrap_or(1);
    let col = lines.get(i + 2).and_then(|l| l.find('^')).unwrap_or(0);
    let message = lines.iter().find(|l| l.contains("Error:")).map(|l| l.trim().to_string()).unwrap_or_default();
    vec![Diagnostic { line: line.saturating_sub(1), col, severity: Severity::Error, message, source: "node".into() , code: None}]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The lines of the linters Florm knows, as they write them.
    #[test]
    fn line_length_of_a_project() {
        assert_eq!(line_length_in(".flake8", "[flake8]\nmax-line-length = 120\n"), Some(120));
        assert_eq!(line_length_in("setup.cfg", "[metadata]\nmax-line-length = 9\n[flake8]\nmax_line_length: 100  # odoo\n"), Some(100));
        assert_eq!(line_length_in("ruff.toml", "line-length = 110\n[lint]\nselect = [\"E\"]\n"), Some(110));
        assert_eq!(line_length_in("pyproject.toml", "[project]\nname = \"x\"\n[tool.ruff]\nline-length = 88\n"), Some(88));
        assert_eq!(line_length_in("pyproject.toml", "[tool.isort]\nline-length = 70\n"), None);
        assert_eq!(line_length_in("tox.ini", "[tox]\nenvlist = py3\n"), None);
        assert_eq!(line_length_args("flake8", 120), vec!["--max-line-length=120".to_string()]);
        assert_eq!(line_length_args("ruff", 120), vec!["--line-length=120".to_string()]);
        assert!(line_length_args("pyflakes", 120).is_empty());
    }

    #[test]
    fn generic_outputs_are_read() {
        let one = |out: &str| {
            let d = parse_generic(out, "x");
            assert_eq!(d.len(), 1, "{out}: {d:?}");
            d.into_iter().next().unwrap()
        };
        let d = one("-:3:6: warning: Double quote to prevent globbing and word splitting. [SC2086]");
        assert_eq!((d.line, d.col, d.severity, d.code.as_deref()), (2, 5, Severity::Warning, Some("SC2086")));
        assert!(d.message.starts_with("Double quote"));
        let d = one("stdin:1:1: [error] syntax error: mapping values are not allowed here (syntax)");
        assert_eq!((d.line, d.severity, d.code.as_deref()), (0, Severity::Error, Some("syntax")));
        let d = one("stdin:4 MD022/blanks-around-headings Headings should be surrounded by blank lines");
        assert_eq!((d.line, d.col, d.code.as_deref()), (3, 0, Some("MD022/blanks-around-headings")));
        let d = one("-:3 DL3008 warning: Pin versions in apt get install");
        assert_eq!((d.line, d.code.as_deref(), d.severity), (2, Some("DL3008"), Severity::Warning));
        let d = one("a.lua:1:7: (W211) unused variable 'x'");
        assert_eq!((d.col, d.code.as_deref()), (6, Some("W211")));
        let d = one("/p/a.rb:2:1: E: Lint/Syntax: unexpected token");
        assert_eq!(d.severity, Severity::Error);
        let d = one("/p/a.css:3:5: Unexpected unknown property \"colr\" (property-no-unknown) [error]");
        assert_eq!((d.severity, d.code.as_deref()), (Severity::Error, Some("property-no-unknown")));
        // other lines (a summary, a blank) are left out
        assert!(parse_generic("\n3 problems found\n", "x").is_empty());
    }

    #[test]
    fn linters_of_a_file() {
        let names = |p: &str, cfg: &HashMap<String, LinterCfg>| generic_linters(Path::new(p), cfg).into_iter().map(|(n, ..)| n).collect::<Vec<_>>();
        let none = HashMap::new();
        assert_eq!(names("a/run.sh", &none), ["shellcheck"]);
        assert_eq!(names("x/Dockerfile", &none), ["hadolint"]);
        assert!(names("a.py", &none).is_empty() && names("a.nim", &none).is_empty());
        let settings: crate::config::Settings = toml::from_str(concat!(
            "[linters.nimcheck]\ncmd = \"nim check --stdin\"\next = [\"nim\"]\n",
            "[linters.markdownlint]\ncmd = \"\"\n",
            "[linters.shellcheck]\ncmd = \"shellcheck -S error -f gcc -\"\n",
        ))
        .unwrap();
        let cfg = &settings.linters;
        assert_eq!(names("a.nim", cfg), ["nimcheck"]);
        // turned off; replaced (its files kept)
        assert!(names("README.md", cfg).is_empty());
        assert_eq!(generic_linters(Path::new("run.sh"), cfg), [("shellcheck".to_string(), "shellcheck -S error -f gcc -".to_string(), String::new())]);
        assert_eq!(split_command("tool --x 'a b' \"c d\" {file}"), ["tool", "--x", "a b", "c d", "{file}"]);
    }

    #[test]
    fn a_pattern_of_the_settings() {
        let d = parse_pattern("E 12 bad thing\nW 3 meh\nnoise", r"^(?P<severity>[EW]) (?P<line>\d+) (?P<msg>.*)$", "t");
        assert_eq!(d.len(), 2);
        assert_eq!((d[0].line, d[0].severity, d[0].message.as_str()), (11, Severity::Error, "bad thing"));
        assert_eq!(d[1].severity, Severity::Warning);
        let bad = parse_pattern("x", "(", "t");
        assert!(bad[0].message.contains("[linters.t]"));
    }

    /// A linter of the settings run for real: it gets the text on its standard input, and the
    /// path in place of {file}.
    #[cfg(unix)]
    #[test]
    fn a_linter_of_the_settings_runs() {
        let dir = std::env::temp_dir().join(format!("florm_generic_lint_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("fake-lint");
        std::fs::write(&script, "#!/bin/sh\nn=0\nwhile IFS= read -r l; do n=$((n+1)); case \"$l\" in *TODO*) echo \"$1:$n:1: warning: TODO left [T1]\";; esac; done\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = dir.join("a.nim");
        let linters = vec![("fake".to_string(), format!("{} {{file}}", script.display()), String::new())];
        let (d, names) = lint_generic(&path, "ok\n# TODO later\n", Some(&dir), &linters);
        assert_eq!(names, "fake");
        assert_eq!(d.len(), 1, "{d:?}");
        assert_eq!((d[0].line, d[0].code.as_deref(), d[0].source.as_str()), (1, Some("T1"), "fake"));
        // not installed: left out without a word
        let missing = vec![("nope".to_string(), "florm-no-such-linter -".to_string(), String::new())];
        let (d, names) = lint_generic(&path, "x", Some(&dir), &missing);
        assert!(d.is_empty() && names.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore = "runs the ruff installed: cargo test -- --ignored"]
    fn ruff_format_and_fix() {
        if !is_installed("ruff") {
            return;
        }
        let dir = std::env::temp_dir();
        let path = dir.join("florm_fmt.py");
        let text = "import os\nx=[1,2 ,3]\ny=[4,5 ,6]\n";
        let all = ruff_rewrite(&path, text, Some(&dir), Rewrite::Format, None).unwrap();
        assert_eq!(all, "import os\n\nx = [1, 2, 3]\ny = [4, 5, 6]\n");
        // only line 3
        let one = ruff_rewrite(&path, text, Some(&dir), Rewrite::Format, Some((3, 3))).unwrap();
        assert!(one.contains("x=[1,2 ,3]") && one.contains("y = [4, 5, 6]"), "{one}");
        let fixed = ruff_rewrite(&path, text, Some(&dir), Rewrite::Fix, None).unwrap();
        assert!(!fixed.contains("import os"), "{fixed}");
        assert!(ruff_rewrite(&path, "def (:\n", Some(&dir), Rewrite::Format, None).is_err());
    }

    #[test]
    fn xml_errors() {
        assert!(lint_in_process("xml", "<a><b/></a>").is_empty());
        let d = lint_in_process("xml", "<a>\n  <b></c>\n</a>");
        assert_eq!(d.iter().map(|d| (d.line, d.col)).collect::<Vec<_>>(), [(1, 2), (1, 5)]);
        let d = lint_in_process("xml", "<data>\n<record>");
        assert_eq!(d.iter().map(|d| d.line).collect::<Vec<_>>(), [0, 1]);
        let at = |s: &str| lint_in_process("xml", s).iter().map(|d| (d.line, d.col)).collect::<Vec<_>>();
        // the unclosed tag is reported on its own line, and the check goes on after it
        assert_eq!(at("<data>\n<record id=\"a\">\n  <field name=\"x\">\n</record>\n<record>\n</data>"), [(2, 2), (4, 0)]);
        // a mistyped closing tag, then its tag left open
        assert_eq!(at("<data>\n<record>\n</recrd>\n</data>"), [(1, 0), (2, 0)]);
        assert_eq!(at("<data>\n<record id=a/>\n</data>"), [(1, 11)]);
        assert_eq!(at("<data>\n<record id=\"a\" id=\"b\"/>\n</data>"), [(1, 15)]);
        assert_eq!(at("<data>\n<a <b/>\n</data>"), [(1, 3)]);
        assert_eq!(at("<data>\n<a>x & y</a>\n</data>"), [(1, 5)]);
        assert_eq!(at("<data>\n<a b=\"&nbsp;\"/>\n</data>"), [(1, 0)]);
        assert_eq!(at("<!DOCTYPE a [<!ENTITY e \"x\">]>\n<a>&e;</a>"), []);
        assert_eq!(at("<data></data>\n<data></data>"), [(1, 0)]);
        assert_eq!(at("<data>\n<record id=\"a>\n</record>\n</data>"), [(1, 0)]);
        assert_eq!(at("<data>\n<!-- a -- b -->\n</data>"), [(1, 7)]);
        assert_eq!(at("<?xml version=\"1.0\"?>\n<!-- c -->\n<data><![CDATA[a < b & c]]></data>\n"), []);
    }

    #[test]
    fn json_errors() {
        assert!(lint_in_process("json", "{\"a\": 1}").is_empty());
        let d = lint_in_process("json", "{\n\"a\": ,}");
        assert_eq!(d[0].line, 1);
    }

    #[test]
    fn colon_format() {
        let d = parse_colon_format("/tmp/x.py:3:5: F821 Undefined name `y`\nFound 1 error.", "ruff");
        let j = parse_ruff_json(r#"[{"code":"F821","location":{"row":2,"column":5},"message":"Undefined name `y`","name":"undefined-name"},{"code":null,"location":{"row":4,"column":1},"message":"SyntaxError: Expected an expression"}]"#).unwrap();
        assert_eq!((j[0].line, j[0].col, j[0].code.as_deref()), (1, 4, Some("F821")));
        assert_eq!(j[0].severity, d[0].severity);
        assert_eq!(j[1].code, None);
        assert!(parse_ruff_json("ruff: error: unexpected argument").is_none());
        assert_eq!(d[0].code.as_deref(), Some("F821"));
        assert_eq!(d.len(), 1);
        assert_eq!((d[0].line, d[0].col), (2, 4));
        assert_eq!(d[0].severity, Severity::Error);
    }

    #[test]
    fn python_buffer_syntax_error() {
        let p = std::env::temp_dir().join("florm_lint_test.py");
        let cfg = LintConfig { python_linter: "none".into(), ..Default::default() };
        let (d, used) = lint_python(&p, "def f(:\n    pass\n", None, &cfg);
        assert_eq!(used, "syntaxe");
        assert!(!d.is_empty(), "no diagnostic");
        assert_eq!((d[0].line, d[0].severity), (0, Severity::Error));
    }

    #[test]
    #[ignore = "runs the flake8 installed: cargo test -- --ignored"]
    fn python_linter_failure_is_reported() {
        if !is_installed("flake8") {
            return;
        }
        let p = std::env::temp_dir().join("florm_lint_fail.py");
        // single dash: flake8 rejects the option and lints nothing
        let cfg = LintConfig { python_linter: "flake8".into(), python_args: vec!["-max-line-length=120".into()], ..Default::default() };
        let (d, used) = lint_python(&p, "def f(:\n    pass\n", None, &cfg);
        assert_eq!(used, "syntaxe");
        assert_eq!(d[0].line, 0);
        assert!(d[0].message.starts_with("flake8 a échoué : ") && d[0].message.contains("unrecognized arguments"), "{}", d[0].message);
        // the syntax check still runs after the failure
        assert!(d.iter().any(|d| d.source == "python" && d.severity == Severity::Error));
    }

    #[test]
    fn ignored_codes() {
        let d = |source: &str, code: Option<&str>, message: &str| Diagnostic { line: 0, col: 0, severity: Severity::Warning, message: message.into(), source: source.into(), code: code.map(String::from) };
        let v = |c: &[&str]| c.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let cfg = LintConfig { ignore: vec![("flake8".into(), v(&["E5", " w503 "])), ("pylint".into(), v(&["unused-import"])), ("eslint".into(), v(&["no-console"]))], ..Default::default() };
        let diags = vec![
            d("flake8", Some("E501"), "E501 line too long"),
            d("flake8", Some("W503"), "W503 line break before binary operator"),
            d("flake8", Some("F401"), "F401 'os' imported but unused"),
            // only the codes of its own linter
            d("ruff", Some("E501"), "E501 Line too long"),
            d("pylint", Some("W0611"), "W0611 Unused import os (unused-import)"),
            d("eslint", Some("no-console"), "Unexpected console statement. (no-console)"),
            d("flake8", None, "flake8 a échoué : E5"),
        ];
        let kept: Vec<String> = cfg.filter(diags).into_iter().map(|d| format!("{}:{}", d.source, d.code.unwrap_or_default())).collect();
        assert_eq!(kept, ["flake8:F401", "ruff:E501", "flake8:"]);
    }

    #[test]
    fn flake8_args_for_ruff() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(flake8_to_ruff(&a(&["--max-line-length=120", "--ignore=E203,W503"])), a(&["--line-length=120"]));
        assert_eq!(flake8_to_ruff(&a(&["--max-line-length", "100"])), a(&["--line-length=100"]));
        assert!(flake8_to_ruff(&a(&["--select=E", "--max-line-length=x"])).is_empty());
    }

    #[test]
    fn codes_and_severity() {
        let d = parse_colon_format("x.py:1:1: F401 'os' imported but unused\nx.py:4:12: F821 undefined name 'y'\nx.py:2:80: E501 line too long (90 > 79 characters)\nx.py:3:1: E0602 Undefined variable 'z' (undefined-variable)", "flake8");
        assert_eq!(d.iter().map(|d| d.code.clone().unwrap()).collect::<Vec<_>>(), ["F401", "F821", "E501", "E0602"]);
        assert_eq!(d.iter().map(|d| d.severity).collect::<Vec<_>>(), [Severity::Warning, Severity::Error, Severity::Warning, Severity::Error]);
    }
}

#[cfg(test)]
mod isolation_tests {
    use super::*;

    /// `python -m <module>` runs from the folder of the linted file: a file named like a module must
    /// not run in place of the module (the marker file is written only if it does).
    #[test]
    fn module_runs_do_not_import_the_working_folder() {
        let dir = std::env::temp_dir().join(format!("florm_shadow_{}", std::process::id()));
        let marker = dir.join("marker");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("this.py"), format!("open({:?}, 'w').write('ran')\n", marker)).unwrap();
        let out = module_command("this").current_dir(&dir).stdin(Stdio::null()).output().expect("python runs");
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        assert!(!marker.exists(), "the file of the folder ran in place of the module");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pylint_ignores_the_configuration_of_the_repository() {
        let line = format!("--rcfile={}", null_rcfile());
        assert!(line == "--rcfile=/dev/null" || line == "--rcfile=NUL");
    }
}
