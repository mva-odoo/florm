//! The screens of the extensions: a tab whose content the extension sends (`view`), drawn here as
//! a toolbar, a note and sections of rows with buttons. A button asks the extension (`action`
//! {view, action, arg, context}); closing the tab tells it (`view_closed` {view}).
//!
//! content = {"toolbar": [button], "note": "…", "note_color": "red",
//!            "sections": [{"title", "buttons": [button], "rows": [row], "empty": "…"}]}
//! row     = {"symbol": "●", "color": "green|red|yellow|gray", "text", "detail", "buttons": [button]}
//! button  = {"label", "action", "arg", "tip", "color"}

use super::*;
use std::hash::{Hash, Hasher};

/// The key of the tab of screen `id` of extension `ext` (the same across a reload).
fn view_key(ext: &str, id: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (ext, id).hash(&mut h);
    h.finish()
}

/// The color named by an extension, or None.
fn named_color(ui: &egui::Ui, v: &Value) -> Option<Color32> {
    match v.as_str()? {
        "green" => Some(ok()),
        "red" => Some(err()),
        "yellow" => Some(warn()),
        "gray" | "grey" => Some(ui.visuals().weak_text_color()),
        _ => None,
    }
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}

/// A button of the screen: (action, arg, label) when clicked.
fn button(ui: &mut egui::Ui, b: &Value, small: bool) -> Option<(String, String, String)> {
    let label = s(&b["label"]);
    let mut text = RichText::new(label);
    if let Some(c) = named_color(ui, &b["color"]) {
        text = text.color(c);
    }
    let mut r = if small { ui.small_button(text) } else { ui.button(text) };
    if !s(&b["tip"]).is_empty() {
        r = r.on_hover_text(s(&b["tip"]));
    }
    r.clicked().then(|| (s(&b["action"]).to_string(), s(&b["arg"]).to_string(), label.to_string()))
}

/// The symbol of a declared screen (its first character; ◆ without one).
fn glyph(d: &ext::ViewDecl) -> char {
    d.symbol.chars().next().unwrap_or('◆')
}

/// A declared screen of an enabled extension, for its symbol among the views.
pub(in crate::app) struct ViewEntry {
    pub key: u64,
    pub ext: usize,
    pub glyph: char,
    pub title: String,
    /// Its command, which shows it.
    pub command: String,
}

impl App {
    /// Where screen `id` of extension `k` goes: as the user chose, else as its extension.toml says.
    pub(in crate::app) fn ext_place(&self, k: usize, id: &str) -> Place {
        let Some(m) = self.ext.host.list.get(k) else { return Place::Tab };
        let Some(d) = m.views.iter().find(|d| d.id == id) else { return Place::Tab };
        let chosen = self.settings.extension_views.iter().find_map(|e| e.strip_prefix(&format!("{}/{}=", m.name, id)).map(str::to_string));
        match chosen.as_deref().unwrap_or(&d.place) {
            "bottom" => Place::Bottom,
            _ => Place::Top,
        }
    }

    /// The declared screens of the enabled extensions that go to `place`.
    pub(in crate::app) fn ext_view_entries(&self, place: Place) -> Vec<ViewEntry> {
        let mut v = Vec::new();
        for (k, m) in self.ext.host.list.iter().enumerate() {
            if !self.ext_on(k) {
                continue;
            }
            for d in &m.views {
                if self.ext_place(k, &d.id) == place {
                    v.push(ViewEntry { key: view_key(&m.name, &d.id), ext: k, glyph: glyph(d), title: d.title.clone(), command: d.command.clone() });
                }
            }
        }
        v
    }

    /// The symbol of a screen clicked (at the top or at the bottom): shown when it is open, else
    /// its command asked (the extension shows it).
    pub(in crate::app) fn ext_view_open(&mut self, e: &ViewEntry) {
        match self.ext.views.get(&e.key).map(|v| v.place) {
            Some(Place::Bottom) => self.bottom = Some(BottomTab::Ext(e.key)),
            Some(_) if self.has_tab(document::View::Ext(e.key)) => self.open_view_tab(document::View::Ext(e.key), e.title.clone()),
            _ => self.ext_command(e.ext, e.command.clone()),
        }
    }

