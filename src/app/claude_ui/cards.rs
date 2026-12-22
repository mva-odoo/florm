//! The commands Claude hands over (`florm-terminal <command>`: they cannot run in its sandbox),
//! shown in the review: the command and its ▶, Modifier, Refuser.
//! Nothing runs before the click. A card warns when the command runs a file Claude changed in the
//! conversation (a script, or a build of the project: `cargo`, `npm`…), which the command line
//! alone does not show.

use super::*;

/// A command waiting for the user's click.
pub(in crate::app) struct Card {
    /// The command, as the user may have changed it.
    pub(in crate::app) cmd: String,
    /// As Claude wrote it.
    pub(in crate::app) asked: String,
    /// The folder Claude was in (empty: the conversation's).
    pub(in crate::app) cwd: String,
    /// Its field open (✏ Modifier).
    pub(in crate::app) editing: bool,
    /// Claude's command had invisible characters (`claude_term::invisible`), taken out.
    pub(in crate::app) hidden: bool,
}

impl Card {
    pub(in crate::app) fn new(cmd: String, cwd: String) -> Card {
        let hidden = cmd.chars().any(crate::claude_term::invisible);
        let cmd: String = cmd.chars().filter(|c| !crate::claude_term::invisible(*c)).collect();
        Card { asked: cmd.clone(), cmd, cwd, editing: false, hidden }
    }
}

/// What a card asked.
pub(super) enum CardAct {
    Run(usize),
    Cancel(usize),
    Diff(PathBuf),
}

/// Programs that run the code of the project they are started in (a build, its tests, a script).
const RUNNERS: &[&str] = &[
    "cargo", "make", "just", "npm", "npx", "yarn", "pnpm", "node", "deno", "bun", "python", "python3", "pytest", "tox", "uv", "pip",
    "go", "sh", "bash", "zsh", "fish", "ruby", "bundle", "rake", "perl", "php", "composer", "mvn", "gradle", "docker", "docker-compose",
];

/// `p` without `.` and `..` (a path need not exist to be compared).
fn normal(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    out
}

/// The repository of `dir` (else `dir`): the code a build started there may run.
fn project_of(dir: &Path) -> PathBuf {
    dir.ancestors().find(|a| a.join(".git").exists()).unwrap_or(dir).to_path_buf()
}

/// Why `cmd`, run in `cwd`, may run code Claude changed (`changed`): (the warning, a file whose
/// changes to show). Empty: nothing it runs was changed by Claude.
pub(in crate::app) fn risks(cmd: &str, cwd: &Path, changed: &[PathBuf]) -> Vec<(String, Option<PathBuf>)> {
    let mut out: Vec<(String, Option<PathBuf>)> = Vec::new();
    let changed: Vec<PathBuf> = changed.iter().map(|p| normal(p)).collect();
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let resolve = |w: &str| -> PathBuf {
        match (w.strip_prefix("~/"), &home) {
            (Some(rest), Some(h)) => normal(&h.join(rest)),
            _ => normal(&cwd.join(w)),
        }
    };
    let project = project_of(cwd);
    let mut runs_project = false;
    // the commands of the line (`a && b; c | d`), each word without its quotes
    for part in cmd.split(['&', ';', '|', '\n', '(', ')']) {
        let words: Vec<&str> = part.split_whitespace().map(|w| w.trim_matches(['\'', '"'])).filter(|w| !w.is_empty()).collect();
        // `VAR=x cmd`, `sudo cmd`, `env cmd`: the program is further
        let Some(first) = words.iter().position(|w| !w.contains('=') && !matches!(*w, "sudo" | "env" | "exec" | "time" | "nohup")) else { continue };
        let program = words[first];
        let name = Path::new(program).file_name().and_then(|n| n.to_str()).unwrap_or(program);
        if RUNNERS.contains(&name) || (program.contains('/') && resolve(program).starts_with(&project)) {
            runs_project = true;
        }
        for w in &words[first..] {
            let w = w.split_once('=').map_or(*w, |(k, v)| if k.starts_with('-') { v } else { w });
            if w.starts_with('-') || w.is_empty() {
                continue;
            }
            let p = resolve(w);
            if let Some(c) = changed.iter().find(|c| **c == p) {
                if !out.iter().any(|(_, f)| f.as_ref() == Some(c)) {
                    let rel = c.strip_prefix(cwd).unwrap_or(c).display().to_string();
                    out.push((tf!("⚠ {rel} a été modifié par Claude dans cette conversation", "⚠ {rel} was changed by Claude in this conversation"), Some(c.clone())));
                }
            }
        }
    }
    let n = changed.iter().filter(|c| c.starts_with(&project)).count();
    if runs_project && n > 0 && out.is_empty() {
        out.push((
            tf!("⚠ Cette commande peut exécuter le code du projet, que Claude a modifié ({n} fichier(s), listés dans la revue)", "⚠ This command may run the project's code, which Claude changed ({n} file(s), listed in the review)"),
            None,
        ));
    }
    out
}

