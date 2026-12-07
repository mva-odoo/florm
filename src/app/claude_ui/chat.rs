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
    /// Keys typed in Claude's terminal (Enter: yes; Escape: no, or stop).
    Keys(&'static str),
    /// Its terminal shown.
    Raw,
    Open(PathBuf),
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
        waiting_card(ui, c, &mut act);
        if c.busy && !c.term_waiting {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new(t!("Claude travaille…", "Claude is working…")).weak());
                if ui.add(egui::Button::new(t!("■ Interrompre", "■ Stop")).frame(false)).on_hover_text(t!("Arrêter sa réponse (Échap dans son terminal)", "Stop its answer (Escape in its terminal)")).clicked() {
                    act = Some(ChatAct::Keys("\x1b"));
                }
            });
            ui.add_space(4.0);
        }
        composer(ui, c, s, &mut act);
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
        egui::ScrollArea::vertical().auto_shrink(false).stick_to_bottom(true).show(ui, |ui| {
            egui::Frame::NONE.inner_margin(egui::Margin { left: side, right: side, top: 14, bottom: 10 }).show(ui, |ui| {
                ui.set_max_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 10.0;
                for (k, item) in items.iter().enumerate() {
                    if matches!(item, Item::User(_)) && k > 0 {
                        turn_footer(ui, t.turn_sum(k));
                    }
                    let id = egui::Id::unique("claude_chat").with(("claude_chat", c.id, k));
                    match item {
                        Item::User(text) => user_bubble(ui, text, s),
                        Item::Text(text) => {
                            md::markdown(ui, cache, Some(hl), text);
                        }
                        Item::Looked { reads, searches, others, what } => looked(ui, id, *reads, *searches, *others, what),
                        Item::Edit { path, lines, added, removed, created } => {
                            if let Some(p) = edit_card(ui, id, s, path, lines, (*added, *removed), *created, hl.is_light()) {
                                act = Some(ChatAct::Open(p));
                            }
                        }
                        Item::Command { desc, cmd, output, failed } => command_card(ui, id, s, desc, cmd, output, *failed),
                    }
                }
                if !c.busy {
                    turn_footer(ui, t.turn_sum(items.len()));
                }
            });
        });
    });
    act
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
        ui.label(RichText::new(t!("⚠ Claude attend ta réponse", "⚠ Claude waits for your answer")).strong());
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
    let enter = focused && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
    egui::Frame::NONE.fill(s.editor).stroke(egui::Stroke::new(1.0, if focused { s.focused } else { s.border })).corner_radius(10.0).inner_margin(egui::Margin { left: 12, right: 8, top: 8, bottom: 8 }).show(ui, |ui| {
        ui.horizontal(|ui| {
            let send_w = 34.0;
            let field = egui::TextEdit::multiline(&mut c.draft)
                .id(id)
                .frame(egui::Frame::NONE)
                .desired_rows(2)
                .desired_width(ui.available_width() - send_w - 8.0)
                .hint_text(t!("Écris à Claude…  (Entrée : envoyer · Maj+Entrée : à la ligne)", "Write to Claude…  (Enter: send · Shift+Enter: new line)"));
            let r = ui.add(field);
            if std::mem::take(&mut c.focus) {
                r.request_focus();
            }
            let can = !c.draft.trim().is_empty();
            let fill = if can { ui.visuals().selection.stroke.color } else { s.border };
            let send = ui.add_enabled(can, egui::Button::new(RichText::new("⬆").color(text_on(fill))).fill(fill).corner_radius(17.0).min_size(egui::vec2(send_w, send_w)));
            if (send.clicked() || enter) && can {
                *act = Some(ChatAct::Send(std::mem::take(&mut c.draft).trim().to_string()));
                r.request_focus();
            }
        });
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
            ui.add(egui::Label::new(shown).wrap_mode(egui::TextWrapMode::Wrap));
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
    let r = ui.add(egui::Label::new(RichText::new(format!("{line} {}", if open { "⌄" } else { "›" })).weak()).sense(Sense::click()));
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
                ui.label(RichText::new(if created { "📄" } else { "✏" }).weak());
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
                ui.label(RichText::new("▶").weak().size(11.0));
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
fn turn_footer(ui: &mut egui::Ui, sum: crate::transcript::TurnSum) {
    if sum.files == 0 {
        return;
    }
    ui.horizontal(|ui| {
        ui.label(RichText::new(tf!("Ce tour : {} fichier(s)", "This turn: {} file(s)", sum.files)).weak().size(12.0));
        ui.label(RichText::new(format!("+{}", sum.added)).color(ok()).size(12.0));
        ui.label(RichText::new(format!("−{}", sum.removed)).color(err()).size(12.0));
    });
    ui.separator();
}