    /// Screen `key` is open (its tab, or shown in the bottom panel).
    fn ext_view_is_open(&self, key: u64, place: Place) -> bool {
        match place {
            Place::Bottom => self.bottom == Some(BottomTab::Ext(key)) && self.ext.views.contains_key(&key),
            _ => self.has_tab(document::View::Ext(key)),
        }
    }

    /// `view` asked by extension `k` (`name`): its screen shown (`show`) or updated. Ok(false): it
    /// is not open and was not to be shown.
    pub(in crate::app) fn ext_view_set(&mut self, k: usize, name: &str, p: &Value) -> Result<Value, String> {
        let id = p["id"].as_str().filter(|i| !i.is_empty()).unwrap_or("main").to_string();
        let key = view_key(name, &id);
        let title = p["title"].as_str().filter(|t| !t.is_empty()).unwrap_or(name).to_string();
        let show = p["show"].as_bool().unwrap_or(true);
        let place = self.ext_place(k, &id);
        if !self.ext_view_is_open(key, place) && !show {
            return Ok(json!(false));
        }
        self.ext.views.insert(key, ExtView { ext: k, place, title: title.clone(), id, content: p["content"].clone() });
        if place == Place::Bottom {
            if show {
                self.bottom = Some(BottomTab::Ext(key));
            }
            return Ok(json!(true));
        }
        if let Some(d) = self.docs.iter_mut().find(|d| d.view == document::View::Ext(key)) {
            d.title_override = Some(title.clone());
        }
        if show {
            self.open_view_tab(document::View::Ext(key), title);
        }
        Ok(json!(true))
    }

    /// A screen of the bottom panel is closed once the panel shows something else (the extension
    /// stops refreshing it); the panel does not come back to a screen that is gone.
    pub(in crate::app) fn ext_views_follow_bottom(&mut self) {
        let gone: Vec<u64> = self.ext.views.iter().filter(|(key, v)| v.place == Place::Bottom && self.bottom != Some(BottomTab::Ext(**key))).map(|(key, _)| *key).collect();
        for key in gone {
            self.ext_view_closed(key);
        }
        if let Some(BottomTab::Ext(key)) = self.bottom {
            if !self.ext.views.contains_key(&key) {
                self.bottom = None;
            }
        }
        if let BottomTab::Ext(key) = self.last_bottom {
            if !self.ext.views.contains_key(&key) {
                self.last_bottom = BottomTab::Terminal;
            }
        }
    }

    /// The user put screen `id` of extension `k` at `place`: kept in the settings, and moved there
    /// when it is open.
    pub(in crate::app) fn ext_view_move(&mut self, k: usize, id: &str, place: Place) {
        let Some(m) = self.ext.host.list.get(k) else { return };
        let prefix = format!("{}/{}=", m.name, id);
        let key = view_key(&m.name, id);
        let command = m.views.iter().find(|d| d.id == id).map(|d| d.command.clone()).unwrap_or_default();
        self.settings.extension_views.retain(|e| !e.starts_with(&prefix));
        self.settings.extension_views.push(format!("{prefix}{}", if place == Place::Bottom { "bottom" } else { "top" }));
        let list = serde_json::to_string(&self.settings.extension_views).unwrap_or_else(|_| "[]".into());
        self.persist("extension_views", list);
        if let Some(old) = self.ext.views.get(&key).map(|v| v.place) {
            if old != place {
                self.ext_view_closed(key);
                self.close_view(document::View::Ext(key));
                if self.bottom == Some(BottomTab::Ext(key)) {
                    self.bottom = None;
                }
                self.ext_command(k, command);
            }
        }
    }

    /// The tab of a screen closed: the extension is told.
    pub(in crate::app) fn ext_view_closed(&mut self, key: u64) {
        if let Some(v) = self.ext.views.remove(&key) {
            if self.ext.host.running(v.ext) {
                self.ext.host.notify(v.ext, "view_closed", json!({"view": v.id}));
            }
        }
    }

    /// The screens of extension `k` (all of them: None) closed, without telling it (it stopped).
    pub(in crate::app) fn ext_views_close(&mut self, k: Option<usize>) {
        let keys: Vec<u64> = self.ext.views.iter().filter(|(_, v)| k.is_none_or(|k| v.ext == k)).map(|(key, _)| *key).collect();
        for key in keys {
            self.ext.views.remove(&key);
            self.close_view(document::View::Ext(key));
            if self.bottom == Some(BottomTab::Ext(key)) {
                self.bottom = None;
            }
        }
    }

