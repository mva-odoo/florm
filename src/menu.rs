//! The menus of Florm (right click, ▾ buttons, drop-down lists): flat rows from edge to edge, as
//! those of the tree, in place of egui's.

use eframe::egui::{self, containers::menu, Popup, Response, Ui};

fn rows(s: &mut egui::Style) {
    menu::menu_style(s);
    for t in [egui::TextStyle::Body, egui::TextStyle::Button] {
        s.text_styles.insert(t, egui::FontId::proportional(13.5));
    }
    s.spacing.menu_margin = egui::Margin::same(5);
    s.spacing.button_padding = egui::vec2(8.0, 4.0);
    s.spacing.interact_size.y = 26.0;
    s.spacing.item_spacing.y = 0.0;
}

pub fn style() -> egui::style::StyleModifier {
    rows.into()
}

/// `p` with these rows, its submenus too.
pub fn popup(p: Popup<'_>) -> Popup<'_> {
    let config = menu::MenuConfig::new().style(rows);
    p.style(rows).info(egui::UiStackInfo::new(egui::UiKind::Menu).with_tag_value(menu::MenuConfig::MENU_CONFIG_TAG, config))
}

pub trait MenuExt {
    /// `Ui::menu_button`, with the rows of Florm.
    fn menu<'a, R>(&mut self, atoms: impl egui::IntoAtoms<'a>, f: impl FnOnce(&mut Ui) -> R) -> egui::InnerResponse<Option<R>>;
}

impl MenuExt for Ui {
    fn menu<'a, R>(&mut self, atoms: impl egui::IntoAtoms<'a>, f: impl FnOnce(&mut Ui) -> R) -> egui::InnerResponse<Option<R>> {
        if menu::is_in_menu(self) {
            return self.menu_button(atoms, f);
        }
        let (r, inner) = menu::MenuButton::new(atoms).config(menu::MenuConfig::new().style(rows)).ui(self, f);
        egui::InnerResponse::new(inner.map(|i| i.inner), r)
    }
}

pub trait RightMenu {
    /// `Response::context_menu`, with the rows of Florm.
    fn right_menu(&self, f: impl FnOnce(&mut Ui));
}

impl RightMenu for Response {
    fn right_menu(&self, f: impl FnOnce(&mut Ui)) {
        popup(Popup::context_menu(self)).show(f);
    }
}
