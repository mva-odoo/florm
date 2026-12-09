//! Language Server Protocol client (completion, go to definition, rename): one server process
//! per language family and root folder, JSON-RPC over stdio, read and written on threads.

use ropey::Rope;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

/// A server nobody asked for this long, with no document open on it, is stopped (it restarts when needed).
const IDLE_STOP: Duration = Duration::from_secs(10 * 60);
/// How often the servers are looked at for that.
const IDLE_CHECK: Duration = Duration::from_secs(60);

/// What `[lsp_servers]` of settings.toml says for a language: the command of its server alone
/// (a language Florm knows), or with the extensions of its files (any other language) and its
/// LSP language id when it is not the name of the entry.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
#[cfg_attr(test, derive(serde::Serialize))]
#[serde(untagged)]
pub enum ServerCfg {
    Cmd(String),
    Full {
        cmd: String,
        /// Extensions ("yml"), or whole file names ("Dockerfile").
        #[serde(default)]
        ext: Vec<String>,
        #[serde(default)]
        id: String,
    },
}

impl ServerCfg {
    pub fn cmd(&self) -> &str {
        match self {
            ServerCfg::Cmd(c) | ServerCfg::Full { cmd: c, .. } => c,
        }
    }
}

/// The servers Florm looks for, per language family: the first one installed is used.
const SERVERS: &[(&str, &[(&str, &[&str])])] = &[
    ("typescript", &[("typescript-language-server", &["--stdio"])]),
    ("rust", &[("rust-analyzer", &[])]),
    ("go", &[("gopls", &[])]),
    ("c", &[("clangd", &[])]),
    ("bash", &[("bash-language-server", &["start"])]),
    ("yaml", &[("yaml-language-server", &["--stdio"])]),
    ("css", &[("vscode-css-language-server", &["--stdio"]), ("css-languageserver", &["--stdio"])]),
    ("html", &[("vscode-html-language-server", &["--stdio"]), ("html-languageserver", &["--stdio"])]),
    ("lua", &[("lua-language-server", &[])]),
    ("ruby", &[("ruby-lsp", &[]), ("solargraph", &["stdio"])]),
    ("php", &[("intelephense", &["--stdio"]), ("phpactor", &["language-server"])]),
    ("markdown", &[("marksman", &["server"])]),
    ("toml", &[("taplo", &["lsp", "stdio"])]),
    ("dockerfile", &[("docker-langserver", &["--stdio"])]),
    ("terraform", &[("terraform-ls", &["serve"])]),
    ("java", &[("jdtls", &[])]),
    ("kotlin", &[("kotlin-language-server", &[])]),
    ("swift", &[("sourcekit-lsp", &[])]),
    ("zig", &[("zls", &[])]),
    ("csharp", &[("csharp-ls", &[])]),
    ("haskell", &[("haskell-language-server-wrapper", &["--lsp"])]),
    ("ocaml", &[("ocamllsp", &[])]),
    ("elixir", &[("elixir-ls", &[]), ("lexical", &[])]),
];

/// The families whose missing server is a warning (the usual languages of code); for the others
/// the status bar only says which server to install.
pub fn usually_wanted(family: &str) -> bool {
    matches!(family, "python" | "typescript" | "rust" | "go" | "c")
}

/// The servers to install for `family`, as said in the status bar ("marksman").
pub fn servers_for(family: &str) -> String {
    let names: Vec<&str> = SERVERS.iter().filter(|(f, _)| *f == family).flat_map(|(_, s)| s.iter().map(|(b, _)| *b)).collect();
    names.join(t!(" ou ", " or "))
}

/// A string kept for the whole run (the few languages of the settings), so that families and
/// ids stay `&'static str` like the built-in ones.
fn intern(s: &str) -> &'static str {
    static SEEN: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(x) = seen.iter().find(|x| **x == s) {
        return x;
    }
    let x: &'static str = Box::leak(s.to_string().into_boxed_str());
    seen.push(x);
    x
}

/// Language family (one server each) and LSP language id of a file: a language of the settings
/// first (its extensions), else one Florm knows.
pub fn language_of(path: &Path, cfg: &HashMap<String, ServerCfg>) -> Option<(&'static str, &'static str)> {
    let name = path.file_name()?.to_str()?;
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    for (family, c) in cfg {
        if let ServerCfg::Full { ext: exts, id, .. } = c {
            let matches = exts.iter().map(|e| e.trim().trim_start_matches('.')).any(|e| (!ext.is_empty() && e.eq_ignore_ascii_case(&ext)) || e == name);
            if matches {
                return Some((intern(family), intern(if id.trim().is_empty() { family } else { id.trim() })));
            }
        }
    }
    // the servers the language packs declare
    for (family, _, exts) in crate::packs::servers() {
        if exts.iter().map(|e| e.trim().trim_start_matches('.')).any(|e| (!ext.is_empty() && e.eq_ignore_ascii_case(&ext)) || e == name) {
            let f = intern(&family);
            return Some((f, f));
        }
    }
    known_language(name, &ext)
}

fn known_language(name: &str, ext: &str) -> Option<(&'static str, &'static str)> {
    // files known by their name
    match name {
        "Dockerfile" | "Containerfile" => return Some(("dockerfile", "dockerfile")),
        "Gemfile" | "Rakefile" => return Some(("ruby", "ruby")),
        _ => {}
    }
    Some(match ext {
        "py" | "pyi" => ("python", "python"),
        "js" | "mjs" | "cjs" => ("typescript", "javascript"),
        "jsx" => ("typescript", "javascriptreact"),
        "ts" | "mts" | "cts" => ("typescript", "typescript"),
        "tsx" => ("typescript", "typescriptreact"),
        "rs" => ("rust", "rust"),
        "go" => ("go", "go"),
        "c" | "h" => ("c", "c"),
        "cpp" | "cc" | "cxx" | "hpp" | "hh" | "hxx" => ("c", "cpp"),
        "sh" | "bash" => ("bash", "shellscript"),
        "yml" | "yaml" => ("yaml", "yaml"),
        "css" => ("css", "css"),
        "scss" => ("css", "scss"),
        "less" => ("css", "less"),
        "html" | "htm" => ("html", "html"),
        "lua" => ("lua", "lua"),
        "rb" | "rake" | "gemspec" => ("ruby", "ruby"),
        "php" => ("php", "php"),
        "md" | "markdown" => ("markdown", "markdown"),
        "toml" => ("toml", "toml"),
        "dockerfile" => ("dockerfile", "dockerfile"),
        "tf" | "tfvars" => ("terraform", "terraform"),
        "java" => ("java", "java"),
        "kt" | "kts" => ("kotlin", "kotlin"),
        "swift" => ("swift", "swift"),
        "zig" => ("zig", "zig"),
        "cs" => ("csharp", "csharp"),
        "hs" => ("haskell", "haskell"),
        "ml" | "mli" => ("ocaml", "ocaml"),
        "ex" | "exs" => ("elixir", "elixir"),
        _ => return None,
    })
}

