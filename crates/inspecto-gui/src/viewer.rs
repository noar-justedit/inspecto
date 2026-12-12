//! Vue centrale d'un fichier analysé, de haut en bas : nom, TC et numéro d'image ; image (zoom)
//! et vumètres ; barre de transport ; défaut sélectionné ; infos du média.

use crate::draw::*;
use crate::filter::{check_label, group_of};
use crate::i18n::{t, Lang};
use crate::{severity_style, tc_ctx, verdict_style, App};
use eframe::egui::{self, Align2, CornerRadius, FontId, Margin, PointerButton, Pos2, Rect, RichText, Sense, Vec2};
use inspecto_core::analyze::FileReport;
use inspecto_core::stats::BlackWhite;
use inspecto_core::event::Event;

/// Mise en évidence sur l'image du défaut sélectionné.
#[derive(Clone, Copy, PartialEq)]
pub enum Mark {
    /// Bords noirs : fractions de l'image (haut, bas, gauche, droite).
    Borders([f32; 4]),
    /// Noirs bouchés ou blancs brûlés : zébra sur les pixels au seuil de la détection.
    Zebra(Level, BlackWhite),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Level {
    Black,
    White,
}

/// Le zébra en cache (numéro de l'image du lecteur, niveau) est celui de l'image affichée pour ce
/// niveau. Le numéro est unique dans toute l'appli : le zébra d'un autre fichier, ou d'une autre
/// image, ne correspond jamais ; avant la première image, le lecteur affiche 0, jamais attribué.
pub fn zebra_matches(cache: Option<(u64, Level)>, shown: u64, level: Level) -> bool {
    cache == Some((shown, level))
}

/// Zébra : rayures rouges sur les pixels dont la luminance Y (8 bits) est au noir ou au blanc selon
/// la règle de la détection (`BlackWhite`). L'image du lecteur est réduite à sa taille
/// d'affichage : c'est un repère visuel, pas la mesure elle-même.
pub fn zebra_image(luma: &[u8], [w, h]: [usize; 2], level: Level, bw: BlackWhite) -> egui::ColorImage {
    let red = egui::Color32::from_rgba_unmultiplied(0xf2, 0x55, 0x5a, 230);
    let mut out = egui::ColorImage::new([w, h], vec![egui::Color32::TRANSPARENT; w * h]);
    // Rayures diagonales, environ 240 sur la largeur : visibles quelle que soit la définition de
    // l'image (l'arrêt sur image est décodé en pleine résolution, puis réduit à l'écran).
    let stripe = (w / 240).max(2);
    for (i, (y, o)) in luma.iter().zip(out.pixels.iter_mut()).enumerate() {
        if (i % w + i / w) / stripe % 2 == 1 {
            continue;
        }
        let hit = match level {
            Level::Black => bw.at_black(*y as f64),
            Level::White => bw.at_white(*y as f64),
        };
        if hit {
            *o = red;
        }
    }
    out
}

/// Zoom et position de l'image dans l'aperçu. `zoom` = 1 : l'image tient dans le cadre.
pub struct View {
    pub zoom: f32,
    /// Décalage du centre de l'image, en points d'écran.
    pub pan: Vec2,
    /// Crête affichée et maintenue par piste : (niveau 0..1, instant du maintien).
    pub hold: Vec<(f32, f64)>,
}

impl Default for View {
    fn default() -> Self {
        View { zoom: 1.0, pan: Vec2::ZERO, hold: Vec::new() }
    }
}

const MAX_ZOOM: f32 = 32.0;
/// Nombre maximal de vumètres affichés (au-delà, l'image n'aurait plus de place).
const MAX_METERS: usize = 16;

impl View {
    /// Change le zoom en gardant le centre de la vue au même endroit de l'image.
    pub fn zoom_by(&mut self, factor: f32) {
        let old = self.zoom;
        self.zoom = (old * factor).clamp(1.0, MAX_ZOOM);
        self.pan *= self.zoom / old;
    }

