//! What the views (Recherche, Git, GitHub, Claude, Terminal) share, so that
//! they behave the same: their title, the buttons at the right of their header always in the
//! same order (⟳ read again, ⇱ / ⇲ editor tab or bottom panel for those that can be in both,
//! ⋯ the other actions and options), and the notice in the bottom panel when the view is in an
//! editor tab.

use eframe::egui::{self, RichText};

/// What the buttons at the right of a header asked.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BarAct {
    /// Into an editor tab (true) or into the bottom panel.
    Move(bool),
    Refresh,
}

/// The size of the text of the interface in the bars of the views (12: what is secondary, 14: the
/// rows of the lists at the left).
pub const UI_TEXT: f32 = 13.0;

/// The bar under the title bar, the same in every view (the tabs of the files, Claude, Git, the
/// pull requests, the search): as high as the tab strip, on the panels' surface, a line under it.
pub fn header(id: impl std::hash::Hash + std::fmt::Debug, ui: &egui::Ui) -> egui::Panel {
    egui::Panel::top(egui::Id::unique(id))
        .exact_size(crate::app::TAB_STRIP_H)
        .resizable(false)
        .frame(egui::Frame::NONE.fill(ui.visuals().panel_fill).inner_margin(egui::Margin { left: 12, right: 10, top: 4, bottom: 4 }))
}

/// The height of what a bar holds (buttons, menus, its field): all the same, centered in it.
pub const ITEM_H: f32 = 24.0;

/// Inside a bar: its buttons, menus and labels at `UI_TEXT`, all as high (`ITEM_H`); as in Zed,
/// buttons and menus are plain text, a soft background under the pointer or while open.
pub fn style(ui: &mut egui::Ui) {
    let s = ui.style_mut();
    for t in [egui::TextStyle::Body, egui::TextStyle::Button] {
        s.text_styles.insert(t, egui::FontId::proportional(UI_TEXT));
    }
    s.spacing.button_padding = egui::vec2(7.0, 3.0);
    s.spacing.interact_size.y = ITEM_H;
    let w = &mut s.visuals.widgets;
    let soft = w.hovered.weak_bg_fill.gamma_multiply(0.7);
    w.inactive.weak_bg_fill = egui::Color32::TRANSPARENT;
    for v in [&mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
        v.bg_stroke = egui::Stroke::NONE;
        v.corner_radius = egui::CornerRadius::same(5);
        v.expansion = 0.0;
    }
    for v in [&mut w.hovered, &mut w.active, &mut w.open] {
        v.weak_bg_fill = soft;
    }
}

/// The title of a view, at the left of its bar.
pub fn title(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).size(UI_TEXT).color(ui.visuals().strong_text_color()));
}

/// « › » between two parts of a bar.
pub fn sep(ui: &mut egui::Ui) {
    ui.label(RichText::new("›").size(UI_TEXT).color(ui.visuals().weak_text_color()));
}

/// `add` with buttons without a frame until hovered, as the folders of the breadcrumb.
pub fn flat<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.scope(|ui| {
        let w = &mut ui.visuals_mut().widgets;
        for s in [&mut w.inactive, &mut w.open] {
            s.weak_bg_fill = egui::Color32::TRANSPARENT;
            s.bg_fill = egui::Color32::TRANSPARENT;
            s.bg_stroke = egui::Stroke::NONE;
        }
        add(ui)
    })
    .inner
}

/// A notice above a file (restricted mode, a tool to install, a conflict, a change on disk): one
/// discreet line on the background of the editor, text at 12, actions as flat buttons, a line
/// under it. No coloured band: the colour is only in its first word.
pub fn notice<R>(ui: &mut egui::Ui, id: impl std::hash::Hash + std::fmt::Debug, fill: egui::Color32, edge: egui::Color32, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let r = egui::Panel::top(egui::Id::unique(("notice", id)))
        .show_separator_line(false)
        .frame(egui::Frame::NONE.fill(fill).inner_margin(egui::Margin { left: 12, right: 10, top: 3, bottom: 3 }))
        .show(ui, |ui| {
            let s = ui.style_mut();
            for t in [egui::TextStyle::Body, egui::TextStyle::Button] {
                s.text_styles.insert(t, egui::FontId::proportional(12.0));
            }
            flat(ui, add)
        });
    let rect = r.response.rect;
    ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, egui::Stroke::new(1.0, edge));
    ui.ctx().data_mut(|d| *d.get_temp_mut_or_default::<u64>(notices_id()) += 1);
    r.inner
}

fn notices_id() -> egui::Id {
    egui::Id::unique("notices_shown")
}

/// How many banners (`notice`) were drawn so far: compared before and after a call, it tells
/// whether that call showed one.
pub fn notices(ctx: &egui::Context) -> u64 {
    ctx.data(|d| d.get_temp::<u64>(notices_id()).unwrap_or(0))
}

/// The right of a header, drawn first in a right-to-left layout: ⋯ at the end, then ⇱ / ⇲ for a
/// view that can be in both places (`place`: Some(true) when it is in an editor tab), then ⟳ when
/// `refresh` gives its tooltip. `more` fills the ⋯ menu (its secondary actions and options). What
/// the caller adds after it goes on their left.
pub fn controls(ui: &mut egui::Ui, place: Option<bool>, refresh: Option<&str>, more: Option<&mut dyn FnMut(&mut egui::Ui)>) -> Option<BarAct> {
    let mut act = None;
    if let Some(more) = more {
        ui.menu_button(RichText::new("⋯").strong(), |ui| {
            ui.set_min_width(240.0);
            more(ui);
        })
        .response
        .on_hover_text(t!("Autres actions et options", "Other actions and options"));
    }
    if let Some(big) = place {
        let (kind, tip) = if big {
            (crate::icons::Layout::ToBottom, t!("Dans le panneau du bas", "In the bottom panel"))
        } else {
            (crate::icons::Layout::ToTab, t!("En grand, dans un onglet de l'éditeur", "Large, in an editor tab"))
        };
        if crate::icons::layout_button(ui, kind, tip).clicked() {
            act = Some(BarAct::Move(!big));
        }
    }
    if let Some(tip) = refresh {
        if ui.button("⟳").on_hover_text(tip).clicked() {
            act = Some(BarAct::Refresh);
        }
    }
    act
}

/// The repository (or folder) a view works on, large and tinted at the left of its header, so it is not
/// mistaken for another. With several, a click lists them (filterable); returns the index chosen.
pub fn repo_chip(ui: &mut egui::Ui, id_salt: impl std::hash::Hash + std::fmt::Debug, name: &str, items: &[String], current: Option<usize>) -> Option<usize> {
    let text = RichText::new(name).size(UI_TEXT).color(ui.visuals().strong_text_color());
    if items.len() > 1 {
        return flat(ui, |ui| crate::pick::combo(ui, id_salt, text, items, current));
    }
    // a single repository: nothing to pick here, say where to go instead
    ui.label(text).on_hover_text(t!(
        "Le seul dépôt du dossier ouvert. Pour un autre projet : Fichier → Changer de projet…",
        "The only repository of the opened folder. For another project: File → Switch project…"
    ));
    None
}
