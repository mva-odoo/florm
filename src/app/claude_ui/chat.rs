//! The conversation drawn by Florm from Claude Code's file of messages (`crate::transcript`), in
//! place of its terminal: the user's messages on the right, Claude's text, what it looked at on
//! one line, each change as a card with its diff, each command as a card with the end of its
//! output, what a turn changed under it. Under them: what Claude waits for (a permission), and
//! the field to write to it. Claude Code still runs in its terminal (⌨ shows it): what is
//! written here is pasted there, a permission is answered there by its keys.

use super::*;
use crate::transcript::Item;

/// What the conversation asked for.
pub(super) enum ChatAct {
    /// A message, sent to Claude.
    Send(String),
    /// One of Claude Code's commands (`/model sonnet`), sent as it is.
    Command(String),
    /// Keys typed in Claude's terminal (Enter: yes; Escape: no, or stop).
    Keys(&'static str),
    /// Its terminal shown.
    Raw,
    /// Back to before a message: Claude Code's /rewind, in its terminal.
    Rewind,
    Open(PathBuf),
    /// A command of an answer, run in the bottom terminal in the folder of the conversation.
    RunCmd(String),
}

/// The widest the column of the conversation gets.
const COLUMN: f32 = 860.0;

pub(super) fn show(ui: &mut egui::Ui, c: &mut ClaudeUi, hl: &Highlighting, cache: &mut egui_commonmark::CommonMarkCache, ready: bool) -> Option<ChatAct> {
    let mut act = None;
    let bg = hl.colors.bg;
    let s = hl.surfaces();
    let pad = |w: f32| ((w - COLUMN) / 2.0).max(16.0) as i8;
    let side = pad(ui.available_width());
    let frame = egui::Frame::NONE.fill(bg).inner_margin(egui::Margin { left: side, right: side, top: 6, bottom: 12 });
    egui::Panel::bottom(egui::Id::unique("claude_chat_input").with(c.id)).frame(frame).resizable(false).show_separator_line(false).show(ui, |ui| {
        todo_card(ui, c);
        waiting_card(ui, c, &mut act);
        if c.busy && !c.term_waiting {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new(t!("Claude travaille…", "Claude is working…")).weak());
            });
            ui.add_space(4.0);
        }
        composer(ui, c, s, &mut act);
        settings_row(ui, c, &mut act);
    });
    egui::CentralPanel::default().frame(egui::Frame::NONE.fill(bg)).show(ui, |ui| {
        let items = c.transcript.as_ref().map_or(&[][..], |t| &t.items[..]);
        if items.is_empty() {
            ui.add_space(ui.available_height() / 3.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(t!("Que doit faire Claude ?", "What should Claude do?")).size(16.0));
                ui.add_space(4.0);
                let hint = if ready { t!("Écris-lui ci-dessous. + Contexte lui donne un fichier, la sélection, le diff…", "Write to it below. + Context gives it a file, the selection, the diff…") } else { t!("Claude démarre…", "Claude is starting…") };
                ui.label(RichText::new(hint).weak());
                if !ready && ui.link(t!("Voir son terminal", "See its terminal")).clicked() {
                    act = Some(ChatAct::Raw);
                }
            });
            return;
        }
        let t = c.transcript.as_ref().unwrap();
        // only what is near the screen is drawn: the others take the room they took when last
        // drawn (a long conversation has hundreds of messages, each laid out at every frame)
        // « ↓ Aller au présent » clicked: down to the last message
        let jump_id = egui::Id::unique("claude_chat_jump").with(c.id);
        let mut scroll = egui::ScrollArea::vertical().auto_shrink(false).stick_to_bottom(true);
        if let Some(y) = ui.data_mut(|d| d.remove_temp::<f32>(jump_id)) {
            scroll = scroll.vertical_scroll_offset(y);
        }
        let out = scroll.show_viewport(ui, |ui, viewport| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let width = ui.available_width();
            let key = egui::Id::unique("claude_chat_heights").with((c.id, width.round() as i32));
            let mut heights: Vec<f32> = ui.data(|d| d.get_temp(key)).unwrap_or_default();
            heights.resize(items.len(), 60.0);
            let near = viewport.expand2(egui::vec2(0.0, viewport.height()));
            let top = ui.min_rect().top();
            let margin = |bottom: i8| egui::Frame::NONE.inner_margin(egui::Margin { left: side, right: side, top: 0, bottom });
            ui.add_space(14.0);
            for (k, item) in items.iter().enumerate() {
                let y = ui.cursor().top() - top;
                if y + heights[k] < near.min.y || y > near.max.y {
                    ui.add_space(heights[k]);
                    continue;
                }
                let start = ui.cursor().top();
                margin(10).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 10.0;
                    // the end of a turn: said by Claude Code (with its time), else before the next message
                    if matches!(item, Item::User(_)) && k > 0 && !matches!(items[k - 1], Item::TurnEnd(_)) {
                        turn_footer(ui, t.turn_sum(k), None);
                    }
                    let id = egui::Id::unique("claude_chat").with(("claude_chat", c.id, k));
                    match item {
                        Item::User(text) => user_bubble(ui, text, s),
                        Item::Text(text) => {
                            if let Some(cmd) = md::markdown_in(ui, cache, Some(hl), text, c.dir.as_deref()) {
                                act = Some(ChatAct::RunCmd(md::one_command(&cmd)));
                            }
                        }
                        Item::Looked { reads, searches, others, what } => looked(ui, id, *reads, *searches, *others, what),
                        Item::Edit { path, lines, added, removed, created } => {
                            if let Some(p) = edit_card(ui, id, s, path, lines, (*added, *removed), *created, hl.is_light()) {
                                act = Some(ChatAct::Open(p));
                            }
                        }
                        Item::Command { desc, cmd, output, failed } => command_card(ui, id, s, desc, cmd, output, *failed),
                        Item::Agent { desc, failed } => agent_line(ui, desc, *failed),
                        Item::Slash(line) => {
                            ui.horizontal(|ui| {
                                let accent = ui.visuals().selection.stroke.color;
                                icon(ui, |p, c| crate::icons::paint_terminal(p, c, accent));
                                ui.label(RichText::new(line).monospace().size(12.5).color(accent));
                            });
                        }
                        Item::Output(text) => {
                            egui::Frame::NONE.fill(s.surface).corner_radius(6.0).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                let shown: String = text.lines().take(40).collect::<Vec<_>>().join("\n");
                                ui.add(egui::Label::new(RichText::new(shown).monospace().size(12.0)).wrap());
                            });
                        }
                        Item::Note(text, error) => {
                            let rich = if *error { RichText::new(format!("✖ {text}")).color(err()) } else { RichText::new(text).weak().italics() };
                            ui.add(egui::Label::new(rich.size(12.5)).wrap());
                        }
                        Item::TurnEnd(ms) => turn_footer(ui, t.turn_sum(k), Some(*ms)),
                    }
                });
                heights[k] = ui.cursor().top() - start;
            }
            ui.data_mut(|d| d.insert_temp(key, heights));
            if !c.busy {
                margin(10).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 10.0;
                    if !matches!(items.last(), Some(Item::TurnEnd(_))) {
                        turn_footer(ui, t.turn_sum(items.len()), None);
                    }
                    ui.horizontal(|ui| {
                        let r = ui.add(egui::Button::new(RichText::new(t!("↶ Revenir en arrière…", "↶ Go back…")).weak().size(12.0)).frame(false));
                        if r.on_hover_text(t!("Revenir à l'état d'avant un de tes messages : la conversation, les fichiers, ou les deux (/rewind de Claude Code, dans son terminal)", "Go back to before one of your messages: the conversation, the files, or both (Claude Code's /rewind, in its terminal)")).clicked() {
                            act = Some(ChatAct::Rewind);
                        }
                    });
                });
            }
        });
        // scrolled up: at the right, a way back to the last message
        let below = out.content_size.y - out.state.clamped_offset().y - out.inner_rect.height();
        if below > 40.0 {
            let size = egui::vec2(150.0, 30.0);
            let at = egui::Rect::from_min_size(out.inner_rect.right_bottom() - size - egui::vec2(18.0, 14.0), size);
            let b = egui::Button::new(RichText::new(t!("↓ Aller au présent", "↓ Jump to now")).size(12.5)).fill(s.surface).stroke(egui::Stroke::new(1.0, s.border)).corner_radius(15.0);
            if ui.put(at, b).on_hover_text(t!("Revenir au dernier message", "Back to the last message")).clicked() {
                let bottom = (out.content_size.y - out.inner_rect.height()).max(0.0);
                ui.data_mut(|d| d.insert_temp(jump_id, bottom));
                ui.ctx().request_repaint();
            }
        }
    });
    act
}

