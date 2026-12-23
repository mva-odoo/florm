//! Preferences page and editable shortcuts.

use super::*;

mod accounts;
mod languages;
mod trusted;
pub(super) use accounts::AccountsUi;

/// A theme in the preferences: its background with a few lines of "code" in its colors.
fn theme_card(ui: &mut egui::Ui, name: &str, pv: &highlight::ThemePreview, selected: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(168.0, 92.0), Sense::click());
    let p = ui.painter();
    let stroke = if selected {
        egui::Stroke::new(2.5_f32, ui.visuals().selection.stroke.color)
    } else if resp.hovered() {
        egui::Stroke::new(1.5_f32, ui.visuals().weak_text_color())
    } else {
        egui::Stroke::new(1.0_f32, ui.visuals().widgets.noninteractive.bg_stroke.color)
    };
    p.rect_filled(rect, 8.0, pv.bg);
    // lines of "code"
    let bars: [(f32, f32, Color32); 4] = [(10.0, 50.0, pv.code[0]), (64.0, 60.0, pv.fg), (10.0, 80.0, pv.code[1]), (24.0, 60.0, pv.code[2])];
    for (k, (x, w, c)) in bars.iter().enumerate() {
        let y = rect.top() + 12.0 + k as f32 * 11.0;
        p.rect_filled(egui::Rect::from_min_size(egui::pos2(rect.left() + x, y), egui::vec2(*w, 5.0)), 2.5, *c);
    }
    p.rect_filled(egui::Rect::from_min_size(egui::pos2(rect.right() - 26.0, rect.top() + 10.0), egui::vec2(16.0, 16.0)), 8.0, pv.accent);
    let band = egui::Rect::from_min_max(egui::pos2(rect.left(), rect.bottom() - 26.0), rect.max);
    let band_bg = icons::mix(pv.bg, pv.fg, 0.08);
    p.rect_filled(band, egui::CornerRadius { nw: 0, ne: 0, sw: 8, se: 8 }, band_bg);
    p.with_clip_rect(band.shrink(4.0)).text(band.left_center() + egui::vec2(10.0, 0.0), Align2::LEFT_CENTER, name, egui::FontId::proportional(12.5), pv.fg);
    p.rect_stroke(rect, 8.0, stroke, egui::StrokeKind::Middle);
    resp
}