/// Executable in PATH, else in the folders where `go install`, `cargo install` and `pip install
/// --user` put them (often missing from the PATH of a program started from the desktop).
pub fn in_path(name: &str) -> Option<PathBuf> {
    let exts: &[&str] = if cfg!(windows) { &[".exe", ".cmd", ".bat", ""] } else { &[""] };
    let path: Vec<PathBuf> = crate::shell_env::path().map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    path.into_iter().chain(tool_dirs()).find_map(|d| exts.iter().map(|e| d.join(format!("{name}{e}"))).find(|p| p.is_file()))
}

/// `$GOPATH/bin` (`~/go/bin`), `~/.cargo/bin`, `~/.local/bin`.
fn tool_dirs() -> Vec<PathBuf> {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    let mut out = Vec::new();
    match std::env::var_os("GOPATH") {
        Some(g) => out.extend(std::env::split_paths(&g).map(|d| d.join("bin"))),
        None => out.extend(home.as_ref().map(|h| h.join("go").join("bin"))),
    }
    if let Some(h) = &home {
        out.push(h.join(".cargo").join("bin"));
        out.push(h.join(".local").join("bin"));
    }
    // what Florm installed itself (language packs)
    out.extend(crate::packs::bin_dirs());
    out.extend(crate::runtimes::bin_dirs());
    out
}

/// Settings given to the servers. Florm shows the problems of its linters (flake8, ruff…), not
/// the servers' own: they are asked not to compute them (less CPU and memory, no duplicates).
pub fn light_settings() -> Value {
    let off = json!({"enabled": false});
    let analysis = json!({"diagnosticMode": "openFilesOnly", "typeCheckingMode": "off", "autoSearchPaths": true,
        // the inlay hints of basedpyright (pyright has none)
        "inlayHints": {"variableTypes": true, "callArgumentNames": true, "functionReturnTypes": true, "genericTypes": false}});
    // typescript-language-server: the same hints as VS Code's
    let ts_hints = json!({"inlayHints": {
        "includeInlayParameterNameHints": "literals", "includeInlayFunctionParameterTypeHints": true,
        "includeInlayVariableTypeHints": true, "includeInlayVariableTypeHintsWhenTypeMatchesName": false,
        "includeInlayPropertyDeclarationTypeHints": true, "includeInlayFunctionLikeReturnTypeHints": true,
        "includeInlayEnumMemberValueHints": true
    }});
    json!({
        "pylsp": {"plugins": {
            "pycodestyle": off, "pyflakes": off, "mccabe": off, "pylint": off, "flake8": off,
            "pydocstyle": off, "autopep8": off, "yapf": off
        }},
        "python": {"analysis": analysis},
        "basedpyright": {"analysis": analysis},
        "typescript": ts_hints,
        "javascript": ts_hints,
        "gopls": {"hints": {
            "assignVariableTypes": true, "compositeLiteralFields": true, "constantValues": true,
            "functionTypeParameters": true, "parameterNames": true, "rangeVariableTypes": true
        }}
    })
}

/// The value of a section ("python.analysis") of `light_settings`, for `workspace/configuration`.
fn setting(section: &str) -> Value {
    let mut v = light_settings();
    for key in section.split('.').filter(|k| !k.is_empty()) {
        v = v.get(key).cloned().unwrap_or(Value::Null);
    }
    v
}

/// Command line (program, args, extra env) of the server for a family.
pub struct ServerSpec {
    pub name: String,
    pub cmd: Vec<String>,
    pub env: Vec<(String, String)>,
}

/// pylsp installed by Florm in its private tools folder.
pub fn private_pylsp() -> bool {
    crate::lint::tools_dir().join("pylsp").is_dir()
}

pub fn find_server(family: &str, overrides: &HashMap<String, ServerCfg>) -> Option<ServerSpec> {
    if let Some(cmd) = overrides.get(family).map(ServerCfg::cmd).filter(|c| !c.trim().is_empty()) {
        let cmd: Vec<String> = cmd.split_whitespace().map(String::from).collect();
        return Some(ServerSpec { name: cmd[0].clone(), cmd, env: Vec::new() });
    }
    let simple = |bin: &str, args: &[&str]| {
        in_path(bin).map(|p| ServerSpec {
            name: bin.to_string(),
            cmd: std::iter::once(p.display().to_string()).chain(args.iter().map(|s| s.to_string())).collect(),
            env: Vec::new(),
        })
    };
    match family {
        "python" => simple("pyright-langserver", &["--stdio"])
            .or_else(|| simple("basedpyright-langserver", &["--stdio"]))
            .or_else(|| simple("pylsp", &[]))
            .or_else(|| {
                private_pylsp().then(|| ServerSpec {
                    name: "pylsp".into(),
                    cmd: vec![crate::lint::python().into(), "-m".into(), "pylsp".into()],
                    env: vec![("PYTHONPATH".into(), crate::lint::tools_dir().display().to_string())],
                })
            }),
        _ => SERVERS.iter().filter(|(f, _)| *f == family).flat_map(|(_, s)| s.iter()).find_map(|(bin, args)| simple(bin, args)).or_else(|| {
            // a server declared by a language pack
            let (_, cmd, _) = crate::packs::servers().into_iter().find(|(f, _, _)| f == family)?;
            let mut cmd: Vec<String> = cmd.split_whitespace().map(String::from).collect();
            let bin = in_path(&cmd[0])?;
            let name = cmd[0].clone();
            cmd[0] = bin.display().to_string();
            Some(ServerSpec { name, cmd, env: Vec::new() })
        }),
    }
}

// ------------------------------------------------------------------ positions and URIs

pub fn path_to_uri(p: &Path) -> String {
    let s = p.display().to_string().replace('\\', "/");
    let mut out = String::from(if s.starts_with('/') { "file://" } else { "file:///" });
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' | b':' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(b) = u8::from_str_radix(&rest[i + 1..i + 3], 16) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    let s = String::from_utf8(out).ok()?;
    // "/C:/x" on Windows
    let s = if s.len() > 2 && s.as_bytes()[0] == b'/' && s.as_bytes()[2] == b':' { s[1..].to_string() } else { s };
    Some(PathBuf::from(s))
}

/// LSP position (line, UTF-16 column) of a char index.
pub fn to_position(rope: &Rope, ch: usize) -> Value {
    let ch = ch.min(rope.len_chars());
    let line = rope.char_to_line(ch);
    let col: usize = rope.slice(rope.line_to_char(line)..ch).chars().map(char::len_utf16).sum();
    json!({ "line": line, "character": col })
}

/// Char index of an LSP position (clamped to the line).
pub fn from_position(rope: &Rope, pos: &Value) -> usize {
    let line = (pos["line"].as_u64().unwrap_or(0) as usize).min(rope.len_lines().saturating_sub(1));
    let mut left = pos["character"].as_u64().unwrap_or(0) as usize;
    let start = rope.line_to_char(line);
    let mut idx = start;
    for c in rope.line(line).chars() {
        if left == 0 || c == '\n' {
            break;
        }
        left = left.saturating_sub(c.len_utf16());
        idx += 1;
    }
    idx
}

