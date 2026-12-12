//! Charte UI Noar (Ingesto 2.7.0) : couleurs, composants et icônes dessinées.
//!
//! Groupement par fond (page, carte, creux, flottant), jamais par trait ; couleurs d'état
//! réservées aux états ; accent réservé au logo.

use eframe::egui::{self, Color32, CornerRadius, FontFamily, FontId, Margin, Pos2, Rect, RichText, Sense, Shape, Stroke, Vec2};

pub const PAGE: Color32 = Color32::from_rgb(0x0a, 0x0b, 0x0e);
pub const CARD: Color32 = Color32::from_rgb(0x14, 0x16, 0x1c);
pub const INS: Color32 = Color32::from_rgb(0x0e, 0x10, 0x14);
pub const RAISE: Color32 = Color32::from_rgb(0x1b, 0x1d, 0x24);
pub const TEXT: Color32 = Color32::from_rgb(0xe8, 0xea, 0xf0);
pub const TEXT2: Color32 = Color32::from_rgb(0xae, 0xb3, 0xbd);
pub const TEXT3: Color32 = Color32::from_rgb(0x8b, 0x90, 0x9b);
pub const TEXT4: Color32 = Color32::from_rgb(0x6f, 0x75, 0x7f);
pub const GREEN: Color32 = Color32::from_rgb(0x35, 0xc9, 0x8b);
pub const RED: Color32 = Color32::from_rgb(0xf2, 0x55, 0x5a);
pub const BLUE: Color32 = Color32::from_rgb(0x4d, 0x90, 0xf0);
pub const ORANGE: Color32 = Color32::from_rgb(0xf2, 0xa0, 0x3d);
/// Couleur de l'appli (logo seul) : violet, et magenta de la marque pour le pic du logo.
pub const ACCENT: Color32 = Color32::from_rgb(0x59, 0x36, 0xd8);
pub const MAGENTA: Color32 = Color32::from_rgb(0xff, 0x00, 0x62);

pub fn tint(c: Color32, a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (a * 255.0) as u8)
}

pub fn mono(size: f32) -> FontId {
    FontId::new(size, FontFamily::Monospace)
}

pub fn logo_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("logo".into()))
}

/// Badge : 9 px gras, couleur pleine sur 15 % de la même couleur.
pub fn badge(ui: &mut egui::Ui, text: &str, c: Color32) -> egui::Response {
    // Taille fixe (texte + marges) : le badge ne s'étire jamais à la hauteur de sa ligne.
    let galley = ui.painter().layout_no_wrap(text.to_string(), FontId::proportional(9.0), c);
    let size = galley.size() + Vec2::new(12.0 + 0.5 * text.chars().count() as f32, 4.0);
    let (r, resp) = ui.allocate_exact_size(size, Sense::hover());
    let p = ui.painter();
    p.rect_filled(r, CornerRadius::same(4), tint(c, 0.15));
    // Gras et espacement simulés : la police d'interface n'a qu'une graisse.
    let mut x = r.left() + 6.0;
    for ch in text.chars() {
        let g = p.layout_no_wrap(ch.to_string(), FontId::proportional(9.0), c);
        let w = g.size().x;
        let y = r.center().y - g.size().y / 2.0;
        p.galley(Pos2::new(x, y), g.clone(), c);
        p.galley(Pos2::new(x + 0.35, y), g, c);
        x += w + 0.5;
    }
    resp
}

/// Étiquette de section : majuscules, 10 px gras.
pub fn section(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text.to_uppercase()).size(10.0).strong().color(TEXT3).extra_letter_spacing(1.4));
}

/// Carte qui occupe toute la hauteur restante.
pub fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    card_with_gap(ui, 8.0, add)
}

