//! Colonne des contrôles : un interrupteur par contrôle et par groupe (à gauche du nom), les
//! réglages de chaque contrôle (sensibilité, valeurs), et la zone Presets (charger, enregistrer,
//! réinitialiser, importer, exporter un preset).

use crate::draw::*;
use crate::i18n::{t, Lang};
use crate::App;
use eframe::egui::{self, CornerRadius, Margin, RichText, Sense, Vec2};
use inspecto_core::preset::Preset;
use inspecto_core::profile::{params_of, Profile, Sensitivity, CATALOG};

/// D'où vient le profil courant : profil de base (Rushes, Master) ou preset chargé.
#[derive(Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum ProfileSource {
    Rushes,
    Master,
    /// Preset n° i de la liste enregistrée.
    Custom(usize),
    /// Preset n° i fourni avec inspecto (`preset::builtin`).
    Builtin(usize),
}

/// Hauteur de la zone Presets (titre, preset chargé, boutons).
const PRESETS_H: f32 = 12.0 + 6.0 + 30.0 + 6.0 + 26.0 + 4.0;

impl App {
    /// Profil choisi, sans les modifications en cours : sert à afficher « modifié ».
    pub fn base_profile(&self) -> Profile {
        use inspecto_core::profile::ProfileKind;
        match self.source {
            ProfileSource::Rushes => Profile::new(ProfileKind::Rushes),
            ProfileSource::Master => Profile::new(ProfileKind::Master),
            ProfileSource::Custom(i) => self.custom_profiles.get(i).map(|p| p.profile.clone()).unwrap_or_else(|| Profile::new(self.profile.kind)),
            ProfileSource::Builtin(i) => self.builtin_presets.get(i).map(|p| p.profile.clone()).unwrap_or_else(|| Profile::new(self.profile.kind)),
        }
    }

    /// Les réglages du contrôle diffèrent de ceux du profil choisi.
    pub fn check_modified(&self, check: &str) -> bool {
        let base = self.base_profile();
        params_of(check).any(|d| (self.profile.v(d.id) - base.v(d.id)).abs() > 1e-9) || (check == "spec" && self.profile.spec != base.spec)
    }