/// iOS-like switch.
fn toggle_switch(ui: &mut egui::Ui, on: &mut bool) -> egui::Response {
    let size = egui::vec2(36.0, 20.0);
    let (rect, mut resp) = ui.allocate_exact_size(size, Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool_responsive(resp.id, *on);
    let v = ui.visuals();
    let off_bg = v.widgets.inactive.bg_fill;
    let on_bg = v.selection.stroke.color;
    let mix = |a: Color32, b: Color32| {
        let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t) as u8;
        Color32::from_rgb(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
    };
    ui.painter().rect_filled(rect, rect.height() / 2.0, mix(off_bg, on_bg));
    let x = egui::lerp((rect.left() + 10.0)..=(rect.right() - 10.0), t);
    ui.painter().circle_filled(egui::pos2(x, rect.center().y), 7.0, Color32::WHITE);
    resp
}

/// Search filter + section header shown only above the first visible row.
struct RowCtx {
    filter: String,
    header: Option<(String, Color32)>,
}

impl RowCtx {
    fn matches(&self, texts: &[&str]) -> bool {
        let f = self.filter.to_lowercase();
        f.is_empty() || texts.iter().any(|t| t.to_lowercase().contains(&f))
    }

    fn header(&mut self, ui: &mut egui::Ui) {
        if let Some((h, color)) = self.header.take() {
            ui.add_space(14.0);
            ui.label(RichText::new(h).small().strong().color(color));
        }
    }
}

/// Title of a group of settings with a line under it, to set the groups apart. Not shown while
/// searching: the rows found are listed under their section.
fn pref_group(ui: &mut egui::Ui, rc: &RowCtx, title: &str, color: Color32) {
    if !rc.filter.is_empty() {
        return;
    }
    ui.add_space(26.0);
    ui.label(RichText::new(title).size(15.5).strong().color(color));
    ui.add_space(2.0);
    let r = ui.available_rect_before_wrap();
    ui.painter().line_segment([egui::pos2(r.left(), r.top()), egui::pos2(r.right(), r.top())], egui::Stroke::new(1.5_f32, color.gamma_multiply(0.6)));
}

/// « Installé » in green, or « Non installé ».
fn install_state(ui: &mut egui::Ui, installed: bool) {
    if installed {
        ui.label(RichText::new(t!("Installé", "Installed")).color(ok()));
    } else {
        ui.label(RichText::new(t!("Non installé", "Not installed")).weak());
    }
}

/// The codes typed in a field: separated by commas or spaces.
fn codes_of(text: &str) -> Vec<String> {
    text.split(|c: char| c == ',' || c.is_whitespace()).filter(|c| !c.is_empty()).map(String::from).collect()
}

/// One setting: title + explanation on the left, control on the right.
/// Hidden when it does not match the search filter.
fn pref_row(ui: &mut egui::Ui, rc: &mut RowCtx, title: &str, desc: &str, control: impl FnOnce(&mut egui::Ui)) {
    if !rc.matches(&[title, desc]) {
        return;
    }
    rc.header(ui);
    ui.add_space(10.0);
    // a narrow page (Florm on half the screen): the control under the text, it would cover it
    if ui.available_width() < 560.0 {
        ui.label(RichText::new(title).strong());
        if !desc.is_empty() {
            ui.add(egui::Label::new(RichText::new(desc).weak().size(12.5)).wrap());
        }
        ui.add_space(4.0);
        ui.horizontal_wrapped(control);
        ui.add_space(10.0);
        let r = ui.available_rect_before_wrap();
        ui.painter().line_segment(
            [egui::pos2(r.left(), r.top()), egui::pos2(r.right(), r.top())],
            egui::Stroke::new(1.0_f32, ui.visuals().widgets.noninteractive.bg_stroke.color),
        );
        return;
    }
    ui.horizontal(|ui| {
        let text_w = (ui.available_width() - 300.0).max(200.0);
        ui.vertical(|ui| {
            ui.set_width(text_w);
            ui.label(RichText::new(title).strong());
            if !desc.is_empty() {
                ui.label(RichText::new(desc).weak().size(12.5));
            }
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), control);
    });
    ui.add_space(10.0);
    let r = ui.available_rect_before_wrap();
    ui.painter().line_segment(
        [egui::pos2(r.left(), r.top()), egui::pos2(r.right(), r.top())],
        egui::Stroke::new(1.0_f32, ui.visuals().widgets.noninteractive.bg_stroke.color),
    );
}

/// A row whose control is too wide for the right of the text (a field and several buttons): it
/// goes under the text.
fn pref_row_wide(ui: &mut egui::Ui, rc: &mut RowCtx, title: &str, desc: &str, control: impl FnOnce(&mut egui::Ui)) {
    if !rc.matches(&[title, desc]) {
        return;
    }
    rc.header(ui);
    ui.add_space(10.0);
    ui.label(RichText::new(title).strong());
    if !desc.is_empty() {
        ui.add(egui::Label::new(RichText::new(desc).weak().size(12.5)).wrap());
    }
    ui.add_space(4.0);
    ui.horizontal_wrapped(control);
    ui.add_space(10.0);
    let r = ui.available_rect_before_wrap();
    ui.painter().line_segment(
        [egui::pos2(r.left(), r.top()), egui::pos2(r.right(), r.top())],
        egui::Stroke::new(1.0_f32, ui.visuals().widgets.noninteractive.bg_stroke.color),
    );
}

impl App {
    pub(super) fn prefs_ui(&mut self, ui: &mut egui::Ui) {
        // the list of sections on the page's background (white with a light theme), a thin line
        // between them and the settings
        let panel = self.hl.colors.bg;
        egui::Panel::left("prefs_nav")
            .exact_size(210.0)
            .resizable(false)
            .show_separator_line(true)
            .frame(egui::Frame::NONE.fill(panel).inner_margin(egui::Margin::symmetric(12, 16)))
            .show(ui, |ui| {
                ui.label(RichText::new(t!("Préférences", "Preferences")).size(19.0).strong());
                ui.add_space(12.0);
                // the languages under « Langages », as in Zed: each one its page
                let langs: Vec<String> = if self.prefs.section == PrefSection::Languages { self.packs.list.iter().map(|p| p.name.clone()).collect() } else { Vec::new() };
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    let item = |ui: &mut egui::Ui, label: &str, selected: bool, indent: f32, size: f32, h: f32| {
                        let (rect, r) = ui.allocate_exact_size(egui::vec2(ui.available_width(), h), Sense::click());
                        let v = ui.visuals();
                        if selected {
                            ui.painter().rect_filled(rect, 7.0, v.selection.bg_fill);
                        } else if r.hovered() {
                            ui.painter().rect_filled(rect, 7.0, v.widgets.hovered.weak_bg_fill);
                        }
                        let color = if selected { v.strong_text_color() } else { v.text_color() };
                        ui.painter().with_clip_rect(rect).text(egui::pos2(rect.left() + 12.0 + indent, rect.center().y), Align2::LEFT_CENTER, label, egui::FontId::proportional(size), color);
                        ui.add_space(2.0);
                        r.clicked()
                    };
                    for (sec, fr, en) in PREF_SECTIONS {
                        let selected = self.prefs.section == sec && self.prefs.filter.is_empty() && (sec != PrefSection::Languages || self.prefs.lang.is_none());
                        if item(ui, t!(fr, en), selected, 0.0, 14.0, 32.0) {
                            self.prefs.section = sec;
                            self.prefs.lang = None;
                            self.prefs.filter.clear();
                        }
                        if sec == PrefSection::Languages {
                            for name in &langs {
                                let selected = self.prefs.filter.is_empty() && self.prefs.lang.as_deref() == Some(name.as_str());
                                if item(ui, name, selected, 14.0, 13.0, 26.0) {
                                    self.prefs.lang = Some(name.clone());
                                    self.prefs.filter.clear();
                                }
                            }
                        }
                    }
                });
            });
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(self.hl.colors.bg).inner_margin(egui::Margin::symmetric(28, 18)))
            .show(ui, |ui| {
                crate::input::add(ui,
                    egui::TextEdit::singleline(&mut self.prefs.filter)
                        .hint_text(t!("Rechercher un réglage…", "Search a setting…"))
                        .desired_width(420.0)
                        .font(egui::FontId::proportional(15.0)),
                );
                ui.add_space(8.0);
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    ui.set_max_width(ui.available_width().min(860.0));
                    let sections: Vec<PrefSection> = if !self.prefs.filter.is_empty() { PREF_SECTIONS.iter().map(|(s, _, _)| *s).collect() } else { vec![self.prefs.section] };
                    let searching = !self.prefs.filter.is_empty();
                    for sec in sections {
                        let name = PREF_SECTIONS.iter().find(|(s, _, _)| *s == sec).map(|(_, fr, en)| t!(*fr, *en)).unwrap_or("");
                        let mut rc = RowCtx { filter: self.prefs.filter.clone(), header: None };
                        if searching {
                            rc.header = Some((name.to_uppercase(), self.hl.colors.accent));
                        } else if let Some(lang) = self.prefs.lang.clone().filter(|_| sec == PrefSection::Languages) {
                            // a language's page: back to all the languages above its name
                            if ui.link(RichText::new(t!("‹ Tous les langages", "‹ All the languages")).small()).clicked() {
                                self.prefs.lang = None;
                            }
                            ui.label(RichText::new(lang).size(22.0).strong());
                        } else {
                            ui.label(RichText::new(name).size(22.0).strong());
                            ui.add_space(4.0);
                        }
                        self.prefs_section(ui, sec, &mut rc);
                    }
                });
            });
    }

    /// The folder of the skills of Claude chosen (empty: the default one); the next
    /// conversations get its skills.
    pub(super) fn skills_dir_set(&mut self, dir: String) {
        self.settings.skills_dir = dir;
        crate::skills::set_dir(&self.settings.skills_dir);
        self.persist("skills_dir", config::toml_str(&self.settings.skills_dir));
        self.prefs.skills = None;
        let n = crate::skills::list().len();
        self.set_status(tf!("Skills de Claude : {n} dans {}, pour les prochaines conversations", "Claude's skills: {n} in {}, for the next conversations", crate::skills::dir().display()));
    }

    fn prefs_section(&mut self, ui: &mut egui::Ui, sec: PrefSection, rc: &mut RowCtx) {
        let before = self.settings.clone();
        let mut actions: Vec<Cmd> = Vec::new();
        // Copilot asked where it stands once the preferences show it
        if sec == PrefSection::Editor && self.ai.copilot.is_none() && !self.ai.copilot_busy {
            self.copilot_check();
        }
        let (copilot, copilot_busy, copilot_code, self_accent) = (self.ai.copilot.clone(), self.ai.copilot_busy, self.ai.copilot_code.clone(), self.hl.colors.accent);
        let mut copilot_act: Option<CopilotAct> = None;
        let s = &mut self.settings;
        // to write in the log once the settings are no longer borrowed
        let mut note: Option<String> = None;
        match sec {
            // turned off: only the switch to turn it back on
            PrefSection::PullRequests | PrefSection::Claude if !feature_enabled(s, sec) => feature_toggle(ui, rc, sec, s),
            PrefSection::Appearance => {
                pref_row(ui, rc, t!("Langue", "Language"), t!("Langue des menus, des panneaux et des messages (Language).", "Language of the menus, panels and messages (Langue)."), |ui| {
                    let cur = crate::i18n::from_code(&s.language);
                    egui::ComboBox::from_id_salt("pref_language").selected_text(crate::i18n::name(cur)).width(220.0).popup_style(crate::menu::style()).show_ui(ui, |ui| {
                        for (l, code, name) in crate::i18n::LANGS {
                            if ui.selectable_label(cur == l, name).clicked() {
                                s.language = code.to_string();
                            }
                        }
                    });
                });
                // the previews of the themes, worked out again only when the themes change
                if self.prefs.themes.as_ref().is_none_or(|(g, _, _)| *g != self.hl.generation) {
                    let theme_dirs = config::theme_dirs();
                    let names = self.hl.theme_names();
                    let user: HashSet<String> = names.iter().filter(|n| theme_dirs.iter().any(|d| d.join(format!("{n}.tmTheme")).is_file())).cloned().collect();
                    let list = names.into_iter().map(|n| (n.clone(), self.hl.preview(&n))).collect();
                    self.prefs.themes = Some((self.hl.generation, list, user));
                }
                let (_, themes, user_themes) = self.prefs.themes.clone().unwrap_or_default();
                pref_row(ui, rc, t!("Thème", "Theme"), t!("Couleurs de l'éditeur et de l'interface. Les .tmTheme du dossier « themes » de la configuration sont listés aussi.", "Colors of the editor and of the interface. The .tmTheme files of the “themes” folder of the configuration are listed too."), |ui| {
                    egui::ComboBox::from_id_salt("pref_theme").selected_text(&s.theme).width(220.0).popup_style(crate::menu::style()).show_ui(ui, |ui| {
                        for (t, _) in &themes {
                            ui.selectable_value(&mut s.theme, t.clone(), t);
                        }
                    });
                });
                if rc.matches(&[t!("Thème", "Theme"), t!("couleurs", "colors"), t!("aperçu", "preview")]) {
                    // the themes side by side, with a few colors of each: a click chooses it
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(10.0, 10.0);
                        for (name, pv) in &themes {
                            let Some(pv) = pv else { continue };
                            if theme_card(ui, name, pv, s.theme == *name).clicked() {
                                s.theme = name.clone();
                            }
                        }
                    });
                    ui.add_space(8.0);
                }
                // a theme of one's own: the colors of the current one, changed here
                let user_theme = |name: &str| user_themes.contains(name);
                let current_is_user = user_theme(&s.theme);
                let mut theme_act = None;
                let mut drop_theme = false;
                if self.prefs.theme_draft.is_none() {
                    pref_row_wide(ui, rc, t!("Couleurs du thème", "Theme colors"), t!("Un thème à toi : les couleurs de l'éditeur et du code, à partir du thème choisi, enregistré dans le dossier « themes » de la configuration.", "A theme of your own: the colors of the editor and of the code, starting from the chosen theme, saved in the “themes” folder of the configuration."), |ui| {
                        if current_is_user && ui.button(t!("Supprimer ce thème", "Delete this theme")).clicked() {
                            drop_theme = true;
                        }
                        let label = if current_is_user { t!("Modifier ce thème", "Edit this theme").to_string() } else { tf!("Créer un thème à partir de « {} »", "Create a theme from “{}”", s.theme) };
                        if ui.button(label).clicked() {
                            theme_act = Some(None);
                        }
                    });
                } else if rc.matches(&[t!("Couleurs du thème", "Theme colors"), t!("thème", "theme"), t!("couleurs", "colors")]) {
                    let builtin: Vec<String> = self.hl.theme_names().into_iter().filter(|n| !user_theme(n)).collect();
                    let accent = self.hl.colors.accent;
                    if let Some(d) = self.prefs.theme_draft.as_mut() {
                        ui.add_space(10.0);
                        theme_act = d.ui(ui, &builtin, accent).map(Some);
                    }
                }
                if theme_act.is_some() {
                    self.prefs.themes = None;
                }
                match theme_act {
                    // start from the current theme
                    Some(None) => self.prefs.theme_draft = Some(theme_edit::ThemeDraft::from_current(&self.hl, current_is_user)),
                    Some(Some(theme_edit::ThemeAct::Changed)) => {
                        if let Some(d) = &self.prefs.theme_draft {
                            if self.hl.add_theme_xml(&d.name, &d.to_tmtheme()).is_ok() {
                                self.hl.set_theme(&d.name);
                            }
                        }
                    }
                    Some(Some(theme_edit::ThemeAct::Save)) => {
                        if let Some(d) = self.prefs.theme_draft.take() {
                            let xml = d.to_tmtheme();
                            let path = d.path();
                            let written = std::fs::create_dir_all(config::themes_dir()).and_then(|_| std::fs::write(&path, &xml));
                            match written {
                                Ok(()) => {
                                    let name = path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or(d.name);
                                    let _ = self.hl.add_theme_xml(&name, &xml);
                                    self.hl.set_theme(&name);
                                    s.theme = name;
                                }
                                Err(e) => note = Some(tf!("Thème non enregistré : {e}", "Theme not saved: {e}")),
                            }
                        }
                    }
                    Some(Some(theme_edit::ThemeAct::Cancel)) => {
                        if let Some(d) = self.prefs.theme_draft.take() {
                            if !user_theme(&d.name) {
                                self.hl.remove_theme(&d.name);
                            }
                        }
                        self.hl.set_theme(&s.theme);
                    }
                    None => {}
                }
                if drop_theme {
                    self.prefs.themes = None;
                    for d in &config::theme_dirs() {
                        let _ = std::fs::remove_file(d.join(format!("{}.tmTheme", s.theme)));
                    }
                    self.hl.remove_theme(&s.theme);
                    s.theme = "Florm".into();
                }
                let theme_accent = self.hl.preview(&s.theme).map(|p| p.accent).unwrap_or(self.hl.colors.accent);
                pref_row(ui, rc, t!("Couleur d'accentuation", "Accent color"), t!("Boutons principaux, onglet actif, sélection dans les listes. Par défaut celle du thème.", "Main buttons, active tab, selection in lists. By default the theme's."), |ui| {
                    let mut c = highlight::parse_hex(&s.accent_color).unwrap_or(theme_accent);
                    if egui::color_picker::color_edit_button_srgba(ui, &mut c, egui::color_picker::Alpha::Opaque).changed() {
                        s.accent_color = highlight::to_hex(c);
                    }
                    for (hex, tip) in [("#4F8CFF", t!("Bleu", "Blue")), ("#2EA043", t!("Vert", "Green")), ("#D2A8FF", t!("Violet", "Purple")), ("#F0883E", "Orange"), ("#E5534B", t!("Rouge", "Red")), ("#39C5CF", "Cyan")] {
                        let col = highlight::parse_hex(hex).unwrap();
                        let (r, resp) = ui.allocate_exact_size(egui::vec2(18.0, 18.0), Sense::click());
                        ui.painter().circle_filled(r.center(), 8.0, col);
                        if s.accent_color.eq_ignore_ascii_case(hex) {
                            ui.painter().circle_stroke(r.center(), 9.5, egui::Stroke::new(1.5_f32, ui.visuals().strong_text_color()));
                        }
                        if resp.on_hover_text(tip).clicked() {
                            s.accent_color = hex.to_string();
                        }
                    }
                    if !s.accent_color.is_empty() && ui.small_button(t!("↺ Celle du thème", "↺ The theme's")).clicked() {
                        s.accent_color.clear();
                    }
                });
                pref_row(ui, rc, t!("Contraste du texte", "Text contrast"), t!("Les couleurs du texte (code et interface). Vers la droite : plus de contraste, texte plus foncé sur un thème clair, plus clair sur un thème sombre. Vers la gauche : texte adouci, qui paraît moins gras.", "The colors of the text (code and interface). To the right: more contrast, darker text on a light theme, brighter on a dark one. To the left: softened text, which looks less bold."), |ui| {
                    // kept as a softness (`text_softness`): more contrast is a negative softness
                    let mut pct = (-s.text_softness * 100.0).round();
                    if ui.add(egui::Slider::new(&mut pct, -40.0..=40.0).step_by(5.0).suffix(" %")).changed() {
                        s.text_softness = -pct / 100.0;
                    }
                });
                pref_row(ui, rc, t!("Taille du texte", "Text size"), t!("Taille de la police de l'éditeur (Ctrl+= / Ctrl+- aussi).", "Font size of the editor (Ctrl+= / Ctrl+- too)."), |ui| {
                    ui.add(egui::Slider::new(&mut s.font_size, 9.0..=28.0).step_by(0.5).suffix(" px"));
                });
                pref_row(ui, rc, t!("Taille du texte de l'arborescence", "File tree text size"), t!("Les noms des fichiers et des dossiers ; la hauteur des lignes suit.", "The names of the files and folders; the height of the rows follows."), |ui| {
                    ui.add(egui::Slider::new(&mut s.tree_font_size, 9.0..=28.0).step_by(0.5).suffix(" px"));
                });
                // a list, not a slider: it would move under the pointer as the window changes size
                pref_row(ui, rc, t!("Taille de l'interface", "Interface size"), t!("Agrandit ou réduit toute la fenêtre : menus, panneaux, icônes, et aussi le code et l'arborescence.", "Makes the whole window larger or smaller: menus, panels, icons, and also the code and the file tree."), |ui| {
                    egui::ComboBox::from_id_salt("ui_scale").selected_text(format!("{} %", s.ui_scale)).popup_style(crate::menu::style()).show_ui(ui, |ui| {
                        for pct in [80, 90, 100, 110, 125, 150] {
                            ui.selectable_value(&mut s.ui_scale, pct, format!("{pct} %"));
                        }
                    });
                });
                pref_row(ui, rc, t!("Interligne", "Line height"), t!("La hauteur des lignes de l'éditeur, comme dans Zed : confortable (1,618 × la taille du texte), standard (1,3), ou une valeur à choisir.", "The height of the editor's lines, as in Zed: comfortable (1.618 × the text size), standard (1.3), or a value of your own."), |ui| {
                    let (comfy, std) = (config::LINE_COMFORTABLE, config::LINE_STANDARD);
                    let named = |h: f32, v: f32| (h - v).abs() < 0.005;
                    let mut custom = !named(s.line_height, comfy) && !named(s.line_height, std);
                    ui.horizontal(|ui| {
                        if ui.selectable_label(named(s.line_height, comfy), t!("Confortable", "Comfortable")).clicked() {
                            s.line_height = comfy;
                        }
                        if ui.selectable_label(named(s.line_height, std), t!("Standard", "Standard")).clicked() {
                            s.line_height = std;
                        }
                        if ui.selectable_label(custom, t!("Autre", "Custom")).clicked() && !custom {
                            s.line_height = 1.5;
                            custom = true;
                        }
                        if custom {
                            ui.add(egui::Slider::new(&mut s.line_height, 1.0..=2.5).step_by(0.05));
                        }
                    });
                });
                if self.prefs.font_list.is_none() && !self.prefs.font_list_loading {
                    self.prefs.font_list_loading = true;
                    self.jobs.spawn(|| JobResult::Fonts(crate::fonts::scan()));
                }
                let fonts = self.prefs.font_list.clone();
                let font_combo = |ui: &mut egui::Ui, id: &str, value: &mut String, mono_only: bool, default: &str| {
                    let shown = if value.is_empty() { tf!("Par défaut ({default})", "Default ({default})") } else { value.clone() };
                    egui::ComboBox::from_id_salt(id).selected_text(shown).width(260.0).height(400.0).popup_style(crate::menu::style()).show_ui(ui, |ui| {
                        ui.selectable_value(value, String::new(), tf!("Par défaut ({default})", "Default ({default})"));
                        match &fonts {
                            None => {
                                spinner(ui);
                            }
                            Some(list) => {
                                for f in list.iter().filter(|f| !mono_only || f.mono) {
                                    ui.selectable_value(value, f.family.clone(), &f.family);
                                }
                            }
                        }
                    });
                };
                let def_editor = crate::fonts::default_editor_font().first().copied().unwrap_or("IBM Plex Mono");
                let def_ui = crate::fonts::default_ui_font().first().copied().unwrap_or("IBM Plex Sans");
                pref_row(ui, rc, t!("Police de l'éditeur", "Editor font"), t!("Polices à chasse fixe installées sur le système (code, terminal).", "Monospaced fonts installed on the system (code, terminal)."), |ui| {
                    font_combo(ui, "editor_font", &mut s.editor_font, true, def_editor);
                });
                pref_row(ui, rc, t!("Police de l'interface", "Interface font"), t!("Menus, panneaux, onglets.", "Menus, panels, tabs."), |ui| {
                    font_combo(ui, "ui_font", &mut s.ui_font, false, def_ui);
                });
                pref_row(ui, rc, "Minimap", t!("Aperçu du fichier à droite de l'éditeur.", "Overview of the file on the right of the editor."), |ui| {
                    toggle_switch(ui, &mut s.show_minimap);
                });
                pref_row(ui, rc, t!("Orthographe", "Spelling"), t!("Souligne en pointillés les mots inconnus du Markdown, des commentaires du code et des messages de commit, en français et en anglais ; Ctrl+. propose des corrections ou ajoute le mot à ton dictionnaire. Les dictionnaires (Grammalecte, SCOWL) sont téléchargés la première fois.", "Underlines with dots the unknown words of the Markdown, the comments of the code and the commit messages, in French and English; Ctrl+. offers corrections or adds the word to your dictionary. The dictionaries (Grammalecte, SCOWL) are downloaded the first time."), |ui| {
                    toggle_switch(ui, &mut s.spell_check);
                    if let Some(e) = crate::spell::failure() {
                        ui.label(RichText::new(tf!("⚠ Dictionnaires non téléchargés : {e} (réessayé au prochain démarrage)", "⚠ Dictionaries not downloaded: {e} (tried again at the next start)")).small().color(ui.visuals().error_fg_color));
                    }
                });
                pref_row(ui, rc, t!("Retour à la ligne automatique", "Word wrap"), t!("Les lignes plus longues que l'éditeur continuent sur les rangées suivantes, coupées après un espace et indentées comme la ligne (Alt+Z). Le fichier n'est pas modifié.", "Lines longer than the editor go on over the next rows, cut after a space and indented like the line (Alt+Z). The file is not changed."), |ui| {
                    toggle_switch(ui, &mut s.word_wrap);
                });
                pref_row(ui, rc, t!("Crochets colorés", "Colored brackets"), t!("Les parenthèses, crochets et accolades prennent une couleur par niveau d'imbrication (or, violet, bleu) : on voit tout de suite lequel ferme lequel.", "Parentheses, brackets and braces get a color per level of nesting (gold, purple, blue): you see at once which one closes which."), |ui| {
                    toggle_switch(ui, &mut s.rainbow_brackets);
                });
                pref_row(ui, rc, t!("Espaces visibles", "Visible whitespace"), t!("Un point pour chaque espace, une flèche pour chaque tabulation : pratique en Python ou en YAML.", "A dot for each space, an arrow for each tab: handy in Python or YAML."), |ui| {
                    toggle_switch(ui, &mut s.show_whitespace);
                });
                pref_row(ui, rc, t!("Classe et fonction figées en haut", "Sticky class and function"), t!("En défilant, les lignes class / def (ou les titres, les records…) qui contiennent le haut de l'écran y restent ; clic : y aller.", "While scrolling, the class / def lines (or the headings, the records…) containing the top of the screen stay there; click: go to it."), |ui| {
                    toggle_switch(ui, &mut s.sticky_scroll);
                });
                let rulers = &mut self.prefs.rulers;
                pref_row(ui, rc, t!("Règles verticales", "Vertical rulers"), t!("Lignes verticales aux colonnes données, séparées par des virgules (ex. 79, 120). Vide : aucune.", "Vertical lines at the given columns, separated by commas (e.g. 79, 120). Empty: none."), |ui| {
                    let r = crate::input::add(ui, egui::TextEdit::singleline(rulers).desired_width(120.0).font(egui::TextStyle::Monospace).hint_text("79, 120"));
                    if r.lost_focus() || r.changed() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        s.rulers = rulers.split(',').filter_map(|c| c.trim().parse().ok()).filter(|c| *c > 0).collect();
                    }
                });
                pref_row(ui, rc, t!("Barre de mise en forme Markdown", "Markdown toolbar"), t!("Au-dessus du texte d'un fichier .md : gras, italique, titres, listes, liens… autour de la sélection.", "Above the text of a .md file: bold, italic, headings, lists, links… around the selection."), |ui| {
                    toggle_switch(ui, &mut s.markdown_toolbar);
                });
                pref_row(ui, rc, t!("Fil d'Ariane", "Breadcrumbs"), t!("Dossier › fichier › classe › fonction au-dessus de l'éditeur ; clic sur un élément pour y aller.", "Folder › file › class › function above the editor; click an item to go to it."), |ui| {
                    toggle_switch(ui, &mut s.breadcrumbs);
                });
                let accent = self_accent;
                pref_group(ui, rc, t!("Curseur et marge", "Cursor and gutter"), accent);
                pref_row(ui, rc, t!("Forme du curseur", "Cursor shape"), t!("Une barre entre deux caractères, un bloc sur le caractère, ou un trait dessous.", "A bar between two characters, a block over the character, or a line under it."), |ui| {
                    let label = |k: &str| match k {
                        "block" => t!("Bloc", "Block"),
                        "underline" => t!("Souligné", "Underline"),
                        _ => t!("Barre", "Bar"),
                    };
                    egui::ComboBox::from_id_salt("pref_cursor_shape").selected_text(label(&s.cursor_shape)).popup_style(crate::menu::style()).show_ui(ui, |ui| {
                        for k in ["bar", "block", "underline"] {
                            ui.selectable_value(&mut s.cursor_shape, k.to_string(), label(k));
                        }
                    });
                });
                pref_row(ui, rc, t!("Curseur clignotant", "Blinking cursor"), t!("Il clignote quand on ne tape pas (toujours visible juste après une frappe).", "It blinks when you are not typing (always visible right after a key)."), |ui| {
                    toggle_switch(ui, &mut s.cursor_blink);
                });
                pref_row(ui, rc, t!("Ligne du curseur surlignée", "Current line highlight"), t!("Un fond un peu plus marqué sur la ligne du curseur.", "A slightly stronger background on the cursor's line."), |ui| {
                    toggle_switch(ui, &mut s.current_line_highlight);
                });
                pref_row(ui, rc, t!("Occurrences de la sélection", "Selection occurrences"), t!("Les autres endroits où se trouve le texte sélectionné sont encadrés.", "The other places where the selected text is are framed."), |ui| {
                    toggle_switch(ui, &mut s.selection_highlight);
                });
                pref_row(ui, rc, t!("Numéros de ligne", "Line numbers"), t!("Dans la marge à gauche du texte.", "In the gutter on the left of the text."), |ui| {
                    toggle_switch(ui, &mut s.line_numbers);
                });
                pref_row(ui, rc, t!("Numéros relatifs", "Relative numbers"), t!("Comptés depuis la ligne du curseur (pratique pour sauter de n lignes) ; la ligne du curseur garde son numéro.", "Counted from the cursor's line (handy to jump n lines); the cursor's line keeps its number."), |ui| {
                    toggle_switch(ui, &mut s.relative_line_numbers);
                });
                pref_row(ui, rc, t!("Guides d'indentation", "Indent guides"), t!("Des traits verticaux à chaque niveau d'indentation, plus marqué pour le bloc du curseur.", "Vertical lines at each indentation level, stronger for the block of the cursor."), |ui| {
                    toggle_switch(ui, &mut s.indent_guides);
                });
                pref_group(ui, rc, t!("Défilement", "Scrolling"), accent);
                pref_row(ui, rc, t!("Défiler après la fin du fichier", "Scroll past the end"), t!("La dernière ligne peut monter jusqu'en haut de l'éditeur.", "The last line can go up to the top of the editor."), |ui| {
                    toggle_switch(ui, &mut s.scroll_beyond_last_line);
                });
                pref_row(ui, rc, t!("Marge autour du curseur", "Margin around the cursor"), t!("Lignes gardées visibles entre le curseur et le haut ou le bas de l'éditeur quand il se déplace au clavier.", "Lines kept visible between the cursor and the top or the bottom of the editor when it moves with the keyboard."), |ui| {
                    ui.add(egui::Slider::new(&mut s.vertical_scroll_margin, 0..=10).suffix(t!(" lignes", " lines")));
                });
            }
            PrefSection::Editor => {
                if rc.filter.is_empty() {
                    ui.label(RichText::new(t!("Ces réglages valent pour tous les langages ; chacun peut avoir les siens (indentation, formatage, retour à la ligne…) dans Langages → sa page.", "These settings apply to all the languages; each one can have its own (indentation, formatting, wrapping…) in Languages → its page.")).weak().size(12.5));
                }
                pref_row(ui, rc, t!("Largeur des tabulations", "Tab width"), t!("Nombre de colonnes d'une tabulation et d'un niveau d'indentation.", "Number of columns of a tab and of an indentation level."), |ui| {
                    ui.add(egui::Slider::new(&mut s.tab_size, 1..=8));
                });
                pref_row(ui, rc, t!("Indenter avec des espaces", "Indent with spaces"), t!("Tab insère des espaces plutôt qu'un caractère de tabulation (les fichiers existants gardent leur style).", "Tab inserts spaces rather than a tab character (existing files keep their style)."), |ui| {
                    toggle_switch(ui, &mut s.translate_tabs_to_spaces);
                });
                pref_row(ui, rc, t!("Fermeture automatique", "Auto-close brackets"), t!("Ferme automatiquement ( [ { \" ' ` et entoure la sélection.", "Closes ( [ { \" ' ` automatically and surrounds the selection."), |ui| {
                    toggle_switch(ui, &mut s.auto_pair);
                });
                pref_row(ui, rc, t!("Tout au clavier (Alt seul)", "Everything from the keyboard (Alt alone)"), t!("Appuyer puis relâcher Alt, sans autre touche, met une ou deux lettres sur chaque bouton, onglet, case ou champ visible : les taper le clique. Échap ferme. Aussi dans la palette : « Clavier : des lettres sur tout ce qui se clique ».", "Pressing then releasing Alt, without another key, puts one or two letters on each visible button, tab, box or field: typing them clicks it. Escape closes. Also in the palette: “Keyboard: letters on everything clickable”."), |ui| {
                    toggle_switch(ui, &mut s.keyboard_hints);
                });
                pref_row(ui, rc, t!("Complétion par IA", "AI completion"), t!("Quand tu t'arrêtes de taper en fin de ligne, GitHub Copilot propose la suite en gris : Tab la prend, Échap ou une autre touche l'ignore (abonnement Copilot). Alt+\\ demande une proposition à tout moment, même désactivée.", "When you stop typing at the end of a line, GitHub Copilot suggests what follows in grey: Tab takes it, Escape or another key ignores it (Copilot plan). Alt+\\ asks for a suggestion at any time, even when turned off."), |ui| {
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            toggle_switch(ui, &mut s.ai_complete);
                            ui.label("GitHub Copilot");
                        });
                        // Copilot: where it stands, and the one step to take (install, sign in)
                        {
                            ui.horizontal_wrapped(|ui| {
                                if copilot_busy {
                                    spinner(ui);
                                }
                                match &copilot {
                                    None => {
                                        ui.label(RichText::new(t!("Vérification de Copilot…", "Checking Copilot…")).weak());
                                    }
                                    Some(Ok(st)) if st == "Missing" => {
                                        ui.label(RichText::new(t!("Copilot n'est pas installé.", "Copilot is not installed.")).color(warn()));
                                        if ui.add_enabled(!copilot_busy, egui::Button::new(t!("Installer Copilot (environ 160 Mo)", "Install Copilot (about 160 MB)"))).on_hover_text(t!("Florm télécharge le serveur officiel de GitHub Copilot dans son dossier, sans npm ni droits administrateur", "Florm downloads GitHub Copilot's official server into its folder, without npm nor admin rights")).clicked() {
                                            copilot_act = Some(CopilotAct::Install);
                                        }
                                    }
                                    Some(Ok(st)) if st == "OK" || st == "MaybeOk" => {
                                        ui.label(RichText::new(t!("✔ Connecté à GitHub", "✔ Signed in to GitHub")).color(ok()));
                                        if ui.add_enabled(!copilot_busy, egui::Button::new(t!("Se déconnecter", "Sign out")).small()).clicked() {
                                            copilot_act = Some(CopilotAct::SignOut);
                                        }
                                    }
                                    Some(Ok(st)) if st == "NotAuthorized" => {
                                        ui.label(RichText::new(t!("Ce compte GitHub n'a pas d'abonnement Copilot.", "This GitHub account has no Copilot plan.")).color(warn()));
                                        if ui.add_enabled(!copilot_busy, egui::Button::new(t!("Changer de compte", "Change account")).small()).clicked() {
                                            copilot_act = Some(CopilotAct::SignOut);
                                        }
                                    }
                                    Some(Ok(_)) => match &copilot_code {
                                        Some((code, uri)) => {
                                            ui.label(t!("Tape ce code sur GitHub (copié) :", "Type this code on GitHub (copied):"));
                                            ui.label(RichText::new(code).monospace().strong().color(self_accent));
                                            if ui.link(uri).clicked() {
                                                ui.ctx().open_url(egui::OpenUrl::new_tab(uri));
                                            }
                                        }
                                        None => {
                                            ui.label(RichText::new(t!("Pas connecté à GitHub.", "Not signed in to GitHub.")).color(warn()));
                                            if ui.add_enabled(!copilot_busy, egui::Button::new(t!("Se connecter à GitHub", "Sign in to GitHub"))).clicked() {
                                                copilot_act = Some(CopilotAct::SignIn);
                                            }
                                        }
                                    },
                                    Some(Err(e)) => {
                                        ui.label(RichText::new(e.lines().next().unwrap_or("")).color(err()));
                                        if ui.add_enabled(!copilot_busy, egui::Button::new("⟳").small()).on_hover_text(t!("Vérifier à nouveau", "Check again")).clicked() {
                                            copilot_act = Some(CopilotAct::Check);
                                        }
                                    }
                                }
                            });
                        }
                    });
                });
                pref_row(ui, rc, t!("Complétion pendant la frappe", "Completion while typing"), t!("La liste des suggestions s'ouvre seule après un point ou deux lettres ; sinon seulement avec Ctrl+Espace.", "The list of suggestions opens by itself after a dot or two letters; else only with Ctrl+Space."), |ui| {
                    toggle_switch(ui, &mut s.show_completions_on_input);
                });
                pref_row(ui, rc, t!("Documentation au survol", "Documentation on hover"), t!("Survoler un nom montre ce qu'en dit le serveur de langage (signature, documentation) ; les erreurs restent montrées.", "Hovering a name shows what the language server says about it (signature, documentation); the errors are still shown."), |ui| {
                    toggle_switch(ui, &mut s.hover_popover);
                });
                pref_row(ui, rc, t!("Indications dans le code", "Inlay hints"), t!("Les types et les noms des paramètres donnés par le serveur de langage, en gris dans le code (rust-analyzer, basedpyright, typescript-language-server, gopls, clangd).", "The types and the names of the parameters given by the language server, in grey in the code (rust-analyzer, basedpyright, typescript-language-server, gopls, clangd)."), |ui| {
                    toggle_switch(ui, &mut s.inlay_hints);
                });
                pref_row(ui, rc, t!("Coloration sémantique", "Semantic highlighting"), t!("Le serveur de langage colore ce que la syntaxe seule ne distingue pas : paramètres, propriétés, types, constantes, self (couleurs du thème).", "The language server colors what the syntax alone cannot tell apart: parameters, properties, types, constants, self (colors of the theme)."), |ui| {
                    toggle_switch(ui, &mut s.semantic_highlighting);
                });
                pref_row(ui, rc, t!("Actions en bout de ligne (CodeLens)", "Code lenses"), t!("Ce que le serveur de langage propose sur une ligne (« ▶ Run », « 3 implémentations »…), en bout de ligne, cliquable.", "What the language server offers on a line (“▶ Run”, “3 implementations”…), at the end of the line, clickable."), |ui| {
                    toggle_switch(ui, &mut s.code_lens);
                });
                pref_row(ui, rc, t!("Emmet", "Emmet"), t!("En HTML, JSX et XML, Tab après une abréviation écrit ses balises : ul>li.item*3, .card>h2+p, field[name=partner_id]. Tab passe ensuite d'un endroit à remplir au suivant.", "In HTML, JSX and XML, Tab after an abbreviation writes its tags: ul>li.item*3, .card>h2+p, field[name=partner_id]. Tab then goes from one place to fill to the next."), |ui| {
                    toggle_switch(ui, &mut s.emmet);
                });
                pref_row(ui, rc, t!("Casse intelligente", "Smart case"), t!("Une recherche (Ctrl+F, dans les fichiers) qui contient une majuscule respecte la casse ; tout en minuscules, elle l'ignore.", "A search (Ctrl+F, in files) with a capital letter is case sensitive; all in lower case, it ignores the case."), |ui| {
                    toggle_switch(ui, &mut s.smartcase_search);
                });
                pref_row(ui, rc, t!("Supprimer les espaces en fin de ligne", "Trim trailing whitespace"), t!("À chaque enregistrement.", "On every save."), |ui| {
                    toggle_switch(ui, &mut s.trim_trailing_whitespace_on_save);
                });
                pref_row(ui, rc, t!("Retour à la ligne final", "Final newline"), t!("Ajouté à l'enregistrement quand le fichier n'en a pas.", "Added on saving when the file has none."), |ui| {
                    toggle_switch(ui, &mut s.ensure_final_newline_on_save);
                });
                pref_row(ui, rc, t!("Enregistrement automatique", "Auto-save"), t!("« En quittant » enregistre les fichiers modifiés quand Florm perd le focus ou qu'on passe à un autre onglet ; « Après une pause », une seconde après la dernière touche. Les nouveaux fichiers sans nom ne sont pas concernés.", "“On leaving” saves the changed files when Florm loses the focus or another tab is shown; “After a pause”, a second after the last key. New files without a name are left out."), |ui| {
                    let label = |m: &str| match m {
                        "focus" => t!("En quittant", "On leaving"),
                        "delay" => t!("Après une pause", "After a pause"),
                        _ => t!("Non", "Off"),
                    };
                    if s.auto_save == "delay" {
                        ui.add(egui::DragValue::new(&mut s.auto_save_delay_ms).range(100..=60_000).speed(50).suffix(" ms"));
                    }
                    egui::ComboBox::from_id_salt("auto_save").selected_text(label(&s.auto_save)).popup_style(crate::menu::style()).show_ui(ui, |ui| {
                        for m in ["off", "focus", "delay"] {
                            ui.selectable_value(&mut s.auto_save, m.to_string(), label(m));
                        }
                    });
                });
                pref_row(ui, rc, t!("Formater à l'enregistrement", "Format on save"), t!("Python avec ruff (comme Ctrl+Alt+F) avant d'enregistrer ; les autres langages par leur serveur de langage, juste après.", "Python with ruff (like Ctrl+Alt+F) before saving; the other languages by their language server, right after."), |ui| {
                    toggle_switch(ui, &mut s.format_on_save);
                });
                pref_row(ui, rc, t!("Demander avant de quitter", "Ask before quitting"), t!("Même quand tout est enregistré.", "Even when everything is saved."), |ui| {
                    toggle_switch(ui, &mut s.confirm_quit);
                });
                pref_row(ui, rc, t!("Garder le travail non enregistré", "Keep unsaved work"), t!("À la fermeture (ou en changeant de projet), les modifications non enregistrées sont gardées et rouvertes ensuite, sans question, même sans dossier ouvert. Elles sont aussi copiées toutes les 30 secondes : après un plantage, on ne perd au plus que les dernières.", "When closing (or switching project), unsaved changes are kept and reopened later, without asking, even without an open folder. They are also copied every 30 seconds: after a crash, only the last ones can be lost."), |ui| {
                    toggle_switch(ui, &mut s.hot_exit);
                });
            }
            PrefSection::Git => {
                feature_toggle(ui, rc, sec, s);
                pref_row(ui, rc, t!("Branche et remote dans l'arborescence", "Branch and remote in the tree"), t!("Sur le dossier de chaque dépôt git : sa branche, la branche distante suivie (↑ à pousser, ↓ à récupérer) et le nombre de fichiers modifiés ; survol : les remotes.", "On the folder of each git repository: its branch, the tracked remote branch (↑ to push, ↓ to pull) and the number of changed files; hover: the remotes."), |ui| {
                    toggle_switch(ui, &mut s.tree_git_info);
                });
                pref_row(ui, rc, t!("Diff dans l'éditeur", "Diff in the editor"), t!("Tous les changements en permanence : lignes ajoutées en vert, anciennes en rouge, dans le code (Ctrl+Alt+D). Sans elle, un clic sur la marque de la marge (ou Ctrl+K Ctrl+D) en montre un seul.", "All the changes all the time: added lines in green, old ones in red, in the code (Ctrl+Alt+D). Without it, a click on the mark in the gutter (or Ctrl+K Ctrl+D) shows one."), |ui| {
                    toggle_switch(ui, &mut s.inline_diff);
                });
                pref_row(ui, rc, t!("Marques des changements", "Change marks"), t!("Dans la marge : vert ajouté, jaune modifié, rouge supprimé ; clic : voir le changement.", "In the gutter: green added, yellow changed, red deleted; click: see the change."), |ui| {
                    toggle_switch(ui, &mut s.git_gutter);
                });
                pref_row(ui, rc, t!("Blame de la ligne", "Line blame"), t!("Auteur et commit de la ligne courante en fin de ligne, dès le démarrage (Ctrl+Maj+B l'affiche ou le masque pour la session).", "Author and commit of the current line at the end of the line, from the start (Ctrl+Shift+B shows or hides it for the session)."), |ui| {
                    toggle_switch(ui, &mut s.inline_blame);
                });
            }
            PrefSection::PullRequests => {
                feature_toggle(ui, rc, sec, s);
                pref_row(ui, rc, t!("État affiché au départ", "State shown at the start"), t!("Les pull requests affichées à l'ouverture de la vue : ouvertes, fusionnées, fermées ou toutes.", "The pull requests shown when the view opens: open, merged, closed or all."), |ui| {
                    let cur = super::pulls::STATES.iter().find(|(k, _, _)| *k == s.pr_default_state).map_or("", |(_, fr, en)| t!(*fr, *en));
                    egui::ComboBox::from_id_salt("pref_pr_state").selected_text(cur).width(220.0).popup_style(crate::menu::style()).show_ui(ui, |ui| {
                        for (key, fr, en) in super::pulls::STATES {
                            if ui.selectable_label(s.pr_default_state == key, t!(fr, en)).clicked() {
                                s.pr_default_state = key.to_string();
                            }
                        }
                    });
                });
                pref_row(ui, rc, t!("Auteur affiché au départ", "Author shown at the start"), t!("Les pull requests affichées à l'ouverture de la vue : les miennes, toutes, à relire par moi ou relues par moi.", "The pull requests shown when the view opens: mine, all, to review by me or reviewed by me."), |ui| {
                    let k = crate::github::WHO_KEYS.iter().position(|k| *k == s.pr_default_who).unwrap_or(1);
                    egui::ComboBox::from_id_salt("pref_pr_who").selected_text(t!(crate::github::WHO[k].1, crate::github::WHO[k].2)).width(220.0).popup_style(crate::menu::style()).show_ui(ui, |ui| {
                        for (key, (_, fr, en)) in crate::github::WHO_KEYS.iter().zip(crate::github::WHO) {
                            if ui.selectable_label(s.pr_default_who == *key, t!(fr, en)).clicked() {
                                s.pr_default_who = key.to_string();
                            }
                        }
                    });
                });
                pref_row(ui, rc, t!("Conversations résolues", "Resolved conversations"), t!("Affichées dans une pull request, sinon masquées (le bouton « afficher les conversations résolues » reste disponible).", "Shown in a pull request, otherwise hidden (the “show resolved conversations” button stays available)."), |ui| {
                    toggle_switch(ui, &mut s.pr_show_resolved);
                });
                pref_row(ui, rc, t!("Nouvelle PR en brouillon", "New PR as a draft"), t!("La case « Brouillon » est cochée à la création d'une pull request.", "The “Draft” box is checked when a pull request is created."), |ui| {
                    toggle_switch(ui, &mut s.pr_draft);
                });
            }
            PrefSection::Claude => {
                feature_toggle(ui, rc, sec, s);
                pref_row(ui, rc, t!("Bac à sable pour les commandes", "Sandbox for the commands"), t!("Les commandes de Claude tournent isolées (le bac à sable de Claude Code) : elles n'écrivent que dans le projet, le réseau est filtré, tes clés SSH et tes jetons (gh, cloud…) restent hors de portée ; ce qui en a besoin (git push, ssh, gh…), Florm te le propose dans une carte sous la conversation, lancée seulement sur ton clic. Linux : paquets bubblewrap et socat ; macOS : intégré ; Windows : non disponible. Désactivé : aucun bac à sable, même si tes réglages de Claude Code en activent un. Les conversations ouvertes repartent avec le nouveau réglage, sans redémarrer Florm (celles qui travaillent, quand elles ont fini).", "Claude's commands run isolated (the sandbox of Claude Code): they write only in the project, the network is filtered, your SSH keys and tokens (gh, cloud…) stay out of reach; what needs them (git push, ssh, gh…), Florm offers it to you in a card under the conversation, run only on your click. Linux: bubblewrap and socat packages; macOS: built in; Windows: not available. Off: no sandbox, even if your settings of Claude Code turn one on. The open conversations start again with the new setting, without restarting Florm (those at work, once they are done)."), |ui| {
                    toggle_switch(ui, &mut s.claude_sandbox);
                    if cfg!(target_os = "linux") && s.claude_sandbox && (crate::lsp::in_path("bwrap").is_none() || crate::lsp::in_path("socat").is_none()) {
                        ui.label(RichText::new(t!("⚠ installe bubblewrap et socat", "⚠ install bubblewrap and socat")).small().color(warn()));
                    }
                });
                pref_row(ui, rc, t!("Claude a fini : clignoter", "Claude is done: blink"), t!("Quand Claude a fini de répondre et que sa conversation n'est pas affichée, son onglet clignote quelques secondes, puis reste vert jusqu'à ce que tu la regardes.", "When Claude is done answering and its conversation is not shown, its tab blinks a few seconds, then stays green until you look at it."), |ui| {
                    toggle_switch(ui, &mut s.claude_done_blink);
                });
                pref_row(ui, rc, t!("Largeur de la conversation", "Width of the conversation"), t!("Sur un écran large, la conversation peut garder des lignes d'au plus ce nombre de colonnes, centrée, pour mieux se lire. 0 : toute la largeur.", "On a wide screen, the conversation can keep lines of at most this many columns, centered, to read better. 0: the whole width."), |ui| {
                    ui.add(egui::DragValue::new(&mut s.claude_max_columns).range(0..=500).speed(1).custom_formatter(|v, _| if v == 0.0 { t!("toute la largeur", "whole width").to_string() } else { tf!("{v} colonnes", "{v} columns") }));
                });
                pref_row(ui, rc, t!("Mettre en pause les conversations au repos", "Pause the conversations at rest"), t!("Chaque conversation ouverte garde un processus claude, qui prend de la mémoire même quand elle ne fait rien. Une conversation au repos et non affichée depuis ce nombre de minutes l'arrête (💤 dans la liste) ; un clic dessus la reprend où elle en était, avec son contexte. Jamais une conversation qui travaille ou qui attend ta réponse. 0 : jamais.", "Each open conversation keeps a claude process, which takes memory even when it does nothing. A conversation at rest and not shown for this many minutes stops it (💤 in the list); a click on it takes it up where it was, with its context. Never a conversation at work or waiting for your answer. 0: never."), |ui| {
                    ui.add(egui::DragValue::new(&mut s.claude_idle_minutes).range(0..=1440).speed(1).custom_formatter(|v, _| if v == 0.0 { t!("jamais", "never").to_string() } else { tf!("{v} min", "{v} min") }));
                });
                pref_row(ui, rc, t!("Claude a fini : son", "Claude is done: sound"), t!("Joué à la fin de chaque réponse de Claude. ▶ pour l'écouter.", "Played at the end of each answer of Claude. ▶ to listen to it."), |ui| {
                    let name = |k: &str| crate::sound::SOUNDS.iter().find(|x| x.0 == k).map_or(t!("Aucun", "None"), |x| t!(x.1, x.2));
                    ui.add_enabled_ui(!s.claude_done_sound.is_empty(), |ui| {
                        if ui.small_button("▶").on_hover_text(t!("Écouter", "Listen")).clicked() {
                            crate::sound::play(&s.claude_done_sound);
                        }
                    });
                    egui::ComboBox::from_id_salt("claude_done_sound").selected_text(name(&s.claude_done_sound)).popup_style(crate::menu::style()).show_ui(ui, |ui| {
                        ui.selectable_value(&mut s.claude_done_sound, String::new(), t!("Aucun", "None"));
                        for (key, fr, en) in crate::sound::SOUNDS {
                            if ui.selectable_value(&mut s.claude_done_sound, key.to_string(), t!(fr, en)).clicked() {
                                crate::sound::play(key);
                            }
                        }
                    });
                });
                if self.prefs.skills.as_ref().is_none_or(|(t, _)| t.elapsed() > Duration::from_secs(3)) {
                    self.prefs.skills = Some((Instant::now(), crate::skills::list()));
                }
                let mut open_skill: Option<PathBuf> = None;
                let (mut new_skill, mut pick_skills, mut default_skills) = (false, false, false);
                let chosen = s.skills_dir.trim().to_string();
                let folder = crate::skills::dir();
                let help = t!(
                    "Un dossier à toi (un dépôt GitHub, par exemple) dont les skills sont donnés à chaque conversation de Claude, quel que soit le compte : aucun projet n'a à les contenir. Range-les comme tu veux : chaque SKILL.md trouvé, même dans des sous-dossiers, est un skill. Claude les voit sous le nom florm:nom. Sans dossier choisi : skills/ de la configuration partagée.",
                    "A folder of yours (a GitHub repository, say) whose skills are given to every conversation of Claude, whatever the account: no project has to hold them. Arrange them as you like: every SKILL.md found, even in sub-folders, is a skill. Claude sees them as florm:name. Without a folder chosen: skills/ of the shared configuration."
                );
                let skills = self.prefs.skills.as_ref().map(|(_, v)| v.as_slice()).unwrap_or(&[]);
                pref_row_wide(ui, rc, t!("Mes skills", "My skills"), help, |ui| {
                    ui.horizontal(|ui| {
                        let shown = if chosen.is_empty() { tf!("{} (par défaut)", "{} (default)", folder.display()) } else { chosen.clone() };
                        ui.label(RichText::new(shown).monospace().small());
                        if ui.small_button(t!("Choisir…", "Choose…")).on_hover_text(t!("Le dossier de tes skills", "The folder of your skills")).clicked() {
                            pick_skills = true;
                        }
                        if !chosen.is_empty() && ui.small_button("↺").on_hover_text(t!("Revenir au dossier par défaut", "Back to the default folder")).clicked() {
                            default_skills = true;
                        }
                        if ui.small_button(t!("Ouvrir", "Open")).on_hover_text(t!("Dans le gestionnaire de fichiers", "In the file manager")).clicked() {
                            let _ = std::fs::create_dir_all(&folder);
                            let _ = crate::os::reveal(&folder);
                        }
                    });
                    let mut group: Option<&str> = None;
                    for sk in skills {
                        if group != Some(sk.group.as_str()) {
                            group = Some(sk.group.as_str());
                            if !sk.group.is_empty() {
                                ui.label(RichText::new(format!("{}/", sk.group)).small().strong());
                            }
                        }
                        ui.horizontal(|ui| {
                            ui.add_space(if sk.group.is_empty() { 0.0 } else { 12.0 });
                            if ui.link(RichText::new(&sk.name).monospace()).on_hover_text(sk.path.display().to_string()).clicked() {
                                open_skill = Some(sk.path.clone());
                            }
                            ui.add(egui::Label::new(RichText::new(&sk.description).small().weak()).truncate());
                        });
                    }
                    if skills.is_empty() {
                        ui.label(RichText::new(t!("Aucun skill dans ce dossier pour l'instant.", "No skill in this folder yet.")).small().weak());
                    }
                    if ui.button(t!("+ Nouveau skill", "+ New skill")).on_hover_text(t!("Crée un SKILL.md à remplir dans ce dossier et l'ouvre (à déplacer dans un sous-dossier si tu veux)", "Creates a SKILL.md to fill in this folder and opens it (to move into a sub-folder if you like)")).clicked() {
                        new_skill = true;
                    }
                });
                let taken: Vec<String> = skills.iter().map(|s| s.name.clone()).collect();
                if pick_skills {
                    self.file_dialog(crate::os::Pick::SkillsDir);
                }
                if default_skills {
                    self.skills_dir_set(String::new());
                }
                if new_skill {
                    let name = (1..).map(|k| if k == 1 { t!("nouveau-skill", "new-skill").to_string() } else { format!("{}-{k}", t!("nouveau-skill", "new-skill")) }).find(|n| !taken.contains(n)).unwrap_or_default();
                    match crate::skills::create(&name) {
                        Ok(p) => open_skill = Some(p),
                        Err(e) => self.set_error(tf!("Skill non créé : {e}", "Skill not created: {e}")),
                    }
                    self.prefs.skills = None;
                }
                if let Some(p) = open_skill {
                    self.open_path(p);
                }
            }
            PrefSection::Terminal => {
                let shell = &mut self.prefs.shell;
                pref_row(ui, rc, "Shell", t!("Shell lancé dans le terminal intégré (ex. bash, zsh, fish, powershell). Vide : $SHELL (Linux / macOS) ou cmd (Windows). Pris en compte pour les nouveaux terminaux.", "Shell run in the built-in terminal (e.g. bash, zsh, fish, powershell). Empty: $SHELL (Linux / macOS) or cmd (Windows). Applies to new terminals."), |ui| {
                    let r = crate::input::add(ui, egui::TextEdit::singleline(shell).desired_width(260.0).font(egui::TextStyle::Monospace).hint_text("/bin/bash"));
                    if r.lost_focus() {
                        s.shell = (!shell.trim().is_empty()).then(|| shell.trim().to_string());
                    }
                });
            }
            PrefSection::Keys => {
                let mut key_action = None;
                if rc.filter.is_empty() {
                    ui.label(
                        RichText::new(t!("Clique sur un raccourci puis appuie sur la nouvelle combinaison (Ctrl+K puis une touche pour un enchaînement). Échap annule.", "Click a shortcut then press the new combination (Ctrl+K then a key for a chord). Escape cancels."))
                            .weak()
                            .size(12.5),
                    );
                    ui.add_space(6.0);
                }
                if let Some((cmd, seq)) = &self.prefs.proposed {
                    rc.header(ui);
                    let other = self.keymap.lookup_seq(seq);
                    let name = |c: Cmd| self.cmd_name(c);
                    egui::Frame::NONE
                        .stroke(egui::Stroke::new(1.0_f32, warn()))
                        .corner_radius(8.0)
                        .inner_margin(egui::Margin::same(10))
                        .show(ui, |ui| {
                            ui.label(tf!(
                                "« {} » est déjà utilisé par « {} ». L'attribuer à « {} » ?",
                                "“{}” is already used by “{}”. Assign it to “{}”?",
                                keymap::seq_label(seq),
                                other.map(name).unwrap_or_default(),
                                name(*cmd)
                            ));
                            ui.horizontal(|ui| {
                                if ui.button(RichText::new(t!("Remplacer", "Replace")).color(warn())).clicked() {
                                    key_action = Some(KeyAction::Confirm);
                                }
                                if ui.button(t!("Annuler", "Cancel")).clicked() {
                                    key_action = Some(KeyAction::Cancel);
                                }
                            });
                        });
                    ui.add_space(8.0);
                }
                let capturing = self.prefs.capture;
                for (id, label, cmd) in commands::ALL.iter().filter(|(_, l, _)| !l.is_empty()) {
                    let label = &commands::label(id, label);
                    let keys = self.keymap.label(*cmd);
                    if !rc.matches(&[label, &keys, id]) {
                        continue;
                    }
                    rc.header(ui);
                    let customized = self.shortcut_customized(*cmd);
                    ui.horizontal(|ui| {
                        let label_w = (ui.available_width() - 420.0).max(220.0);
                        // fixed-width label column so the shortcut chips line up
                        let (r, _) = ui.allocate_exact_size(egui::vec2(label_w, 28.0), Sense::hover());
                        ui.painter().with_clip_rect(r).text(
                            egui::pos2(r.left(), r.center().y),
                            Align2::LEFT_CENTER,
                            *label,
                            egui::FontId::proportional(14.0),
                            ui.visuals().text_color(),
                        );
                        let this = capturing.filter(|c| c.cmd == *cmd);
                        let (text, color) = match this {
                            Some(c) => (
                                match c.first {
                                    Some(f) => format!("{} …", f.label()),
                                    None => t!("Appuyez sur une combinaison…", "Press a combination…").to_string(),
                                },
                                self.hl.colors.accent,
                            ),
                            None if keys.is_empty() => (t!("Ajouter", "Add").to_string(), ui.visuals().weak_text_color()),
                            None => (keys.clone(), ui.visuals().strong_text_color()),
                        };
                        let chip = egui::Button::new(RichText::new(text).monospace().color(color))
                            .fill(ui.visuals().widgets.inactive.bg_fill)
                            .min_size(egui::vec2(210.0, 24.0));
                        if ui.add(chip).on_hover_text(t!("Cliquer pour changer", "Click to change")).clicked() {
                            key_action = Some(KeyAction::Capture(*cmd));
                        }
                        if !keys.is_empty() && crate::icons::icon_button(ui, crate::icons::Glyph::Close, t!("Supprimer ce raccourci", "Remove this shortcut")).clicked() {
                            key_action = Some(KeyAction::Unbind(*cmd));
                        }
                        if customized {
                            if ui.button("↺").on_hover_text(t!("Revenir au raccourci par défaut", "Back to the default shortcut")).clicked() {
                                key_action = Some(KeyAction::Reset(*cmd));
                            }
                            ui.label(RichText::new(t!("modifié", "changed")).small().color(self.hl.colors.accent));
                        }
                        ui.label(RichText::new(*id).weak().small());
                    });
                }
                if let Some(a) = key_action {
                    self.prefs.key_action = Some(a);
                }
            }
            PrefSection::Languages => match self.prefs.lang.clone().filter(|_| rc.filter.is_empty()) {
                Some(name) => self.language_page(ui, rc, &name, &mut actions),
                None => self.languages_overview(ui, rc, &mut actions),
            },
            PrefSection::Extensions => {
                if rc.matches(&["Extensions", "extension", "plugin", "python", "script"]) {
                    rc.header(ui);
                    self.extensions_page(ui);
                }
            }
            PrefSection::Templates => {
                if rc.matches(&["Modèles", "modèle", "template", "snippet", "déclencheur", "trigger"]) {
                    rc.header(ui);
                    if self.templates.is_empty() {
                        self.templates = crate::templates::load_all();
                    }
                    let accent = self.hl.colors.accent;
                    let act = template_edit::section(ui, &self.templates, &mut self.prefs.template, accent);
                    let mut reload = false;
                    match act {
                        Some(template_edit::TplAct::Edit(k)) => self.prefs.template = self.templates.get(k).map(template_edit::TemplateDraft::of),
                        Some(template_edit::TplAct::New) => self.prefs.template = Some(template_edit::TemplateDraft::new()),
                        Some(template_edit::TplAct::Save) => {
                            if let Some(d) = self.prefs.template.as_mut() {
                                d.error = d.save().err();
                                reload = d.error.is_none();
                            }
                        }
                        Some(template_edit::TplAct::Delete) => {
                            if let Some(d) = self.prefs.template.take() {
                                if let Err(e) = d.delete() {
                                    self.log(tf!("Modèle non supprimé : {e}", "Template not deleted: {e}"));
                                }
                                reload = true;
                            }
                        }
                        Some(template_edit::TplAct::Cancel) => self.prefs.template = None,
                        None => {}
                    }
                    if reload {
                        self.templates = crate::templates::load_all();
                    }
                }
            }
            PrefSection::Advanced => {
                let exclude = &mut self.prefs.exclude;
                pref_row_wide(
                    ui,
                    rc,
                    t!("Fichiers exclus", "Excluded files"),
                    t!("Ni dans « aller au fichier » (Ctrl+P), ni dans l'index des symboles, ni dans la recherche. Séparés par des virgules, syntaxe .gitignore (dossier/ ou *.ext). Le .gitignore des dépôts et .git sont toujours appliqués.", "Not in “go to file” (Ctrl+P), nor in the symbol index, nor in the search. Separated by commas, .gitignore syntax (folder/ or *.ext). The .gitignore of the repositories and .git always apply."),
                    |ui| {
                        let r = crate::input::add(ui, egui::TextEdit::singleline(exclude).desired_width(320.0).font(egui::TextStyle::Monospace).hint_text("__pycache__/, *.pyc"));
                        if r.lost_focus() || r.changed() && ui.input(|i| i.key_pressed(Key::Enter)) {
                            s.exclude = exclude.split(',').map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect();
                        }
                    },
                );
                pref_row(ui, rc, t!("Taille de l'index des symboles", "Size of the symbol index"), t!("Fichiers source lus au plus (définitions F12, survol, complétion). Les dépôts des fichiers ouverts passent en premier ; plus grand = plus de mémoire et un chargement plus long.", "Most source files read (F12 definitions, hover, completion). The repositories of the open files come first; bigger = more memory and a longer load."), |ui| {
                    // fixed choices: each change builds the index again
                    let label = |n: usize| tf!("{} fichiers", "{} files", n.to_string().as_bytes().rchunks(3).rev().map(|c| std::str::from_utf8(c).unwrap()).collect::<Vec<_>>().join(t!(" ", ",")));
                    egui::ComboBox::from_id_salt("pref_index_max").selected_text(label(s.index_max_files)).popup_style(crate::menu::style()).show_ui(ui, |ui| {
                        for n in [50_000, 150_000, 300_000, 600_000, 1_500_000] {
                            ui.selectable_value(&mut s.index_max_files, n, label(n));
                        }
                    });
                });
                pref_row(ui, rc, t!("Chercher les mises à jour", "Check for updates"), &tf!("Au démarrage, Florm regarde s'il existe une version plus récente que la {} sur GitHub et la propose en haut à droite, à gauche de l'icône des Préférences.", "At startup, Florm checks GitHub for a version newer than {} and offers it at the top right, at the left of the Preferences icon.", crate::update::current()), |ui| {
                    toggle_switch(ui, &mut s.check_updates);
                });
                let shared = &mut self.prefs.shared;
                let shared_dir = crate::shared::dir();
                let busy = self.upd.shared_busy;
                let mut shared_op = None;
                let mut open_shared = false;
                let help = match &shared_dir {
                    Some(d) => tf!("Récupérée dans {}. Publier envoie les changements (préférences, modèles, thèmes) sur GitHub.", "Fetched in {}. Publish sends the changes (preferences, templates, themes) to GitHub.", d.display()),
                    None => t!("Un dépôt GitHub avec settings.toml, templates/, themes/ et skills/, utilisé sur chaque ordinateur : « login » (= login/florm-config), « owner/repo » ou une adresse git. « Créer » le fait sur GitHub (privé, avec gh) à partir de cet ordinateur.", "A GitHub repository with settings.toml, templates/, themes/ and skills/, used on every computer: “login” (= login/florm-config), “owner/repo” or a git address. “Create” makes it on GitHub (private, with gh) from this computer.").to_string(),
                };
                pref_row_wide(ui, rc, t!("Configuration partagée", "Shared configuration"), &help, |ui| {
                    let r = crate::input::add(ui, egui::TextEdit::singleline(shared).desired_width(220.0).font(egui::TextStyle::Monospace).hint_text("login/florm-config"));
                    if r.lost_focus() || r.changed() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        s.shared_config = shared.trim().to_string();
                    }
                    ui.add_enabled_ui(!busy, |ui| {
                        if shared_dir.is_some() {
                            if ui.button(t!("Synchroniser", "Synchronize")).clicked() {
                                shared_op = Some(crate::shared::Op::Sync);
                            }
                            if ui.button(t!("Publier", "Publish")).clicked() {
                                shared_op = Some(crate::shared::Op::Publish);
                            }
                            if ui.button(t!("Ouvrir le dossier", "Open the folder")).clicked() {
                                open_shared = true;
                            }
                        } else if ui.button(t!("Créer sur GitHub", "Create on GitHub")).on_hover_text(t!("Nouveau dépôt privé avec les préférences, modèles, thèmes et plugins de cet ordinateur", "New private repository with the preferences, templates, themes and plugins of this computer")).clicked() {
                            s.shared_config = shared.trim().to_string();
                            shared_op = Some(crate::shared::Op::Create);
                        }
                    });
                    if busy {
                        spinner(ui);
                    }
                });
                if let Some(op) = shared_op {
                    self.upd.shared_op = Some(op);
                }
                if open_shared {
                    if let Some(d) = crate::shared::dir() {
                        let p = if d.join("settings.toml").is_file() { d.join("settings.toml") } else { d.join("README.md") };
                        self.open_path(p);
                    }
                }
                pref_row(ui, rc, t!("Fichier de préférences", "Preferences file"), &config::settings_path().display().to_string(), |ui| {
                    if ui.button(t!("Ouvrir settings.toml", "Open settings.toml")).clicked() {
                        actions.push(Cmd::OpenSettingsFile);
                    }
                });
                pref_row(ui, rc, t!("Historique de recherche", "Search history"), t!("Recherches et filtres mémorisés.", "Remembered searches and filters."), |ui| {
                    if ui.button(t!("Effacer", "Clear")).clicked() {
                        actions.push(Cmd::ClearSearchHistory);
                    }
                });
            }
        }
        let needs = match sec {
            PrefSection::Git if !crate::features::on(crate::features::Feature::Git) => Some(crate::features::Feature::Git),
            PrefSection::PullRequests if !self.settings.github => Some(crate::features::Feature::GitHub),
            PrefSection::Claude if !self.settings.claude => Some(crate::features::Feature::Claude),
            _ => None,
        };
        if sec == PrefSection::Claude && self.settings.claude {
            self.claude_accounts_prefs(ui, rc);
        }
        if let Some(f) = needs.filter(|_| rc.filter.is_empty()) {
            self.feature_needs(ui, f);
        }
        if let Some(n) = note {
            self.log(n);
        }
        self.pending.extend(actions);
        match copilot_act {
            Some(CopilotAct::Install) => self.copilot_install(),
            Some(CopilotAct::SignIn) => self.copilot_sign_in(),
            Some(CopilotAct::SignOut) => self.copilot_sign_out(),
            Some(CopilotAct::Check) => self.copilot_check(),
            None => {}
        }
        self.apply_settings_change(&before);
        if let Some(a) = self.prefs.key_action.take() {
            match a {
                KeyAction::Capture(cmd) => {
                    self.prefs.proposed = None;
                    self.prefs.capture = Some(Capture { cmd, first: None });
                    // no text field must receive the keys being recorded
                    if let Some(id) = ui.ctx().memory(|m| m.focused()) {
                        ui.ctx().memory_mut(|m| m.surrender_focus(id));
                    }
                }
                KeyAction::Unbind(cmd) => self.unbind_shortcut(cmd),
                KeyAction::Reset(cmd) => self.reset_shortcut(cmd),
                KeyAction::Confirm => {
                    if let Some((cmd, seq)) = self.prefs.proposed.take() {
                        self.bind_shortcut(cmd, seq);
                    }
                }
                KeyAction::Cancel => self.prefs.proposed = None,
            }
        }
    }

    // ------------------------------------------------------------------ editable shortcuts

    /// Human name of a command (its palette label).
    fn cmd_name(&self, cmd: Cmd) -> String {
        commands::ALL.iter().find(|(_, _, c)| *c == cmd).map(|(id, l, _)| commands::label(id, l).to_string()).unwrap_or_else(|| format!("{cmd:?}"))
    }

    fn write_key(&mut self, key: String, value: Option<String>) {
        if let Err(e) = config::set_key(&key, value.as_deref()) {
            self.log(tf!("Raccourci non enregistré : {e}", "Shortcut not saved: {e}"));
        }
        match value {
            Some(v) => {
                self.settings.keys.insert(key, v);
            }
            None => {
                self.settings.keys.remove(&key);
            }
        }
    }

    /// [keys] entries (exact text) describing `seq`.
    fn user_entries_for(&self, seq: &[Combo]) -> Vec<String> {
        self.settings.keys.keys().filter(|k| keymap::parse_seq(k).as_deref() == Some(seq)).cloned().collect()
    }

    fn shortcut_customized(&self, cmd: Cmd) -> bool {
        let Some(id) = commands::id_of(cmd) else { return false };
        let defaults = Keymap::default_seqs(cmd);
        self.settings
            .keys
            .iter()
            .any(|(k, v)| v == id || (v == UNBOUND && keymap::parse_seq(k).is_some_and(|s| defaults.contains(&s))))
    }

    /// Removes every current shortcut of `cmd` (built-in ones are disabled with "none").
    fn clear_shortcuts_of(&mut self, cmd: Cmd) {
        let defaults = Keymap::default_seqs(cmd);
        for seq in self.keymap.seqs_of(cmd) {
            for k in self.user_entries_for(&seq) {
                self.write_key(k, None);
            }
            if defaults.contains(&seq) {
                self.write_key(keymap::seq_config(&seq), Some(UNBOUND.to_string()));
            }
        }
    }

    /// Called when a combination was recorded: binds it, or asks first if it is taken.
    pub(super) fn propose_shortcut(&mut self, cmd: Cmd, seq: Seq) {
        match self.keymap.lookup_seq(&seq) {
            Some(other) if other == cmd => self.set_status(t!("C'est déjà ce raccourci", "That is already the shortcut")),
            Some(_) => self.prefs.proposed = Some((cmd, seq)),
            None => self.bind_shortcut(cmd, seq),
        }
    }

    fn bind_shortcut(&mut self, cmd: Cmd, seq: Seq) {
        let Some(id) = commands::id_of(cmd) else { return };
        self.clear_shortcuts_of(cmd);
        for k in self.user_entries_for(&seq) {
            self.write_key(k, None);
        }
        self.write_key(keymap::seq_config(&seq), Some(id.to_string()));
        self.rebuild_keymap();
        self.set_status(tf!("Raccourci {} enregistré", "Shortcut {} saved", keymap::seq_label(&seq)));
    }

    fn unbind_shortcut(&mut self, cmd: Cmd) {
        self.clear_shortcuts_of(cmd);
        self.rebuild_keymap();
    }

    fn reset_shortcut(&mut self, cmd: Cmd) {
        let Some(id) = commands::id_of(cmd) else { return };
        let defaults = Keymap::default_seqs(cmd);
        let entries: Vec<String> = self
            .settings
            .keys
            .iter()
            .filter(|(k, v)| *v == id || (*v == UNBOUND && keymap::parse_seq(k).is_some_and(|s| defaults.contains(&s))))
            .map(|(k, _)| k.clone())
            .collect();
        for k in entries {
            self.write_key(k, None);
        }
        self.rebuild_keymap();
        self.set_status(t!("Raccourci par défaut rétabli", "Default shortcut restored"));
    }

    /// Saves changed settings to settings.toml and applies their effects right away.
    pub(super) fn apply_settings_change(&mut self, before: &Settings) {
        // nothing changed (most frames of the preferences): no copy, no comparison field by field
        if self.settings == *before {
            return;
        }
        let s = self.settings.clone();
        if s.language != before.language {
            crate::i18n::set(crate::i18n::from_code(&s.language));
            self.persist("language", config::toml_str(&s.language));
        }
        if s.theme != before.theme {
            if self.hl.set_theme(&s.theme) {
                self.visuals_dirty = true;
            }
            self.persist("theme", config::toml_str(&s.theme));
        }
        if s.font_size != before.font_size {
            self.persist("font_size", format!("{:.1}", s.font_size));
        }
        if s.tree_font_size != before.tree_font_size {
            self.persist("tree_font_size", format!("{:.1}", s.tree_font_size));
        }
        if s.ui_scale != before.ui_scale {
            self.persist("ui_scale", s.ui_scale.to_string());
        }
        if s.line_height != before.line_height {
            self.persist("line_height", config::line_height_toml(s.line_height));
        }
        if s.accent_color != before.accent_color || s.text_softness != before.text_softness {
            self.hl.set_overrides(highlight::parse_hex(&s.accent_color), s.text_softness);
            self.visuals_dirty = true;
            self.persist("accent_color", config::toml_str(&s.accent_color));
            self.persist("text_softness", format!("{:.2}", s.text_softness));
        }
        if s.editor_font != before.editor_font || s.ui_font != before.ui_font {
            self.egui_ctx.set_fonts(crate::fonts::definitions(&s.editor_font, &s.ui_font));
            self.persist("editor_font", config::toml_str(&s.editor_font));
            self.persist("ui_font", config::toml_str(&s.ui_font));
        }
        if s.tab_size != before.tab_size || s.translate_tabs_to_spaces != before.translate_tabs_to_spaces {
            self.persist("tab_size", s.tab_size.to_string());
            self.persist("translate_tabs_to_spaces", s.translate_tabs_to_spaces.to_string());
        }
        if s.languages != before.languages {
            if let Err(e) = config::set_languages(&s.languages) {
                self.log(tf!("Préférences non enregistrées : {e}", "Preferences not saved: {e}"));
            }
        }
        if s.tab_size != before.tab_size || s.translate_tabs_to_spaces != before.translate_tabs_to_spaces || s.languages != before.languages {
            // only the documents whose language's value changed (a width chosen by hand stays)
            for d in self.docs.iter_mut() {
                let (now, was) = (s.lang_of(d.path.as_deref()), before.lang_of(d.path.as_deref()));
                if now.tab_size != was.tab_size {
                    d.tab_size = now.tab_size;
                }
                if now.translate_tabs_to_spaces != was.translate_tabs_to_spaces {
                    d.use_spaces = now.translate_tabs_to_spaces;
                }
            }
        }
        if s.languages != before.languages || s.lint_live != before.lint_live {
            for d in self.docs.iter_mut() {
                d.lint_version = u64::MAX;
            }
        }
        if s.cursor_shape != before.cursor_shape {
            self.persist("cursor_shape", config::toml_str(&s.cursor_shape));
        }
        if s.vertical_scroll_margin != before.vertical_scroll_margin {
            self.persist("vertical_scroll_margin", s.vertical_scroll_margin.to_string());
        }
        if s.claude_max_columns != before.claude_max_columns {
            self.persist("claude_max_columns", s.claude_max_columns.to_string());
        }
        if s.claude_idle_minutes != before.claude_idle_minutes {
            self.persist("claude_idle_minutes", s.claude_idle_minutes.to_string());
        }
        if s.auto_save_delay_ms != before.auto_save_delay_ms {
            self.persist("auto_save_delay_ms", s.auto_save_delay_ms.to_string());
        }
        if s.inline_blame != before.inline_blame && self.blame.on != s.inline_blame {
            self.pending.push(Cmd::GitBlame);
        }
        let bools = [
            ("show_minimap", s.show_minimap, before.show_minimap),
            ("spell_check", s.spell_check, before.spell_check),
            ("rainbow_brackets", s.rainbow_brackets, before.rainbow_brackets),
            ("show_whitespace", s.show_whitespace, before.show_whitespace),
            ("word_wrap", s.word_wrap, before.word_wrap),
            ("sticky_scroll", s.sticky_scroll, before.sticky_scroll),
            ("breadcrumbs", s.breadcrumbs, before.breadcrumbs),
            ("claude_sandbox", s.claude_sandbox, before.claude_sandbox),
            ("claude_done_blink", s.claude_done_blink, before.claude_done_blink),
            ("git", s.git, before.git),
            ("github", s.github, before.github),
            ("claude", s.claude, before.claude),
            ("tree_git_info", s.tree_git_info, before.tree_git_info),
            ("auto_pair", s.auto_pair, before.auto_pair),
            ("keyboard_hints", s.keyboard_hints, before.keyboard_hints),
            ("ai_complete", s.ai_complete, before.ai_complete),
            ("trim_trailing_whitespace_on_save", s.trim_trailing_whitespace_on_save, before.trim_trailing_whitespace_on_save),
            ("hot_exit", s.hot_exit, before.hot_exit),
            ("format_on_save", s.format_on_save, before.format_on_save),
            ("markdown_toolbar", s.markdown_toolbar, before.markdown_toolbar),
            ("lsp", s.lsp, before.lsp),
            ("lint_live", s.lint_live, before.lint_live),
            ("lint_on_save", s.lint_on_save, before.lint_on_save),
            ("inline_diff", s.inline_diff, before.inline_diff),
            ("check_updates", s.check_updates, before.check_updates),
            ("ensure_final_newline_on_save", s.ensure_final_newline_on_save, before.ensure_final_newline_on_save),
            ("cursor_blink", s.cursor_blink, before.cursor_blink),
            ("line_numbers", s.line_numbers, before.line_numbers),
            ("relative_line_numbers", s.relative_line_numbers, before.relative_line_numbers),
            ("current_line_highlight", s.current_line_highlight, before.current_line_highlight),
            ("indent_guides", s.indent_guides, before.indent_guides),
            ("scroll_beyond_last_line", s.scroll_beyond_last_line, before.scroll_beyond_last_line),
            ("selection_highlight", s.selection_highlight, before.selection_highlight),
            ("hover_popover", s.hover_popover, before.hover_popover),
            ("inlay_hints", s.inlay_hints, before.inlay_hints),
            ("semantic_highlighting", s.semantic_highlighting, before.semantic_highlighting),
            ("code_lens", s.code_lens, before.code_lens),
            ("emmet", s.emmet, before.emmet),
            ("show_completions_on_input", s.show_completions_on_input, before.show_completions_on_input),
            ("smartcase_search", s.smartcase_search, before.smartcase_search),
            ("git_gutter", s.git_gutter, before.git_gutter),
            ("inline_blame", s.inline_blame, before.inline_blame),
            ("confirm_quit", s.confirm_quit, before.confirm_quit),
        ];
        for (key, now, was) in bools {
            if now != was {
                self.persist(key, now.to_string());
            }
        }
        // the conversations open start again with it (no restart of Florm)
        if s.claude_sandbox != before.claude_sandbox {
            self.claude_restart_terms();
        }
        if (s.git, s.github, s.claude) != (before.git, before.github, before.claude) {
            self.apply_features();
        }
        let mut lint_changed = s.python_linter != before.python_linter || s.python_lint_args != before.python_lint_args || s.lint_live != before.lint_live;
        if s.auto_save != before.auto_save {
            self.persist("auto_save", config::toml_str(&s.auto_save));
        }
        if s.claude_done_sound != before.claude_done_sound {
            self.persist("claude_done_sound", config::toml_str(&s.claude_done_sound));
        }
        if s.pr_default_state != before.pr_default_state || s.pr_default_who != before.pr_default_who || s.pr_show_resolved != before.pr_show_resolved {
            self.pr.apply_settings(&s.pr_default_state, &s.pr_default_who, s.pr_show_resolved);
            self.reload_prs();
        }
        if s.pr_default_state != before.pr_default_state {
            self.persist("pr_default_state", config::toml_str(&s.pr_default_state));
        }
        if s.pr_default_who != before.pr_default_who {
            self.persist("pr_default_who", config::toml_str(&s.pr_default_who));
        }
        if s.pr_show_resolved != before.pr_show_resolved {
            self.persist("pr_show_resolved", s.pr_show_resolved.to_string());
        }
        if s.pr_draft != before.pr_draft {
            self.persist("pr_draft", s.pr_draft.to_string());
        }
        if s.python_linter != before.python_linter {
            self.persist("python_linter", config::toml_str(&s.python_linter));
        }
        if s.python_lint_args != before.python_lint_args {
            self.persist("python_lint_args", config::toml_str_array(&s.python_lint_args));
        }
        let ignored = [
            ("lint_ignore_flake8", &s.lint_ignore_flake8, &before.lint_ignore_flake8),
            ("lint_ignore_ruff", &s.lint_ignore_ruff, &before.lint_ignore_ruff),
            ("lint_ignore_pylint", &s.lint_ignore_pylint, &before.lint_ignore_pylint),
            ("lint_ignore_eslint", &s.lint_ignore_eslint, &before.lint_ignore_eslint),
        ];
        for (key, now, was) in ignored {
            if now != was {
                self.persist(key, config::toml_str_array(now));
                lint_changed = true;
            }
        }
        if lint_changed {
            for d in self.docs.iter_mut() {
                d.lint_version = u64::MAX; // re-lint with the new settings
            }
        }
        if s.lsp != before.lsp || s.lsp_servers != before.lsp_servers {
            self.lsp.manager.reset();
            self.lsp.notes.clear();
            self.lsp.completion = None;
        }
        if s.rulers != before.rulers {
            self.persist("rulers", format!("[{}]", s.rulers.iter().map(|c| c.to_string()).collect::<Vec<_>>().join(", ")));
        }
        if s.exclude != before.exclude {
            self.persist("exclude", config::toml_str_array(&s.exclude));
        }
        if s.index_max_files != before.index_max_files {
            self.persist("index_max_files", s.index_max_files.to_string());
        }
        if s.exclude != before.exclude || s.index_max_files != before.index_max_files {
            // file list and symbol index made again with the new rules
            self.index.symbols_for = None;
            self.refresh_index();
        }
        if s.shell != before.shell {
            self.persist("shell", config::toml_str(s.shell.as_deref().unwrap_or("")));
        }
        if s.shared_config != before.shared_config {
            self.persist("shared_config", config::toml_str(&s.shared_config));
            if s.shared_config.is_empty() {
                self.reload_shared();
            } else if self.upd.shared_op.is_none() {
                self.upd.shared_op = Some(crate::shared::Op::Sync);
            }
        }
        if let Some(op) = self.upd.shared_op.take() {
            self.shared_job(op);
        }
    }
}

