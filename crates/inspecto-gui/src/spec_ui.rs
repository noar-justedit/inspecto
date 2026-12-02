//! Éditeur de la spec de livraison du profil (réglages du contrôle « Delivery specification »).
//! Un champ vide ou « Any » n'est pas vérifié. La spec s'enregistre avec le profil, et
//! s'échange entre postes par un fichier JSON (Import / Export).

use crate::draw::*;
use crate::i18n::{t, Lang};
use crate::App;
use eframe::egui::{self, CornerRadius, Margin, RichText, Sense, Vec2};
use inspecto_core::spec::{self, DeliverySpec, Range, Scan};

/// Pastille à bascule (choix multiples). Renvoie vrai au clic.
fn chip(ui: &mut egui::Ui, text: &str, on: bool) -> bool {
    let font = egui::FontId::proportional(11.5);
    let w = ui.fonts_mut(|f| f.layout_no_wrap(text.to_string(), font.clone(), TEXT).size().x) + 16.0;
    let (r, resp) = ui.allocate_exact_size(Vec2::new(w, 22.0), Sense::click());
    let fill = if on { tint(BLUE, 0.18) } else if resp.hovered() { RAISE } else { CARD };
    ui.painter().rect_filled(r, CornerRadius::same(8), fill);
    ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, text, font, if on { BLUE } else { TEXT2 });
    resp.clicked()
}

/// Rangée de pastilles : chaque valeur de `all` (identifiant, libellé) peut être dans `list`.
fn chips(ui: &mut egui::Ui, list: &mut Vec<String>, all: &[(&str, &str)]) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
        for (id, label) in all {
            let on = list.iter().any(|x| x == id);
            if chip(ui, label, on) {
                if on {
                    list.retain(|x| x != id);
                } else {
                    list.push(id.to_string());
                }
            }
        }
    });
}

fn field_style(ui: &mut egui::Ui) {
    let vis = &mut ui.visuals_mut().widgets;
    for w in [&mut vis.inactive, &mut vis.hovered, &mut vis.active] {
        w.bg_fill = CARD;
        w.weak_bg_fill = CARD;
    }
}

/// Nombre optionnel : 0 s'affiche « Any » et veut dire « non vérifié ».
fn opt_number(ui: &mut egui::Ui, v: &mut Option<f64>, max: f64, decimals: usize, suffix: &str, any: &str) {
    let mut x = v.unwrap_or(0.0);
    let (any, suffix) = (any.to_string(), suffix.to_string());
    let speed = if max > 1000.0 { 4.0 } else { 0.5 };
    let resp = ui.add_sized(
        [92.0, 22.0],
        egui::DragValue::new(&mut x).range(0.0..=max).speed(speed).custom_formatter(move |n, _| if n == 0.0 { any.clone() } else { format!("{n:.decimals$}{suffix}") }),
    );
    if resp.changed() {
        *v = (x > 0.0).then_some(x);
    }
}

fn opt_u32(ui: &mut egui::Ui, v: &mut Option<u32>, max: u32, suffix: &str, any: &str) {
    let mut f = v.map(|x| x as f64);
    opt_number(ui, &mut f, max as f64, 0, suffix, any);
    *v = f.map(|x| x.round() as u32);
}

/// Ligne « libellé à gauche, champ à droite ».
fn line(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).color(TEXT2));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            field_style(ui);
            add(ui);
        });
    });
}

fn title(ui: &mut egui::Ui, text: &str) {
    ui.add_space(6.0);
    ui.label(RichText::new(text).size(11.5).color(TEXT3));
}

