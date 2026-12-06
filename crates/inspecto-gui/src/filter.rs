//! Filtre des défauts affichés, par type (Fichier, Mouvement, Image, Audio, Référence) : un
//! bouton par type avec son icône active ou masque le type d'un clic ; sa flèche ouvre le menu
//! des contrôles de ce type. S'applique à la liste, à la timeline et à la navigation ↑ ↓ ;
//! ne change ni l'analyse ni le rapport.

use crate::draw::*;
use crate::i18n::{t, Lang};
use eframe::egui::{self, Align2, CornerRadius, Frame, Margin, RichText, Sense, Stroke, Vec2};
use inspecto_core::analyze::FileReport;
use inspecto_core::event::Event;
use inspecto_core::profile::{check_of, def, CATALOG};
use std::collections::BTreeSet;

/// Types de défauts, dans l'ordre du catalogue.
pub const GROUPS: [&str; 5] = ["File", "Motion", "Picture", "Audio", "Reference"];

/// Type d'un défaut : celui de son contrôle ; tout défaut porté par une piste est audio.
pub fn group_of(e: &Event) -> &'static str {
    if e.track.is_some() {
        return "Audio";
    }
    def(check_of(&e.check)).map(|d| d.group).unwrap_or("File")
}

/// Nom affiché du contrôle d'un défaut.
pub fn check_label(e: &Event, lang: Lang) -> String {
    match def(check_of(&e.check)) {
        Some(d) if lang == Lang::Fr => d.label_fr.to_string(),
        Some(d) => d.label.to_string(),
        None => e.check.clone(),
    }
}

pub struct IssueFilter {
    hidden_groups: BTreeSet<&'static str>,
    /// Contrôles masqués (identifiants du catalogue).
    hidden_checks: BTreeSet<String>,
    pub show_ignored: bool,
}

impl Default for IssueFilter {
    fn default() -> Self {
        IssueFilter { hidden_groups: BTreeSet::new(), hidden_checks: BTreeSet::new(), show_ignored: true }
    }
}

impl IssueFilter {
    pub fn visible(&self, e: &Event) -> bool {
        (self.show_ignored || !e.ignored) && !self.hidden_groups.contains(group_of(e)) && !self.hidden_checks.contains(check_of(&e.check))
    }

    /// Masque de visibilité, dans l'ordre des événements du rapport.
    pub fn mask(&self, r: &FileReport) -> Vec<bool> {
        r.events.iter().map(|e| self.visible(e) && r.in_range(e)).collect()
    }

    /// Un bouton par type présent dans le rapport. Renvoie `true` si le filtre a changé.
    pub fn ui(&mut self, ui: &mut egui::Ui, lang: Lang, r: &FileReport) -> bool {
        let mut changed = false;
        for g in GROUPS {
            if g == "Reference" && !r.events.iter().any(|e| group_of(e) == g) {
                continue;
            }
            changed |= self.chip(ui, lang, r, g);
        }
        changed
    }