/// A painted icon of 18 × 18 points, in the line.
fn icon(ui: &mut egui::Ui, paint: impl FnOnce(&egui::Painter, egui::Pos2)) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(18.0, 18.0), Sense::hover());
    paint(ui.painter(), rect.center());
}

/// Claude's list of tasks while some are not done: ✓ done, ◌ under way, ○ to do.
fn todo_card(ui: &mut egui::Ui, c: &ClaudeUi) {
    let Some(t) = &c.transcript else { return };
    if t.todos.is_empty() || t.todos.iter().all(|(_, s)| s == "completed") && !c.busy {
        return;
    }
    let done = t.todos.iter().filter(|(_, s)| s == "completed").count();
    egui::Frame::NONE.inner_margin(egui::Margin { left: 4, right: 4, top: 0, bottom: 6 }).show(ui, |ui| {
        ui.label(RichText::new(tf!("Tâches · {done}/{}", "Tasks · {done}/{}", t.todos.len())).weak().size(12.0));
        for (text, status) in &t.todos {
            let (mark, rich) = match status.as_str() {
                "completed" => ("✓", RichText::new(text).weak().strikethrough()),
                "in_progress" => ("◌", RichText::new(text).strong()),
                _ => ("○", RichText::new(text)),
            };
            ui.horizontal(|ui| {
                ui.label(RichText::new(mark).weak());
                ui.add(egui::Label::new(rich.size(13.0)).truncate());
            });
        }
    });
}