/// Carte qui remplit sa zone, moins `gap` en bas. Dans un panneau redimensionnable en hauteur
/// (la timeline), `gap` doit être nul : le panneau se cale sur la hauteur de son contenu, et une
/// carte plus courte que lui le ferait rétrécir à chaque image.
pub fn card_with_gap<R>(ui: &mut egui::Ui, gap: f32, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let h = ui.available_height() - 28.0 - gap;
    // La carte tient dans sa colonne : marges comprises, elle ne déborde pas sous la poignée de
    // redimensionnement de la colonne.
    let w = ui.available_width() - 28.0;
    egui::Frame::new()
        .fill(CARD)
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::same(14))
        .show(ui, |ui| {
            ui.set_width(w.max(60.0));
            ui.set_height(h.max(60.0));
            add(ui)
        })
        .inner
}

/// Ligne en creux (liste), cliquable. La ligne est déclarée cliquable avant son contenu :
/// les boutons posés dedans reçoivent leurs clics, la ligne reçoit les autres.
pub fn row(ui: &mut egui::Ui, selected: bool, add: impl FnOnce(&mut egui::Ui)) -> egui::Response {
    row_progress(ui, selected, None, add)
}

/// Ligne de liste dont le fond se remplit de gauche à droite avec l'avancement (0 à 1), en bleu
/// à 15 % sous le contenu, comme dans Presto et Ingesto.
pub fn row_progress(ui: &mut egui::Ui, selected: bool, progress: Option<f32>, add: impl FnOnce(&mut egui::Ui)) -> egui::Response {
    ui.scope_builder(egui::UiBuilder::new().sense(Sense::click()), |ui| {
        let frame = egui::Frame::new().fill(if selected { RAISE } else { INS }).corner_radius(CornerRadius::same(11)).inner_margin(Margin::symmetric(10, 7)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            // Place réservée sous le contenu pour le remplissage, tracé une fois la taille connue.
            let slot = ui.painter().add(egui::Shape::Noop);
            add(ui);
            slot
        });
        if let Some(p) = progress.map(|p| p.clamp(0.0, 1.0)).filter(|p| *p > 0.0) {
            let r = frame.response.rect;
            let fill = Rect::from_min_max(r.min, Pos2::new(r.left() + r.width() * p, r.bottom()));
            // Coins arrondis comme la ligne, sans dépasser la moitié de la largeur remplie.
            let left = (fill.width() / 2.0).min(11.0) as u8;
            let right = if p >= 0.99 { left } else { 0 };
            let radius = CornerRadius { nw: left, sw: left, ne: right, se: right };
            ui.painter().set(frame.inner, egui::Shape::rect_filled(fill, radius, Color32::from_rgba_unmultiplied(0x4d, 0x90, 0xf0, 38)));
        }
    })
    .response
}

/// Logo d'inspecto (viewBox 100) : loupe blanche, signal violet, pic magenta (l'anomalie).
pub fn app_icon(p: &egui::Painter, r: Rect) {
    let k = r.width() / 100.0;
    let at = |x: f32, y: f32| Pos2::new(r.left() + x * k, r.top() + y * k);
    p.circle_stroke(at(44.0, 44.0), 25.0 * k, Stroke::new(7.0 * k, TEXT));
    p.line_segment([at(63.0, 63.0), at(80.0, 80.0)], Stroke::new(9.0 * k, TEXT));
    p.circle_filled(at(80.0, 80.0), 4.5 * k, TEXT);
    let bar = |x: f32, y: f32, h: f32, w: f32, c: Color32| {
        p.rect_filled(Rect::from_min_size(at(x, y), Vec2::new(w * k, h * k)), CornerRadius::same((w * k / 2.0) as u8), c);
    };
    for (x, y, h) in [(29.0, 40.0, 8.0), (35.0, 34.0, 20.0), (41.0, 38.0, 12.0), (53.0, 37.0, 14.0), (59.0, 41.0, 6.0)] {
        bar(x, y, h, 3.5, ACCENT);
    }
    bar(47.0, 29.0, 30.0, 4.0, MAGENTA);
}