    pub fn fit(&mut self) {
        self.zoom = 1.0;
        self.pan = Vec2::ZERO;
    }
}

/// Niveau d'une crête sur l'échelle des vumètres : -60 dBFS à 0 dBFS.
fn meter_level(peak: f32) -> f32 {
    if peak <= 1e-6 {
        return 0.0;
    }
    ((20.0 * peak.log10() + 60.0) / 60.0).clamp(0.0, 1.0)
}

/// Taille de la vue zoomée et marges : sert aussi au bouton 1:1.
fn image_rect(frame: Rect, aspect: f32, v: &View) -> Rect {
    let fit = if frame.width() / frame.height() > aspect {
        Vec2::new(frame.height() * aspect, frame.height())
    } else {
        Vec2::new(frame.width(), frame.width() / aspect)
    };
    Rect::from_center_size(frame.center() + v.pan, fit * v.zoom)
}

impl App {
    pub fn viewer(&mut self, ui: &mut egui::Ui, r: &FileReport, w: f32, h: f32) {
        let lang = self.lang;
        let ctx = tc_ctx(r);
        let tracks = r.media.as_ref().map(|m| m.audio.len()).unwrap_or(0);
        let Some(p) = self.player.as_ref() else { return };
        let (frame, aspect) = (p.frame, p.aspect());

        // 1. Nom - TC (numéro d'image), centré.
        ui.allocate_ui(Vec2::new(w, 34.0), |ui| {
            ui.set_width(w);
            ui.horizontal(|ui| {
                let name = std::path::Path::new(&r.path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                let tc = ctx.tc(frame);
                let fr = format!("({frame})");
                let text_w = ui.fonts_mut(|f| {
                    f.layout_no_wrap(name.clone(), FontId::proportional(14.0), TEXT).size().x
                        + f.layout_no_wrap(tc.clone(), mono(24.0), TEXT).size().x
                        + f.layout_no_wrap(fr.clone(), mono(14.0), TEXT).size().x
                }) + 60.0;
                ui.add_space(((w - text_w) / 2.0).max(0.0));
                // Pas de verdict avant l'analyse (aperçu).
                if !self.is_preview() {
                    let (vl, vc) = verdict_style(r.verdict);
                    badge(ui, vl, vc);
                }
                ui.add(egui::Label::new(RichText::new(&name).size(14.0).color(TEXT2)).truncate());
                ui.label(RichText::new("–").color(TEXT4));
                ui.label(RichText::new(tc).font(mono(24.0)).strong().color(TEXT));
                ui.label(RichText::new(fr).font(mono(14.0)).color(TEXT3));
            });
        });
        ui.add_space(4.0);

        // 2. Image et vumètres.
        let meters_w = if tracks > 0 { 26.0 + tracks.min(MAX_METERS) as f32 * 14.0 } else { 0.0 };
        // Sous l'image : barre de transport (44), zoom et son (34), défaut sélectionné (environ 84).
        let below = 8.0 + 44.0 + 6.0 + 28.0 + 8.0 + 84.0;
        let ph = (h - 38.0 - below).max(80.0);
        let pw = w - if meters_w > 0.0 { meters_w + 8.0 } else { 0.0 };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let mark = self.highlight(r, frame);
            self.preview(ui, Vec2::new(pw, ph), aspect, mark);
            if tracks > 0 {
                self.meters(ui, r, Vec2::new(meters_w, ph), tracks.min(MAX_METERS));
            }
        });
        ui.add_space(8.0);

        // 3. Transport, centré ; zoom à gauche, piste écoutée et son à droite.
        self.transport(ui, r, w, lang);
        ui.add_space(8.0);

        // 4. Défaut sélectionné.
        let sel = self.selected_event.and_then(|i| r.events.get(i).map(|e| (i, e.clone())));
        match sel {
            Some((i, e)) => self.issue_detail(ui, lang, i, &e, w),
            None => {
                egui::Frame::new().fill(INS).corner_radius(CornerRadius::same(11)).inner_margin(Margin::symmetric(12, 9)).show(ui, |ui| {
                    ui.set_width(w - 24.0);
                    ui.label(RichText::new(t(lang, "Select an issue in the list or on the timeline")).color(TEXT3));
                });
            }
        }
    }