/// Claude waits for the user: a permission (Autoriser / Refuser, its keys in the terminal), or a
/// question of its own (answered in its terminal).
fn waiting_card(ui: &mut egui::Ui, c: &ClaudeUi, act: &mut Option<ChatAct>) {
    if !c.term_waiting {
        return;
    }
    let message = c.term_state.message.trim();
    let tint = crate::highlight::mix(ui.visuals().panel_fill, warn(), 0.10);
    egui::Frame::NONE.fill(tint).stroke(egui::Stroke::new(1.0, crate::highlight::mix(ui.visuals().panel_fill, warn(), 0.45))).corner_radius(8.0).inner_margin(egui::Margin::symmetric(12, 10)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            let accent = ui.visuals().selection.stroke.color;
            icon(ui, |p, c| crate::icons::paint_shield(p, c, 15.0, accent, Color32::WHITE));
            ui.label(RichText::new(t!("Claude attend ta réponse", "Claude waits for your answer")).strong());
        });
        if !message.is_empty() {
            ui.label(message);
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if message.contains("permission") {
                if ui.add(filled_button(t!("Autoriser", "Allow"), ui.visuals().selection.stroke.color)).on_hover_text(t!("Oui, cette fois (Entrée dans son terminal)", "Yes, this time (Enter in its terminal)")).clicked() {
                    *act = Some(ChatAct::Keys("\r"));
                }
                if ui.button(t!("Refuser", "Deny")).on_hover_text(t!("Non, et lui dire quoi faire à la place (Échap)", "No, and tell it what to do instead (Escape)")).clicked() {
                    *act = Some(ChatAct::Keys("\x1b"));
                }
            }
            if ui.add(egui::Button::new(t!("⌨ Répondre dans le terminal", "⌨ Answer in the terminal")).frame(false)).on_hover_text(t!("Toutes les réponses possibles (« toujours », une autre option…)", "Every possible answer (“always”, another option…)")).clicked() {
                *act = Some(ChatAct::Raw);
            }
        });
    });
    ui.add_space(6.0);
}

/// The field to write to Claude: Enter sends, Shift+Enter goes to the line.
fn composer(ui: &mut egui::Ui, c: &mut ClaudeUi, s: crate::highlight::Surfaces, act: &mut Option<ChatAct>) {
    let id = egui::Id::unique("claude_chat").with(("claude_chat_field", c.id));
    let focused = ui.memory(|m| m.has_focus(id));
    // what is proposed for the `/…` or the `@…` being written: ↑ ↓ choose, Tab or Enter takes it
    let mut take: Option<String> = None;
    if focused && !c.mentions.1.is_empty() {
        let sel_id = id.with("sel");
        let n = c.mentions.1.len();
        let mut sel = ui.data(|d| d.get_temp::<usize>(sel_id).unwrap_or(0)).min(n - 1);
        ui.input_mut(|i| {
            if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) {
                sel = (sel + 1) % n;
            }
            if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) {
                sel = (sel + n - 1) % n;
            }
            if i.consume_key(egui::Modifiers::NONE, egui::Key::Tab) || i.consume_key(egui::Modifiers::NONE, egui::Key::Enter) {
                take = Some(c.mentions.1[sel].0.clone());
            }
        });
        ui.data_mut(|d| d.insert_temp(sel_id, sel));
        egui::Frame::NONE.fill(s.surface).stroke(egui::Stroke::new(1.0, s.border)).corner_radius(8.0).inner_margin(4).show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                for (k, (insert, detail)) in c.mentions.1.iter().enumerate() {
                    let (rect, r) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 22.0), Sense::click());
                    if k == sel || r.hovered() {
                        ui.painter().rect_filled(rect, 4.0, s.selected);
                    }
                    let font = egui::FontId::monospace(12.5);
                    let name = ui.painter().text(rect.left_center() + egui::vec2(8.0, 0.0), egui::Align2::LEFT_CENTER, insert.trim_end(), font, ui.visuals().strong_text_color());
                    if !detail.is_empty() {
                        ui.painter_at(rect).text(egui::pos2(name.right() + 14.0, rect.center().y), egui::Align2::LEFT_CENTER, detail, egui::FontId::proportional(12.0), ui.visuals().weak_text_color());
                    }
                    if r.clicked() {
                        take = Some(insert.clone());
                    }
                }
            });
        });
        ui.add_space(4.0);
    }
    if let Some(m) = take {
        // a command takes the whole field; a file, the `@…` being written
        if m.starts_with('/') {
            c.draft = m;
        } else {
            let at = c.draft.rfind('@').unwrap_or(c.draft.len());
            c.draft.truncate(at);
            c.draft.push_str(&m);
        }
        c.mentions = (String::new(), Vec::new());
        c.focus = true;
    }
    // Ctrl+Enter sends (⌘+Enter on macOS, as for a commit message), taken before the field sees
    // it; Enter goes to the line
    let enter = focused && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter));
    egui::Frame::NONE.fill(s.editor).stroke(egui::Stroke::new(1.0, if focused { s.focused } else { s.border })).corner_radius(10.0).inner_margin(egui::Margin { left: 12, right: 8, top: 8, bottom: 8 }).show(ui, |ui| {
        ui.horizontal(|ui| {
            let send_w = 140.0;
            let field = egui::TextEdit::multiline(&mut c.draft)
                .id(id)
                .frame(egui::Frame::NONE)
                .desired_rows(2)
                .desired_width(ui.available_width() - send_w - 8.0)
                .hint_text(t!("Écris à Claude…  (/ commandes · @ fichiers)", "Write to Claude…  (/ commands · @ files)"));
            let r = ui.add(field);
            if std::mem::take(&mut c.focus) {
                r.request_focus();
            }
            let can = !c.draft.trim().is_empty();
            let fill = if can { ui.visuals().selection.stroke.color } else { s.border };
            // at the bottom right of the field, as wide as its words
            let send = ui
                .with_layout(egui::Layout::bottom_up(egui::Align::Max), |ui| {
                    let key = if cfg!(target_os = "macos") { "⌘↵" } else { "Ctrl+↵" };
                    let b = egui::Button::new(RichText::new(t!("Envoyer", "Send")).color(text_on(fill))).fill(fill).stroke(egui::Stroke::NONE).corner_radius(7.0).min_size(egui::vec2(0.0, 28.0));
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let r = ui.add_enabled(can, b).on_hover_text(tf!("Envoyer à Claude ({key}) ; Entrée va à la ligne", "Send to Claude ({key}); Enter goes to the line"));
                            // while Claude works: stop, at the left of Send (a square in a disc, as in Claude)
                            if c.busy && !c.term_waiting && stop_button(ui).clicked() {
                                *act = Some(ChatAct::Keys("\x1b"));
                            }
                            ui.label(RichText::new(key).size(11.5).weak());
                            r
                        })
                        .inner
                    })
                    .inner
                })
                .inner;
            if (send.clicked() || enter) && can {
                *act = Some(ChatAct::Send(std::mem::take(&mut c.draft).trim().to_string()));
                r.request_focus();
            }
        });
    });
}