/// Icône d'un groupe de contrôles (Lucide : file, film, image, audio-waveform, git-compare),
/// tracée dans `r` (viewBox 24). Sert aux filtres et aux lignes de la liste des défauts.
pub fn group_icon(p: &egui::Painter, r: Rect, group: &str, c: Color32) {
    let k = r.width() / 24.0;
    let at = |x: f32, y: f32| Pos2::new(r.left() + x * k, r.top() + y * k);
    let st = Stroke::new(1.8 * k.max(0.6), c);
    let rr = |x: f32, y: f32, w: f32, h: f32| p.rect_stroke(Rect::from_min_size(at(x, y), Vec2::new(w * k, h * k)), CornerRadius::same((2.0 * k) as u8), st, egui::StrokeKind::Middle);
    match group {
        "File" => {
            p.add(Shape::closed_line(vec![at(6.0, 2.0), at(15.0, 2.0), at(20.0, 7.0), at(20.0, 22.0), at(6.0, 22.0)], st));
            p.add(Shape::line(vec![at(14.0, 2.0), at(14.0, 8.0), at(20.0, 8.0)], st));
        }
        "Motion" => {
            rr(3.0, 3.0, 18.0, 18.0);
            for x in [7.0, 17.0] {
                p.line_segment([at(x, 3.0), at(x, 21.0)], st);
            }
            p.line_segment([at(3.0, 12.0), at(21.0, 12.0)], st);
            for (x1, x2) in [(3.0, 7.0), (17.0, 21.0)] {
                p.line_segment([at(x1, 7.5), at(x2, 7.5)], st);
                p.line_segment([at(x1, 16.5), at(x2, 16.5)], st);
            }
        }
        "Picture" => {
            rr(3.0, 3.0, 18.0, 18.0);
            p.circle_stroke(at(9.0, 9.0), 2.0 * k, st);
            p.add(Shape::line(vec![at(21.0, 15.0), at(16.0, 10.0), at(6.0, 21.0)], st));
        }
        "Audio" => {
            p.add(Shape::line(
                vec![at(2.0, 13.0), at(4.0, 13.0), at(5.0, 6.0), at(7.0, 6.0), at(8.0, 19.0), at(10.0, 19.0), at(11.0, 4.0), at(13.0, 4.0), at(14.0, 17.0), at(16.0, 17.0), at(17.0, 9.0), at(19.0, 9.0), at(20.0, 13.0), at(22.0, 13.0)],
                st,
            ));
        }
        _ => {
            p.circle_stroke(at(18.0, 18.0), 3.0 * k, st);
            p.circle_stroke(at(6.0, 6.0), 3.0 * k, st);
            p.add(Shape::line(vec![at(13.0, 6.0), at(16.0, 6.0), at(18.0, 8.0), at(18.0, 15.0)], st));
            p.add(Shape::line(vec![at(11.0, 18.0), at(8.0, 18.0), at(6.0, 16.0), at(6.0, 9.0)], st));
        }
    }
}

/// État d'un interrupteur.
#[derive(Clone, Copy, PartialEq)]
pub enum SwitchState {
    Off,
    On,
}

/// Interrupteur de la charte (repris d'Ingesto) : allumé vert plein et pastille blanche,
/// éteint en creux avec pastille grise.
/// `big` : 32×19 (groupe), sinon 28×16. Renvoie vrai au clic.
pub fn switch(ui: &mut egui::Ui, state: SwitchState, big: bool, enabled: bool, tip: &str) -> bool {
    let (w, h, knob) = if big { (32.0, 19.0, 13.0) } else { (28.0, 16.0, 10.0) };
    let (r, resp) = ui.allocate_exact_size(Vec2::new(w, h), if enabled { Sense::click() } else { Sense::hover() });
    let p = ui.painter();
    let rad = CornerRadius::same((h / 2.0) as u8);
    let pad = (h - knob) / 2.0;
    let on = ui.ctx().animate_bool_with_time(resp.id, state == SwitchState::On, 0.15);
    if on > 0.0 {
        p.rect_filled(r, rad, tint(GREEN, on));
    }
    if on < 1.0 {
        p.rect_filled(r, rad, tint(INS, 1.0 - on));
        p.rect_stroke(r, rad, Stroke::new(1.0, tint(Color32::WHITE, 0.09 * (1.0 - on))), egui::StrokeKind::Inside);
    }
    let x0 = r.left() + pad + knob / 2.0;
    let x1 = r.right() - pad - knob / 2.0;
    let x = x0 + (x1 - x0) * on;
    let g = Color32::from_rgb(0x5c, 0x62, 0x70);
    let kc = Color32::from_rgb(
        (g.r() as f32 + (255.0 - g.r() as f32) * on) as u8,
        (g.g() as f32 + (255.0 - g.g() as f32) * on) as u8,
        (g.b() as f32 + (255.0 - g.b() as f32) * on) as u8,
    );
    p.circle_filled(Pos2::new(x, r.center().y), knob / 2.0, if enabled { kc } else { tint(kc, 0.5) });
    let clicked = resp.clicked();
    if !tip.is_empty() {
        resp.on_hover_text(tip);
    }
    clicked
}