/// The shortcut that runs the newest card.
fn run_key_name() -> &'static str {
    if cfg!(target_os = "macos") { "⌘+Entrée" } else { t!("Ctrl+Entrée", "Ctrl+Enter") }
}

/// The cards of conversation `c`, the newest last. `keys`: Ctrl+Enter runs the newest (the
/// conversation or nothing has the focus: taken before Claude's terminal sees it).
pub(super) fn show(ui: &mut egui::Ui, c: &mut ClaudeUi, keys: bool) -> Option<CardAct> {
    let mut act = None;
    if keys && !c.cards.is_empty() && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter)) {
        act = Some(CardAct::Run(c.cards.len() - 1));
    }
    let newest = c.cards.len().saturating_sub(1);
    let weak = ui.visuals().weak_text_color();
    let dir = c.dir.clone().unwrap_or_default();
    let changed = c.changed.clone();
    for (k, card) in c.cards.iter_mut().enumerate() {
        let cwd = if card.cwd.is_empty() { dir.clone() } else { PathBuf::from(&card.cwd) };
        ui.label(RichText::new(t!("Commande à lancer", "Command to run")).font(icons::semibold(13.0)).color(ui.visuals().text_color())).on_hover_text(t!("Claude ne peut pas la lancer dans son bac à sable", "Claude cannot run it in its sandbox"));
        ui.add_space(2.0);
        let mut run = false;
        if card.editing {
            let r = ui.add(egui::TextEdit::singleline(&mut card.cmd).font(egui::TextStyle::Monospace).desired_width(f32::INFINITY).margin(egui::Margin::symmetric(10, 8)));
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                card.editing = false;
            }
        } else {
            egui::Frame::NONE.fill(ui.visuals().extreme_bg_color).corner_radius(4.0).inner_margin(egui::Margin { left: 10, right: 4, top: 3, bottom: 3 }).show(ui, |ui| {
                ui.horizontal(|ui| ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let (rect, r) = ui.allocate_exact_size(egui::vec2(32.0, 28.0), Sense::click());
                    if r.hovered() {
                        ui.painter().rect_filled(rect, 4.0, ui.visuals().widgets.hovered.weak_bg_fill);
                    }
                    icons::paint_line(ui.painter(), rect.center(), "play", 16.0, ui.visuals().text_color());
                    let tip = tf!("Lancer ({}) dans le terminal du bas, avec tes accès ; Claude reçoit sa sortie", "Run ({}) in the bottom terminal, with your access; Claude gets its output", run_key_name());
                    let tip = if keys && k == newest { tip } else { tip.replace(&format!(" ({})", run_key_name()), "") };
                    run = r.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip).clicked() && !card.cmd.trim().is_empty();
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(&card.cmd).monospace().size(13.0).color(ui.visuals().text_color())).wrap().selectable(true));
                    });
                }));
            });
        }
        if run {
            act = Some(CardAct::Run(k));
        }
        if card.cmd != card.asked {
            ui.label(RichText::new(tf!("Claude avait proposé : {}", "Claude had proposed: {}", card.asked)).color(weak));
        }
        if cwd != dir {
            ui.label(RichText::new(tf!("Dans {}", "In {}", cwd.display())).color(weak));
        }
        if card.hidden {
            ui.label(RichText::new(t!("⚠ La commande de Claude contenait des caractères invisibles (qui peuvent changer ce qu'on lit) : ils ont été retirés, relis-la", "⚠ Claude's command had invisible characters (which can change what you read): they were taken out, read it again")).color(warn()));
        }
        for (why, file) in risks(&card.cmd, &cwd, &changed) {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(why).color(warn()));
                if let Some(f) = file {
                    if ui.link(RichText::new(t!("Voir les changements", "See the changes")).underline()).clicked() {
                        act = Some(CardAct::Diff(f));
                    }
                }
            });
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            let link = |ui: &mut egui::Ui, text: &str| ui.add(egui::Label::new(RichText::new(text).color(weak).underline()).selectable(false).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand);
            if link(ui, if card.editing { t!("Fini", "Done") } else { t!("Modifier", "Edit") }).clicked() {
                card.editing = !card.editing;
            }
            if link(ui, t!("Refuser", "Decline")).on_hover_text(t!("Ne pas la lancer ; Claude en est prévenu", "Do not run it; Claude is told")).clicked() {
                act = Some(CardAct::Cancel(k));
            }
        });
        if k < newest {
            ui.add_space(12.0);
        }
    }
    act
}