/// A disc with a square in it: stops Claude's answer (Escape in its terminal).
fn stop_button(ui: &mut egui::Ui) -> egui::Response {
    let (rect, r) = ui.allocate_exact_size(egui::vec2(28.0, 28.0), Sense::click());
    let text = ui.visuals().strong_text_color();
    let fill = if r.hovered() { text } else { crate::highlight::mix(text, ui.visuals().extreme_bg_color, 0.15) };
    ui.painter().circle_filled(rect.center(), 14.0, fill);
    ui.painter().rect_filled(egui::Rect::from_center_size(rect.center(), egui::vec2(10.0, 10.0)), 2.0, ui.visuals().extreme_bg_color);
    r.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(t!("Arrêter sa réponse (Échap)", "Stop its answer (Escape)"))
}

/// The `/…` being written: the whole field is a command name, not yet followed by a space.
pub(super) fn slash_query(draft: &str) -> Option<&str> {
    draft.strip_prefix('/').filter(|q| !q.contains(char::is_whitespace))
}

/// Claude Code's own commands that open a menu or a screen of theirs: shown in its terminal.
pub(super) fn opens_screen(cmd: &str) -> bool {
    let name = cmd.trim().trim_start_matches('/');
    let (name, args) = name.split_once(' ').unwrap_or((name, ""));
    const SCREENS: [&str; 22] = ["config", "resume", "rewind", "mcp", "memory", "agents", "permissions", "hooks", "login", "logout", "doctor", "status", "usage", "help", "output-style", "export", "statusline", "ide", "plugin", "bashes", "add-dir", "terminal-setup"];
    SCREENS.contains(&name) || name == "model" && args.trim().is_empty()
}

/// The commands that can be typed in Claude Code: its own (with what they do), the project's
/// and the user's (`.claude/commands`), their skills, and those Florm gives it.
pub(super) fn commands(dir: Option<&Path>, account_dir: &Path) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = [
        ("clear", t!("Nouvelle conversation (oublie tout)", "New conversation (forgets everything)")),
        ("compact", t!("Résumer la conversation pour libérer du contexte", "Sum up the conversation to free context")),
        ("context", t!("Ce qui occupe le contexte", "What fills the context")),
        ("model", t!("Choisir le modèle", "Choose the model")),
        ("rewind", t!("Revenir avant un message (conversation, fichiers)", "Go back to before a message (conversation, files)")),
        ("resume", t!("Reprendre une autre conversation", "Resume another conversation")),
        ("review", t!("Relire les changements", "Review the changes")),
        ("security-review", t!("Revue de sécurité des changements", "Security review of the changes")),
        ("init", t!("Écrire le CLAUDE.md du projet", "Write the project's CLAUDE.md")),
        ("memory", t!("Modifier les mémoires (CLAUDE.md)", "Edit the memories (CLAUDE.md)")),
        ("usage", t!("Quotas et consommation", "Quotas and usage")),
        ("cost", t!("Coût de la conversation", "Cost of the conversation")),
        ("mcp", t!("Serveurs MCP", "MCP servers")),
        ("agents", t!("Sous-agents", "Sub-agents")),
        ("permissions", t!("Permissions des outils", "Permissions of the tools")),
        ("hooks", t!("Hooks", "Hooks")),
        ("config", t!("Réglages de Claude Code", "Claude Code's settings")),
        ("add-dir", t!("Ajouter un dossier de travail", "Add a working folder")),
        ("export", t!("Exporter la conversation", "Export the conversation")),
        ("status", t!("Version, compte, modèle", "Version, account, model")),
        ("doctor", t!("Vérifier l'installation", "Check the installation")),
        ("help", t!("Aide", "Help")),
    ]
    .into_iter()
    .map(|(n, d)| (format!("/{n} "), d.to_string()))
    .collect();
    let mut add = |name: String, desc: String| {
        if !out.iter().any(|(n, _)| n.trim_end() == format!("/{name}")) {
            out.push((format!("/{name} "), desc));
        }
    };
    let skills_florm = crate::config::data_dir().join("skills-plugin").join("skills");
    let mut roots: Vec<(PathBuf, &str)> = Vec::new();
    if let Some(d) = dir {
        roots.push((d.join(".claude"), ""));
    }
    roots.push((account_dir.to_path_buf(), ""));
    for (root, prefix) in &roots {
        for (name, file) in md_files(&root.join("commands"), "") {
            add(format!("{prefix}{name}"), description(&file));
        }
        for (name, file) in skill_files(&root.join("skills")) {
            add(format!("{prefix}{name}"), description(&file));
        }
    }
    for (name, file) in skill_files(&skills_florm) {
        add(format!("florm:{name}"), description(&file));
    }
    out
}