/// Grand bouton d'action (charte d'Ingesto) : fond sombre teinté, contour et texte de la couleur
/// de l'état, en majuscules. `breathe` : lueur qui respire (au survol, ou en continu).
pub enum Breathe {
    OnHover,
    Always,
}

pub fn action_button(ui: &mut egui::Ui, text: &str, c: Color32, bg: Color32, width: f32, breathe: Breathe, enabled: bool) -> bool {
    let h = 42.0;
    let (r, resp) = ui.allocate_exact_size(Vec2::new(width, h), if enabled { Sense::click() } else { Sense::hover() });
    let p = ui.painter();
    let rad = CornerRadius::same(12);
    if !enabled {
        p.rect_filled(r, rad, RAISE);
        p.text(r.center(), egui::Align2::CENTER_CENTER, text.to_uppercase(), FontId::proportional(14.0), TEXT3);
        return false;
    }
    let glow = match breathe {
        Breathe::Always => true,
        Breathe::OnHover => resp.hovered(),
    };
    if glow {
        // Cycle de 1,9 s : lueur de 6 à 18 px, opacité de 32 à 72 %.
        let t = ui.input(|i| i.time);
        let k = (0.5 - 0.5 * (t * std::f64::consts::TAU / 1.9).cos()) as f32;
        let shadow = egui::Shadow { offset: [0, 0], blur: (6.0 + 12.0 * k) as u8, spread: (2.0 * k) as u8, color: tint(c, 0.32 + 0.40 * k) };
        p.add(shadow.as_shape(r, rad));
        ui.ctx().request_repaint();
    }
    p.rect_filled(r, rad, bg);
    p.rect_stroke(r, rad, Stroke::new(1.0, tint(c, 0.45)), egui::StrokeKind::Inside);
    let galley = ui.painter().layout_no_wrap(text.to_uppercase(), FontId::proportional(14.0), c);
    let pos = r.center() - galley.size() / 2.0;
    // Gras simulé par un léger double tracé (la police d'interface n'a qu'une graisse).
    ui.painter().galley(pos, galley.clone(), c);
    ui.painter().galley(pos + Vec2::new(0.4, 0.0), galley, c);
    let clicked = resp.clicked();
    if clicked {
        ui.ctx().request_repaint();
    }
    clicked
}

/// Bouton texte court de la barre de transport (IN, OUT, LOOP) ; `active` : teinte bleue.
pub fn text_button(ui: &mut egui::Ui, text: &str, tip: &str, size: Vec2, active: bool) -> bool {
    let (r, resp) = ui.allocate_exact_size(size, Sense::click());
    let p = ui.painter();
    let fill = if active { tint(BLUE, 0.18) } else if resp.hovered() { RAISE } else { INS };
    p.rect_filled(r, CornerRadius::same(8), fill);
    let c = if active { BLUE } else if resp.hovered() { TEXT } else { TEXT2 };
    p.text(r.center(), egui::Align2::CENTER_CENTER, text, FontId::proportional(11.0), c);
    let clicked = resp.clicked();
    resp.on_hover_text(tip);
    clicked
}