    fn chip(&mut self, ui: &mut egui::Ui, lang: Lang, r: &FileReport, g: &'static str) -> bool {
        // Contrôles présents dans ce type, dans l'ordre du catalogue, avec leur nombre de défauts.
        let mut kinds: Vec<(&'static str, String, usize)> = Vec::new();
        for e in r.events.iter().filter(|e| group_of(e) == g && (self.show_ignored || !e.ignored) && r.in_range(e)) {
            let id = check_of(&e.check);
            match kinds.iter_mut().find(|k| k.0 == id) {
                Some(k) => k.2 += 1,
                None => {
                    let (id, name) = match def(id) {
                        Some(d) => (d.id, if lang == Lang::Fr { d.label_fr } else { d.label }.to_string()),
                        None => ("", e.check.clone()),
                    };
                    kinds.push((id, name, 1));
                }
            }
        }
        let rank = |id: &str| CATALOG.iter().position(|d| d.id == id).unwrap_or(usize::MAX);
        kinds.sort_by_key(|k| rank(k.0));
        let total: usize = kinds.iter().map(|k| k.2).sum();
        let on = !self.hidden_groups.contains(g);
        let shown: usize = if on { kinds.iter().filter(|k| !self.hidden_checks.contains(k.0)).map(|k| k.2).sum() } else { 0 };
        let enabled = total > 0;

        // Bouton en deux parties sur un même fond : l'icône et le compte activent le type,
        // la flèche ouvre le menu des contrôles.
        let count = if shown == total { format!("{total}") } else { format!("{shown}/{total}") };
        let cw = ui.fonts_mut(|f| f.layout_no_wrap(count.clone(), mono(11.0), TEXT).size().x);
        let h = 26.0;
        let main_w = 8.0 + 14.0 + 5.0 + cw + 4.0;
        let (rect, _) = ui.allocate_exact_size(Vec2::new(main_w + 20.0, h), Sense::hover());
        let main = egui::Rect::from_min_max(rect.min, egui::pos2(rect.left() + main_w, rect.bottom()));
        let arrow = egui::Rect::from_min_max(egui::pos2(main.right(), rect.top()), rect.max);
        let sense = if enabled { Sense::click() } else { Sense::hover() };
        let main_resp = ui.interact(main, ui.scope_id().with(("filter", g)), sense);
        let arrow_resp = ui.interact(arrow, ui.scope_id().with(("filter_menu", g)), sense);

        let p = ui.painter();
        let active = on && enabled;
        p.rect_filled(rect, CornerRadius::same(8), if active { RAISE } else { INS });
        if enabled && (main_resp.hovered() || arrow_resp.hovered()) {
            let hr = if main_resp.hovered() { main } else { arrow };
            p.rect_filled(hr, CornerRadius::same(8), tint(TEXT, 0.05));
        }
        let (ic, cc) = if active { (TEXT, TEXT2) } else { (TEXT4, TEXT4) };
        let icon_r = egui::Rect::from_center_size(egui::pos2(main.left() + 8.0 + 7.0, main.center().y), Vec2::splat(14.0));
        group_icon(p, icon_r, g, ic);
        p.text(egui::pos2(icon_r.right() + 5.0, main.center().y), Align2::LEFT_CENTER, &count, mono(11.0), cc);
        let m = arrow.center() + Vec2::new(-2.0, 0.0);
        let ac = if enabled { TEXT3 } else { TEXT4 };
        p.line_segment([m + Vec2::new(-3.5, -1.5), m + Vec2::new(0.0, 2.0)], Stroke::new(1.4, ac));
        p.line_segment([m + Vec2::new(0.0, 2.0), m + Vec2::new(3.5, -1.5)], Stroke::new(1.4, ac));

        let mut changed = false;
        let tip = format!("{} · {}", t(lang, g), t(lang, "Show or hide this type of issue"));
        if main_resp.on_hover_text(tip).clicked() {
            if on {
                self.hidden_groups.insert(g);
            } else {
                self.hidden_groups.remove(g);
            }
            changed = true;
        }
        let arrow_resp = arrow_resp.on_hover_text(t(lang, "Choose which issues to show"));
        let frame = Frame::new()
            .fill(RAISE)
            .corner_radius(CornerRadius::same(12))
            .inner_margin(Margin::same(10))
            .shadow(egui::Shadow { offset: [0, 18], blur: 44, spread: 0, color: egui::Color32::from_black_alpha(153) });
        egui::Popup::menu(&arrow_resp)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .frame(frame)
            .show(|ui| {
                ui.set_min_width(240.0);
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                    group_icon(ui.painter(), r, g, TEXT3);
                    ui.label(RichText::new(t(lang, g)).size(11.5).color(TEXT3));
                });
                ui.add_space(4.0);
                for (id, name, n) in &kinds {
                    let vis = !self.hidden_checks.contains(*id);
                    ui.horizontal(|ui| {
                        if switch(ui, if vis { SwitchState::On } else { SwitchState::Off }, false, true, "") {
                            if vis {
                                self.hidden_checks.insert(id.to_string());
                            } else {
                                self.hidden_checks.remove(*id);
                            }
                            // Afficher un contrôle rend son type visible.
                            self.hidden_groups.remove(g);
                            changed = true;
                        }
                        ui.label(RichText::new(name).color(if vis { TEXT } else { TEXT3 }));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(RichText::new(n.to_string()).font(mono(11.0)).color(TEXT3));
                        });
                    });
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.button(t(lang, "Show all")).clicked() {
                        for (id, _, _) in &kinds {
                            self.hidden_checks.remove(*id);
                        }
                        self.hidden_groups.remove(g);
                        changed = true;
                    }
                    if ui.button(t(lang, "Hide all")).clicked() {
                        self.hidden_groups.insert(g);
                        changed = true;
                    }
                });
            });
        changed
    }
}