/// The `.md` files under `dir`, named as Claude Code names their commands (`sub:name`).
fn md_files(dir: &Path, prefix: &str) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        if p.is_dir() {
            out.extend(md_files(&p, &format!("{prefix}{name}:")));
        } else if let Some(stem) = name.strip_suffix(".md") {
            out.push((format!("{prefix}{stem}"), p));
        }
    }
    out
}

/// The skills under `dir`: each folder with a SKILL.md.
fn skill_files(dir: &Path) -> Vec<(String, PathBuf)> {
    std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| (e.file_name().to_string_lossy().into_owned(), e.path().join("SKILL.md"))).filter(|(_, f)| f.is_file()).collect()
}

/// The `description:` of a command or skill file, on one line.
fn description(file: &Path) -> String {
    let text = std::fs::read_to_string(file).unwrap_or_default();
    let lines: Vec<&str> = text.lines().take(40).collect();
    let Some(k) = lines.iter().position(|l| l.starts_with("description:")) else { return String::new() };
    let first = lines[k]["description:".len()..].trim();
    // a text on several lines (`description: >` or `|`): its indented lines
    let d = if matches!(first, ">" | "|" | ">-" | "|-" | "") {
        lines[k + 1..].iter().take_while(|l| l.starts_with(' ') || l.starts_with('\t')).map(|l| l.trim()).collect::<Vec<_>>().join(" ")
    } else {
        first.trim_matches('"').trim_matches('\'').to_string()
    };
    let mut d: String = d.chars().take(90).collect();
    if d.chars().count() == 90 {
        d.push('…');
    }
    d
}

/// The `@…` being written at the end of `draft` (what follows the @), if there is one.
pub(super) fn mention_query(draft: &str) -> Option<String> {
    let word = draft.rsplit(char::is_whitespace).next()?;
    let q = word.strip_prefix('@')?;
    (!q.is_empty() && !q.contains('@')).then(|| q.to_string())
}

/// Under the field: the model and the mode of permissions, changed in Claude Code (/model,
/// Shift+Tab).
fn settings_row(ui: &mut egui::Ui, c: &ClaudeUi, act: &mut Option<ChatAct>) {
    ui.add_space(2.0);
    ui.horizontal(|ui| {
        let model = if c.term_state.model.is_empty() { t!("par défaut", "default").to_string() } else { c.term_state.model.clone() };
        ui.menu_button(RichText::new(tf!("Modèle : {model} ▾", "Model: {model} ▾")).weak().size(12.0), |ui| {
            for (label, arg) in [("Opus", "opus"), ("Sonnet", "sonnet"), ("Haiku", "haiku")] {
                if ui.button(label).clicked() {
                    *act = Some(ChatAct::Command(format!("/model {arg}")));
                    ui.close();
                }
            }
        });
        let mode = c.transcript.as_ref().map_or("", |t| t.mode.as_str());
        let label = match mode {
            "acceptEdits" => t!("accepte les modifications", "accepts edits"),
            "plan" => t!("plan", "plan"),
            "auto" => t!("auto", "auto"),
            "bypassPermissions" => t!("sans permissions", "no permissions"),
            _ => t!("normal", "normal"),
        };
        let r = ui.add(egui::Button::new(RichText::new(tf!("Mode : {label} ⇄", "Mode: {label} ⇄")).weak().size(12.0)).frame(false));
        if r.on_hover_text(t!("Passer au mode suivant (Maj+Tab dans Claude Code) : normal, accepte les modifications, plan…", "Go to the next mode (Shift+Tab in Claude Code): normal, accepts edits, plan…")).clicked() {
            *act = Some(ChatAct::Keys("\x1b[Z"));
        }
        // how full its context is; near the end, /compact proposed
        let (tokens, window) = c.context;
        if tokens > 0 && window > 0 {
            let used = (tokens as f32 / window as f32).min(1.0);
            let full = used >= 0.8;
            let color = if full { warn() } else { ui.visuals().weak_text_color() };
            let r = ui.label(RichText::new(tf!("Contexte {} %", "Context {} %", (used * 100.0).round() as u32)).color(color).size(12.0));
            r.on_hover_text(tf!("{} k jetons sur {} k lus par sa dernière réponse", "{} k tokens out of {} k read by its last answer", tokens / 1000, window / 1000));
            if full && ui.add(egui::Button::new(RichText::new(t!("Résumer (/compact)", "Sum up (/compact)")).size(12.0)).frame(false)).on_hover_text(t!("Claude résume la conversation et repart de ce résumé : de la place pour la suite", "Claude sums up the conversation and goes on from the summary: room for what follows")).clicked() {
                *act = Some(ChatAct::Command("/compact".into()));
            }
        }
    });
}