#[derive(Clone, Copy)]
pub enum Icon {
    PrevIssue,
    PrevFrame,
    Play,
    Pause,
    NextFrame,
    NextIssue,
    Sound,
    Muted,
    Folder,
    Remove,
    Loop,
    ZoomIn,
    ZoomOut,
    Info,
    Settings,
}

pub fn paint_icon(p: &egui::Painter, r: Rect, icon: Icon, c: Color32) {
    let m = r.center();
    let tri = |right: bool, x: f32| {
        let pts = if right {
            vec![Pos2::new(x - 4.0, m.y - 5.0), Pos2::new(x + 4.0, m.y), Pos2::new(x - 4.0, m.y + 5.0)]
        } else {
            vec![Pos2::new(x + 4.0, m.y - 5.0), Pos2::new(x + 4.0, m.y + 5.0), Pos2::new(x - 4.0, m.y)]
        };
        Shape::convex_polygon(pts, c, Stroke::NONE)
    };
    let bar = |x: f32| Shape::line_segment([Pos2::new(x, m.y - 5.0), Pos2::new(x, m.y + 5.0)], Stroke::new(1.8, c));
    let speaker = || {
        Shape::convex_polygon(
            vec![
                Pos2::new(m.x - 7.0, m.y - 2.5),
                Pos2::new(m.x - 4.0, m.y - 2.5),
                Pos2::new(m.x, m.y - 6.0),
                Pos2::new(m.x, m.y + 6.0),
                Pos2::new(m.x - 4.0, m.y + 2.5),
                Pos2::new(m.x - 7.0, m.y + 2.5),
            ],
            c,
            Stroke::NONE,
        )
    };
    match icon {
        Icon::PrevIssue => {
            p.add(bar(m.x - 5.0));
            p.add(tri(false, m.x + 1.0));
        }
        Icon::PrevFrame => {
            p.add(tri(false, m.x - 1.0));
            p.add(bar(m.x + 5.0));
        }
        Icon::Play => {
            p.add(tri(true, m.x + 1.0));
        }
        Icon::Pause => {
            p.add(Shape::line_segment([Pos2::new(m.x - 3.0, m.y - 5.0), Pos2::new(m.x - 3.0, m.y + 5.0)], Stroke::new(2.4, c)));
            p.add(Shape::line_segment([Pos2::new(m.x + 3.0, m.y - 5.0), Pos2::new(m.x + 3.0, m.y + 5.0)], Stroke::new(2.4, c)));
        }
        Icon::NextFrame => {
            p.add(bar(m.x - 5.0));
            p.add(tri(true, m.x + 1.0));
        }
        Icon::NextIssue => {
            p.add(tri(true, m.x - 1.0));
            p.add(bar(m.x + 5.0));
        }
        Icon::Sound => {
            p.add(speaker());
            p.add(Shape::line_segment([Pos2::new(m.x + 3.0, m.y - 3.0), Pos2::new(m.x + 3.0, m.y + 3.0)], Stroke::new(1.5, c)));
            p.add(Shape::line_segment([Pos2::new(m.x + 6.0, m.y - 5.0), Pos2::new(m.x + 6.0, m.y + 5.0)], Stroke::new(1.5, c)));
        }
        Icon::Muted => {
            p.add(speaker());
            p.add(Shape::line_segment([Pos2::new(m.x + 2.0, m.y - 3.0), Pos2::new(m.x + 7.0, m.y + 3.0)], Stroke::new(1.5, c)));
            p.add(Shape::line_segment([Pos2::new(m.x + 2.0, m.y + 3.0), Pos2::new(m.x + 7.0, m.y - 3.0)], Stroke::new(1.5, c)));
        }
        Icon::Folder => {
            let k = r.width() / 24.0;
            let at = |x: f32, y: f32| Pos2::new(r.left() + x * k, r.top() + y * k);
            p.add(Shape::closed_line(vec![at(3.0, 6.0), at(9.0, 6.0), at(11.0, 8.0), at(21.0, 8.0), at(21.0, 19.0), at(3.0, 19.0)], Stroke::new(1.8 * k, c)));
        }
        Icon::Info => {
            // Lucide « info » : cercle, point et trait.
            let k = r.width() / 24.0;
            let at = |x: f32, y: f32| Pos2::new(r.left() + x * k, r.top() + y * k);
            let st = Stroke::new(1.8 * k, c);
            p.circle_stroke(at(12.0, 12.0), 10.0 * k, st);
            p.line_segment([at(12.0, 16.0), at(12.0, 12.0)], st);
            p.circle_filled(at(12.0, 8.0), 1.2 * k, c);
        }
        Icon::Loop => {
            let k = r.width() / 24.0;
            let at = |x: f32, y: f32| Pos2::new(r.left() + x * k, r.top() + y * k);
            let st = Stroke::new(1.7 * k, c);
            p.add(Shape::line(vec![at(17.0, 2.0), at(21.0, 6.0), at(17.0, 10.0)], st));
            p.add(Shape::line(vec![at(3.0, 11.0), at(3.0, 9.0), at(5.0, 6.0), at(21.0, 6.0)], st));
            p.add(Shape::line(vec![at(7.0, 22.0), at(3.0, 18.0), at(7.0, 14.0)], st));
            p.add(Shape::line(vec![at(21.0, 13.0), at(21.0, 15.0), at(19.0, 18.0), at(3.0, 18.0)], st));
        }
        Icon::ZoomIn | Icon::ZoomOut => {
            let d = r.width() * 0.2;
            p.add(Shape::line_segment([m + Vec2::new(-d, 0.0), m + Vec2::new(d, 0.0)], Stroke::new(1.6, c)));
            if matches!(icon, Icon::ZoomIn) {
                p.add(Shape::line_segment([m + Vec2::new(0.0, -d), m + Vec2::new(0.0, d)], Stroke::new(1.6, c)));
            }
        }
        Icon::Settings => {
            // Roue dentée : couronne, huit dents, moyeu.
            let (ro, ri) = (r.width() * 0.30, r.width() * 0.12);
            p.circle_stroke(m, ro * 0.78, Stroke::new(1.5, c));
            p.circle_stroke(m, ri, Stroke::new(1.3, c));
            for k in 0..8 {
                let a = k as f32 * std::f32::consts::TAU / 8.0;
                let d = Vec2::new(a.cos(), a.sin());
                p.add(Shape::line_segment([m + d * ro * 0.78, m + d * ro * 1.18], Stroke::new(2.0, c)));
            }
        }
        Icon::Remove => {
            let d = r.width() * 0.2;
            p.add(Shape::line_segment([m + Vec2::new(-d, -d), m + Vec2::new(d, d)], Stroke::new(1.5, c)));
            p.add(Shape::line_segment([m + Vec2::new(-d, d), m + Vec2::new(d, -d)], Stroke::new(1.5, c)));
        }
    }
}

/// Bouton icône 28 px sur creux (ou sans fond si `bare`), libellé au survol uniquement.
pub fn icon_button(ui: &mut egui::Ui, icon: Icon, tip: &str, bare: bool, enabled: bool) -> bool {
    icon_button_sized(ui, icon, tip, if bare { 18.0 } else { 28.0 }, bare, enabled, false)
}

/// Bouton icône de taille donnée ; `strong` : fond flottant (bouton principal de la barre).
pub fn icon_button_sized(ui: &mut egui::Ui, icon: Icon, tip: &str, size: f32, bare: bool, enabled: bool, strong: bool) -> bool {
    let (r, resp) = ui.allocate_exact_size(Vec2::splat(size), if enabled { Sense::click() } else { Sense::hover() });
    let p = ui.painter();
    if !bare {
        let fill = if strong || (resp.hovered() && enabled) { RAISE } else { INS };
        p.rect_filled(r, CornerRadius::same(8), fill);
    }
    let c = if !enabled {
        TEXT4
    } else if resp.hovered() {
        TEXT
    } else if bare {
        TEXT3
    } else {
        TEXT2
    };
    paint_icon(p, r, icon, c);
    let clicked = resp.clicked();
    resp.on_hover_text(tip);
    clicked
}