// ------------------------------------------------------------------ client

/// Message from a server, for the UI thread.
pub enum Incoming {
    Response { id: i64, result: Result<Value, String> },
    /// The server asks for a workspace edit to be made (after a command of a code action).
    ApplyEdit(Value),
    /// The problems of a file, as the server sees them (LSP diagnostics, positions in UTF-16).
    Diagnostics { uri: String, items: Vec<Value> },
    Exited(String),
}

/// A message for the server: ready, or written on the writer thread (a whole text turned into
/// JSON there rather than on the UI thread).
enum Out {
    Ready(String),
    Lazy(Box<dyn FnOnce() -> String + Send>),
}

impl From<String> for Out {
    fn from(s: String) -> Self {
        Out::Ready(s)
    }
}

pub struct Client {
    pub family: String,
    pub root: PathBuf,
    pub name: String,
    pub ready: bool,
    out: Sender<Out>,
    next_id: i64,
    /// Messages waiting for the end of `initialize`.
    queue: Vec<String>,
    init_id: i64,
    /// Document uid -> (version sent, file).
    pub opened: HashMap<u64, (u64, PathBuf)>,
    /// The server gives inlay hints (its capabilities, read at the end of `initialize`).
    pub inlay_hints: bool,
    /// The server changes the imports when a file is renamed (workspace/willRenameFiles).
    pub will_rename: bool,
    /// The names of its semantic token types and modifiers (none: it gives no semantic tokens).
    pub semantic_legend: Option<(Vec<String>, Vec<String>)>,
    /// It gives code lenses (Some), and completes them afterwards (true: codeLens/resolve).
    pub code_lens: Option<bool>,
    /// Last request or change sent to it.
    used: Instant,
    child: Child,
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.out.send(json!({"jsonrpc": "2.0", "method": "exit"}).to_string().into());
        let _ = self.child.kill();
    }
}

impl Client {
    fn spawn(idx: usize, family: &str, root: &Path, spec: ServerSpec, events: Sender<(usize, Incoming)>, repaint: impl Fn() + Send + 'static + Clone) -> Result<Client, String> {
        let mut cmd = crate::os::command(&spec.cmd[0]);
        cmd.args(&spec.cmd[1..])
            .envs(spec.env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = cmd.spawn().map_err(|e| format!("{} : {e}", spec.name))?;
        let mut stdin = child.stdin.take().ok_or("stdin")?;
        let stdout = child.stdout.take().ok_or("stdout")?;
        let (out, out_rx) = channel::<Out>();
        crate::os::spawn_named("lsp-read", move || {
            for msg in out_rx {
                let msg = match msg {
                    Out::Ready(s) => s,
                    Out::Lazy(f) => f(),
                };
                let frame = format!("Content-Length: {}\r\n\r\n{msg}", msg.len());
                if stdin.write_all(frame.as_bytes()).and_then(|_| stdin.flush()).is_err() {
                    break;
                }
            }
        });
        let reply = out.clone();
        let name = spec.name.clone();
        crate::os::spawn_named("lsp-err", move || {
            let mut r = BufReader::new(stdout);
            loop {
                let Some(msg) = read_message(&mut r) else { break };
                let Ok(v) = serde_json::from_str::<Value>(&msg) else { continue };
                match (v.get("id"), v.get("method")) {
                    // request from the server: answer so that it does not wait
                    (Some(id), Some(m)) => {
                        let result = match m.as_str().unwrap_or("") {
                            "workspace/configuration" => {
                                let items = v["params"]["items"].as_array().cloned().unwrap_or_default();
                                Value::Array(items.iter().map(|it| setting(it["section"].as_str().unwrap_or(""))).collect())
                            }
                            "workspace/workspaceFolders" => Value::Null,
                            "workspace/applyEdit" => {
                                let _ = events.send((idx, Incoming::ApplyEdit(v["params"]["edit"].clone())));
                                repaint();
                                json!({"applied": true})
                            }
                            _ => Value::Null,
                        };
                        let _ = reply.send(json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string().into());
                    }
                    (Some(id), None) => {
                        let id = id.as_i64().unwrap_or(-1);
                        let result = match v.get("error") {
                            Some(e) => Err(e["message"].as_str().unwrap_or(t!("erreur du serveur", "server error")).to_string()),
                            None => Ok(v.get("result").cloned().unwrap_or(Value::Null)),
                        };
                        let _ = events.send((idx, Incoming::Response { id, result }));
                        repaint();
                    }
                    (None, Some(m)) if m == "textDocument/publishDiagnostics" => {
                        let uri = v["params"]["uri"].as_str().unwrap_or("").to_string();
                        let items = v["params"]["diagnostics"].as_array().cloned().unwrap_or_default();
                        let _ = events.send((idx, Incoming::Diagnostics { uri, items }));
                        repaint();
                    }
                    _ => {}
                }
            }
            let _ = events.send((idx, Incoming::Exited(name)));
            repaint();
        });
        let mut c = Client {
            family: family.to_string(),
            root: root.to_path_buf(),
            name: spec.name,
            ready: false,
            out,
            next_id: 1,
            queue: Vec::new(),
            init_id: 0,
            opened: HashMap::new(),
            inlay_hints: false,
            will_rename: false,
            semantic_legend: None,
            code_lens: None,
            used: Instant::now(),
            child,
        };
        let root_uri = path_to_uri(root);
        let params = json!({
            "processId": std::process::id(),
            "rootUri": root_uri,
            "rootPath": root.display().to_string(),
            "workspaceFolders": [{ "uri": root_uri, "name": root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default() }],
            "clientInfo": { "name": "florm" },
            "capabilities": {
                "general": { "positionEncodings": ["utf-16"] },
                "workspace": { "workspaceEdit": { "documentChanges": true }, "configuration": true, "workspaceFolders": true, "applyEdit": true, "executeCommand": {},
                    "fileOperations": { "willRename": true, "didRename": true } },
                "textDocument": {
                    "synchronization": { "didSave": true },
                    "publishDiagnostics": { "relatedInformation": false },
                    "formatting": {},
                    "completion": {
                        "completionItem": { "snippetSupport": true, "documentationFormat": ["plaintext"], "insertReplaceSupport": false },
                        "contextSupport": true
                    },
                    "definition": { "linkSupport": true },
                    "signatureHelp": { "signatureInformation": { "documentationFormat": ["plaintext"], "parameterInformation": { "labelOffsetSupport": true }, "activeParameterSupport": true } },
                    "rename": { "prepareSupport": false },
                    "inlayHint": { "dynamicRegistration": false },
                    "callHierarchy": { "dynamicRegistration": false },
                    "codeLens": { "dynamicRegistration": false },
                    "semanticTokens": {
                        "requests": { "full": true },
                        "tokenTypes": ["namespace", "type", "class", "enum", "interface", "struct", "typeParameter", "parameter", "variable", "property", "enumMember", "event", "function", "method", "macro", "keyword", "modifier", "comment", "string", "number", "regexp", "operator", "decorator", "selfParameter", "clsParameter", "module"],
                        "tokenModifiers": ["declaration", "definition", "readonly", "static", "deprecated", "abstract", "async", "modification", "documentation", "defaultLibrary"],
                        "formats": ["relative"]
                    },
                    "codeAction": {
                        "codeActionLiteralSupport": { "codeActionKind": { "valueSet": ["", "quickfix", "refactor", "refactor.extract", "refactor.inline", "refactor.rewrite", "source", "source.organizeImports", "source.fixAll"] } },
                        "resolveSupport": { "properties": ["edit"] },
                        "dataSupport": true,
                        "isPreferredSupport": true
                    }
                }
            }
        });
        c.init_id = c.send_now("initialize", params);
        Ok(c)
    }

    fn send_now(&mut self, method: &str, params: Value) -> i64 {
        let id = self.next_id;
        self.next_id += 1;
        let _ = self.out.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string().into());
        id
    }