/// The switch of Git, GitHub or Claude, on top of its section.
fn feature_switch(s: &mut Settings, sec: PrefSection) -> Option<&mut bool> {
    match sec {
        PrefSection::Git => Some(&mut s.git),
        PrefSection::PullRequests => Some(&mut s.github),
        PrefSection::Claude => Some(&mut s.claude),
        _ => None,
    }
}

fn feature_enabled(s: &mut Settings, sec: PrefSection) -> bool {
    feature_switch(s, sec).is_none_or(|on| *on)
}

fn feature_toggle(ui: &mut egui::Ui, rc: &mut RowCtx, sec: PrefSection, s: &mut Settings) {
    let (label, tip) = match sec {
        PrefSection::PullRequests => (
            t!("Activer GitHub", "Enable GitHub"),
            t!("Désactivé : plus de vue Pull requests, de création de PR, de lien GitHub ni de PR liées dans la vue Git ; gh n'est plus appelé.", "Off: no more Pull requests view, PR creation, GitHub link nor linked PRs in the Git view; gh is no longer called."),
        ),
        PrefSection::Git => (
            t!("Activer Git", "Enable Git"),
            t!("Désactivé (ou git pas installé) : plus de vue Git, d'historique, de blame, de marques de changement dans la marge ni de pull requests ; git n'est plus appelé.", "Off (or git not installed): no more Git view, history, blame, change marks in the gutter nor pull requests; git is no longer called."),
        ),
        _ => (
            t!("Activer Claude", "Enable Claude"),
            t!("Désactivé : plus de vue Claude, de ✨ dans Git, de revue IA, de « Corriger avec Claude » ni d'entrées Claude dans les menus.", "Off: no more Claude view, ✨ in Git, AI review, “Fix with Claude” nor Claude entries in the menus."),
        ),
    };
    if let Some(on) = feature_switch(s, sec) {
        pref_row(ui, rc, label, tip, |ui| {
            toggle_switch(ui, on);
        });
    }
}