    /// A button of screen `key` clicked: the extension asked.
    pub(in crate::app) fn ext_view_action(&mut self, key: u64, action: String, arg: String, label: String) {
        let Some(v) = self.ext.views.get(&key) else { return };
        let (k, id) = (v.ext, v.id.clone());
        let ctx = self.egui_ctx.clone();
        if let Err(e) = self.ext.host.ensure(k, &ctx) {
            self.log(e.clone());
            self.set_error(e);
            return;
        }
        let context = self.ext_context(self.active);
        let rid = self.ext.host.request(k, "action", json!({"view": id, "action": action, "arg": arg, "context": context}));
        self.ext.asked.insert(rid, (k, label, Some(key)));
    }

    /// The tab of screen `key`.
    pub(in crate::app) fn ext_view_ui(&mut self, ui: &mut egui::Ui, key: u64) {
        let Some(v) = self.ext.views.get(&key) else {
            ui.label(RichText::new(t!("L'extension s'est arrêtée.", "The extension stopped.")).weak());
            return;
        };
        let c = v.content.clone();
        let busy: Vec<String> = self.ext.asked.values().filter(|a| a.2 == Some(key)).map(|a| a.1.clone()).collect();
        let mut click = None;
        let weak = ui.visuals().weak_text_color();
        let hover = ui.visuals().widgets.hovered.weak_bg_fill;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.add_space(2.0);
            ui.horizontal_wrapped(|ui| {
                for b in c["toolbar"].as_array().into_iter().flatten() {
                    click = button(ui, b, false).or(click.take());
                }
                if !busy.is_empty() {
                    ui.add(egui::Spinner::new().size(12.0));
                    ui.label(RichText::new(busy.join(", ")).small().color(weak));
                }
            });
            if !s(&c["note"]).is_empty() {
                ui.add_space(4.0);
                let color = named_color(ui, &c["note_color"]).unwrap_or(weak);
                ui.label(RichText::new(s(&c["note"])).color(color));
            }
            for (si, sec) in c["sections"].as_array().into_iter().flatten().enumerate() {
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(s(&sec["title"])).strong().size(14.0));
                    ui.add_space(8.0);
                    for b in sec["buttons"].as_array().into_iter().flatten() {
                        click = button(ui, b, true).or(click.take());
                    }
                });
                ui.add_space(2.0);
                ui.separator();
                let rows = sec["rows"].as_array().map(Vec::as_slice).unwrap_or(&[]);
                if rows.is_empty() && !s(&sec["empty"]).is_empty() {
                    ui.label(RichText::new(s(&sec["empty"])).color(weak));
                }
                for (ri, row) in rows.iter().enumerate() {
                    // the row's shade on hover, put under it once its size is known
                    let bg = ui.painter().add(egui::Shape::Noop);
                    let r = ui
                        .push_id(("ext_row", si, ri), |ui| {
                            ui.horizontal(|ui| {
                                ui.set_min_height(24.0);
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    ui.add_space(4.0);
                                    for b in row["buttons"].as_array().into_iter().flatten().rev() {
                                        click = button(ui, b, true).or(click.take());
                                    }
                                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                        ui.add_space(4.0);
                                        let color = named_color(ui, &row["color"]).unwrap_or(weak);
                                        if !s(&row["symbol"]).is_empty() {
                                            ui.label(RichText::new(s(&row["symbol"])).color(color));
                                        }
                                        ui.add(egui::Label::new(RichText::new(s(&row["text"])).strong()).truncate());
                                        if !s(&row["detail"]).is_empty() {
                                            ui.add_space(6.0);
                                            ui.add(egui::Label::new(RichText::new(s(&row["detail"])).small().color(weak)).truncate());
                                        }
                                    });
                                });
                            })
                            .response
                        })
                        .inner;
                    let rect = r.rect.expand2(egui::vec2(4.0, 1.0));
                    if ui.rect_contains_pointer(rect) {
                        ui.painter().set(bg, egui::Shape::rect_filled(rect, 4.0, hover));
                    }
                }
            }
            ui.add_space(12.0);
        });
        if let Some((action, arg, label)) = click {
            self.ext_view_action(key, action, arg, label);
        }
    }
}