    /// Sends a request (queued until the server is initialized); returns its id.
    pub fn request(&mut self, method: &str, params: Value) -> i64 {
        let id = self.next_id;
        self.next_id += 1;
        let msg = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string();
        if self.ready {
            let _ = self.out.send(msg.into());
        } else {
            self.queue.push(msg);
        }
        id
    }

    pub fn notify(&mut self, method: &str, params: Value) {
        let msg = json!({"jsonrpc": "2.0", "method": method, "params": params}).to_string();
        if self.ready {
            let _ = self.out.send(msg.into());
        } else {
            self.queue.push(msg);
        }
    }

    /// Opens or updates a document on the server (whole text, turned into JSON on the writer
    /// thread: a copy of the rope costs nothing).
    pub fn sync(&mut self, uid: u64, path: &Path, language: &str, version: u64, rope: &Rope) {
        let open = match self.opened.get(&uid).map(|o| o.0) {
            Some(v) if v == version => return,
            Some(_) => false,
            None => true,
        };
        let (uri, language, rope) = (path_to_uri(path), language.to_string(), rope.clone());
        let build = move || {
            let text = rope.to_string();
            let msg = if open {
                json!({"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": { "textDocument": { "uri": uri, "languageId": language, "version": version, "text": text } }})
            } else {
                json!({"jsonrpc": "2.0", "method": "textDocument/didChange", "params": { "textDocument": { "uri": uri, "version": version }, "contentChanges": [{ "text": text }] }})
            };
            msg.to_string()
        };
        if self.ready {
            let _ = self.out.send(Out::Lazy(Box::new(build)));
        } else {
            self.queue.push(build());
        }
        self.opened.insert(uid, (version, path.to_path_buf()));
    }

    /// Tells the server that the documents not in `alive` were closed.
    pub fn close_missing(&mut self, alive: &HashSet<u64>) {
        let gone: Vec<u64> = self.opened.keys().filter(|u| !alive.contains(u)).copied().collect();
        for uid in gone {
            if let Some((_, path)) = self.opened.remove(&uid) {
                self.notify("textDocument/didClose", json!({ "textDocument": { "uri": path_to_uri(&path) } }));
            }
        }
    }
}

pub(crate) fn read_message(r: &mut impl BufRead) -> Option<String> {
    let mut len = None;
    loop {
        let mut line = String::new();
        if r.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let t = line.trim_end();
        if t.is_empty() {
            break;
        }
        if let Some(v) = t.to_ascii_lowercase().strip_prefix("content-length:") {
            len = v.trim().parse::<usize>().ok();
        }
    }
    let mut buf = vec![0; len?];
    r.read_exact(&mut buf).ok()?;
    String::from_utf8(buf).ok()
}

/// All the servers of the session.
pub struct Manager {
    pub clients: Vec<Option<Client>>,
    events_tx: Sender<(usize, Incoming)>,
    events: Receiver<(usize, Incoming)>,
    /// (family, root) whose server is missing or crashed: not retried until `reset`.
    pub failed: HashSet<(String, PathBuf)>,
    /// When the idle servers were last looked at.
    checked: Instant,
}

impl Default for Manager {
    fn default() -> Self {
        let (events_tx, events) = channel();
        Manager { clients: Vec::new(), events_tx, events, failed: HashSet::new(), checked: Instant::now() }
    }
}

impl Manager {
    /// Index of the running server for (family, root), started if needed. Err: why there is none.
    pub fn ensure(&mut self, family: &str, root: &Path, overrides: &HashMap<String, ServerCfg>, ctx: &eframe::egui::Context) -> Result<usize, String> {
        if let Some(i) = self.clients.iter().position(|c| c.as_ref().is_some_and(|c| c.family == family && c.root == root)) {
            return Ok(i);
        }
        let key = (family.to_string(), root.to_path_buf());
        if self.failed.contains(&key) {
            return Err(String::new());
        }
        let Some(spec) = find_server(family, overrides) else {
            self.failed.insert(key);
            let to_install = servers_for(family);
            return Err(if to_install.is_empty() {
                tf!("aucun serveur de langage pour {family}", "no language server for {family}")
            } else {
                tf!("{family} : installer {to_install}", "{family}: install {to_install}")
            });
        };
        let idx = self.clients.len();
        let ctx = ctx.clone();
        match Client::spawn(idx, family, root, spec, self.events_tx.clone(), move || ctx.request_repaint()) {
            Ok(c) => {
                self.clients.push(Some(c));
                Ok(idx)
            }
            Err(e) => {
                self.failed.insert(key);
                Err(e)
            }
        }
    }

    pub fn client(&mut self, i: usize) -> Option<&mut Client> {
        let c = self.clients.get_mut(i)?.as_mut()?;
        c.used = Instant::now();
        Some(c)
    }

    /// Stops the servers unused for `IDLE_STOP` and with no document open: they use memory for
    /// nothing. The slot stays (the indexes of the others do not move); `ensure` starts it again.
    fn stop_idle(&mut self) {
        if self.checked.elapsed() < IDLE_CHECK {
            return;
        }
        self.checked = Instant::now();
        for slot in self.clients.iter_mut() {
            if slot.as_ref().is_some_and(|c| c.opened.is_empty() && c.used.elapsed() >= IDLE_STOP) {
                *slot = None;
            }
        }
    }