/// What the Copilot part of the AI completion asks.
enum CopilotAct {
    Install,
    SignIn,
    SignOut,
    Check,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Préférences → Langages, as in Zed: the languages in the column on the left, the page of all
    /// of them (language servers, when to lint, the linters of settings.toml, trusted folders),
    /// and the page of one (its linters, its own settings, ↺ back to the general one).
    #[test]
    fn languages_have_their_page() {
        let dir = std::env::temp_dir().join(format!("florm_prefs_lint_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let text = "check_updates = false\nlsp = false\n[linters.nimcheck]\ncmd = \"nim check --stdin\"\next = [\"nim\"]\n[linters.markdownlint]\ncmd = \"\"\n";
        std::fs::write(dir.join("settings.toml"), text).unwrap();
        let _lock = config::TEST_CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("FLORM_CONFIG", &dir);
        let ctx = egui::Context::default();
        let mut app = App::with_ctx(&ctx, None);
        let list = crate::packs::shipped();
        let status: Vec<Vec<bool>> = list.iter().map(|p| p.tools.iter().map(|t| t.builtin).collect()).collect();
        app.on_pack_status(list, status);
        app.open_settings();
        app.prefs.section = PrefSection::Languages;
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 6000.0));
        let page = |app: &mut App| {
            let mut texts = String::new();
            for _ in 0..2 {
                let out = crate::run_ui(&ctx, egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
                    egui::CentralPanel::default().show(ui, |ui| app.prefs_ui(ui));
                });
                fn walk(s: &egui::Shape, out: &mut String) {
                    match s {
                        egui::Shape::Text(t) => {
                            out.push_str(t.galley.text());
                            out.push('|');
                        }
                        egui::Shape::Vec(v) => v.iter().for_each(|x| walk(x, out)),
                        _ => {}
                    }
                }
                texts.clear();
                out.shapes.iter().for_each(|c| walk(&c.shape, &mut texts));
            }
            texts
        };
        let texts = page(&mut app);
        for want in ["|Langages|", "|Python|", "|Markdown|", "|Serveurs de langage (LSP)|", "|Dossiers de confiance|", "nimcheck", "|Un autre linter|", "|Ouvrir settings.toml|", "|+ Nouveau pack…|"] {
            assert!(texts.contains(want), "{want} in {texts}");
        }
        assert!(!texts.contains("|Lint|") && !texts.contains("Codes ignorés"), "{texts}");
        // the page of a language: its linters and its settings
        app.prefs.lang = Some("Markdown".into());
        let texts = page(&mut app);
        for want in ["|‹ Tous les langages|", "|markdownlint|", "|Coupé (settings.toml)|", "|Largeur des tabulations|", "|Retour à la ligne automatique|", "|Formater à l'enregistrement|"] {
            assert!(texts.contains(want), "{want} in {texts}");
        }
        assert!(!texts.contains("|shellcheck|") && !texts.contains("|à lui|"), "{texts}");
        app.prefs.lang = Some("Python".into());
        let texts = page(&mut app);
        for want in ["|Linter Python|", "|Codes ignorés par flake8|", "|Codes ignorés par ruff|"] {
            assert!(texts.contains(want), "{want} in {texts}");
        }
        // a setting of its own: written in settings.toml, used for its files only, marked
        app.settings.languages.insert("Python".into(), config::LangOverride { tab_size: Some(2), word_wrap: Some(true), ..Default::default() });
        let before = { let mut b = app.settings.clone(); b.languages.clear(); b };
        app.apply_settings_change(&before);
        assert!(page(&mut app).contains("|à lui|"));
        let (back, _) = config::load();
        assert_eq!(back.lang(Some("Python")).tab_size, 2);
        assert!(back.lang(Some("Python")).word_wrap && !back.lang(Some("Go")).word_wrap);
        assert_eq!(back.lang_of(Some(Path::new("a.py"))).tab_size, 2);
        assert_eq!(back.lang_of(Some(Path::new("a.go"))).tab_size, back.tab_size);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