fn user_bubble(ui: &mut egui::Ui, text: &str, s: crate::highlight::Surfaces) {
    // a long paste: its beginning
    let mut shown: String = text.lines().take(14).collect::<Vec<_>>().join("\n");
    if text.lines().count() > 14 {
        shown.push_str("\n…");
    }
    let max = ui.available_width() * 0.78;
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
        egui::Frame::NONE.fill(s.selected).corner_radius(12.0).inner_margin(egui::Margin::symmetric(12, 8)).show(ui, |ui| {
            ui.set_max_width(max);
            // the text read from the left, the bubble at the right
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.add(egui::Label::new(shown).wrap_mode(egui::TextWrapMode::Wrap));
            });
        });
    });
}

/// « A lu 2 fichiers et fait 3 recherches › »: a click shows what.
fn looked(ui: &mut egui::Ui, id: egui::Id, reads: usize, searches: usize, others: usize, what: &[String]) {
    let mut parts = Vec::new();
    if reads > 0 {
        parts.push(tf!("a lu {reads} fichier(s)", "read {reads} file(s)"));
    }
    if searches > 0 {
        parts.push(tf!("fait {searches} recherche(s)", "made {searches} search(es)"));
    }
    if others > 0 {
        parts.push(tf!("utilisé {others} outil(s)", "used {others} tool(s)"));
    }
    let mut line = parts.join(t!(" et ", " and "));
    if let Some(first) = line.get_mut(0..1) {
        first.make_ascii_uppercase();
    }
    let open = ui.data(|d| d.get_temp::<bool>(id).unwrap_or(false));
    let r = ui.horizontal(|ui| {
        let weak = ui.visuals().weak_text_color();
        icon(ui, |p, c| crate::icons::paint_search(p, c, weak));
        ui.add(egui::Label::new(RichText::new(format!("{line} {}", if open { "⌄" } else { "›" })).weak()).sense(Sense::click()))
    }).inner;
    if r.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if r.clicked() {
        ui.data_mut(|d| d.insert_temp(id, !open));
    }
    if open {
        ui.indent(id, |ui| {
            for w in what {
                ui.label(RichText::new(w).monospace().weak().size(12.0));
            }
        });
    }
}

fn card(ui: &mut egui::Ui, s: crate::highlight::Surfaces, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::NONE.fill(s.editor).stroke(egui::Stroke::new(1.0, s.border)).corner_radius(8.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        add(ui);
    });
}

/// A change of a file: its name, +/−, Ouvrir; the first lines of its diff (all after a click).
fn edit_card(ui: &mut egui::Ui, id: egui::Id, s: crate::highlight::Surfaces, path: &str, lines: &[String], (added, removed): (usize, usize), created: bool, light: bool) -> Option<PathBuf> {
    let mut open_file = None;
    let open = ui.data(|d| d.get_temp::<bool>(id).unwrap_or(false));
    let p = Path::new(path);
    let name = p.file_name().map_or(path.to_string(), |n| n.to_string_lossy().into_owned());
    let dir = p.parent().and_then(|d| d.file_name()).map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
    card(ui, s, |ui| {
        egui::Frame::NONE.inner_margin(egui::Margin { left: 10, right: 8, top: 6, bottom: 6 }).show(ui, |ui| {
            ui.horizontal(|ui| {
                if created {
                    let bg = ui.visuals().panel_fill;
                    let light = !ui.visuals().dark_mode;
                    let (rect, _) = ui.allocate_exact_size(egui::vec2(16.0, 16.0), Sense::hover());
                    crate::icons::paint_file(ui.painter(), rect, &name, bg, light);
                } else {
                    ui.label(RichText::new("✏").color(warn()));
                }
                ui.add(egui::Label::new(RichText::new(&name).strong()).truncate()).on_hover_text(path);
                if !dir.is_empty() {
                    ui.label(RichText::new(&dir).weak().size(12.0));
                }
                if added > 0 {
                    ui.label(RichText::new(format!("+{added}")).color(ok()).monospace().size(12.0));
                }
                if removed > 0 {
                    ui.label(RichText::new(format!("−{removed}")).color(err()).monospace().size(12.0));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(t!("Ouvrir", "Open")).clicked() {
                        open_file = Some(PathBuf::from(path));
                    }
                });
            });
        });
        if lines.is_empty() {
            return;
        }
        let max = if open { lines.len() } else { 8 };
        diff_lines(ui, &lines[..lines.len().min(max)], s, light);
        if lines.len() > max || open && lines.len() > 8 {
            let more = lines.len().saturating_sub(max);
            let label = if open { t!("Replier", "Fold").to_string() } else { tf!("{more} ligne(s) de plus", "{more} more line(s)") };
            egui::Frame::NONE.inner_margin(egui::Margin { left: 10, right: 8, top: 2, bottom: 6 }).show(ui, |ui| {
                if ui.add(egui::Label::new(RichText::new(label).weak().size(12.0)).sense(Sense::click())).clicked() {
                    ui.data_mut(|d| d.insert_temp(id, !open));
                }
            });
        }
    });
    open_file
}