    /// Responses received since the last call (the end of `initialize` is handled here).
    pub fn poll(&mut self) -> Vec<(usize, Incoming)> {
        self.stop_idle();
        let mut out = Vec::new();
        while let Ok((i, msg)) = self.events.try_recv() {
            match &msg {
                Incoming::Response { id, result } => {
                    if let Some(c) = self.clients.get_mut(i).and_then(|c| c.as_mut()) {
                        if *id == c.init_id {
                            c.ready = true;
                            let caps = result.as_ref().map(|r| &r["capabilities"]);
                            c.inlay_hints = caps.is_ok_and(|c| c["inlayHintProvider"].is_object() || c["inlayHintProvider"].as_bool() == Some(true));
                            c.will_rename = caps.is_ok_and(|c| c["workspace"]["fileOperations"]["willRename"].is_object());
                            c.code_lens = caps.as_ref().ok().map(|c| &c["codeLensProvider"]).filter(|l| l.is_object()).map(|l| l["resolveProvider"].as_bool().unwrap_or(false));
                            c.semantic_legend = caps.ok().map(|c| &c["semanticTokensProvider"]).filter(|s| s.is_object() && !s["full"].is_null() && s["full"] != json!(false)).map(|s| {
                                let names = |k: &str| s["legend"][k].as_array().map(|a| a.iter().filter_map(|t| t.as_str().map(String::from)).collect()).unwrap_or_default();
                                (names("tokenTypes"), names("tokenModifiers"))
                            });
                            let _ = c.out.send(json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}).to_string().into());
                            let settings = json!({"jsonrpc": "2.0", "method": "workspace/didChangeConfiguration", "params": {"settings": light_settings()}});
                            let _ = c.out.send(settings.to_string().into());
                            for m in std::mem::take(&mut c.queue) {
                                let _ = c.out.send(m.into());
                            }
                            continue;
                        }
                    }
                }
                Incoming::ApplyEdit(_) | Incoming::Diagnostics { .. } => {}
                Incoming::Exited(_) => {
                    if let Some(c) = self.clients.get_mut(i).and_then(|c| c.take()) {
                        self.failed.insert((c.family.clone(), c.root.clone()));
                    }
                }
            }
            out.push((i, msg));
        }
        out
    }

    /// Forget the failures (after installing a server, or changing the settings).
    pub fn reset(&mut self) {
        self.failed.clear();
        self.clients.clear();
    }
}

// ------------------------------------------------------------------ results

#[derive(Clone, Debug)]
pub struct CompletionItem {
    pub label: String,
    pub detail: String,
    pub kind: u64,
    pub filter: String,
    pub sort: String,
    pub insert: String,
    /// Range replaced (from the server), else the word before the cursor.
    pub range: Option<Value>,
    /// Body of a Florm template, expanded when accepted (variables, indentation, `$0`).
    pub template: Option<String>,
}

impl CompletionItem {
    pub fn icon(&self) -> &'static str {
        match self.kind {
            2 | 3 | 4 => "ƒ",
            5 | 10 => "·",
            6 => "x",
            7 | 8 | 22 => "C",
            9 => "M",
            14 => "k",
            21 => "π",
            15 => "»",
            _ => "·",
        }
    }
}

/// Items of a completion response; the bool says the list is incomplete (ask again while typing).
pub fn parse_completion(v: &Value) -> (Vec<CompletionItem>, bool) {
    let (items, incomplete) = match v {
        Value::Array(a) => (a.clone(), false),
        Value::Object(_) => (v["items"].as_array().cloned().unwrap_or_default(), v["isIncomplete"].as_bool().unwrap_or(false)),
        _ => (Vec::new(), false),
    };
    let items = items
        .iter()
        .map(|it| {
            let label = it["label"].as_str().unwrap_or("").to_string();
            let (insert, range) = match &it["textEdit"] {
                Value::Object(te) => (
                    te.get("newText").and_then(|t| t.as_str()).unwrap_or(&label).to_string(),
                    te.get("range").or_else(|| te.get("replace")).cloned(),
                ),
                _ => (it["insertText"].as_str().unwrap_or(&label).to_string(), None),
            };
            CompletionItem {
                detail: it["detail"].as_str().unwrap_or("").to_string(),
                kind: it["kind"].as_u64().unwrap_or(0),
                filter: it["filterText"].as_str().unwrap_or(&label).to_string(),
                sort: it["sortText"].as_str().unwrap_or(&label).to_string(),
                // a snippet (insertTextFormat 2: the call with its arguments to fill): Tab goes from one to the next
                template: (it["insertTextFormat"].as_u64() == Some(2) && insert.contains('$')).then(|| insert.clone()),
                insert,
                range,
                label,
            }
        })
        .collect();
    (items, incomplete)
}

/// First location of a definition response: (file, LSP position).
pub fn parse_location(v: &Value) -> Option<(PathBuf, Value)> {
    let first = match v {
        Value::Array(a) => a.first()?.clone(),
        Value::Object(_) => v.clone(),
        _ => return None,
    };
    let uri = first.get("uri").or_else(|| first.get("targetUri"))?.as_str()?;
    let range = first.get("targetSelectionRange").or_else(|| first.get("range"))?;
    Some((uri_to_path(uri)?, range["start"].clone()))
}