    pub fn checks_panel(&mut self, ui: &mut egui::Ui, running: bool) {
        let lang = self.lang;
        card(ui, |ui| {
            section(ui, t(lang, "Checks"));
            ui.add_space(4.0);
            let bottom = PRESETS_H + 6.0;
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
                ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.add_space((ui.available_height() - PRESETS_H).max(0.0));
                    self.presets_zone(ui, lang, running);
                });
            });
        });
        self.save_preset_window(ui.ctx());
    }

    fn group_rows(&mut self, ui: &mut egui::Ui, lang: Lang, g: &'static str, running: bool) {
        let ids: Vec<&'static str> = CATALOG.iter().filter(|d| d.group == g).map(|d| d.id).collect();
        let n_on = ids.iter().filter(|id| self.profile.on(id)).count();
        // Allumé dès qu'un contrôle du groupe l'est (le compteur dit combien) ; un clic éteint
        // alors tout le groupe, et sur un groupe éteint il allume tout.
        let state = if n_on > 0 { SwitchState::On } else { SwitchState::Off };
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
            // La spec de livraison a son propre éditeur, sans réglage chiffré.
            let has_params = params_of(d.id).next().is_some() || d.id == "spec";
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
                    if self.check_modified(d.id) {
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
        if check == "spec" {
            return self.spec_box(ui, lang, running);
        }
        egui::Frame::new().fill(INS).corner_radius(CornerRadius::same(11)).inner_margin(Margin::same(10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add_enabled_ui(!running, |ui| {
                if check == "loudness" {
                    self.standard_selector(ui, lang);
                }
                // Les valeurs d'une norme (loudness, true peak) n'ont pas de sensibilité.
                let has_sensitivity = params_of(check).any(|d| d.sense != inspecto_core::profile::Sense::Fixed);
                if has_sensitivity {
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
                }
                // « Par défaut » = la valeur du profil choisi (Rushes, Master, PAD France, personnel).
                let base = self.base_profile();
                let mut defaults = Vec::new();
                for d in params_of(check) {
                    let mut v = self.profile.v(d.id);
                    let changed_from_default = (v - base.v(d.id)).abs() > 1e-9;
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
                    defaults.push(format!("{:.*}{}", d.decimals, base.v(d.id), unit));
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    // Bouton à droite d'abord ; le rappel des valeurs prend la place qui reste, coupé
                    // s'il est trop long.
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add_enabled(self.check_modified(check), egui::Button::new(t(lang, "Reset")).fill(CARD)).clicked() {
                            for d in params_of(check) {
                                self.profile.set_value(d.id, base.v(d.id));
                            }
                            if check == "loudness" {
                                self.profile.standard = base.standard.clone();
                            }
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            let text = format!("{}{} {}", t(lang, "Default"), if lang == Lang::Fr { " :" } else { ":" }, defaults.join(" · "));
                            ui.add(egui::Label::new(RichText::new(text).size(11.5).color(TEXT4)).truncate());
                        });
                    });
                });
            });
        });
        ui.add_space(4.0);
    }

    /// Choix de la norme de loudness : elle remplit la cible, la tolérance, les limites et le
    /// seuil du contrôle True peak. Une valeur modifiée ensuite : « Custom ».
    fn standard_selector(&mut self, ui: &mut egui::Ui, lang: Lang) {
        use inspecto_core::loudness::STANDARDS;
        ui.label(RichText::new(t(lang, "Standard")).size(11.5).color(TEXT3));
        let current = self.profile.standard();
        let mut pick = None;
        {
            let vis = &mut ui.visuals_mut().widgets;
            for w in [&mut vis.inactive, &mut vis.hovered, &mut vis.active, &mut vis.open] {
                w.bg_fill = CARD;
                w.weak_bg_fill = CARD;
            }
        }
        egui::ComboBox::from_id_salt("loudness_standard")
            .selected_text(current.map(|s| s.label).unwrap_or(t(lang, "Custom values")))
            .width(ui.available_width() - 8.0)
            .height(420.0)
            .show_ui(ui, |ui| {
                let mut group = "";
                for s in STANDARDS {
                    if s.group != group {
                        group = s.group;
                        ui.add_space(4.0);
                        ui.label(RichText::new(t(lang, group).to_uppercase()).size(10.0).color(TEXT4));
                    }
                    let tol = s.tolerance.map(|x| format!(" ±{x}")).unwrap_or_default();
                    let text = format!("{}   {:.0} LUFS{tol} · {:.0} dBTP", s.label, s.target, s.true_peak);
                    if ui.selectable_label(current.is_some_and(|c| c.id == s.id), text).clicked() {
                        pick = Some(s.id);
                    }
                }
            });
        if let Some(id) = pick {
            self.profile.apply_standard(id);
        }
        if let Some(s) = self.profile.standard() {
            let mut notes = vec![s.source.to_string()];
            if s.tolerance.is_none() {
                notes.push(t(lang, "This standard gives no tolerance: ±1 LU is inspecto's choice.").to_string());
            }
            if let Some(sf) = s.short_form {
                notes.push(if lang == Lang::Fr {
                    format!("Programmes de {:.0} s ou moins : la cible devient un maximum, short-term {:.0} LUFS au plus.", sf.max_s, sf.short_term_max)
                } else {
                    format!("Programmes of {:.0} s or less: the target becomes a maximum, short-term {:.0} LUFS at most.", sf.max_s, sf.short_term_max)
                });
            }
            if s.dialogue_gated {
                notes.push(t(lang, "Indicative: this standard is measured on dialogue, inspecto measures the whole programme.").to_string());
            }
            notes.push(t(lang, "It also sets the True peak limit.").to_string());
            for n in notes {
                ui.label(RichText::new(n).size(11.5).color(TEXT4));
            }
        }
        ui.add_space(6.0);
    }

    /// Nom du preset chargé, s'il y en a un.
    pub fn preset_name(&self) -> Option<String> {
        match self.source {
            ProfileSource::Custom(i) => self.custom_profiles.get(i).map(|p| p.name.clone()),
            ProfileSource::Builtin(i) => self.builtin_presets.get(i).map(|p| p.name.clone()),
            _ => None,
        }
    }

    /// Charge un preset de la liste.
    fn load_preset(&mut self, i: usize) {
        if let Some(p) = self.custom_profiles.get(i) {
            self.profile = p.profile.clone();
            self.source = ProfileSource::Custom(i);
        }
    }

    /// Ajoute un preset à la liste (ou remplace celui du même nom) et le charge.
    fn store_preset(&mut self, p: Preset) -> bool {
        let replaced = match self.custom_profiles.iter().position(|x| x.name == p.name) {
            Some(i) => {
                self.custom_profiles[i] = p;
                self.load_preset(i);
                true
            }
            None => {
                self.custom_profiles.push(p);
                self.load_preset(self.custom_profiles.len() - 1);
                false
            }
        };
        replaced
    }

    fn delete_preset(&mut self, i: usize) {
        if i >= self.custom_profiles.len() {
            return;
        }
        self.custom_profiles.remove(i);
        self.source = match self.source {
            // Le preset supprimé était chargé : on garde ses réglages, comme profil de base modifié.
            ProfileSource::Custom(j) if j == i => {
                if self.profile.kind == inspecto_core::profile::ProfileKind::Rushes {
                    ProfileSource::Rushes
                } else {
                    ProfileSource::Master
                }
            }
            ProfileSource::Custom(j) if j > i => ProfileSource::Custom(j - 1),
            s => s,
        };
    }

    /// Zone Presets, en bas de la colonne des contrôles : le preset chargé, puis Load, Save,
    /// Reset, Import et Export.
    fn presets_zone(&mut self, ui: &mut egui::Ui, lang: Lang, running: bool) {
        let modified = self.profile != self.base_profile();
        ui.horizontal(|ui| {
            section(ui, t(lang, "Presets"));
            if modified {
                badge(ui, &t(lang, "modified").to_uppercase(), ORANGE).on_hover_text(t(lang, "Checks or settings differ from the loaded preset"));
            }
        });
        ui.add_space(6.0);
        let current = self.preset_name();
        egui::Frame::new().fill(INS).corner_radius(CornerRadius::same(8)).inner_margin(Margin::symmetric(10, 6)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            match &current {
                Some(n) => ui.add(egui::Label::new(RichText::new(n).color(TEXT)).truncate()),
                None => ui.add(egui::Label::new(RichText::new(t(lang, "No preset loaded")).color(TEXT3)).truncate()),
            };
        });
        ui.add_space(6.0);
        let mut load: Option<usize> = None;
        let mut load_builtin: Option<usize> = None;
        let mut delete: Option<usize> = None;
        ui.add_enabled_ui(!running, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let w = ((ui.available_width() - 4.0 * 4.0) / 5.0).floor();
                let button = |ui: &mut egui::Ui, text: &str, tip: &str, enabled: bool| {
                    ui.add_enabled(enabled, egui::Button::new(text).truncate().min_size(Vec2::new(w, 26.0))).on_hover_text(tip)
                };
                // Load : menu des presets enregistrés, avec une croix pour supprimer.
                let resp = button(ui, t(lang, "Load"), t(lang, "Load a saved preset"), true);
                egui::Popup::menu(&resp).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                    ui.set_min_width(240.0);
                    // Presets fournis avec inspecto : toujours là, pas de suppression.
                    for (i, p) in self.builtin_presets.iter().enumerate() {
                        let on = self.source == ProfileSource::Builtin(i);
                        if ui.add(egui::Button::selectable(on, &p.name).truncate().min_size(Vec2::new(200.0, 24.0))).on_hover_text(t(lang, "Preset provided with inspecto")).clicked() {
                            load_builtin = Some(i);
                            ui.close();
                        }
                    }
                    if !self.builtin_presets.is_empty() {
                        ui.separator();
                    }
                    if self.custom_profiles.is_empty() {
                        ui.label(RichText::new(t(lang, "No saved preset")).color(TEXT3));
                    }
                    for (i, p) in self.custom_profiles.iter().enumerate() {
                        ui.horizontal(|ui| {
                            let on = self.source == ProfileSource::Custom(i);
                            if ui.add(egui::Button::selectable(on, &p.name).truncate().min_size(Vec2::new(200.0, 24.0))).clicked() {
                                load = Some(i);
                                ui.close();
                            }
                            if icon_button(ui, Icon::Remove, t(lang, "Delete preset"), true, true) {
                                delete = Some(i);
                            }
                        });
                    }
                });
                if button(ui, t(lang, "Save"), t(lang, "Save the current checks and settings as a preset"), true).clicked() {
                    self.profile_name = Some(current.clone().unwrap_or_default());
                }
                if button(ui, t(lang, "Reset"), t(lang, "Back to the loaded preset's checks and settings"), modified).clicked() {
                    self.profile = self.base_profile();
                }
                if button(ui, t(lang, "Import"), t(lang, "Add a preset from a file"), true).clicked() {
                    self.import_preset(lang);
                }
                if button(ui, t(lang, "Export"), t(lang, "Write the current checks and settings to a file"), true).clicked() {
                    self.export_preset(lang);
                }
            });
        });
        if let Some(i) = load {
            self.load_preset(i);
        }
        if let Some(p) = load_builtin.and_then(|i| self.builtin_presets.get(i).map(|p| (i, p.profile.clone()))) {
            self.profile = p.1;
            self.source = ProfileSource::Builtin(p.0);
        }
        if let Some(i) = delete {
            self.delete_preset(i);
        }
    }

    fn import_preset(&mut self, lang: Lang) {
        let Some(f) = rfd::FileDialog::new().add_filter("inspecto preset", &["json"]).pick_file() else { return };
        let res = std::fs::read_to_string(&f).map_err(anyhow::Error::from).and_then(|txt| Preset::from_json(&txt));
        let msg = match res {
            Ok(p) => {
                let name = p.name.clone();
                let replaced = self.store_preset(p);
                format!("{}: {name}{}", t(lang, "Preset imported"), if replaced { format!(" ({})", t(lang, "replaces the preset of the same name")) } else { String::new() })
            }
            Err(e) => format!("{}: {e}", t(lang, "Preset not imported")),
        };
        self.shared.lock().unwrap().status = msg;
    }

    fn export_preset(&mut self, lang: Lang) {
        let name = self.preset_name().unwrap_or_else(|| t(lang, if self.profile.kind == inspecto_core::profile::ProfileKind::Rushes { "Rushes" } else { "Master" }).to_string());
        let file = format!("{}.json", name.replace(['/', '\\', ':', '*', '?', '"', '<', '>', '|'], "-"));
        let Some(f) = rfd::FileDialog::new().add_filter("inspecto preset", &["json"]).set_file_name(file).save_file() else { return };
        let msg = match std::fs::write(&f, Preset::new(name, self.profile.clone()).to_json() + "\n") {
            Ok(()) => format!("{}: {}", t(lang, "Preset exported"), f.display()),
            Err(e) => e.to_string(),
        };
        self.shared.lock().unwrap().status = msg;
    }

    /// Fenêtre « Enregistrer le preset » : un nom, Enregistrer ou Annuler.
    fn save_preset_window(&mut self, ctx: &egui::Context) {
        let Some(mut name) = self.profile_name.take() else { return };
        let lang = self.lang;
        let mut keep = true;
        egui::Modal::new(egui::Id::NULL.with("save_profile"))
            .frame(egui::Frame::new().fill(RAISE).corner_radius(CornerRadius::same(14)).inner_margin(Margin::same(16)))
            .show(ctx, |ui| {
                ui.set_width(320.0);
                ui.label(RichText::new(t(lang, "Save preset")).size(16.0).strong());
                ui.add_space(8.0);
                let field = ui.add(egui::TextEdit::singleline(&mut name).hint_text(t(lang, "Preset name")).desired_width(f32::INFINITY));
                field.request_focus();
                let exists = self.custom_profiles.iter().any(|p| p.name == name.trim());
                if exists {
                    ui.label(RichText::new(t(lang, "Replaces the preset of the same name")).size(11.5).color(ORANGE));
                }
                ui.add_space(10.0);
                let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.horizontal(|ui| {
                    let ok = !name.trim().is_empty();
                    let label = if exists { t(lang, "Replace") } else { t(lang, "Save") };
                    if ui.add_enabled(ok, egui::Button::new(RichText::new(label).color(GREEN)).fill(tint(GREEN, 0.15))).clicked() || (ok && enter) {
                        self.store_preset(Preset::new(name.trim(), self.profile.clone()));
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