impl App {
    /// The cards of the conversation shown, in the column at its right.
    pub(in crate::app) fn claude_cards_ui(&mut self, ui: &mut egui::Ui, keys: bool) {
        let keys = keys && (self.term.has_focus(ui.ctx()) || ui.ctx().memory(|m| m.focused().is_none()));
        if let Some(act) = show(ui, &mut self.claude, keys) {
            self.claude_card_act(act);
        }
    }

    /// What a card of the conversation shown asked.
    pub(super) fn claude_card_act(&mut self, act: CardAct) {
        match act {
            CardAct::Diff(f) => {
                let Some(repo) = self.repo_for(&f) else {
                    self.open_path(f);
                    return;
                };
                let rel = f.strip_prefix(&repo).unwrap_or(&f).to_string_lossy().into_owned();
                self.jobs.spawn(move || {
                    let text = git::run(&repo, &["diff", "HEAD", "--", &rel]).unwrap_or_else(|e| e);
                    let text = if text.trim().is_empty() { t!("(aucune différence avec le dernier commit : le fichier est peut-être nouveau)", "(no difference with the last commit: the file may be new)").into() } else { text };
                    JobResult::NewTab { title: format!("diff : {rel}"), text, syntax: "Diff".into() }
                });
            }
            CardAct::Cancel(k) => {
                let c = &mut self.claude;
                if k >= c.cards.len() {
                    return;
                }
                let card = c.cards.remove(k);
                let msg = tf!(
                    "[Florm] L'utilisateur n'a pas lancé la commande que tu lui as confiée : `{}`. Ne la relance pas d'une autre façon ; s'il faut, demande-lui ce qu'il préfère.",
                    "[Florm] The user did not run the command you handed over: `{}`. Do not run it another way; if needed, ask them what they prefer.",
                    card.asked
                );
                c.term_pending = if c.term_pending.is_empty() { msg } else { format!("{}\n\n{msg}", c.term_pending) };
                c.term_submit = true;
            }
            CardAct::Run(k) => {
                if k >= self.claude.cards.len() {
                    return;
                }
                let card = self.claude.cards.remove(k);
                let shell = crate::claude_term::Shell::of(self.term_shell().as_deref());
                let exe = std::env::current_exe().ok();
                let c = &mut self.claude;
                let ran = exe.as_deref().zip(c.term_file.as_deref());
                let typed = crate::claude_term::typed_line(&card.cmd, &card.cwd, c.dir.as_deref(), shell, ran);
                // its end told to Claude (not on Windows: no code comes back)
                if shell != crate::claude_term::Shell::Other && ran.is_some() {
                    let said = if card.cmd == card.asked { card.cmd.clone() } else { tf!("{} (modifiée par l'utilisateur ; tu avais proposé `{}`)", "{} (changed by the user; you had proposed `{}`)", card.cmd, card.asked) };
                    c.handed.push_back(said);
                }
                // its terminal busy (ssh, a shell in a container, a build): a new one
                if self.install_term.is_some_and(|t| self.term.busy(t)) {
                    self.install_term = None;
                }
                self.install_type(&typed, true);
                if let Some(id) = self.install_term {
                    self.term.type_text(id, "\r");
                }
                self.set_status(tf!("Lancée : {}", "Running: {}", card.cmd));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A card warns when the command runs a file Claude changed, or builds a project it changed;
    /// not for a command that runs nothing of the project.
    #[test]
    fn what_a_card_warns_of() {
        let dir = std::env::temp_dir().join(format!("florm_cards_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        let script = dir.join("scripts/release.sh");
        let changed = vec![script.clone(), dir.join("src/a.rs")];
        let r = risks("scripts/release.sh --patch", &dir, &changed);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].1.as_deref(), Some(script.as_path()));
        assert_eq!(risks("bash ./scripts/../scripts/release.sh", &dir, &changed)[0].1.as_deref(), Some(script.as_path()));
        // a build of the project: one warning, without a file
        let r = risks("cd sub && cargo run -- .", &dir, &changed);
        assert!(r.len() == 1 && r[0].1.is_none(), "{r:?}");
        assert_eq!(risks("FOO=1 npm test", &dir, &changed).len(), 1);
        // git runs nothing of the project (its hooks and its config are out of Claude's reach)
        assert!(risks("git push origin main", &dir, &changed).is_empty());
        assert!(risks("cargo build", &dir, &[]).is_empty());
        // changes elsewhere do not count
        assert!(risks("cargo build", &dir, &[PathBuf::from("/elsewhere/x.rs")]).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A command handed over becomes a card, typed nowhere; cancelled, Claude is told.
    #[test]
    fn invisible_characters_are_taken_out() {
        // "ls #\u{202E}lmth.txt": reads "ls #txt.html", nothing hidden may run
        let c = Card::new("echo ok\u{200B} && ls #\u{202E}txt".into(), String::new());
        assert!(c.hidden);
        assert_eq!(c.cmd, "echo ok && ls #txt");
        assert!(!Card::new("git status".into(), String::new()).hidden);
        assert_eq!(crate::claude_term::typed_line("a\u{2066}b", "", None, crate::claude_term::Shell::Other, None), "ab");
    }

    #[test]
    fn a_command_handed_over_waits_for_a_click() {
        let dir = std::env::temp_dir().join(format!("florm_cards_app_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("settings.toml"), "check_updates = false\nlsp = false\n").unwrap();
        let _lock = config::TEST_CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("FLORM_CONFIG", &dir);
        let ctx = egui::Context::default();
        let mut app = App::with_ctx(&ctx, None);
        let file = dir.join("1.json");
        app.claude.term = Some(100);
        app.claude.term_file = Some(file.clone());
        std::fs::write(crate::claude_term::runs_of(&file), "{\"cmd\":\"git push origin main\",\"cwd\":\"/p\"}\n").unwrap();
        app.claude_term_tick();
        assert_eq!(app.claude.cards.len(), 1);
        assert_eq!((app.claude.cards[0].cmd.as_str(), app.claude.cards[0].cwd.as_str()), ("git push origin main", "/p"));
        assert!(app.install_term.is_none(), "nothing typed before the click");
        app.claude_card_act(CardAct::Cancel(0));
        assert!(app.claude.cards.is_empty());
        assert!(app.claude.term_pending.contains("git push origin main") && app.claude.term_submit, "{}", app.claude.term_pending);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