    /// Mise en évidence du défaut sélectionné, si l'image affichée est dans le défaut : zone des
    /// bords noirs, ou zébra des noirs bouchés et des blancs brûlés.
    fn highlight(&self, r: &FileReport, frame: i64) -> Option<Mark> {
        use inspecto_core::stats::{CLIPPED_HIGHLIGHTS, CRUSHED_BLACKS};
        let e = self.selected_event.and_then(|i| r.events.get(i))?;
        let inside = if e.occurrences.is_empty() { (e.start_frame..=e.end_frame).contains(&frame) } else { e.occurrences.iter().any(|(a, b)| (*a..=*b).contains(&frame)) };
        if !inside {
            return None;
        }
        let v = r.media.as_ref()?.main_video()?;
        if let Some(area) = e.area {
            let (w, h) = (v.width.max(1) as f32, v.height.max(1) as f32);
            return Some(Mark::Borders([area[0] as f32 / h, area[1] as f32 / h, area[2] as f32 / w, area[3] as f32 / w]));
        }
        let level = match e.label.as_str() {
            CRUSHED_BLACKS => Level::Black,
            CLIPPED_HIGHLIGHTS => Level::White,
            _ => return None,
        };
        Some(Mark::Zebra(level, BlackWhite::of(v)))
    }

