//! The session of a conversation, in the list of the conversations: a thin line of its context
//! under the row of the one shown (its model on hover); at the bottom, the quotas of the plan on
//! one line (from the status line of Claude Code).

use super::*;

/// The context used by the conversation shown, drawn as a thin gauge at the bottom of its row
/// (`rect`), and what it means for the tooltip of the row.
pub(super) fn context_gauge(ui: &egui::Ui, rect: egui::Rect, c: &ClaudeUi, accent: Color32) -> String {
    let (tokens, window) = c.context;
    let used = if window > 0 { tokens as f32 / window as f32 } else { 0.0 };
    let mut tip = if window > 0 {
        tf!("Contexte : {:.0} % ({} / {} tokens lus par Claude pour sa dernière réponse ; plein, il résume le début de la conversation : /compact)", "Context: {:.0} % ({} / {} tokens read by Claude for its last answer; when full, it summarizes the start of the conversation: /compact)", used * 100.0, thousands(tokens), thousands(window))
    } else {
        t!("Contexte : connu à la première réponse de Claude", "Context: known at Claude's first answer").to_string()
    };
    if !c.term_state.model.is_empty() {
        tip.push_str(&tf!("\nModèle : {} (se change dans Claude : /model)", "\nModel: {} (changed in Claude: /model)", c.term_state.model));
    }
    if window > 0 {
        let color = if used > 0.9 {
            err()
        } else if used > 0.7 {
            warn()
        } else {
            accent
        };
        let line = egui::Rect::from_min_max(egui::pos2(rect.left(), rect.bottom() - 2.0), rect.right_bottom());
        ui.painter().rect_filled(egui::Rect::from_min_size(line.min, egui::vec2(line.width() * used.clamp(0.0, 1.0), 2.0)), 0.0, color);
    }
    tip
}

/// The quotas of the plan on one line, under the list: « 5 h · 38 %   7 j · 12 % » (red past 90 %).
pub(super) fn quotas_line(ui: &mut egui::Ui, limits: &[(String, f32, i64)]) {
    let weak = ui.visuals().weak_text_color();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 14.0;
        for (window, label) in [("five_hour", t!("5 h", "5 h")), ("seven_day", t!("7 j", "7 d"))] {
            match limits.iter().find(|l| l.0 == window) {
                Some((_, used, reset)) => {
                    let used = if *reset > 0 && *reset <= now_secs() { 0.0 } else { *used };
                    let color = if used > 0.9 { err() } else { weak };
                    ui.label(RichText::new(format!("{label} · {:.0} %", used * 100.0)).size(12.0).color(color))
                        .on_hover_text(tf!("Quota de ton abonnement, remis à zéro {}", "Quota of your subscription, reset {}", until(*reset)));
                }
                None => {
                    ui.label(RichText::new(format!("{label} · –")).size(12.0).color(weak))
                        .on_hover_text(t!("Quota de ton abonnement : connu à la première réponse de Claude", "Quota of your subscription: known at Claude's first answer"));
                }
            }
        }
    });
}