fn diff_lines(ui: &mut egui::Ui, lines: &[String], s: crate::highlight::Surfaces, light: bool) {
    let font = egui::FontId::monospace(12.0);
    let row = 17.0;
    let text = ui.visuals().text_color();
    let weak = ui.visuals().weak_text_color();
    ui.spacing_mut().item_spacing.y = 0.0;
    let (top, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(top.x_range(), top.center().y, egui::Stroke::new(1.0, s.border_variant));
    for l in lines {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), row), Sense::hover());
        let (bg, color) = match l.chars().next() {
            Some('+') => (Some(crate::editor_view::added_bg(light)), text),
            Some('-') => (Some(crate::editor_view::removed_bg(light)), text),
            _ => (None, weak),
        };
        if let Some(bg) = bg {
            ui.painter().rect_filled(rect, 0.0, bg);
        }
        let shown = l.replace('\t', "    ");
        ui.painter_at(rect).text(rect.left_center() + egui::vec2(10.0, 0.0), egui::Align2::LEFT_CENTER, shown, font.clone(), color);
    }
    ui.add_space(4.0);
}

/// A command: what it does, ✔ / ✖ (or running), the command and the end of its output.
fn command_card(ui: &mut egui::Ui, id: egui::Id, s: crate::highlight::Surfaces, desc: &str, cmd: &str, output: &str, failed: Option<bool>) {
    let open = ui.data(|d| d.get_temp::<bool>(id).unwrap_or(false));
    card(ui, s, |ui| {
        egui::Frame::NONE.inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
            let r = ui.horizontal(|ui| {
                let weak = ui.visuals().weak_text_color();
                icon(ui, |p, c| crate::icons::paint_terminal(p, c, weak));
                let title = if desc.is_empty() { t!("Commande", "Command") } else { desc };
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    match failed {
                        None => {
                            ui.spinner();
                        }
                        Some(false) => {
                            ui.label(RichText::new("✔").color(ok()));
                        }
                        Some(true) => {
                            ui.label(RichText::new("✖").color(err()));
                        }
                    }
                    ui.allocate_ui_with_layout(ui.available_size(), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(title).strong()).truncate());
                    });
                });
            });
            let r = ui.interact(r.response.rect, id.with("head"), Sense::click());
            if r.clicked() {
                ui.data_mut(|d| d.insert_temp(id, !open));
            }
            let first: String = if open { cmd.to_string() } else { cmd.lines().next().unwrap_or("").chars().take(200).collect() };
            ui.add(egui::Label::new(RichText::new(format!("$ {first}")).monospace().size(12.0).color(ui.visuals().weak_text_color())).wrap());
            if !output.is_empty() {
                let lines: Vec<&str> = output.lines().collect();
                let n = if open || failed == Some(true) { lines.len() } else { 2 };
                let shown = lines[lines.len().saturating_sub(n)..].join("\n");
                let color = if failed == Some(true) { err() } else { ui.visuals().text_color() };
                ui.add(egui::Label::new(RichText::new(shown).monospace().size(12.0).color(color)).wrap());
            }
        });
    });
}

/// « Ce tour : 3 fichiers · +80 −57 », under a turn that changed files.
fn turn_footer(ui: &mut egui::Ui, sum: crate::transcript::TurnSum, ms: Option<u64>) {
    if sum.files == 0 && ms.is_none() {
        return;
    }
    ui.horizontal(|ui| {
        if sum.files > 0 {
            ui.label(RichText::new(tf!("Ce tour : {} fichier(s)", "This turn: {} file(s)", sum.files)).weak().size(12.0));
            ui.label(RichText::new(format!("+{}", sum.added)).color(ok()).size(12.0));
            ui.label(RichText::new(format!("−{}", sum.removed)).color(err()).size(12.0));
        }
        if let Some(ms) = ms.filter(|ms| *ms >= 1000) {
            ui.label(RichText::new(format!("{}🕘 {}", if sum.files > 0 { "· " } else { "" }, duration(ms))).weak().size(12.0));
        }
    });
    ui.separator();
}

/// « 3 min 36 s », « 12 s », « 1 h 05 ».
fn duration(ms: u64) -> String {
    let s = ms / 1000;
    match s {
        0..60 => format!("{s} s"),
        60..3600 => format!("{} min {} s", s / 60, s % 60),
        _ => format!("{} h {:02}", s / 3600, s % 3600 / 60),
    }
}