    fn preview(&mut self, ui: &mut egui::Ui, size: Vec2, aspect: f32, mark: Option<Mark>) {
        let (rect, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, CornerRadius::same(11), egui::Color32::BLACK);

        // Cmd + molette (Ctrl sous Windows) : zoom autour du pointeur. Image zoomée : glisser
        // (ou clic molette) pour la déplacer.
        self.viewer_hovered = resp.hovered();
        if resp.hovered() {
            // egui transforme Cmd/Ctrl + molette (et le pincement du pavé tactile) en facteur de zoom.
            let factor = ui.input(|i| i.zoom_delta());
            if factor != 1.0 {
                if let Some(pos) = resp.hover_pos() {
                    let old = self.view.zoom;
                    let new = (old * factor).clamp(1.0, MAX_ZOOM);
                    // Le point sous le pointeur reste sous le pointeur.
                    let center = rect.center() + self.view.pan;
                    self.view.pan += (pos - center) * (1.0 - new / old);
                    self.view.zoom = new;
                }
            }
        }
        if resp.dragged_by(PointerButton::Middle) || (self.view.zoom > 1.0 && resp.dragged_by(PointerButton::Primary)) {
            self.view.pan += resp.drag_delta();
        }
        if self.view.zoom <= 1.0 {
            self.view.pan = Vec2::ZERO;
        }
        self.preview_fit_w = image_rect(rect, aspect, &View::default()).width();
        let img = image_rect(rect, aspect, &self.view);
        // L'image ne quitte pas le cadre : au moins la moitié reste visible.
        if self.view.zoom > 1.0 {
            let max = (img.size() - rect.size()).max(Vec2::ZERO) / 2.0 + rect.size() / 4.0;
            self.view.pan = self.view.pan.clamp(-max, max);
        }
        let img = image_rect(rect, aspect, &self.view);
        let Some(p) = self.player.as_mut() else { return };
        if p.no_picture {
            // L'image demandée n'existe pas (fichier plus court qu'annoncé, fichier retiré) :
            // on ne laisse pas l'ancienne image sous un TC qui a changé.
            painter.text(rect.center(), Align2::CENTER_CENTER, t(self.lang, "No picture at this position"), FontId::proportional(13.0), TEXT3);
        } else if let Some(tex) = p.texture() {
            painter.image(tex.id(), img, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), egui::Color32::WHITE);
            let on = (ui.input(|i| i.time) * 2.0).fract() < 0.5;
            // Noirs bouchés, blancs brûlés : zébra clignotant sur les pixels concernés.
            if let Some(Mark::Zebra(level, th)) = mark {
                let stale = !zebra_matches(self.zebra.as_ref().map(|(n, l, _)| (*n, *l)), p.shown, level);
                if stale {
                    if let Some((luma, size)) = p.luma() {
                        let z = zebra_image(luma, size, level, th);
                        match &mut self.zebra {
                            Some((n, l, tex)) => {
                                tex.set(z, egui::TextureOptions::NEAREST);
                                (*n, *l) = (p.shown, level);
                            }
                            None => self.zebra = Some((p.shown, level, ui.ctx().load_texture("zebra", z, egui::TextureOptions::NEAREST))),
                        }
                    }
                }
                if on {
                    // Seulement le zébra calculé sur l'image affichée.
                    if let Some((_, _, tex)) = self.zebra.as_ref().filter(|(n, l, _)| zebra_matches(Some((*n, *l)), p.shown, level)) {
                        painter.image(tex.id(), img, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), egui::Color32::WHITE);
                    }
                }
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
            }
            // Bords noirs signalés : la zone clignote, noir puis rouge, pour être vue d'un coup d'œil.
            if let Some(Mark::Borders([t, b, l, rr])) = mark {
                if on {
                    let red = egui::Color32::from_rgba_unmultiplied(0xf2, 0x55, 0x5a, 200);
                    // Au moins 3 points à l'écran : un bord de quelques pixels resterait invisible
                    // une fois l'image réduite à la taille de la fenêtre.
                    let (iw, ih) = (img.width(), img.height());
                    let size = |f: f32, full: f32| if f > 0.0 { (f * full).max(3.0) } else { 0.0 };
                    for z in [
                        Rect::from_min_max(img.min, Pos2::new(img.right(), img.top() + size(t, ih))),
                        Rect::from_min_max(Pos2::new(img.left(), img.bottom() - size(b, ih)), img.max),
                        Rect::from_min_max(img.min, Pos2::new(img.left() + size(l, iw), img.bottom())),
                        Rect::from_min_max(Pos2::new(img.right() - size(rr, iw), img.top()), img.max),
                    ] {
                        if z.width() > 0.0 && z.height() > 0.0 {
                            painter.rect_filled(z, CornerRadius::ZERO, red);
                        }
                    }
                }
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
            }
        }
        if resp.clicked_by(PointerButton::Primary) {
            p.toggle();
        }
        // Repères discrets : zoom, vitesse.
        let mut tags: Vec<String> = Vec::new();
        if self.view.zoom > 1.0 {
            let ppp = ui.ctx().pixels_per_point();
            let pct = img.width() * ppp / p.media.width.max(1) as f32 * 100.0;
            tags.push(format!("{pct:.0} %"));
        }
        if p.speed.abs() > 1 || p.speed < 0 {
            tags.push(format!("{} ×{}", if p.speed < 0 { "◀" } else { "▶" }, p.speed.abs()));
        }
        let mut x = rect.left() + 8.0;
        for tag in tags {
            let g = painter.layout_no_wrap(tag, mono(10.0), TEXT2);
            let r = Rect::from_min_size(Pos2::new(x, rect.bottom() - 26.0), g.size() + Vec2::new(12.0, 6.0));
            painter.rect_filled(r, CornerRadius::same(4), tint(PAGE, 0.75));
            painter.galley(r.min + Vec2::new(6.0, 3.0), g, TEXT2);
            x = r.right() + 6.0;
        }
    }

    /// Un vumètre par piste audio : crête à la position de lecture, avec maintien d'une seconde.
    /// Un clic passe de la crête des échantillons (PEAK, dBFS) au true peak (TP, dBTP).
    fn meters(&mut self, ui: &mut egui::Ui, r: &FileReport, size: Vec2, tracks: usize) {
        let lang = self.lang;
        let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
        if resp.clicked() {
            self.meters_true_peak = !self.meters_true_peak;
            self.view.hold.clear();
        }
        // Le true peak n'est mesuré que si Loudness ou True peak était coché à l'analyse.
        let has_tp = r.waveforms.iter().any(|w| !w.true_peaks.is_empty());
        let tp = self.meters_true_peak && has_tp;
        let tip = match (self.meters_true_peak, has_tp) {
            (true, false) => t(lang, "True peak not measured: turn on Loudness or True peak, then analyse again. Click: sample peak"),
            (true, true) => t(lang, "True peak (dBTP). Click: sample peak"),
            (false, _) => t(lang, "Sample peak (dBFS). Click: true peak"),
        };
        resp.on_hover_text(tip);
        let p = ui.painter();
        p.rect_filled(rect, CornerRadius::same(11), INS);
        let Some(pl) = self.player.as_ref() else { return };
        let (frame, fps, listened) = (pl.frame, pl.media.fps, pl.track);
        let now = ui.input(|i| i.time);
        self.view.hold.resize(tracks, (0.0, 0.0));
        let top = rect.top() + 10.0;
        let bottom = rect.bottom() - 30.0;
        p.text(Pos2::new(rect.center().x, rect.bottom() - 8.0), Align2::CENTER_CENTER, if tp { "TP" } else { "PEAK" }, mono(8.5), if tp { BLUE } else { TEXT3 });
        let hgt = bottom - top;
        // Graduations : 0, -12, -24, -48 dBFS.
        for db in [0.0f32, -12.0, -24.0, -48.0] {
            let y = bottom - hgt * ((db + 60.0) / 60.0);
            p.text(Pos2::new(rect.left() + 5.0, y), Align2::LEFT_CENTER, format!("{}", db as i32), mono(8.0), TEXT4);
        }
        for k in 0..tracks {
            let x = rect.left() + 24.0 + k as f32 * 14.0;
            let bar = Rect::from_min_max(Pos2::new(x, top), Pos2::new(x + 9.0, bottom));
            p.rect_filled(bar, CornerRadius::same(2), egui::Color32::from_rgb(0x19, 0x1c, 0x22));
            let peak = r
                .waveforms
                .iter()
                .find(|w| w.track as usize == k + 1)
                .and_then(|w| {
                    let i = w.window_at(frame as f64 / fps)?;
                    if tp { w.true_peaks.get(i).copied() } else { w.peaks.get(i).copied() }
                })
                .unwrap_or(0.0);
            let lvl = meter_level(peak);
            let hold = &mut self.view.hold[k];
            if lvl >= hold.0 || now - hold.1 > 1.0 {
                *hold = (lvl, now);
            }
            if lvl > 0.0 {
                // Vert jusqu'à -12 dBFS, orange jusqu'à -3, rouge au-delà.
                let fill = |a: f32, b: f32, c| {
                    let (a, b) = (a.min(lvl), b.min(lvl));
                    if b > a {
                        p.rect_filled(Rect::from_min_max(Pos2::new(x, bottom - hgt * b), Pos2::new(x + 9.0, bottom - hgt * a)), CornerRadius::same(1), c);
                    }
                };
                fill(0.0, 0.8, GREEN);
                fill(0.8, 0.95, ORANGE);
                fill(0.95, 1.0, RED);
            }
            if hold.0 > 0.0 {
                let y = bottom - hgt * hold.0;
                p.line_segment([Pos2::new(x, y), Pos2::new(x + 9.0, y)], egui::Stroke::new(2.0, TEXT2));
            }
            let c = if k == listened { TEXT } else { TEXT4 };
            p.text(Pos2::new(x + 4.5, rect.bottom() - 21.0), Align2::CENTER_CENTER, format!("{}", k + 1), mono(9.0), c);
        }
        if self.player.as_ref().is_some_and(|p| p.playing()) {
            ui.ctx().request_repaint();
        }
    }

    fn transport(&mut self, ui: &mut egui::Ui, r: &FileReport, w: f32, lang: Lang) {
        let issue_count = self.positioned(r).len();
        let tracks = r.media.as_ref().map(|m| m.audio.len()).unwrap_or(0);
        let mut jump: Option<bool> = None;
        let Some(p) = self.player.as_mut() else { return };
        let bw = 36.0;
        let total = bw * 7.0 + 44.0 + 6.0 * 7.0;
        ui.horizontal(|ui| {
            ui.set_width(w);
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.add_space(((w - total) / 2.0).max(0.0));
            let sz = Vec2::splat(bw);
            if text_button(ui, "IN", t(lang, "Set IN point (I)"), sz, p.mark_in.is_some()) {
                p.set_in();
            }
            if icon_button_sized(ui, Icon::PrevIssue, t(lang, "Previous issue (↑)"), bw, false, issue_count > 0, false) {
                jump = Some(false);
            }
            if icon_button_sized(ui, Icon::PrevFrame, t(lang, "Previous frame (←)"), bw, false, true, false) {
                p.step(-1);
            }
            let (icon, tip) = if p.playing() { (Icon::Pause, t(lang, "Pause (Space, K)")) } else { (Icon::Play, t(lang, "Play (Space, L)")) };
            if icon_button_sized(ui, icon, tip, 44.0, false, true, true) {
                p.toggle();
            }
            if icon_button_sized(ui, Icon::NextFrame, t(lang, "Next frame (→)"), bw, false, true, false) {
                p.step(1);
            }
            if icon_button_sized(ui, Icon::NextIssue, t(lang, "Next issue (↓)"), bw, false, issue_count > 0, false) {
                jump = Some(true);
            }
            if text_button(ui, "OUT", t(lang, "Set OUT point (O)"), sz, p.mark_out.is_some()) {
                p.set_out();
            }
            let (r, resp) = ui.allocate_exact_size(sz, Sense::click());
            let fill = if p.looping { tint(BLUE, 0.18) } else if resp.hovered() { RAISE } else { INS };
            ui.painter().rect_filled(r, CornerRadius::same(8), fill);
            let c = if p.looping { BLUE } else if resp.hovered() { TEXT } else { TEXT2 };
            paint_icon(ui.painter(), Rect::from_center_size(r.center(), Vec2::splat(18.0)), Icon::Loop, c);
            if resp.on_hover_text(t(lang, "Loop between IN and OUT")).clicked() {
                p.looping = !p.looping;
            }
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.set_width(w);
            ui.spacing_mut().item_spacing.x = 4.0;
            if icon_button(ui, Icon::ZoomOut, t(lang, if cfg!(target_os = "macos") { "Zoom out (Cmd + wheel)" } else { "Zoom out (Ctrl + wheel)" }), false, self.view.zoom > 1.0) {
                self.view.zoom_by(1.0 / 1.5);
            }
            if icon_button(ui, Icon::ZoomIn, t(lang, if cfg!(target_os = "macos") { "Zoom in (Cmd + wheel)" } else { "Zoom in (Ctrl + wheel)" }), false, self.view.zoom < MAX_ZOOM) {
                self.view.zoom_by(1.5);
            }
            if text_button(ui, "FIT", t(lang, "Fit the picture"), Vec2::new(36.0, 28.0), false) {
                self.view.fit();
            }
            if text_button(ui, "1:1", t(lang, "Actual pixels"), Vec2::new(36.0, 28.0), false) {
                // Une image pixel pour un pixel d'écran, centrée.
                if let Some(p) = self.player.as_ref() {
                    let fit_w = self.preview_fit_w.max(1.0);
                    let ppp = ui.ctx().pixels_per_point();
                    self.view.zoom = (p.media.width as f32 / (fit_w * ppp)).clamp(1.0, MAX_ZOOM);
                    self.view.pan = Vec2::ZERO;
                }
            }
            if tracks > 0 {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let Some(p) = self.player.as_mut() else { return };
                    let (icon, tip) = if p.muted() { (Icon::Muted, t(lang, "Unmute (M)")) } else { (Icon::Sound, t(lang, "Mute (M)")) };
                    if icon_button(ui, icon, tip, false, true) {
                        p.toggle_mute();
                    }
                    let mut k = p.track;
                    egui::ComboBox::from_id_salt("track")
                        .selected_text(format!("{} {}", t(lang, "Audio"), k + 1))
                        .width(84.0)
                        .show_ui(ui, |ui| {
                            for i in 0..tracks {
                                ui.selectable_value(&mut k, i, format!("{} {}", t(lang, "Audio"), i + 1));
                            }
                        })
                        .response
                        .on_hover_text(t(lang, "Listened track"));
                    if k != p.track {
                        p.set_track(k);
                    }
                });
            }
        });
        if let Some(fwd) = jump {
            self.jump_issue(r, fwd);
        }
    }

    fn issue_detail(&mut self, ui: &mut egui::Ui, lang: Lang, i: usize, e: &Event, w: f32) {
        let (sl, sc) = severity_style(e.severity);
        let fill = if e.ignored { INS } else { tint(sc, 0.12) };
        let mut toggle = false;
        egui::Frame::new().fill(fill).corner_radius(CornerRadius::same(11)).inner_margin(Margin::symmetric(12, 9)).show(ui, |ui| {
            ui.set_width(w - 24.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("#{}", e.id)).font(mono(12.0)).color(TEXT3));
                let (r, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                group_icon(ui.painter(), r, group_of(e), TEXT);
                badge(ui, sl, sc);
                if e.experimental {
                    badge(ui, "EXP", BLUE);
                }
                ui.add(egui::Label::new(RichText::new(&e.label).size(14.0).strong().color(if e.ignored { TEXT3 } else { TEXT })).truncate());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let (label, tip) = if e.ignored {
                        (t(lang, "Restore"), t(lang, "Count this issue again"))
                    } else {
                        (t(lang, "Ignore"), t(lang, "False positive: leave it out of the verdict and mark it ignored in the report"))
                    };
                    if ui.button(label).on_hover_text(tip).clicked() {
                        toggle = true;
                    }
                });
            });
            let pos = if e.start_frame < 0 {
                t(lang, "whole file").to_string()
            } else {
                let n = e.end_frame - e.start_frame + 1;
                format!("{} → {} · {} {}", e.tc_in, e.tc_out, n, if n > 1 { t(lang, "frames") } else { t(lang, "frame") })
            };
            ui.label(RichText::new(format!("{pos} · {}", check_label(e, lang))).font(mono(11.5)).color(TEXT2));
            if !e.detail.is_empty() {
                ui.label(RichText::new(&e.detail).size(11.5).color(TEXT3));
            }
        });
        if toggle {
            self.toggle_ignored(i);
        }
    }

    /// Infos complètes du média, en bas de la vue centrale.
    /// Renvoie la hauteur occupée.
    pub fn media_info(&self, ui: &mut egui::Ui, r: &FileReport) -> f32 {
        let lang = self.lang;
        let Some(m) = &r.media else { return 0.0 };
        egui::Frame::new().fill(INS).corner_radius(CornerRadius::same(11)).inner_margin(Margin::symmetric(12, 10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            section(ui, t(lang, "Media"));
            ui.add_space(4.0);
            let mut rows: Vec<(String, String)> = Vec::new();
            for v in &m.video {
                let mut f = vec![format!("{} {}", v.codec, v.profile).trim().to_string(), format!("{}×{}", v.width, v.height)];
                let scan = if v.field_order.is_empty() || v.field_order == "progressive" { "progressive".to_string() } else { v.field_order.clone() };
                f.push(format!("{} fps {scan}", v.frame_rate_raw_display()));
                f.push(format!("{}{}", v.pix_fmt, v.bit_depth.map(|b| format!(" ({b} bit)")).unwrap_or_default()));
                let color = [&v.color_primaries, &v.color_transfer, &v.color_space].iter().filter(|s| !s.is_empty() && s.as_str() != "unknown").map(|s| s.as_str()).collect::<Vec<_>>().join(" / ");
                if !color.is_empty() {
                    f.push(color);
                }
                if !v.color_range.is_empty() {
                    f.push(format!("range {}", v.color_range));
                }
                if v.sar != "1:1" && !v.sar.is_empty() && v.sar != "0:1" {
                    f.push(format!("SAR {} DAR {}", v.sar, v.dar));
                }
                if let Some(b) = v.bit_rate {
                    f.push(format!("{:.1} Mb/s", b as f64 / 1e6));
                }
                rows.push((t(lang, "Video").to_string(), f.join(" · ")));
            }
            let container = m.container_short();
            let mut file = vec![container, format!("{:.2} s", m.duration_s)];
            if let Some(v) = m.main_video() {
                if let Some(n) = v.nb_frames {
                    file.push(format!("{n} {}", t(lang, "frames")));
                }
            }
            file.push(format!("TC {}", m.start_tc.clone().unwrap_or_else(|| "-".into())));
            file.push(format!("{:.1} MB", m.size_bytes as f64 / 1e6));
            if let Some(b) = m.bit_rate {
                file.push(format!("{:.1} Mb/s", b as f64 / 1e6));
            }
            rows.push((t(lang, "File").to_string(), file.join(" · ")));
            let mut audio_rows: Vec<(usize, String)> = Vec::new();
            for (k, a) in m.audio.iter().enumerate() {
                let mut f = vec![a.codec.clone()];
                if let Some(b) = a.bit_depth {
                    f.push(format!("{b} bit"));
                }
                f.push(format!("{:.1} kHz", a.sample_rate as f64 / 1000.0));
                f.push(if a.channel_layout.is_empty() { format!("{} ch", a.channels) } else { format!("{} ({} ch)", a.channel_layout, a.channels) });
                // Niveaux mesurés pendant l'analyse, par canal de la piste.
                let chans: Vec<_> = r.audio.iter().filter(|c| c.stream == a.index).collect();
                if !chans.is_empty() {
                    if chans.iter().all(|c| c.silent) {
                        f.push(t(lang, "silent").to_string());
                    } else {
                        let pk = chans.iter().map(|c| c.peak_dbfs).fold(f64::MIN, f64::max);
                        f.push(format!("peak {pk:.1} dBFS"));
                    }
                }
                if let Some(l) = r.loudness.iter().find(|l| l.covers(k + 1)) {
                    f.push(format!("{:.1} LUFS · TP {:.1} dBTP", l.integrated_lufs, l.true_peak_dbtp));
                }
                audio_rows.push((k + 1, f.join(" · ")));
            }
            // Pistes voisines identiques (PAD à 8 pistes mono) : une seule ligne « Audio 1-8 ».
            let mut k = 0;
            while k < audio_rows.len() {
                let mut end = k;
                while end + 1 < audio_rows.len() && audio_rows[end + 1].1 == audio_rows[k].1 {
                    end += 1;
                }
                let name = if end > k { format!("{} {}-{}", t(lang, "Audio"), audio_rows[k].0, audio_rows[end].0) } else { format!("{} {}", t(lang, "Audio"), audio_rows[k].0) };
                rows.push((name, audio_rows[k].1.clone()));
                k = end + 1;
            }
            egui::Grid::new("media").num_columns(2).spacing([12.0, 3.0]).show(ui, |ui| {
                for (k, v) in rows {
                    ui.label(RichText::new(k).font(mono(11.5)).color(TEXT4));
                    ui.add(egui::Label::new(RichText::new(v).font(mono(11.5)).color(TEXT2)).wrap());
                    ui.end_row();
                }
            });
        })
        .response
        .rect
        .height()
    }
}