/// Every location of a list (references): (path, start position).
pub fn parse_locations(v: &Value) -> Vec<(PathBuf, Value)> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|l| {
                    let uri = l.get("uri").or_else(|| l.get("targetUri"))?.as_str()?;
                    let range = l.get("targetSelectionRange").or_else(|| l.get("range"))?;
                    Some((uri_to_path(uri)?, range["start"].clone()))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The calls of a callHierarchy/incomingCalls (`from`) or outgoingCalls (`to`) answer: (the
/// function's name, its file, the line of the call (incoming) or of the function (outgoing)).
pub fn parse_calls(v: &Value, incoming: bool) -> Vec<(String, PathBuf, usize)> {
    let key = if incoming { "from" } else { "to" };
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|c| {
                    let item = &c[key];
                    let path = uri_to_path(item["uri"].as_str()?)?;
                    // incoming: where it is called from (the first call), else where the function is
                    let line = if incoming { c["fromRanges"][0]["start"]["line"].as_u64() } else { None }.or_else(|| item["selectionRange"]["start"]["line"].as_u64())?;
                    let name = match item["detail"].as_str().filter(|d| !d.is_empty()) {
                        Some(d) => format!("{} — {d}", item["name"].as_str().unwrap_or("")),
                        None => item["name"].as_str().unwrap_or("").to_string(),
                    };
                    Some((name, path, line as usize))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// A code lens: (char position of its line, its range as the server gave it, its command if it has
/// one yet: title and the command itself).
pub fn parse_code_lenses(rope: &Rope, v: &Value) -> Vec<(usize, Value, Option<(String, Value)>)> {
    let mut out: Vec<(usize, Value, Option<(String, Value)>)> = v
        .as_array()
        .map(|a| a.as_slice())
        .unwrap_or_default()
        .iter()
        .map(|l| (from_position(rope, &l["range"]["start"]), l.clone(), lens_command(l)))
        .collect();
    out.sort_by_key(|l| l.0);
    out
}

/// The title and command of a code lens (None: to resolve, or without a title).
pub fn lens_command(l: &Value) -> Option<(String, Value)> {
    let c = l.get("command").filter(|c| c.is_object())?;
    let title = c["title"].as_str().map(|t| t.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|t| !t.is_empty())?;
    Some((title, c.clone()))
}

/// Text of a hover answer (markdown, plain text or the older "marked strings"), without the
/// code fences.
pub fn parse_hover(v: &Value) -> String {
    fn text(c: &Value) -> String {
        match c {
            Value::String(s) => s.clone(),
            Value::Array(a) => a.iter().map(text).filter(|t| !t.trim().is_empty()).collect::<Vec<_>>().join("\n\n"),
            Value::Object(o) => o.get("value").and_then(Value::as_str).unwrap_or("").to_string(),
            _ => String::new(),
        }
    }
    let raw = text(&v["contents"]);
    raw.lines().filter(|l| !l.trim_start().starts_with("```")).collect::<Vec<_>>().join("\n").trim().to_string()
}

/// The inlay hints of a textDocument/inlayHint answer: (char position, text), sorted, the text with
/// the spaces the server asks for around it (`paddingLeft` / `paddingRight`).
pub fn parse_inlay_hints(rope: &Rope, v: &Value) -> Vec<(usize, String)> {
    let mut out: Vec<(usize, String)> = v
        .as_array()
        .map(|a| a.as_slice())
        .unwrap_or_default()
        .iter()
        .filter_map(|h| {
            let label = match &h["label"] {
                Value::String(s) => s.clone(),
                Value::Array(parts) => parts.iter().filter_map(|p| p["value"].as_str()).collect(),
                _ => return None,
            };
            // one line: a hint never breaks the row it is in
            let label = label.split_whitespace().collect::<Vec<_>>().join(" ");
            if label.is_empty() {
                return None;
            }
            let pad = |k: &str| if h[k].as_bool().unwrap_or(false) { " " } else { "" };
            Some((from_position(rope, &h["position"]), format!("{}{label}{}", pad("paddingLeft"), pad("paddingRight"))))
        })
        .collect();
    out.sort_by_key(|h| h.0);
    out
}

/// The kinds of semantic tokens Florm colors (the others keep the color of the syntax): what
/// `Highlighting::semantic_color` gives a color to.
pub const SEMANTIC_KINDS: usize = 9;

/// The kind (index < SEMANTIC_KINDS) of a token type and its modifiers, None: left to the syntax.
pub fn semantic_kind(kind: &str, modifiers: &[&str]) -> Option<u8> {
    let readonly = modifiers.contains(&"readonly");
    Some(match kind {
        "parameter" | "clsParameter" => 0,
        "property" => {
            if readonly && modifiers.contains(&"static") {
                5
            } else {
                1
            }
        }
        "function" | "method" => 2,
        "class" | "type" | "struct" | "enum" | "interface" | "typeParameter" | "builtinType" => 3,
        "namespace" | "module" => 4,
        "enumMember" => 5,
        "variable" if readonly => 5,
        "macro" => 6,
        "decorator" => 7,
        "selfParameter" | "selfKeyword" => 8,
        _ => return None,
    })
}

/// A textDocument/semanticTokens/full answer: (start char, end char, kind) sorted, those Florm colors.
pub fn parse_semantic_tokens(rope: &Rope, v: &Value, legend: &(Vec<String>, Vec<String>)) -> Vec<(usize, usize, u8)> {
    let Some(data) = v["data"].as_array() else { return Vec::new() };
    let nums: Vec<u64> = data.iter().filter_map(Value::as_u64).collect();
    let (mut line, mut col) = (0usize, 0usize);
    let mut out = Vec::with_capacity(nums.len() / 5);
    // the kind of each (type, modifiers), worked out once
    let mut kinds: HashMap<(usize, u64), Option<u8>> = HashMap::new();
    // UTF-16 columns to chars: a cursor walks each line once, its tokens come in order
    // (from the start of the line for each token, a long line took quadratic time)
    let mut cur: Option<(usize, usize, usize, std::iter::Peekable<ropey::iter::Chars>)> = None; // (line, utf16, char, rest)
    for t in nums.chunks_exact(5) {
        let (dl, dc, len, ty, mods) = (t[0] as usize, t[1] as usize, t[2] as usize, t[3] as usize, t[4]);
        if dl > 0 {
            line += dl;
            col = dc;
        } else {
            col += dc;
        }
        let kind = *kinds.entry((ty, mods)).or_insert_with(|| {
            let name = legend.0.get(ty)?;
            let m: Vec<&str> = legend.1.iter().enumerate().filter(|(k, _)| mods & (1 << k) != 0).map(|(_, n)| n.as_str()).collect();
            semantic_kind(name, &m)
        });
        let Some(kind) = kind else { continue };
        if line >= rope.len_lines() {
            break;
        }
        let c = match &mut cur {
            Some(c) if c.0 == line && c.1 <= col => c,
            _ => {
                let start = rope.line_to_char(line);
                cur.insert((line, 0, start, rope.chars_at(start).peekable()))
            }
        };
        // clamped to the line, as `from_position`
        let mut walk = |to: usize| {
            while c.1 < to {
                match c.3.peek() {
                    Some(&ch) if ch != '\n' => {
                        c.1 += ch.len_utf16();
                        c.2 += 1;
                        c.3.next();
                    }
                    _ => break,
                }
            }
            c.2
        };
        let a = walk(col);
        let b = walk(col + len);
        if b > a {
            out.push((a, b, kind));
        }
    }
    out.sort_by_key(|t| t.0);
    out
}

/// A signature of a signatureHelp answer: its label ("f(a: int, b: str) -> None"), the char range
/// of the parameter being typed in it, and its documentation. None when there is none.
pub fn parse_signature(v: &Value) -> Option<(String, Option<(usize, usize)>, String)> {
    let sigs = v["signatures"].as_array().filter(|a| !a.is_empty())?;
    let k = v["activeSignature"].as_u64().unwrap_or(0) as usize;
    let sig = sigs.get(k).unwrap_or(&sigs[0]);
    let label = sig["label"].as_str()?.to_string();
    let active = sig["activeParameter"].as_u64().or_else(|| v["activeParameter"].as_u64()).unwrap_or(0) as usize;
    let range = sig["parameters"].as_array().and_then(|ps| ps.get(active)).and_then(|p| match &p["label"] {
        Value::String(s) => label.find(s.as_str()).map(|b| {
            let a = label[..b].chars().count();
            (a, a + s.chars().count())
        }),
        Value::Array(a) => Some((a.first()?.as_u64()? as usize, a.get(1)?.as_u64()? as usize)),
        _ => None,
    });
    let doc = |d: &Value| match d {
        Value::String(s) => s.clone(),
        Value::Object(o) => o.get("value").and_then(Value::as_str).unwrap_or("").to_string(),
        _ => String::new(),
    };
    let pdoc = sig["parameters"].as_array().and_then(|ps| ps.get(active)).map(|p| doc(&p["documentation"])).unwrap_or_default();
    let text = if pdoc.trim().is_empty() { doc(&sig["documentation"]) } else { pdoc };
    Some((label, range, text.trim().to_string()))
}

/// Text edits of a workspace edit, per file: (path, [(range, new text)]).
pub fn parse_workspace_edit(v: &Value) -> Vec<(PathBuf, Vec<(Value, String)>)> {
    let mut out: Vec<(PathBuf, Vec<(Value, String)>)> = Vec::new();
    let mut add = |uri: &str, edits: &Value| {
        let Some(p) = uri_to_path(uri) else { return };
        let list: Vec<(Value, String)> = edits
            .as_array()
            .map(|a| a.iter().map(|e| (e["range"].clone(), e["newText"].as_str().unwrap_or("").to_string())).collect())
            .unwrap_or_default();
        match out.iter_mut().find(|(q, _)| *q == p) {
            Some((_, l)) => l.extend(list),
            None => out.push((p, list)),
        }
    };
    if let Some(changes) = v["changes"].as_object() {
        for (uri, edits) in changes {
            add(uri, edits);
        }
    }
    if let Some(dc) = v["documentChanges"].as_array() {
        for d in dc {
            if let Some(uri) = d["textDocument"]["uri"].as_str() {
                add(uri, &d["edits"]);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {

    #[test]
    fn calls_of_a_hierarchy() {
        let v = json!([{"from": {"name": "caller", "detail": "mod.py", "uri": "file:///p/a.py", "selectionRange": {"start": {"line": 3, "character": 4}}},
                        "fromRanges": [{"start": {"line": 9, "character": 8}}]}]);
        assert_eq!(parse_calls(&v, true), vec![("caller — mod.py".to_string(), PathBuf::from("/p/a.py"), 9)]);
        let v = json!([{"to": {"name": "callee", "uri": "file:///p/b.py", "selectionRange": {"start": {"line": 1, "character": 0}}}, "fromRanges": []}]);
        assert_eq!(parse_calls(&v, false), vec![("callee".to_string(), PathBuf::from("/p/b.py"), 1)]);
    }

    #[test]
    fn semantic_tokens_decoded() {
        let rope = Rope::from_str("def f(self, x):\n    return é.y\n");
        let legend = (vec!["function".into(), "parameter".into(), "selfParameter".into(), "variable".into(), "property".into()], vec!["readonly".into()]);
        // f (function), self (selfParameter), x (parameter), next line: é (variable, ignored), y (property)
        let v = json!({"data": [0, 4, 1, 0, 0, 0, 2, 4, 2, 0, 0, 6, 1, 1, 0, 1, 11, 1, 3, 0, 0, 2, 1, 4, 0]});
        assert_eq!(parse_semantic_tokens(&rope, &v, &legend), vec![(4, 5, 2), (6, 10, 8), (12, 13, 0), (29, 30, 1)]);
        // a readonly variable: a constant
        let v = json!({"data": [1, 11, 1, 3, 1]});
        assert_eq!(parse_semantic_tokens(&rope, &v, &legend), vec![(27, 28, 5)]);
    }

    #[test]
    fn semantic_tokens_decoded_as_position_by_position() {
        // accents, a char of two UTF-16 units, tokens past the end of their line, several lines
        let rope = Rope::from_str("é😀 ab cd\n\n x😀y z\r\nlast line here\n");
        let legend = (vec!["function".into()], vec![]);
        let mut data = Vec::new();
        let mut want = Vec::new();
        let (mut line, mut col) = (0u64, 0u64);
        for (l, c, len) in [(0u64, 0u64, 1u64), (0, 1, 2), (0, 4, 2), (0, 7, 9), (2, 1, 1), (2, 2, 2), (2, 4, 1), (2, 6, 4), (3, 5, 4), (3, 10, 40)] {
            data.extend([l - line, if l == line { c - col } else { c }, len, 0, 0]);
            (line, col) = (l, c);
            let a = from_position(&rope, &json!({"line": l, "character": c}));
            let b = from_position(&rope, &json!({"line": l, "character": c + len}));
            if b > a {
                want.push((a, b, 2));
            }
        }
        assert_eq!(parse_semantic_tokens(&rope, &json!({ "data": data }), &legend), want);
    }

    #[test]
    fn inlay_hints_with_their_padding() {
        let rope = Rope::from_str("let x = f(1);\nlet é = 2;\n");
        let v: Value = serde_json::from_str(r#"[
            {"position": {"line": 1, "character": 5}, "label": ": i32", "kind": 1},
            {"position": {"line": 0, "character": 10}, "label": [{"value": "a"}, {"value": ":"}], "paddingRight": true, "kind": 2},
            {"position": {"line": 0, "character": 5}, "label": ": u8"},
            {"position": {"line": 0, "character": 1}, "label": "  "}
        ]"#).unwrap();
        assert_eq!(parse_inlay_hints(&rope, &v), vec![(5, ": u8".to_string()), (10, "a: ".to_string()), (19, ": i32".to_string())]);
        assert!(parse_inlay_hints(&rope, &Value::Null).is_empty());
    }

    #[test]
    fn the_signature_being_typed() {
        let v: Value = serde_json::from_str(r#"{"signatures":[{"label":"f(a: int, b: str)","parameters":[{"label":"a: int"},{"label":[10,16]}]}],"activeParameter":1}"#).unwrap();
        let (label, range, _) = parse_signature(&v).unwrap();
        assert_eq!((label.as_str(), range), ("f(a: int, b: str)", Some((10, 16))));
        let v: Value = serde_json::from_str(r#"{"signatures":[{"label":"g(x, y)","parameters":[{"label":"x"},{"label":"y"}],"activeParameter":0}]}"#).unwrap();
        assert_eq!(parse_signature(&v).unwrap().1, Some((2, 3)));
        assert!(parse_signature(&serde_json::json!({"signatures": []})).is_none());
    }

    use super::*;

    /// The languages Florm knows, and those of `[lsp_servers]` (a command alone, or with the
    /// extensions of their files).
    #[test]
    fn languages_known_and_from_the_settings() {
        let none = HashMap::new();
        let of = |p: &str, cfg: &HashMap<String, ServerCfg>| language_of(Path::new(p), cfg);
        assert_eq!(of("a/x.py", &none), Some(("python", "python")));
        assert_eq!(of("deploy.yml", &none), Some(("yaml", "yaml")));
        assert_eq!(of("s.scss", &none), Some(("css", "scss")));
        assert_eq!(of("run.sh", &none), Some(("bash", "shellscript")));
        assert_eq!(of("app/Dockerfile", &none), Some(("dockerfile", "dockerfile")));
        assert_eq!(of("notes.nim", &none), None);
        let settings: crate::config::Settings = toml::from_str(
            "[lsp_servers]\npython = \"pylsp\"\nnim = { cmd = \"nimlangserver\", ext = [\"nim\", \".nims\"] }\njustfile = { cmd = \"just-lsp\", ext = [\"justfile\"], id = \"just\" }\n",
        )
        .unwrap();
        let cfg = &settings.lsp_servers;
        assert_eq!(cfg["python"].cmd(), "pylsp");
        assert_eq!(of("notes.nim", cfg), Some(("nim", "nim")));
        assert_eq!(of("build.nims", cfg), Some(("nim", "nim")));
        assert_eq!(of("x/justfile", cfg), Some(("justfile", "just")));
        // the command of a known language is changed, its files stay its own
        assert_eq!(of("a/x.py", cfg), Some(("python", "python")));
        assert_eq!(find_server("nim", cfg).unwrap().cmd, ["nimlangserver"]);
        assert!(servers_for("markdown").contains("marksman") && servers_for("nim").is_empty());
        assert!(usually_wanted("rust") && !usually_wanted("markdown"));
    }

    #[test]
    fn hover_and_references_answers() {
        let md = serde_json::json!({ "contents": { "kind": "markdown", "value": "```python\ndef f(a: int) -> str\n```\nDoes things." } });
        assert_eq!(parse_hover(&md), "def f(a: int) -> str\nDoes things.");
        let old = serde_json::json!({ "contents": [{ "language": "python", "value": "x: int" }, "doc"] });
        assert_eq!(parse_hover(&old), "x: int\n\ndoc");
        assert_eq!(parse_hover(&serde_json::json!(null)), "");
        let refs = serde_json::json!([
            { "uri": "file:///a/b.py", "range": { "start": { "line": 3, "character": 4 }, "end": { "line": 3, "character": 7 } } },
            { "uri": "file:///a/c.py", "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 1 } } }
        ]);
        let l = parse_locations(&refs);
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].1["line"], 3);
    }

    #[test]
    fn positions_are_utf16() {
        let rope = Rope::from_str("é😀x\nab\n");
        // 😀 is 2 UTF-16 units: "x" is at column 3
        assert_eq!(to_position(&rope, 2), json!({"line": 0, "character": 3}));
        assert_eq!(from_position(&rope, &json!({"line": 0, "character": 3})), 2);
        assert_eq!(from_position(&rope, &json!({"line": 1, "character": 1})), 5);
        assert_eq!(from_position(&rope, &json!({"line": 1, "character": 99})), 6);
    }

    #[test]
    fn uris() {
        let p = Path::new("/home/a b/é.py");
        let u = path_to_uri(p);
        assert_eq!(u, "file:///home/a%20b/%C3%A9.py");
        assert_eq!(uri_to_path(&u).unwrap(), p);
    }

    #[test]
    fn parse_results() {
        let (items, inc) = parse_completion(&json!({"isIncomplete": true, "items": [
            {"label": "append", "kind": 2, "detail": "list.append"},
            {"label": "x", "textEdit": {"newText": "xyz", "range": {"start": {"line": 0, "character": 1}, "end": {"line": 0, "character": 2}}}}
        ]}));
        assert!(inc);
        assert_eq!((items[0].insert.as_str(), items[0].icon()), ("append", "ƒ"));
        assert_eq!(items[1].insert, "xyz");
        assert!(items[1].range.is_some());
        let (p, pos) = parse_location(&json!([{"targetUri": "file:///a/b.py", "targetRange": {}, "targetSelectionRange": {"start": {"line": 4, "character": 2}}}])).unwrap();
        assert_eq!((p, pos), (PathBuf::from("/a/b.py"), json!({"line": 4, "character": 2})));
        let e = parse_workspace_edit(&json!({"documentChanges": [{"textDocument": {"uri": "file:///a.py", "version": 1}, "edits": [{"range": {}, "newText": "n"}]}]}));
        assert_eq!(e[0].0, PathBuf::from("/a.py"));
        assert_eq!(e[0].1[0].1, "n");
    }

    #[test]
    fn framing() {
        let mut r = std::io::Cursor::new(b"Content-Length: 7\r\nContent-Type: x\r\n\r\n{\"a\":1}Content-Length: 2\r\n\r\n{}".to_vec());
        assert_eq!(read_message(&mut r).as_deref(), Some("{\"a\":1}"));
        assert_eq!(read_message(&mut r).as_deref(), Some("{}"));
        assert!(read_message(&mut r).is_none());
    }

    /// Real server: `FLORM_TEST_PYLSP=<folder with pylsp installed by pip --target> cargo test`.
    #[test]
    fn pylsp_end_to_end() {
        let Ok(dir) = std::env::var("FLORM_TEST_PYLSP") else { return };
        let root = std::env::temp_dir().join(format!("florm_lsp_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let src = "def helper(x):\n    return x\n\n\nclass Thing:\n    def method(self):\n        pass\n\n\nhelper(1)\nt = Thing()\nt.me\n";
        let file = root.join("a.py");
        std::fs::write(&file, src).unwrap();
        let rope = Rope::from_str(src);
        let spec = ServerSpec { name: "pylsp".into(), cmd: vec!["python3".into(), "-m".into(), "pylsp".into()], env: vec![("PYTHONPATH".into(), dir)] };
        let (tx, rx) = channel();
        let mut c = Client::spawn(0, "python", &root, spec, tx, || {}).unwrap();
        let wait = |rx: &Receiver<(usize, Incoming)>, want: i64| -> Value {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
            loop {
                let left = deadline.saturating_duration_since(std::time::Instant::now());
                match rx.recv_timeout(left).expect("pas de réponse du serveur") {
                    (_, Incoming::Response { id, result }) if id == want => return result.unwrap(),
                    (_, Incoming::Exited(n)) => panic!("{n} s'est arrêté"),
                    _ => {}
                }
            }
        };
        wait(&rx, c.init_id);
        c.ready = true;
        c.notify("initialized", json!({}));
        c.sync(1, &file, "python", 1, &rope);
        let doc = json!({ "uri": path_to_uri(&file) });
        // completion after "t.me"
        let end = rope.line_to_char(11) + 4;
        let id = c.request("textDocument/completion", json!({ "textDocument": doc, "position": to_position(&rope, end) }));
        let (items, _) = parse_completion(&wait(&rx, id));
        assert!(items.iter().any(|i| i.label.starts_with("method")), "{:?}", items.iter().map(|i| &i.label).collect::<Vec<_>>());
        // definition of "helper" in "helper(1)"
        let at = rope.line_to_char(9) + 2;
        let id = c.request("textDocument/definition", json!({ "textDocument": doc, "position": to_position(&rope, at) }));
        let (p, pos) = parse_location(&wait(&rx, id)).expect("pas de définition");
        assert_eq!(p.canonicalize().unwrap(), file.canonicalize().unwrap());
        assert_eq!(pos["line"], 0);
        // rename "helper" -> "aide": the definition and the call
        let id = c.request("textDocument/rename", json!({ "textDocument": doc, "position": to_position(&rope, at), "newName": "aide" }));
        let edits = parse_workspace_edit(&wait(&rx, id));
        assert_eq!(edits.len(), 1);
        let new: String = {
            // apply like the editor: from the end so that positions stay valid
            let mut r = rope.clone();
            let mut list: Vec<(usize, usize, String)> = edits[0]
                .1
                .iter()
                .map(|(range, t)| (from_position(&r, &range["start"]), from_position(&r, &range["end"]), t.clone()))
                .collect();
            list.sort_by_key(|e| std::cmp::Reverse(e.0));
            for (a, b, t) in list {
                r.remove(a..b);
                r.insert(a, &t);
            }
            r.to_string()
        };
        assert!(new.starts_with("def aide(x):") && new.contains("\naide(1)\n") && !new.contains("helper"), "{new}");
        drop(c);
        let _ = std::fs::remove_dir_all(&root);
    }
}