/// A sub-agent: ✳ what it was asked, working or done.
fn agent_line(ui: &mut egui::Ui, desc: &str, failed: Option<bool>) {
    ui.horizontal(|ui| {
        ui.label(RichText::new("✳").color(crate::icons::CLAUDE).strong());
        ui.label(RichText::new(tf!("Agent : {desc}", "Agent: {desc}")).weak());
        match failed {
            None => {
                ui.spinner();
            }
            Some(false) => {
                ui.label(RichText::new("✔").color(ok()));
            }
            Some(true) => {
                ui.label(RichText::new("✖").color(err()));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the field does with Enter typed with `modifiers`: (sent, the text left in the field).
    fn type_enter(modifiers: egui::Modifiers) -> (Option<String>, String) {
        let dir = std::env::temp_dir().join(format!("florm_chat_enter_{}_{}", std::process::id(), modifiers.ctrl as u8 + 2 * modifiers.shift as u8));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("settings.toml"), "check_updates = false\nlsp = false\n").unwrap();
        let _lock = config::TEST_CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("FLORM_CONFIG", &dir);
        let ctx = egui::Context::default();
        let app = App::with_ctx(&ctx, None);
        let mut c = app.claude_fresh(None);
        c.draft = "bonjour".into();
        c.focus = true;
        let s = app.hl.surfaces();
        let mut sent = None;
        for frame in 0..4 {
            let events = if frame == 2 {
                vec![
                    egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers },
                    egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed: false, repeat: false, modifiers },
                ]
            } else {
                Vec::new()
            };
            let raw = egui::RawInput { events, ..Default::default() };
            crate::run_ui(&ctx, raw, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let mut act = None;
                    composer(ui, &mut c, s, &mut act);
                    if let Some(ChatAct::Send(t)) = act {
                        sent = Some(t);
                    }
                });
            });
        }
        let _ = std::fs::remove_dir_all(&dir);
        (sent, c.draft)
    }

    /// Scrolled up, « ↓ Aller au présent » shows; a click goes back down, and it goes.
    #[test]
    fn jump_to_now_after_scrolling_up() {
        let dir = std::env::temp_dir().join(format!("florm_chat_jump_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("settings.toml"), "check_updates = false\nlsp = false\n").unwrap();
        let lines: Vec<String> = (0..80)
            .flat_map(|k| {
                [
                    format!(r#"{{"type":"user","message":{{"role":"user","content":"question {k}"}}}}"#),
                    format!(r#"{{"type":"assistant","message":{{"content":[{{"type":"text","text":"réponse {k}"}}]}}}}"#),
                ]
            })
            .collect();
        let file = dir.join("s.jsonl");
        std::fs::write(&file, lines.join("\n") + "\n").unwrap();
        let _lock = config::TEST_CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("FLORM_CONFIG", &dir);
        let ctx = egui::Context::default();
        let app = App::with_ctx(&ctx, None);
        let mut c = app.claude_fresh(None);
        let mut t = crate::transcript::Transcript::new(file);
        t.poll();
        c.transcript = Some(t);
        let mut cache = egui_commonmark::CommonMarkCache::default();
        let screen = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 700.0)));
        // the time goes on (the wheel's smooth scrolling ends)
        let mut time = 0.0;
        let mut frame = |events: Vec<egui::Event>| {
            time += 0.1;
            let out = crate::run_ui(&ctx, egui::RawInput { screen_rect: screen, events, time: Some(time), ..Default::default() }, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    show(ui, &mut c, &app.hl, &mut cache, true);
                });
            });
            let mut found = None;
            fn walk(s: &egui::Shape, f: &mut Option<egui::Pos2>) {
                match s {
                    egui::Shape::Text(t) if t.galley.text().contains("Aller au présent") => *f = Some(t.pos + t.galley.rect.center().to_vec2()),
                    egui::Shape::Vec(v) => v.iter().for_each(|x| walk(x, f)),
                    _ => {}
                }
            }
            out.shapes.iter().for_each(|c| walk(&c.shape, &mut found));
            found
        };
        for _ in 0..4 {
            assert!(frame(Vec::new()).is_none(), "at the bottom: no button");
        }
        let wheel = |dy: f32| vec![egui::Event::PointerMoved(egui::pos2(500.0, 300.0)), egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0.0, dy), phase: egui::TouchPhase::Move, modifiers: Default::default(), source: egui::MouseWheelSource::Unknown }];
        let mut at = None;
        for _ in 0..20 {
            at = at.or(frame(wheel(400.0)));
        }
        for _ in 0..10 {
            at = frame(Vec::new()).or(at);
        }
        let at = at.expect("scrolled up: the button");
        frame(vec![egui::Event::PointerMoved(at)]);
        frame(vec![egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() }]);
        frame(vec![egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() }]);
        let mut gone = false;
        for _ in 0..6 {
            gone |= frame(Vec::new()).is_none();
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert!(gone, "back at the bottom: the button goes");
    }

    /// Ctrl+Enter sends; Enter and Shift+Enter go to the line.
    #[test]
    fn ctrl_enter_sends_and_enter_goes_to_the_line() {
        // Ctrl on Linux and Windows, ⌘ on macOS
        let mac = cfg!(target_os = "macos");
        let ctrl = egui::Modifiers { ctrl: !mac, mac_cmd: mac, command: true, ..Default::default() };
        assert_eq!(type_enter(ctrl), (Some("bonjour".into()), String::new()));
        let (sent, left) = type_enter(egui::Modifiers::NONE);
        assert_eq!((sent, left.trim_end()), (None, "bonjour"));
        assert!(left.contains('\n'), "{left:?}");
    }
    #[test]
    fn the_mention_being_written_is_found() {
        assert_eq!(super::mention_query("regarde @src/ap").as_deref(), Some("src/ap"));
        assert_eq!(super::mention_query("regarde @src/app.rs "), None);
        assert_eq!(super::mention_query("a@b"), None);
        assert_eq!(super::mention_query("@"), None);
        assert_eq!(super::slash_query("/comp"), Some("comp"));
        assert_eq!(super::slash_query("/model sonnet"), None);
        assert!(super::opens_screen("/model") && !super::opens_screen("/model sonnet") && !super::opens_screen("/compact"));
    }
}
