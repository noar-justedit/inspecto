//! Colonne des contrôles : un interrupteur par contrôle et par groupe (à gauche du nom), les
//! réglages de chaque contrôle (sensibilité, valeurs), et les profils personnels.

use crate::draw::*;
use crate::i18n::{t, Lang};
use crate::App;
use eframe::egui::{self, CornerRadius, Margin, RichText, Sense, Vec2};
use inspecto_core::profile::{params_of, Profile, Sensitivity, CATALOG};

/// Profil enregistré par l'utilisateur.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct NamedProfile {
    pub name: String,
    pub profile: Profile,
}

/// Profil de départ choisi en haut de la fenêtre.
#[derive(Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum ProfileSource {
    Rushes,
    Master,
    Custom(usize),
}

impl App {
    /// Profil choisi, sans les modifications en cours : sert à afficher « modifié ».
    pub fn base_profile(&self) -> Profile {
        use inspecto_core::profile::ProfileKind;
        match self.source {
            ProfileSource::Rushes => Profile::new(ProfileKind::Rushes),
            ProfileSource::Master => Profile::new(ProfileKind::Master),
            ProfileSource::Custom(i) => self.custom_profiles.get(i).map(|p| p.profile.clone()).unwrap_or_else(|| Profile::new(self.profile.kind)),
        }
    }