impl App {
    pub fn spec_box(&mut self, ui: &mut egui::Ui, lang: Lang, running: bool) {
        egui::Frame::new().fill(INS).corner_radius(CornerRadius::same(11)).inner_margin(Margin::same(10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add_enabled_ui(!running, |ui| {
                self.spec_buttons(ui, lang);
                let any = t(lang, "Any");
                let Some(s) = self.profile.spec.as_mut() else {
                    ui.add_space(4.0);
                    ui.label(RichText::new(t(lang, "No delivery spec in this profile. Create one, or import a spec file.")).size(11.5).color(TEXT3));
                    return;
                };
                ui.add_space(6.0);
                field_style(ui);
                ui.add(egui::TextEdit::singleline(&mut s.name).hint_text(t(lang, "Spec name")).desired_width(f32::INFINITY));
                if !s.source.is_empty() {
                    ui.label(RichText::new(&s.source).size(11.5).color(TEXT4));
                }

                title(ui, t(lang, "Container"));
                let containers: Vec<(&str, &str)> = spec::CONTAINERS.iter().map(|c| (*c, *c)).collect();
                chips(ui, &mut s.containers, &containers);

                title(ui, t(lang, "Picture"));
                line(ui, t(lang, "Width"), |ui| opt_u32(ui, &mut s.width, 16384, " px", any));
                line(ui, t(lang, "Height"), |ui| opt_u32(ui, &mut s.height, 16384, " px", any));
                line(ui, t(lang, "Bit depth"), |ui| opt_u32(ui, &mut s.video_bit_depth, 16, " bit", any));
                ui.label(RichText::new(t(lang, "Frame rate")).color(TEXT2));
                let rates: Vec<(&str, &str)> = spec::FRAME_RATES.iter().map(|r| (r.0, r.0)).collect();
                chips(ui, &mut s.frame_rates, &rates);
                ui.label(RichText::new(t(lang, "Scan")).color(TEXT2));
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
                    for (sc, label) in [(Scan::Progressive, "Progressive"), (Scan::InterlacedTff, "Interlaced TFF"), (Scan::InterlacedBff, "Interlaced BFF")] {
                        let on = s.scan.contains(&sc);
                        if chip(ui, t(lang, label), on) {
                            if on {
                                s.scan.retain(|x| *x != sc);
                            } else {
                                s.scan.push(sc);
                            }
                        }
                    }
                });
                ui.label(RichText::new(t(lang, "Video codec")).color(TEXT2));
                let codecs: Vec<(&str, &str)> = spec::VIDEO_CODECS.iter().map(|c| (c.0, c.1)).collect();
                chips(ui, &mut s.video_codecs, &codecs);
                line(ui, t(lang, "Bitrate min"), |ui| opt_number(ui, &mut s.video_mbps_min, 2000.0, 0, " Mb/s", any));
                line(ui, t(lang, "Bitrate max"), |ui| opt_number(ui, &mut s.video_mbps_max, 2000.0, 0, " Mb/s", any));
                ui.label(RichText::new(t(lang, "Chroma subsampling")).color(TEXT2));
                let chroma: Vec<(&str, &str)> = spec::CHROMA.iter().map(|c| (*c, *c)).collect();
                chips(ui, &mut s.chroma, &chroma);
                ui.label(RichText::new(t(lang, "Colour space")).color(TEXT2));
                chips(ui, &mut s.colors, spec::COLORS);
                ui.label(RichText::new(t(lang, "Video range")).color(TEXT2));
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    for (r, label) in [(Range::Legal, "Legal"), (Range::Full, "Full")] {
                        let on = s.range == Some(r);
                        if chip(ui, t(lang, label), on) {
                            s.range = if on { None } else { Some(r) };
                        }
                    }
                });
                line(ui, t(lang, "Active picture heights"), |ui| {
                    let id = ui.scope_id().with("active_heights");
                    let shown: String = s.active_heights.iter().map(|h| h.to_string()).collect::<Vec<_>>().join(", ");
                    let mut txt = ui.data_mut(|d| d.get_temp::<String>(id)).unwrap_or(shown);
                    let resp = ui.add(egui::TextEdit::singleline(&mut txt).hint_text(any).desired_width(120.0));
                    if resp.changed() {
                        s.active_heights = txt.split([',', ' ', ';']).filter_map(|x| x.trim().parse().ok()).filter(|h| *h > 0).collect();
                    }
                    // Le texte tapé est gardé tel quel tant que le champ a le focus.
                    // Lu avant d'ouvrir la mémoire d'egui : `has_focus` la verrouille aussi.
                    let focused = resp.has_focus();
                    ui.data_mut(|d| {
                        if focused {
                            d.insert_temp(id, txt);
                        } else {
                            d.remove::<String>(id);
                        }
                    });
                    resp.on_hover_text(t(lang, "Allowed heights of the picture inside the frame, in lines, separated by commas (±4 lines)"));
                });

                title(ui, t(lang, "Audio"));
                line(ui, t(lang, "Tracks"), |ui| opt_u32(ui, &mut s.audio_tracks, 128, "", any));
                line(ui, t(lang, "Channels per track"), |ui| opt_u32(ui, &mut s.audio_channels_per_track, 64, "", any));
                line(ui, t(lang, "Sample rate"), |ui| opt_u32(ui, &mut s.audio_sample_rate, 384000, " Hz", any));
                line(ui, t(lang, "Bit depth"), |ui| opt_u32(ui, &mut s.audio_bit_depth, 64, " bit", any));
                ui.label(RichText::new(t(lang, "Audio codec")).color(TEXT2));
                chips(ui, &mut s.audio_codecs, spec::AUDIO_CODECS);

                title(ui, t(lang, "Timecode and duration"));
                line(ui, t(lang, "Start timecode"), |ui| {
                    let mut tc = s.start_tc.clone().unwrap_or_default();
                    if ui.add(egui::TextEdit::singleline(&mut tc).hint_text(any).font(mono(12.0)).desired_width(96.0)).changed() {
                        s.start_tc = Some(tc.trim().to_string()).filter(|x| !x.is_empty());
                    }
                });
                line(ui, t(lang, "Duration min"), |ui| opt_number(ui, &mut s.duration_min_s, 360000.0, 0, " s", any));
                line(ui, t(lang, "Duration max"), |ui| opt_number(ui, &mut s.duration_max_s, 360000.0, 0, " s", any));
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 9.0;
                    let tip = t(lang, "Warns when the first programme frame (after the leader) is not on a round hour, like 10:00:00:00");
                    if switch(ui, if s.program_on_hour { SwitchState::On } else { SwitchState::Off }, false, true, tip) {
                        s.program_on_hour = !s.program_on_hour;
                    }
                    ui.label(RichText::new(t(lang, "Programme starts on a round hour")).color(TEXT2));
                });
            });
        });
        ui.add_space(4.0);
    }

    /// Nouvelle spec, import, export, suppression.
    fn spec_buttons(&mut self, ui: &mut egui::Ui, lang: Lang) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
            let has = self.profile.spec.is_some();
            let button = |ui: &mut egui::Ui, text: &str, enabled: bool| ui.add_enabled(enabled, egui::Button::new(text).fill(CARD)).clicked();
            if !has && button(ui, t(lang, "New spec"), true) {
                self.profile.spec = Some(DeliverySpec::default());
                self.profile.set("spec", true);
            }
            if button(ui, t(lang, "Import…"), true) {
                if let Some(f) = rfd::FileDialog::new().add_filter("JSON", &["json"]).pick_file() {
                    match std::fs::read_to_string(&f).map_err(anyhow::Error::from).and_then(|txt| DeliverySpec::from_json(&txt)) {
                        Ok(s) => {
                            self.profile.spec = Some(s);
                            self.profile.set("spec", true);
                        }
                        Err(e) => self.shared.lock().unwrap().status = format!("{}: {e}", t(lang, "Spec not imported")),
                    }
                }
            }
            if button(ui, t(lang, "Export…"), has) {
                if let Some(s) = &self.profile.spec {
                    let name = if s.name.trim().is_empty() { "spec".to_string() } else { s.name.replace(['/', '\\', ':'], "-") };
                    if let Some(f) = rfd::FileDialog::new().add_filter("JSON", &["json"]).set_file_name(format!("{name}.json")).save_file() {
                        if let Err(e) = std::fs::write(&f, s.to_json()) {
                            self.shared.lock().unwrap().status = e.to_string();
                        }
                    }
                }
            }
            if button(ui, t(lang, "Remove spec"), has) {
                self.profile.spec = None;
                self.profile.set("spec", false);
            }
        });
    }
}
