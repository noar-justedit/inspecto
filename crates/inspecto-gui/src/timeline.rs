//! Timeline : une piste Image pour les défauts d'image, une piste des plans (vignettes), une ligne
//! par canal audio (forme d'onde et défauts de ce canal), la zone d'analyse, une règle de TC et la
//! tête de lecture.
//! Clic sur un défaut : sélection et déplacement ; clic ou glisser ailleurs : déplacement.

use crate::draw::*;
use crate::i18n::{t, Lang};

/// Plans impairs : un cran plus clair que le fond surélevé (bloc) ou que le creux (piste Image).
const SHOT_ALT: egui::Color32 = egui::Color32::from_rgb(0x26, 0x29, 0x32);
const SHOT_ALT_LANE: egui::Color32 = egui::Color32::from_rgb(0x13, 0x15, 0x1b);
use eframe::egui::{self, Align2, CornerRadius, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use inspecto_core::analyze::FileReport;
use inspecto_core::event::TcCtx;

/// Zoom et défilement, conservés d'une image à l'autre.
pub struct TimelineState {
    pub zoom: f32,
    /// Première image visible.
    pub offset: f64,
    /// Tête de lecture à l'image d'écran précédente : la vue ne la suit que si elle a bougé.
    last_playhead: i64,
    /// Le pointeur est sur la timeline (pour Cmd + et Cmd −).
    pub hovered: bool,
    /// Image sous le pointeur, centre du zoom au clavier.
    hover_frame: Option<f64>,
}

impl Default for TimelineState {
    fn default() -> Self {
        TimelineState { zoom: 1.0, offset: 0.0, last_playhead: -1, hovered: false, hover_frame: None }
    }
}

pub const MAX_ZOOM: f32 = 256.0;

/// Largeur d'un bouton texte selon son libellé (anglais ou français).
fn label_width(text: &str) -> f32 {
    (text.chars().count() as f32 * 7.0 + 20.0).max(56.0)
}

impl TimelineState {
    /// Change le zoom en gardant l'image `around` au même endroit de l'écran.
    pub fn zoom_by(&mut self, factor: f32, around: Option<f64>, total: i64) {
        let old_span = total.max(1) as f64 / self.zoom as f64;
        self.zoom = (self.zoom * factor).clamp(1.0, MAX_ZOOM);
        let span = total.max(1) as f64 / self.zoom as f64;
        if let Some(f) = around {
            let k = ((f - self.offset) / old_span).clamp(0.0, 1.0);
            self.offset = f - k * span;
        }
    }

    /// Zoom au clavier ou aux boutons : autour de l'image sous le pointeur, sinon de `playhead`.
    pub fn zoom_step(&mut self, zoom_in: bool, playhead: i64, total: i64) {
        let around = self.hover_frame.filter(|_| self.hovered).unwrap_or(playhead as f64);
        self.zoom_by(if zoom_in { 2.0 } else { 0.5 }, Some(around), total);
    }

    pub fn reset_zoom(&mut self) {
        self.zoom = 1.0;
        self.offset = 0.0;
    }
}

pub enum Action {
    /// Clic : la tête de lecture va à cette image.
    Seek(i64),
    /// Glisser : la lecture s'arrête et l'image suit le pointeur.
    Scrub(i64),
    Select(usize),
    Track(usize),
    /// Zone d'analyse : début ou fin à la tête de lecture, ou toute la durée.
    RangeIn,
    RangeOut,
    RangeClear,
}

#[allow(clippy::too_many_arguments)]
pub fn show(
    ui: &mut egui::Ui,
    lang: Lang,
    st: &mut TimelineState,
    r: &FileReport,
    visible: &[bool],
    ctx: &TcCtx,
    total: i64,
    playhead: i64,
    selected: Option<usize>,
    track: usize,
    marks: (Option<i64>, Option<i64>),
    thumbs: &[Option<egui::TextureId>],
    range: Option<(i64, i64)>,
) -> Vec<Action> {
    let mut actions = Vec::new();
    let total = total.max(1);
    let tracks = r.media.as_ref().map(|m| m.audio.len()).unwrap_or(0);
    // Une ligne par canal : (piste 1.., canal 0.., nom).
    let channel_lanes: Vec<(usize, usize, String)> = r
        .media
        .as_ref()
        .map(|m| {
            m.audio
                .iter()
                .enumerate()
                .flat_map(|(i, a)| {
                    let n = a.channels.max(1) as usize;
                    let stereo = n == 2 && (a.channel_layout.is_empty() || a.channel_layout.starts_with("stereo"));
                    (0..n).map(move |c| {
                        let name = match (n, stereo) {
                            (1, _) => format!("A{}", i + 1),
                            (_, true) => format!("A{} {}", i + 1, if c == 0 { "L" } else { "R" }),
                            _ => format!("A{} · {}", i + 1, c + 1),
                        };
                        (i + 1, c, name)
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    ui.horizontal(|ui| {
        section(ui, t(lang, "Timeline"));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(RichText::new(ctx.base.format(total)).font(mono(11.5)).color(TEXT3));
            // Mêmes boutons que sous l'image (de droite à gauche : FIT, +, −).
            ui.spacing_mut().item_spacing.x = 4.0;
            if text_button(ui, "FIT", t(lang, "Show the whole file"), Vec2::new(36.0, 28.0), false) {
                st.reset_zoom();
            }
            if icon_button(ui, Icon::ZoomIn, t(lang, if cfg!(target_os = "macos") { "Zoom in (Cmd + wheel)" } else { "Zoom in (Ctrl + wheel)" }), false, st.zoom < MAX_ZOOM) {
                st.zoom_by(2.0, Some(playhead as f64), total);
            }
            if icon_button(ui, Icon::ZoomOut, t(lang, if cfg!(target_os = "macos") { "Zoom out (Cmd + wheel)" } else { "Zoom out (Ctrl + wheel)" }), false, st.zoom > 1.0) {
                st.zoom_by(0.5, Some(playhead as f64), total);
            }
            // Zone d'analyse (indépendante de IN / OUT de lecture). De droite à gauche.
            ui.add_space(12.0);
            if range.is_some() && text_button(ui, t(lang, "Full file"), t(lang, "Count the issues of the whole file again; the next analysis reads the whole file"), Vec2::new(label_width(t(lang, "Full file")), 28.0), false) {
                actions.push(Action::RangeClear);
            }
            // Allumé quand ce bout de la zone est posé (pas au début ou à la fin du fichier).
            let (in_set, out_set) = range.map(|(a, b)| (a > 0, b < total - 1)).unwrap_or((false, false));
            if text_button(ui, t(lang, "Range out"), t(lang, "End of the analysis range at the playhead: the next analysis stops here, issues after it are left out"), Vec2::new(label_width(t(lang, "Range out")), 28.0), out_set) {
                actions.push(Action::RangeOut);
            }
            if text_button(ui, t(lang, "Range in"), t(lang, "Start of the analysis range at the playhead: the next analysis starts here, issues before it are left out"), Vec2::new(label_width(t(lang, "Range in")), 28.0), in_set) {
                actions.push(Action::RangeIn);
            }
        });
    });
    ui.add_space(6.0);

    let label_w = 70.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), (ui.available_height() - 2.0).max(60.0)), Sense::click_and_drag());
    let x0 = rect.left() + label_w;
    let x1 = rect.right();

    // Cmd + molette (Ctrl sous Windows) ou pincement : zoom autour de l'image sous le pointeur.
    st.hovered = resp.hovered();
    st.hover_frame = None;
    if let Some(pos) = resp.hover_pos().filter(|p| p.x >= x0) {
        let span = (total as f64 / st.zoom as f64).max(10.0);
        let under = st.offset + ((pos.x - x0) / (x1 - x0)) as f64 * span;
        st.hover_frame = Some(under);
        let factor = ui.input(|i| i.zoom_delta());
        if factor != 1.0 {
            st.zoom_by(factor, Some(under), total);
        }
    }
    // Fenêtre visible : suit la tête de lecture quand elle bouge et sort de la vue. Tant qu'elle
    // ne bouge pas, on peut faire défiler la timeline loin d'elle.
    let span = (total as f64 / st.zoom as f64).max(10.0);
    if playhead != st.last_playhead && ((playhead as f64) < st.offset || (playhead as f64) > st.offset + span) {
        st.offset = playhead as f64 - span * 0.1;
    }
    st.last_playhead = playhead;
    if resp.hovered() && !ui.input(|i| i.modifiers.command) {
        let scroll = ui.input(|i| i.smooth_scroll_delta);
        let d = if scroll.x.abs() > 0.0 { scroll.x } else { scroll.y };
        if d != 0.0 {
            st.offset -= d as f64 * span / (x1 - x0) as f64;
        }
    }
    st.offset = st.offset.clamp(0.0, (total as f64 - span).max(0.0));
    let fx = |f: f64| x0 + ((f - st.offset) / span) as f32 * (x1 - x0);
    let xf = |x: f32| (st.offset + ((x - x0) / (x1 - x0)) as f64 * span).round() as i64;

    // Défauts d'image répartis sur des rangées pour qu'un défaut long n'en cache pas un autre.
    let mut row_of: Vec<usize> = vec![0; r.events.len()];
    let mut row_end: Vec<i64> = Vec::new();
    let shown = |i: usize| visible.get(i).copied().unwrap_or(true);
    let mut order: Vec<usize> = (0..r.events.len()).filter(|&i| shown(i) && r.events[i].start_frame >= 0 && r.events[i].track.is_none()).collect();
    order.sort_by_key(|&i| (r.events[i].start_frame, -(r.events[i].end_frame)));
    for i in order {
        let e = &r.events[i];
        let k = row_end.iter().position(|&end| end < e.start_frame).unwrap_or(row_end.len());
        if k == row_end.len() {
            row_end.push(e.end_frame);
        } else {
            row_end[k] = e.end_frame;
        }
        row_of[i] = k;
    }
    let rows = row_end.len().max(1);
    let row_h = 12.0;
    let ruler_h = 18.0;
    let pic_h = (rows as f32 * row_h + 6.0).max(26.0);
    // Piste des plans (vignette au début de chaque plan), sous la piste Image.
    let shots = &r.shot_list;
    let shot_h = if shots.is_empty() { 0.0 } else { 40.0 };
    let shot_gap = if shots.is_empty() { 0.0 } else { 6.0 };
    // Les canaux d'une même piste sont serrés (2 px), les pistes séparées de 6 px.
    let (gap_track, gap_channel) = (6.0, 2.0);
    let n_lanes = channel_lanes.len();
    let gaps = gap_track * (tracks as f32 + 1.0) + gap_channel * n_lanes.saturating_sub(tracks) as f32;
    // Beaucoup de canaux (master à 16 pistes) : les lignes se serrent jusqu'à 4 px pour que tout
    // tienne dans le panneau ; sous 12 px, seul le nom de la piste est écrit (« A1 »).
    let audio_h = if n_lanes > 0 { ((rect.height() - pic_h - shot_h - shot_gap - ruler_h - gaps) / n_lanes as f32).max(4.0) } else { 0.0 };
    let compact = audio_h < 12.0;
    let p = ui.painter_at(rect.expand(6.0));

    // lanes[0] : piste Image ; ensuite un canal par ligne, dans l'ordre de `channel_lanes`.
    let mut lanes: Vec<Rect> = Vec::new();
    let mut y = rect.top();
    let lr = Rect::from_min_max(Pos2::new(x0, y), Pos2::new(x1, y + pic_h));
    p.rect_filled(lr, CornerRadius::same(8), INS);
    // Un plan sur deux légèrement éclairci dans la piste Image : on voit à quel plan appartient
    // un défaut et où sont les coupes (groupement par fond, pas de filet).
    {
        let clip = p.with_clip_rect(lr.intersect(p.clip_rect()));
        for (a, b) in shots.iter().skip(1).step_by(2) {
            let (xa, xb) = (fx(*a as f64).max(x0), fx((*b + 1) as f64).min(x1));
            if xb > xa {
                clip.rect_filled(Rect::from_min_max(Pos2::new(xa, lr.top()), Pos2::new(xb, lr.bottom())), CornerRadius::ZERO, SHOT_ALT_LANE);
            }
        }
    }
    p.text(Pos2::new(rect.left(), lr.center().y), Align2::LEFT_CENTER, t(lang, "Picture"), egui::FontId::proportional(11.5), TEXT3);
    lanes.push(lr);
    y += pic_h + gap_track;
    if !shots.is_empty() {
        let sl = Rect::from_min_max(Pos2::new(x0, y), Pos2::new(x1, y + shot_h));
        p.text(Pos2::new(rect.left(), sl.center().y), Align2::LEFT_CENTER, t(lang, "Shots"), egui::FontId::proportional(11.5), TEXT3);
        let clip = p.with_clip_rect(sl.intersect(p.clip_rect()));
        clip.rect_filled(sl, CornerRadius::same(8), INS);
        let thumb_w = shot_h * 16.0 / 9.0;
        for (k, (a, b)) in shots.iter().enumerate() {
            // Chaque plan est un bloc sur fond surélevé, séparé du suivant par 2 px (pas de filet).
            let (xa, xb) = (fx(*a as f64).max(x0), (fx((*b + 1) as f64) - 2.0).min(x1));
            if xb <= x0 || xa >= x1 || xb - xa < 1.0 {
                continue;
            }
            let blk = Rect::from_min_max(Pos2::new(xa, sl.top()), Pos2::new(xb, sl.bottom()));
            // Plans en gris alternés, comme les plans d'une timeline de montage.
            clip.rect_filled(blk, CornerRadius::same(4), if k % 2 == 0 { RAISE } else { SHOT_ALT });
            if let Some(Some(tex)) = thumbs.get(k) {
                let img = Rect::from_min_size(blk.min, Vec2::new(thumb_w, shot_h));
                clip.with_clip_rect(blk.intersect(sl)).image(*tex, img, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), egui::Color32::WHITE);
            }
            // Numéro et durée du plan (secondes:images), s'il y a la place.
            let len = b - a + 1;
            let fps = ctx.rate.round().max(1.0) as i64;
            let label = format!("{}  {}:{:02}", k + 1, len / fps, len % fps);
            if xb - xa > thumb_w + 64.0 {
                clip.text(Pos2::new(xa + thumb_w + 6.0, blk.bottom() - 4.0), Align2::LEFT_BOTTOM, label, mono(10.5), TEXT2);
            } else if xb - xa > thumb_w + 22.0 {
                clip.text(Pos2::new(xa + thumb_w + 6.0, blk.bottom() - 4.0), Align2::LEFT_BOTTOM, format!("{}", k + 1), mono(10.5), TEXT3);
            }
        }
        // Clic sur un plan : la tête de lecture va à sa première image.
        let sresp = ui.interact(sl, ui.scope_id().with("shots"), Sense::click());
        if let Some(pos) = sresp.interact_pointer_pos().filter(|_| sresp.clicked()) {
            let f = xf(pos.x);
            if let Some((a, _)) = shots.iter().find(|(a, b)| f >= *a && f <= *b) {
                actions.push(Action::Seek(*a));
            }
        }
        y += shot_h + shot_gap;
    }
    let mut next_label_y = f32::MIN;
    for (k, (tk, _, name)) in channel_lanes.iter().enumerate() {
        let lr = Rect::from_min_max(Pos2::new(x0, y), Pos2::new(x1, y + audio_h));
        p.rect_filled(lr, CornerRadius::same(8), INS);
        let label_rect = Rect::from_min_max(Pos2::new(rect.left(), y), Pos2::new(x0 - 4.0, y + audio_h));
        let listening = tk - 1 == track;
        let first_of_track = k == 0 || channel_lanes[k - 1].0 != *tk;
        if !compact {
            p.text(label_rect.left_center(), Align2::LEFT_CENTER, name, mono(11.0), if listening { TEXT } else { TEXT3 });
        } else if first_of_track && y >= next_label_y {
            // Les noms qui se chevaucheraient sont sautés (une piste sur deux, sur trois…).
            p.text(label_rect.left_top(), Align2::LEFT_TOP, format!("A{tk}"), mono(10.0), if listening { TEXT } else { TEXT3 });
            next_label_y = y + 12.0;
        }
        let lresp = ui.interact(label_rect, ui.scope_id().with(("lane", k)), Sense::click()).on_hover_text(t(lang, "Listen to this track"));
        if lresp.clicked() {
            actions.push(Action::Track(tk - 1));
        }
        lanes.push(lr);
        let last_of_track = channel_lanes.get(k + 1).is_none_or(|n| n.0 != *tk);
        y += audio_h + if last_of_track { gap_track } else { gap_channel };
    }
    // Rectangle d'un défaut audio : la ligne de son canal, ou toutes les lignes de sa piste.
    // Deux pistes mono voisines sont mesurées ensemble (loudness, true peak, phase) : un défaut de
    // ce programme couvre les lignes des deux pistes.
    let pairs: Vec<(usize, usize)> = r
        .media
        .as_ref()
        .map(|m| inspecto_core::audio::programs(&m.audio).iter().filter_map(|g| g.second.map(|s| (g.first + 1, s + 1))).collect())
        .unwrap_or_default();
    let audio_rect = |e: &inspecto_core::event::Event| -> Option<Rect> {
        let tk = e.track? as usize;
        let program = matches!(e.check.as_str(), "loudness" | "true_peak" | "phase");
        let partner = if program && e.channel.is_none() { pairs.iter().find(|p| p.0 == tk).map(|p| p.1) } else { None };
        let mut out: Option<Rect> = None;
        for (k, (t2, c, _)) in channel_lanes.iter().enumerate() {
            let on_track = *t2 == tk || Some(*t2) == partner;
            if on_track && e.channel.is_none_or(|ch| ch as usize == c + 1) {
                out = Some(out.map_or(lanes[k + 1], |o| o.union(lanes[k + 1])));
            }
        }
        out
    };

    // Formes d'onde (crête par 100 ms, échelle en dB sur 60 dB), une par canal.
    for (k, (tk, c, _)) in channel_lanes.iter().enumerate() {
        let lr = &lanes[k + 1];
        let Some(w) = r.waveforms.iter().find(|w| w.track as usize == *tk) else { continue };
        let peaks = w.channel_peaks.get(*c).unwrap_or(&w.peaks);
        if peaks.is_empty() {
            continue;
        }
        let cols = (lr.width() / 2.0) as usize;
        for c in 0..cols {
            let fa = st.offset + span * c as f64 / cols as f64;
            let fb = st.offset + span * (c + 1) as f64 / cols as f64;
            // Avant la portion analysée : pas de forme d'onde.
            let Some(wa) = w.window_at(fa / ctx.rate) else { continue };
            let wb = w.window_at(fb / ctx.rate).unwrap_or(0).max(wa + 1).min(peaks.len());
            if wa >= peaks.len() {
                break;
            }
            let pk = peaks[wa..wb].iter().fold(0f32, |m, v| m.max(*v));
            let dbv = if pk > 1e-6 { 20.0 * pk.log10() } else { -120.0 };
            let level = ((dbv + 60.0) / 60.0).clamp(0.0, 1.0);
            let col = if pk >= 0.999 {
                RED
            } else if dbv > -3.0 {
                ORANGE
            } else {
                TEXT4
            };
            let h = (level * (lr.height() / 2.0 - 2.0)).max(0.5);
            let x = lr.left() + c as f32 * 2.0 + 1.0;
            p.line_segment([Pos2::new(x, lr.center().y - h), Pos2::new(x, lr.center().y + h)], Stroke::new(1.2, col));
        }
    }

    // Défauts : image sur la piste Image, audio sur la piste concernée.
    let mut hit_marker = false;
    for (i, e) in r.events.iter().enumerate() {
        if !shown(i) || e.start_frame < 0 || (e.end_frame as f64) < st.offset || (e.start_frame as f64) > st.offset + span {
            continue;
        }
        let (lane, lr) = match audio_rect(e) {
            Some(lr) => (1, lr),
            None => (0, lanes[0]),
        };
        // Un défaut ignoré reste visible, en gris.
        let c = if e.ignored { TEXT4 } else { crate::severity_style(e.severity).1 };
        let xa = fx(e.start_frame as f64).max(x0);
        let xb = fx((e.end_frame + 1) as f64).min(x1).max(xa + 3.0);
        let sel = selected == Some(i);
        let mr = if lane == 0 {
            let top = lr.top() + 3.0 + row_of[i] as f32 * row_h;
            let bottom = if rows == 1 { lr.bottom() - 7.0 } else { top + row_h - 3.0 };
            let top = if rows == 1 { lr.top() + 7.0 } else { top };
            Rect::from_min_max(Pos2::new(xa, top), Pos2::new(xb, bottom))
        } else {
            Rect::from_min_max(Pos2::new(xa, lr.top()), Pos2::new(xb, lr.bottom()))
        };
        if !e.occurrences.is_empty() {
            // Défaut regroupé : la plage en fond léger, chaque occurrence en plein.
            p.rect_filled(mr, CornerRadius::same(3), tint(c, if sel { 0.3 } else { 0.16 }));
            for &(a, b) in &e.occurrences {
                let oa = fx(a as f64).max(x0);
                let ob = fx((b + 1) as f64).min(x1).max(oa + 2.0);
                if ob > x0 && oa < x1 {
                    p.rect_filled(Rect::from_min_max(Pos2::new(oa, mr.top()), Pos2::new(ob, mr.bottom())), CornerRadius::same(2), if lane == 0 { c } else { tint(c, 0.5) });
                }
            }
        } else if lane == 0 {
            p.rect_filled(mr, CornerRadius::same(3), if sel { c } else { tint(c, 0.8) });
        } else {
            p.rect_filled(mr, CornerRadius::same(3), tint(c, if sel { 0.4 } else { 0.22 }));
        }
        if sel {
            p.rect_stroke(mr.expand(2.0), CornerRadius::same(4), Stroke::new(1.0, TEXT), egui::StrokeKind::Outside);
        }
        let mresp = ui.interact(mr.expand2(Vec2::new(2.0, 0.0)), ui.scope_id().with(("ev", i)), Sense::click());
        if mresp.clicked() {
            actions.push(Action::Select(i));
            hit_marker = true;
        }
        let tip = if e.tc_in == e.tc_out { format!("{}  {}", e.tc_in, e.label) } else { format!("{} → {}  {}", e.tc_in, e.tc_out, e.label) };
        mresp.on_hover_text(tip);
    }

    // Règle de TC : graduations adaptées à la largeur visible.
    let ry = y;
    let secs_visible = span / ctx.rate;
    let step_s = [1.0, 2.0, 5.0, 10.0, 30.0, 60.0, 120.0, 300.0, 600.0, 1800.0, 3600.0]
        .into_iter()
        .find(|s| secs_visible / s <= ((x1 - x0) / 110.0) as f64)
        .unwrap_or(3600.0);
    let step_f = (step_s * ctx.rate).round().max(1.0) as i64;
    let mut f = ((st.offset as i64) / step_f) * step_f;
    while (f as f64) <= st.offset + span {
        let x = fx(f as f64);
        if x >= x0 {
            p.line_segment([Pos2::new(x, ry), Pos2::new(x, ry + 5.0)], Stroke::new(1.0, TEXT4));
            p.text(Pos2::new(x + 3.0, ry + 1.0), Align2::LEFT_TOP, ctx.tc(f), mono(10.0), TEXT3);
        }
        f += step_f;
    }

    // Points IN et OUT : zone teintée et deux traits bleus.
    if marks.0.is_some() || marks.1.is_some() {
        let a = fx(marks.0.unwrap_or(0) as f64).clamp(x0, x1);
        let b = fx((marks.1.unwrap_or(total - 1) + 1) as f64).clamp(x0, x1);
        if b > a {
            p.rect_filled(Rect::from_min_max(Pos2::new(a, rect.top()), Pos2::new(b, ry)), CornerRadius::ZERO, tint(BLUE, 0.08));
        }
        for (m, name, x) in [(marks.0, "IN", a), (marks.1, "OUT", b)] {
            if m.is_some() && x > x0 && x < x1 {
                p.line_segment([Pos2::new(x, rect.top() - 2.0), Pos2::new(x, ry + 4.0)], Stroke::new(2.0, BLUE));
                let align = if name == "IN" { Align2::LEFT_BOTTOM } else { Align2::RIGHT_BOTTOM };
                let dx = if name == "IN" { 3.0 } else { -3.0 };
                p.text(Pos2::new(x + dx, rect.top() + 9.0), align, name, mono(9.0), BLUE);
            }
        }
    }

    // Hors zone d'analyse : assombri.
    if let Some((a, b)) = range {
        let (top, bottom) = (rect.top(), ry);
        let shade = egui::Color32::from_black_alpha(150);
        let xa = fx(a as f64).clamp(x0, x1);
        let xb = fx((b + 1) as f64).clamp(x0, x1);
        if xa > x0 {
            p.rect_filled(Rect::from_min_max(Pos2::new(x0, top), Pos2::new(xa, bottom)), CornerRadius::ZERO, shade);
        }
        if xb < x1 {
            p.rect_filled(Rect::from_min_max(Pos2::new(xb, top), Pos2::new(x1, bottom)), CornerRadius::ZERO, shade);
        }
    }

    // Tête de lecture.
    let xp = fx(playhead as f64);
    if xp >= x0 && xp <= x1 {
        p.line_segment([Pos2::new(xp, rect.top() - 2.0), Pos2::new(xp, ry + 4.0)], Stroke::new(1.5, TEXT));
        p.add(egui::Shape::convex_polygon(
            vec![Pos2::new(xp - 5.0, rect.top() - 5.0), Pos2::new(xp + 5.0, rect.top() - 5.0), Pos2::new(xp, rect.top() + 2.0)],
            TEXT,
            Stroke::NONE,
        ));
    }

    // Clic hors d'un repère : s'il tombe dans la durée d'un défaut, ce défaut est sélectionné
    // (la vue se place sur lui), sinon la tête de lecture va à l'endroit cliqué. Glisser déplace
    // toujours la tête de lecture.
    if !hit_marker && (resp.clicked() || resp.dragged()) {
        if let Some(pos) = resp.interact_pointer_pos() {
            if pos.x >= x0 {
                let frame = xf(pos.x).clamp(0, total - 1);
                let hit = if resp.clicked() { issue_at(r, visible, &lanes[0], &audio_rect, pos, frame) } else { None };
                actions.push(match hit {
                    Some(i) => Action::Select(i),
                    None if resp.dragged() => Action::Scrub(frame),
                    None => Action::Seek(frame),
                });
            }
        }
    }
    actions
}

/// Défaut dont la durée contient `frame`. Priorité à la piste sous le pointeur, puis à
/// n'importe quelle piste ; entre plusieurs candidats, le plus court (le plus précis).
fn issue_at(r: &FileReport, visible: &[bool], picture: &Rect, audio_rect: &dyn Fn(&inspecto_core::event::Event) -> Option<Rect>, pos: Pos2, frame: i64) -> Option<usize> {
    // Ligne (ou groupe de lignes) d'un défaut : sa piste audio et son canal, sinon la piste Image.
    let rect_of = |i: usize| audio_rect(&r.events[i]).unwrap_or(*picture);
    let inside = |l: Rect| pos.y >= l.top() && pos.y <= l.bottom();
    let covering: Vec<usize> = (0..r.events.len())
        .filter(|&i| {
            let e = &r.events[i];
            visible.get(i).copied().unwrap_or(true) && e.start_frame >= 0 && e.start_frame <= frame && frame <= e.end_frame
        })
        .collect();
    let shortest = |v: Vec<usize>| v.into_iter().min_by_key(|&i| r.events[i].end_frame - r.events[i].start_frame);
    let on_lane: Vec<usize> = covering.iter().copied().filter(|&i| inside(rect_of(i))).collect();
    if on_lane.is_empty() { shortest(covering) } else { shortest(on_lane) }
}