    pub fn checks_panel(&mut self, ui: &mut egui::Ui, running: bool) {
        let lang = self.lang;
        card(ui, |ui| {
            section(ui, t(lang, "Checks"));
            ui.add_space(4.0);
            let bottom = 40.0;
            egui::ScrollArea::vertical().auto_shrink([false, false]).max_height(ui.available_height() - bottom).show(ui, |ui| {
                let mut groups: Vec<&'static str> = Vec::new();
                for d in CATALOG {
                    if !groups.contains(&d.group) {
                        groups.push(d.group);
                    }
                }
                for g in groups {
                    self.group_rows(ui, lang, g, running);
                }
            });
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                ui.horizontal(|ui| {
                    // Deux boutons de même largeur : les libellés longs (français) sont coupés, la
                    // colonne ne s'élargit pas.
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let half = ((ui.available_width() - 6.0) / 2.0).floor();
                    let modified = self.profile != self.base_profile();
                    let reset = egui::Button::new(t(lang, "Reset profile")).truncate();
                    if ui.add_enabled_ui(!running && modified, |ui| ui.add_sized([half, 26.0], reset)).inner.on_hover_text(t(lang, "Back to the profile's checks and settings")).clicked() {
                        self.profile = self.base_profile();
                    }
                    let save = egui::Button::new(t(lang, "Save as profile…")).truncate();
                    if ui.add_enabled_ui(!running, |ui| ui.add_sized([half, 26.0], save)).inner.clicked() {
                        self.profile_name = Some(match self.source {
                            ProfileSource::Custom(i) => self.custom_profiles.get(i).map(|p| p.name.clone()).unwrap_or_default(),
                            _ => String::new(),
                        });
                    }
                });
            });
        });
        self.save_profile_window(ui.ctx());
    }

    fn group_rows(&mut self, ui: &mut egui::Ui, lang: Lang, g: &'static str, running: bool) {
        let ids: Vec<&'static str> = CATALOG.iter().filter(|d| d.group == g).map(|d| d.id).collect();
        let n_on = ids.iter().filter(|id| self.profile.on(id)).count();
        let state = if n_on == ids.len() {
            SwitchState::On
        } else if n_on == 0 {
            SwitchState::Off
        } else {
            SwitchState::Mixed
        };
        let open = !self.collapsed.contains(g);
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 9.0;
            if switch(ui, state, true, !running, t(lang, "Turn on or off every check of this group")) {
                let on = state != SwitchState::On;
                for id in &ids {
                    self.profile.set(id, on);
                }
            }
            let (r, _) = ui.allocate_exact_size(Vec2::splat(15.0), Sense::hover());
            group_icon(ui.painter(), r, g, TEXT3);
            let name = ui.add(egui::Label::new(RichText::new(t(lang, g)).size(13.0).strong().color(TEXT)).sense(Sense::click()));
            let tip = if open { t(lang, "Fold") } else { t(lang, "Unfold") };
            if name.on_hover_text(tip).clicked() {
                if open {
                    self.collapsed.insert(g);
                } else {
                    self.collapsed.remove(g);
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(format!("{n_on}/{}", ids.len())).font(mono(11.0)).color(TEXT3));
            });
        });
        if !open {
            return;
        }
        for d in CATALOG.iter().filter(|d| d.group == g) {
            let on = self.profile.on(d.id);
            let has_params = params_of(d.id).next().is_some();
            let settings_open = self.open_settings == Some(d.id);
            ui.horizontal(|ui| {
                ui.add_space(20.0);
                ui.spacing_mut().item_spacing.x = 9.0;
                let (label, desc) = if lang == Lang::Fr { (d.label_fr, d.description_fr) } else { (d.label, d.description) };
                if switch(ui, if on { SwitchState::On } else { SwitchState::Off }, false, !running, desc) {
                    self.profile.set(d.id, !on);
                }
                ui.spacing_mut().item_spacing.x = 6.0;
                // De droite à gauche : flèche des réglages, badges, puis le nom dans la place qui reste.
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let mut toggle = false;
                    if has_params {
                        let (r, chev) = ui.allocate_exact_size(Vec2::new(16.0, 18.0), Sense::click());
                        let c = if chev.hovered() { TEXT } else { TEXT4 };
                        let m = r.center();
                        let (a, b) = if settings_open { (2.0, -2.0) } else { (-2.0, 2.0) };
                        ui.painter().line_segment([m + Vec2::new(-4.0, a), m + Vec2::new(0.0, b)], egui::Stroke::new(1.4, c));
                        ui.painter().line_segment([m + Vec2::new(0.0, b), m + Vec2::new(4.0, a)], egui::Stroke::new(1.4, c));
                        toggle |= chev.on_hover_text(t(lang, "Settings")).clicked();
                    }
                    if self.profile.customised(d.id) {
                        badge(ui, &t(lang, "custom").to_uppercase(), ORANGE);
                    }
                    if d.experimental {
                        badge(ui, "EXP", BLUE).on_hover_text(t(lang, "Experimental: indicative, confirm by eye"));
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        // Le nom ouvre aussi les réglages quand le contrôle en a.
                        let sense = if has_params { Sense::click() } else { Sense::hover() };
                        let resp = ui.add(egui::Label::new(RichText::new(label).color(if on { TEXT } else { TEXT3 })).truncate().sense(sense));
                        toggle |= resp.on_hover_text(desc).clicked();
                    });
                    if toggle && has_params {
                        self.open_settings = if settings_open { None } else { Some(d.id) };
                    }
                });
            });
            if settings_open {
                self.settings_box(ui, lang, d.id, running);
            }
        }
    }

    /// Réglages d'un contrôle : sensibilité en trois crans, ou valeurs exactes.
    fn settings_box(&mut self, ui: &mut egui::Ui, lang: Lang, check: &'static str, running: bool) {
        egui::Frame::new().fill(INS).corner_radius(CornerRadius::same(11)).inner_margin(Margin::same(10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add_enabled_ui(!running, |ui| {
                ui.label(RichText::new(t(lang, "Sensitivity")).size(11.5).color(TEXT3));
                let cur = self.profile.sensitivity(check);
                // Sélecteur segmenté sur fond de carte ; le cran actif est flottant.
                egui::Frame::new().fill(CARD).corner_radius(CornerRadius::same(8)).inner_margin(Margin::same(2)).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        let w = (ui.available_width() / 4.0).floor();
                        for (s, name) in [(Sensitivity::Low, "Low"), (Sensitivity::Normal, "Normal"), (Sensitivity::High, "High"), (Sensitivity::Custom, "Custom")] {
                            let on = cur == s;
                            let (r, resp) = ui.allocate_exact_size(Vec2::new(w, 24.0), if s == Sensitivity::Custom { Sense::hover() } else { Sense::click() });
                            if on {
                                ui.painter().rect_filled(r, CornerRadius::same(6), RAISE);
                            }
                            let c = if on { TEXT } else if resp.hovered() && s != Sensitivity::Custom { TEXT2 } else { TEXT3 };
                            ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, t(lang, name), egui::FontId::proportional(12.0), c);
                            if resp.clicked() {
                                self.profile.set_sensitivity(check, s);
                            }
                        }
                    });
                });
                ui.add_space(6.0);
                let kind = self.profile.kind;
                let mut defaults = Vec::new();
                for d in params_of(check) {
                    let mut v = self.profile.v(d.id);
                    let changed_from_default = (v - d.default_for(kind)).abs() > 1e-9;
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(if lang == Lang::Fr { d.label_fr } else { d.label }).color(TEXT2));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let (r, _) = ui.allocate_exact_size(Vec2::new(10.0, 10.0), Sense::hover());
                            if changed_from_default {
                                ui.painter().circle_filled(r.center(), 3.5, ORANGE);
                            }
                            // Champ sur fond de carte (le cadre est déjà en creux).
                            let vis = &mut ui.visuals_mut().widgets;
                            for w in [&mut vis.inactive, &mut vis.hovered, &mut vis.active] {
                                w.bg_fill = CARD;
                                w.weak_bg_fill = CARD;
                            }
                            let unit = if d.unit.is_empty() { String::new() } else { format!(" {}", t(lang, d.unit)) };
                            let speed = ((d.max - d.min) / 400.0).max(10f64.powi(-(d.decimals as i32)));
                            let resp = ui.add_sized(
                                [86.0, 22.0],
                                egui::DragValue::new(&mut v).range(d.min..=d.max).speed(speed).fixed_decimals(d.decimals).suffix(unit),
                            );
                            if resp.changed() {
                                self.profile.set_value(d.id, v);
                            }
                        });
                    });
                    let unit = if d.unit.is_empty() { String::new() } else { format!(" {}", t(lang, d.unit)) };
                    defaults.push(format!("{:.*}{}", d.decimals, d.default_for(kind), unit));
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{}{} {}", t(lang, "Default"), if lang == Lang::Fr { " :" } else { ":" }, defaults.join(" · "))).size(11.5).color(TEXT4));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add_enabled(self.profile.customised(check), egui::Button::new(t(lang, "Reset")).fill(CARD)).clicked() {
                            self.profile.set_sensitivity(check, Sensitivity::Normal);
                        }
                    });
                });
            });
        });
        ui.add_space(4.0);
    }

    /// Fenêtre « Enregistrer comme profil » : un nom, Enregistrer ou Annuler.
    fn save_profile_window(&mut self, ctx: &egui::Context) {
        let Some(mut name) = self.profile_name.take() else { return };
        let lang = self.lang;
        let mut keep = true;
        egui::Modal::new(egui::Id::NULL.with("save_profile"))
            .frame(egui::Frame::new().fill(RAISE).corner_radius(CornerRadius::same(14)).inner_margin(Margin::same(16)))
            .show(ctx, |ui| {
                ui.set_width(320.0);
                ui.label(RichText::new(t(lang, "Save as profile")).size(16.0).strong());
                ui.add_space(8.0);
                let field = ui.add(egui::TextEdit::singleline(&mut name).hint_text(t(lang, "Profile name")).desired_width(f32::INFINITY));
                field.request_focus();
                let exists = self.custom_profiles.iter().any(|p| p.name == name.trim());
                if exists {
                    ui.label(RichText::new(t(lang, "Replaces the profile of the same name")).size(11.5).color(ORANGE));
                }
                ui.add_space(10.0);
                let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.horizontal(|ui| {
                    let ok = !name.trim().is_empty();
                    let label = if exists { t(lang, "Replace") } else { t(lang, "Save") };
                    if ui.add_enabled(ok, egui::Button::new(RichText::new(label).color(GREEN)).fill(tint(GREEN, 0.15))).clicked() || (ok && enter) {
                        let n = name.trim().to_string();
                        let np = NamedProfile { name: n.clone(), profile: self.profile.clone() };
                        match self.custom_profiles.iter().position(|p| p.name == n) {
                            Some(i) => {
                                self.custom_profiles[i] = np;
                                self.source = ProfileSource::Custom(i);
                            }
                            None => {
                                self.custom_profiles.push(np);
                                self.source = ProfileSource::Custom(self.custom_profiles.len() - 1);
                            }
                        }
                        keep = false;
                    }
                    if ui.button(t(lang, "Cancel")).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        keep = false;
                    }
                });
            });
        if keep {
            self.profile_name = Some(name);
        }
    }
}