/// Cadence lisible (« 25 », « 23.976 », « 29.97 »).
trait RateDisplay {
    fn frame_rate_raw_display(&self) -> String;
}

impl RateDisplay for inspecto_core::probe::VideoStream {
    fn frame_rate_raw_display(&self) -> String {
        let r = self.frame_rate;
        if (r - r.round()).abs() < 0.001 {
            format!("{}", r.round() as i64)
        } else {
            format!("{r:.3}").trim_end_matches('0').to_string()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zebra_d_une_autre_image_jamais_affiche() {
        // Zébra calculé sur l'image 41 (noirs) : bon pour cette image et ce niveau seulement.
        let cache = Some((41, Level::Black));
        assert!(zebra_matches(cache, 41, Level::Black));
        assert!(!zebra_matches(cache, 41, Level::White));
        // Image suivante, ou premier affichage d'un autre fichier (numéro différent).
        assert!(!zebra_matches(cache, 42, Level::Black));
        // Lecteur neuf, pas encore d'image (numéro 0).
        assert!(!zebra_matches(cache, 0, Level::Black));
        assert!(!zebra_matches(None, 41, Level::Black));
    }

    #[test]
    fn zebra_au_seuil() {
        // Une ligne de 8 pixels, rayures de 2 : pixels 0, 1, 4, 5 peints s'ils sont au seuil.
        let luma = [16, 17, 18, 16, 16, 234, 235, 16];
        let t = BlackWhite { black: 16.0, white: 235.0 };
        let red = |img: &egui::ColorImage| img.pixels.iter().map(|p| p.a() > 0).collect::<Vec<_>>();
        assert_eq!(red(&zebra_image(&luma, [8, 1], Level::Black, t)), [true, true, false, false, true, false, false, false]);
        assert_eq!(red(&zebra_image(&luma, [8, 1], Level::White, t)), [false, false, false, false, false, true, false, false]);
    }
}
