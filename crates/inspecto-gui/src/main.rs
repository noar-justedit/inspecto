//! inspecto : interface. Fichiers, profil et contrôles à cocher, analyse en arrière-plan,
//! résultats par fichier avec lecteur et timeline des défauts, enregistrement du rapport.

#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod checks;
mod draw;
mod filter;
mod i18n;
mod player;
mod timeline;
mod update;
mod viewer;

use draw::*;
use checks::{NamedProfile, ProfileSource};
use eframe::egui::{self, CornerRadius, FontFamily, FontId, Key, Margin, RichText, Sense, Stroke, Vec2};
use i18n::{t, Lang};
use inspecto_core::analyze::{self, FileReport, Verdict};
use inspecto_core::event::{Severity, TcCtx};
use inspecto_core::control::Control;
use inspecto_core::profile::{Profile, ProfileKind};
use inspecto_core::report;
use inspecto_core::tools::Tools;
use player::{Media, Player};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use timeline::{Action, TimelineState};

pub fn verdict_style(v: Verdict) -> (&'static str, egui::Color32) {
    match v {
        Verdict::Ok => ("OK", GREEN),
        Verdict::Check => ("CHECK", ORANGE),
        Verdict::Problem => ("PROBLEM", RED),
        Verdict::Failed => ("FAILED", RED),
    }
}

/// Libellé et couleur d'une sévérité : seul endroit où elle est fixée (liste, timeline, détail).
pub fn severity_style(s: Severity) -> (&'static str, egui::Color32) {
    match s {
        Severity::Info => ("INFO", BLUE),
        Severity::Warning => ("WARNING", ORANGE),
        Severity::Error => ("ERROR", RED),
    }
}

#[derive(Default)]
struct Shared {
    running: bool,
    current: usize,
    progress: f32,
    reports: Vec<Option<FileReport>>,
    status: String,
}

/// Ce qui est gardé d'un lancement à l'autre (en plus des tailles de colonnes et de fenêtre).
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Saved {
    profile: Option<Profile>,
    source: Option<ProfileSource>,
    custom_profiles: Vec<NamedProfile>,
    /// Défauts ignorés par fichier : chemin → clés des événements (`Event::key`).
    ignored: BTreeMap<String, BTreeSet<String>>,
    #[serde(default)]
    formats: Option<report::Formats>,
    /// Version dont l'avis de mise à jour a été fermé : il n'est plus proposé.
    #[serde(default)]
    update_dismissed: String,
}

pub struct App {
    lang: Lang,
    tools: Option<Tools>,
    files: Vec<PathBuf>,
    profile: Profile,
    /// Profil choisi en haut de la fenêtre (le profil courant peut s'en écarter).
    source: ProfileSource,
    custom_profiles: Vec<NamedProfile>,
    /// Nom en cours de saisie dans la fenêtre « Enregistrer comme profil ».
    profile_name: Option<String>,
    /// Groupes de contrôles repliés, et contrôle dont les réglages sont ouverts.
    collapsed: BTreeSet<&'static str>,
    open_settings: Option<&'static str>,
    ignored: BTreeMap<String, BTreeSet<String>>,
    reference: Option<PathBuf>,
    shared: Arc<Mutex<Shared>>,
    control: Arc<Control>,
    selected: Option<usize>,
    selected_event: Option<usize>,
    /// La liste des défauts doit défiler jusqu'à la sélection (posé par `select_event`).
    scroll_to_selected: bool,
    /// Défauts affichés (liste, timeline, ↑ ↓).
    filter: filter::IssueFilter,
    player: Option<Player>,
    timeline: TimelineState,
    view: viewer::View,
    /// Largeur de l'image « ajustée » dans l'aperçu (sert au bouton 1:1).
    preview_fit_w: f32,
    /// Hauteur des infos du média, mesurée à l'image précédente.
    media_h: f32,
    /// Formats du rapport, choisis dans la fenêtre « Enregistrer le rapport ».
    formats: report::Formats,
    report_dialog: bool,
    about: bool,
    update: Arc<Mutex<Option<update::Available>>>,
    update_dismissed: String,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> App {
        setup_style(&cc.egui_ctx);
        let tools = Tools::locate().ok();
        let lang = Lang::detect();
        let shared = Shared { status: if tools.is_none() { t(lang, "FFmpeg not found").into() } else { String::new() }, ..Default::default() };
        let saved: Saved = cc.storage.and_then(|s| s.get_string("inspecto")).and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default();
        let mut app = App {
            lang,
            tools,
            files: Vec::new(),
            profile: saved.profile.unwrap_or_else(|| Profile::new(ProfileKind::Rushes)),
            source: saved.source.unwrap_or(ProfileSource::Rushes),
            custom_profiles: saved.custom_profiles,
            profile_name: None,
            collapsed: BTreeSet::new(),
            open_settings: None,
            ignored: saved.ignored,
            reference: None,
            shared: Arc::new(Mutex::new(shared)),
            control: Arc::new(Control::new()),
            selected: None,
            selected_event: None,
            scroll_to_selected: false,
            filter: filter::IssueFilter::default(),
            player: None,
            timeline: TimelineState::default(),
            view: viewer::View::default(),
            preview_fit_w: 1.0,
            media_h: 130.0,
            formats: saved.formats.unwrap_or_default(),
            report_dialog: false,
            about: false,
            update: Arc::new(Mutex::new(None)),
            update_dismissed: saved.update_dismissed,
        };
        update::check(inspecto_core::VERSION, app.update.clone(), cc.egui_ctx.clone());
        if let ProfileSource::Custom(i) = app.source {
            if i >= app.custom_profiles.len() {
                app.source = ProfileSource::Rushes;
            }
        }
        // Fichiers passés en argument (glisser sur l'icône, ligne de commande).
        let args: Vec<PathBuf> = std::env::args().skip(1).map(PathBuf::from).collect();
        app.add(&args);
        app
    }

    fn add(&mut self, paths: &[PathBuf]) {
        for f in analyze::collect_media(paths) {
            if !self.files.contains(&f) {
                self.files.push(f);
            }
        }
        let mut s = self.shared.lock().unwrap();
        s.reports.resize(self.files.len(), None);
    }

    fn select_file(&mut self, i: Option<usize>) {
        if self.selected != i {
            self.selected = i;
            self.selected_event = None;
            self.player = None;
            self.timeline = TimelineState::default();
            self.view = viewer::View::default();
        }
    }

    fn start(&mut self, ctx: &egui::Context) {
        let Some(tools) = self.tools.clone() else { return };
        self.player = None;
        let files = self.files.clone();
        let profile = self.profile.clone();
        let reference = self.reference.clone();
        let shared = self.shared.clone();
        let control = self.control.clone();
        control.reset();
        let ignored = self.ignored.clone();
        {
            let mut s = shared.lock().unwrap();
            s.running = true;
            s.reports = vec![None; files.len()];
            s.status.clear();
        }
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let mut done = Vec::new();
            for (i, f) in files.iter().enumerate() {
                if control.cancelled() {
                    break;
                }
                {
                    let mut s = shared.lock().unwrap();
                    s.current = i;
                    s.progress = 0.0;
                }
                let sh = shared.clone();
                let c2 = ctx.clone();
                let progress = move |p: f32| {
                    sh.lock().unwrap().progress = p;
                    c2.request_repaint();
                };
                let mut r = analyze::analyze_file(&tools, f, &profile, reference.as_deref(), &progress, &control);
                if control.cancelled() {
                    break;
                }
                if let Some(keys) = ignored.get(&r.path) {
                    r.apply_ignored(keys);
                }
                shared.lock().unwrap().reports[i] = Some(r.clone());
                done.push((i, r));
                ctx.request_repaint();
            }
            // Contrôles sur le lot (doublons de TC, prises plus molles).
            let mut reports: Vec<FileReport> = done.iter().map(|(_, r)| r.clone()).collect();
            analyze::batch_checks(&mut reports, &profile);
            let mut s = shared.lock().unwrap();
            for ((i, _), mut r) in done.iter().zip(reports) {
                // Les contrôles sur le lot renumérotent : on réapplique les défauts ignorés.
                if let Some(keys) = ignored.get(&r.path) {
                    r.apply_ignored(keys);
                }
                s.reports[*i] = Some(r);
            }
            s.running = false;
            ctx.request_repaint();
        });
    }

    fn save_report(&mut self, ctx: &egui::Context) {
        let Some(tools) = self.tools.clone() else { return };
        let Some(dir) = rfd::FileDialog::new().pick_folder() else { return };
        let shared = self.shared.clone();
        let ctx = ctx.clone();
        let lang = self.lang;
        let formats = self.formats;
        {
            let mut s = shared.lock().unwrap();
            s.running = true;
            s.status = t(lang, "Preparing thumbnails").into();
        }
        std::thread::spawn(move || {
            let mut reports: Vec<FileReport> = shared.lock().unwrap().reports.iter().flatten().cloned().collect();
            for r in reports.iter_mut() {
                report::add_thumbnails(&tools, r);
            }
            let res = report::write_all(&reports, &dir, "inspecto_report", formats);
            let mut s = shared.lock().unwrap();
            s.running = false;
            match res {
                Ok(paths) => {
                    s.status = format!("{} : {}", t(lang, "Report saved"), dir.display());
                    // Ouvre le rapport lisible (HTML, sinon PDF), ou le dossier.
                    let readable = paths.iter().find(|p| p.extension().is_some_and(|e| e == "html" || e == "pdf"));
                    match readable {
                        Some(p) => open_path(p),
                        None => open_path(&dir),
                    }
                }
                Err(e) => s.status = e.to_string(),
            }
            ctx.request_repaint();
        });
    }

    /// Rapport du fichier sélectionné.
    fn current_report(&self) -> Option<FileReport> {
        let i = self.selected?;
        self.shared.lock().unwrap().reports.get(i).cloned().flatten()
    }

    /// Crée le lecteur du fichier sélectionné quand son rapport est disponible.
    fn ensure_player(&mut self, ctx: &egui::Context, r: &FileReport) {
        let Some(tools) = self.tools.clone() else { return };
        let Some(m) = &r.media else { return };
        let Some(v) = m.main_video() else { return };
        if self.player.as_ref().map(|p| p.media.path.as_path() != Path::new(&r.path)).unwrap_or(true) {
            let frames = (r.decoded_frames as i64).max(v.nb_frames.unwrap_or(0) as i64).max((m.duration_s * v.frame_rate).round() as i64);
            let media = Media {
                path: PathBuf::from(&r.path),
                fps: if v.frame_rate > 0.0 { v.frame_rate } else { 25.0 },
                frames: frames.max(1),
                width: v.width,
                height: v.height,
                audio_tracks: m.audio.len(),
            };
            self.player = Some(Player::new(tools, media, ctx.clone()));
        }
    }

    /// Défauts positionnés, dans l'ordre du fichier : (index, première image).
    /// Défauts visibles placés dans le temps, triés par image de début.
    fn positioned(&self, r: &FileReport) -> Vec<(usize, i64)> {
        let mut v: Vec<(usize, i64)> = r
            .events
            .iter()
            .enumerate()
            .filter(|(_, e)| e.start_frame >= 0 && self.filter.visible(e))
            .map(|(i, e)| (i, e.start_frame))
            .collect();
        v.sort_by_key(|x| x.1);
        v
    }

    fn select_event(&mut self, r: &FileReport, i: usize) {
        self.selected_event = Some(i);
        self.scroll_to_selected = true;
        if let (Some(p), Some(e)) = (self.player.as_mut(), r.events.get(i)) {
            if e.start_frame >= 0 {
                p.seek(e.start_frame);
            }
        }
    }

    /// Ignore un défaut (faux positif) ou le rétablit ; retenu pour ce fichier.
    fn toggle_ignored(&mut self, i: usize) {
        let Some(f) = self.selected else { return };
        let mut s = self.shared.lock().unwrap();
        let Some(Some(r)) = s.reports.get_mut(f) else { return };
        let Some(e) = r.events.get(i) else { return };
        let keys = self.ignored.entry(r.path.clone()).or_default();
        let k = e.key();
        if !keys.remove(&k) {
            keys.insert(k);
        }
        let keys = keys.clone();
        r.apply_ignored(&keys);
        if self.ignored.get(&r.path).is_some_and(|k| k.is_empty()) {
            self.ignored.remove(&r.path);
        }
    }

    fn jump_issue(&mut self, r: &FileReport, forward: bool) {
        let Some(p) = &self.player else { return };
        let here = p.frame;
        let list = self.positioned(r);
        let target = if forward { list.iter().find(|(_, f)| *f > here) } else { list.iter().rev().find(|(_, f)| *f < here) };
        if let Some(&(i, _)) = target {
            self.select_event(r, i);
        }
    }

    fn shortcuts(&mut self, ctx: &egui::Context, r: &FileReport) {
        // Seule une saisie de texte garde le clavier. Les touches sont consommées ici, avant les
        // boutons : Espace ne déclenche pas en plus le bouton qui a le focus.
        if self.player.is_none() || ctx.text_edit_focused() {
            return;
        }
        let none = egui::Modifiers::NONE;
        let keys = [Key::Space, Key::ArrowLeft, Key::ArrowRight, Key::ArrowUp, Key::ArrowDown, Key::M, Key::J, Key::K, Key::L, Key::I, Key::O];
        let hit: Vec<bool> = ctx.input_mut(|i| keys.iter().map(|k| i.consume_key(none, *k)).collect());
        let [space, left, right, up, down, m, j, k, l, key_i, key_o] = hit[..] else { return };
        if up {
            self.jump_issue(r, false);
        }
        if down {
            self.jump_issue(r, true);
        }
        let p = self.player.as_mut().unwrap();
        if space {
            p.toggle();
        }
        if left {
            p.step(-1);
        }
        if right {
            p.step(1);
        }
        if m {
            p.toggle_mute();
        }
        // J K L comme dans les logiciels de montage.
        if j {
            p.shuttle(false);
        }
        if k {
            p.pause();
        }
        if l {
            p.shuttle(true);
        }
        if key_i {
            p.set_in();
        }
        if key_o {
            p.set_out();
        }
    }
}

fn open_path(p: &Path) {
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(p).spawn();
    #[cfg(target_os = "windows")]
    let _ = inspecto_core::tools::command("cmd").args(["/C", "start", ""]).arg(p).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(p).spawn();
}

/// Ouvre le dossier du fichier, fichier sélectionné.
fn reveal(p: &Path) {
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg("-R").arg(p).spawn();
    #[cfg(target_os = "windows")]
    {
        let mut arg = std::ffi::OsString::from("/select,");
        arg.push(p.as_os_str());
        let _ = std::process::Command::new("explorer").arg(arg).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    if let Some(d) = p.parent() {
        let _ = std::process::Command::new("xdg-open").arg(d).spawn();
    }
}

fn reveal_label(lang: Lang) -> &'static str {
    if cfg!(target_os = "windows") {
        t(lang, "Show in Explorer")
    } else {
        t(lang, "Reveal in Finder")
    }
}

fn setup_style(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    // Logo : Poppins (embarquée). Interface : polices système de la charte si présentes.
    fonts.font_data.insert("poppins".into(), Arc::new(egui::FontData::from_static(include_bytes!("../../../assets/fonts/Poppins-SemiBold.ttf"))));
    fonts.families.insert(FontFamily::Name("logo".into()), vec!["poppins".into()]);
    let candidates = [
        ("ui", FontFamily::Proportional, ["/System/Library/Fonts/SFNS.ttf", "C:\\Windows\\Fonts\\SegUIVar.ttf", "C:\\Windows\\Fonts\\segoeui.ttf"]),
        ("mono", FontFamily::Monospace, ["/System/Library/Fonts/SFNSMono.ttf", "C:\\Windows\\Fonts\\CascadiaMono.ttf", "C:\\Windows\\Fonts\\consola.ttf"]),
    ];
    for (name, family, paths) in candidates {
        if let Some(bytes) = paths.iter().find_map(|p| std::fs::read(p).ok()) {
            fonts.font_data.insert(name.into(), Arc::new(egui::FontData::from_owned(bytes)));
            fonts.families.entry(family).or_default().insert(0, name.into());
        }
    }
    ctx.set_fonts(fonts);
    ctx.set_theme(egui::Theme::Dark);
    ctx.global_style_mut(|s| {
        s.spacing.item_spacing = Vec2::new(8.0, 6.0);
        // Barres de défilement fines qui prennent leur propre place : posées par-dessus le contenu,
        // elles capteraient les clics des éléments du bord droit (flèches des réglages).
        s.spacing.scroll = egui::style::ScrollStyle::solid();
        s.spacing.scroll.bar_width = 6.0;
        s.spacing.scroll.bar_inner_margin = 6.0;
        s.spacing.button_padding = Vec2::new(10.0, 5.0);
        let v = &mut s.visuals;
        v.panel_fill = PAGE;
        v.window_fill = RAISE;
        v.window_stroke = Stroke::NONE;
        v.extreme_bg_color = INS;
        v.faint_bg_color = INS;
        v.override_text_color = Some(TEXT);
        v.hyperlink_color = BLUE;
        v.selection.bg_fill = tint(BLUE, 0.35);
        // Focus d'un champ : liseré intérieur blanc à 18 % (charte).
        v.selection.stroke = Stroke::new(1.0, tint(egui::Color32::WHITE, 0.18));
        for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
            w.corner_radius = CornerRadius::same(8);
            w.bg_stroke = Stroke::NONE;
        }
        v.widgets.inactive.bg_fill = INS;
        v.widgets.inactive.weak_bg_fill = INS;
        v.widgets.hovered.bg_fill = RAISE;
        v.widgets.hovered.weak_bg_fill = RAISE;
        v.widgets.active.bg_fill = RAISE;
        v.widgets.active.weak_bg_fill = RAISE;
        // Pas de trait de séparation entre colonnes : la poignée n'apparaît qu'au survol.
        v.widgets.noninteractive.bg_stroke = Stroke::NONE;
        s.text_styles.insert(egui::TextStyle::Body, FontId::proportional(12.5));
        s.text_styles.insert(egui::TextStyle::Button, FontId::proportional(12.5));
        s.text_styles.insert(egui::TextStyle::Small, FontId::proportional(11.5));
    });
}

impl eframe::App for App {
    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        let saved = Saved {
            profile: Some(self.profile.clone()),
            source: Some(self.source),
            custom_profiles: self.custom_profiles.clone(),
            ignored: self.ignored.clone(),
            formats: Some(self.formats),
            update_dismissed: self.update_dismissed.clone(),
        };
        if let Ok(j) = serde_json::to_string(&saved) {
            storage.set_string("inspecto", j);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let running = self.shared.lock().unwrap().running;

        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        if !dropped.is_empty() && !running {
            self.add(&dropped);
        }

        let report = self.current_report();
        if let Some(r) = &report {
            self.ensure_player(&ctx, r);
            self.shortcuts(&ctx, r);
        }
        if let Some(p) = self.player.as_mut() {
            p.update(&ctx);
        }

        egui::Panel::top("top").frame(egui::Frame::new().fill(PAGE).inner_margin(Margin::symmetric(16, 12))).show(ui, |ui| {
            self.top_bar(ui);
        });

        egui::Panel::bottom("footer").frame(egui::Frame::new().fill(PAGE).inner_margin(Margin::symmetric(16, 6))).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(inspecto_core::VERSION).font(mono(11.0)).color(TEXT4));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if icon_button(ui, Icon::Info, t(self.lang, "About inspecto"), true, true) {
                        self.about = true;
                    }
                });
            });
        });

        if let (Some(r), true) = (&report, self.player.is_some()) {
            egui::Panel::bottom("timeline")
                .default_size(220.0)
                .min_size(150.0)
                .max_size(600.0)
                .resizable(true)
                .frame(egui::Frame::new().fill(PAGE).inner_margin(Margin { left: 16, right: 16, top: 0, bottom: 4 }))
                .show(ui, |ui| {
                    self.timeline_panel(ui, r);
                });
        }

        egui::Panel::left("files")
            .default_size(240.0)
            .min_size(200.0)
            .max_size(600.0)
            .resizable(true)
            .frame(egui::Frame::new().fill(PAGE).inner_margin(Margin { left: 16, right: 6, top: 4, bottom: 12 }))
            .show(ui, |ui| {
                self.files_panel(ui, &ctx, running);
            });
        egui::Panel::left("checks")
            .default_size(340.0)
            .min_size(250.0)
            .max_size(560.0)
            .resizable(true)
            .frame(egui::Frame::new().fill(PAGE).inner_margin(Margin { left: 6, right: 6, top: 4, bottom: 12 }))
            .show(ui, |ui| {
                self.checks_panel(ui, running);
            });
        self.report_window(&ctx);
        self.about_window(&ctx);
        self.update_window(&ctx);

        egui::CentralPanel::no_frame().frame(egui::Frame::new().fill(PAGE).inner_margin(Margin { left: 6, right: 16, top: 4, bottom: 12 })).show(ui, |ui| {
            self.results_panel(ui, report.as_ref());
        });
    }
}

impl App {
    /// Fenêtre « Enregistrer le rapport » : un interrupteur par format, puis le choix du dossier.
    fn report_window(&mut self, ctx: &egui::Context) {
        if !self.report_dialog {
            return;
        }
        let lang = self.lang;
        let mut close = false;
        let mut save = false;
        egui::Modal::new(egui::Id::NULL.with("report_formats"))
            .frame(egui::Frame::new().fill(RAISE).corner_radius(CornerRadius::same(14)).inner_margin(Margin::same(16)))
            .show(ctx, |ui| {
                ui.set_width(340.0);
                ui.label(RichText::new(t(lang, "Save report")).size(16.0).strong());
                ui.add_space(10.0);
                let f = &mut self.formats;
                for (on, name, desc) in [
                    (&mut f.html, "HTML", t(lang, "Readable report with thumbnails")),
                    (&mut f.pdf, "PDF", t(lang, "To print or send")),
                    (&mut f.csv, "CSV", t(lang, "For a spreadsheet")),
                    (&mut f.json, "JSON", t(lang, "Full data, for scripts")),
                ] {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 9.0;
                        if switch(ui, if *on { SwitchState::On } else { SwitchState::Off }, false, true, "") {
                            *on = !*on;
                        }
                        ui.add_sized([40.0, 18.0], egui::Label::new(RichText::new(name).font(mono(12.0)).color(if *on { TEXT } else { TEXT3 })));
                        ui.label(RichText::new(desc).size(11.5).color(TEXT3));
                    });
                    ui.add_space(2.0);
                }
                ui.add_space(10.0);
                let any = f.html || f.pdf || f.csv || f.json;
                ui.horizontal(|ui| {
                    if ui.add_enabled(any, egui::Button::new(RichText::new(t(lang, "Choose folder…")).color(GREEN)).fill(tint(GREEN, 0.15))).clicked() {
                        save = true;
                    }
                    if ui.button(t(lang, "Cancel")).clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                        close = true;
                    }
                });
            });
        if save {
            self.report_dialog = false;
            self.save_report(ctx);
        } else if close {
            self.report_dialog = false;
        }
    }

    /// Avis de nouvelle version (comme Ingesto) : Télécharger ou Annuler ; une version refusée
    /// n'est plus proposée.
    fn update_window(&mut self, ctx: &egui::Context) {
        let Some(a) = self.update.lock().unwrap().clone() else { return };
        if a.version == self.update_dismissed {
            return;
        }
        let lang = self.lang;
        let mut done = false;
        egui::Modal::new(egui::Id::NULL.with("update"))
            .frame(egui::Frame::new().fill(RAISE).corner_radius(CornerRadius::same(14)).inner_margin(Margin::same(18)))
            .show(ctx, |ui| {
                ui.set_width(340.0);
                ui.label(RichText::new(t(lang, "New version available")).size(16.0).strong());
                ui.add_space(6.0);
                let text = if lang == Lang::Fr {
                    format!("inspecto v{} est disponible. Vous avez la v{}.", a.version, inspecto_core::VERSION)
                } else {
                    format!("inspecto v{} is available. You're on v{}.", a.version, inspecto_core::VERSION)
                };
                ui.label(RichText::new(text).color(TEXT2));
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui.add(egui::Button::new(RichText::new(t(lang, "Download")).color(GREEN)).fill(tint(GREEN, 0.15))).clicked() {
                        ctx.open_url(egui::OpenUrl::new_tab(&a.url));
                        done = true;
                    }
                    if ui.button(t(lang, "Cancel")).clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                        done = true;
                    }
                });
            });
        if done {
            self.update_dismissed = a.version;
        }
    }

    /// Fenêtre « À propos », ouverte par le bouton (i) du pied de fenêtre.
    fn about_window(&mut self, ctx: &egui::Context) {
        if !self.about {
            return;
        }
        let lang = self.lang;
        let mut close = false;
        egui::Modal::new(egui::Id::NULL.with("about"))
            .frame(egui::Frame::new().fill(RAISE).corner_radius(CornerRadius::same(14)).inner_margin(Margin::same(20)))
            .show(ctx, |ui| {
                ui.set_width(380.0);
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(40.0), Sense::hover());
                    app_icon(ui.painter(), r);
                    ui.label(RichText::new("inspecto").font(logo_font(28.0)).color(TEXT));
                    ui.label(RichText::new(inspecto_core::VERSION).font(mono(12.0)).color(TEXT3));
                });
                ui.add_space(8.0);
                ui.label(RichText::new(t(lang, "Automatic picture and sound QC: it watches your files and tells you where to look.")).color(TEXT2));
                ui.add_space(10.0);
                let line = |ui: &mut egui::Ui, k: &str, v: &str| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(k).size(11.5).color(TEXT4));
                        ui.label(RichText::new(v).size(11.5).color(TEXT2));
                    });
                };
                line(ui, t(lang, "Idea"), "Manuel López (DigitalFrozen)");
                line(ui, t(lang, "Made by"), "Noar · just edit");
                line(ui, t(lang, "Licence"), "MIT");
                line(ui, "FFmpeg", t(lang, "LGPL 2.1, separate programme next to the app"));
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui.button("GitHub").on_hover_text("github.com/noar-justedit/inspecto").clicked() {
                        ctx.open_url(egui::OpenUrl::new_tab("https://github.com/noar-justedit/inspecto"));
                    }
                    if ui.button("just-edit.fr").clicked() {
                        ctx.open_url(egui::OpenUrl::new_tab("https://www.just-edit.fr"));
                    }
                    if ui.button(t(lang, "Licences")).on_hover_text(t(lang, "Third-party licences")).clicked() {
                        ctx.open_url(egui::OpenUrl::new_tab("https://github.com/noar-justedit/inspecto/blob/main/THIRD_PARTY_NOTICES.md"));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(t(lang, "Close")).clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                            close = true;
                        }
                    });
                });
            });
        if close {
            self.about = false;
        }
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::hover());
            app_icon(ui.painter(), r);
            ui.label(RichText::new("inspecto").font(logo_font(24.0)).color(TEXT));
        });
    }

    /// Choix du profil, au-dessus du bouton d'analyse : grand sélecteur segmenté (Rushes, Master,
    /// puis les profils personnels), badge MODIFIÉ quand le profil courant s'en écarte.
    fn profile_selector(&mut self, ui: &mut egui::Ui, running: bool) {
        let lang = self.lang;
        let mut choose: Option<ProfileSource> = None;
        let mut delete: Option<usize> = None;
        let items: Vec<(ProfileSource, String, &str)> = [
            (ProfileSource::Rushes, t(lang, "Rushes").to_string(), t(lang, "Proxies and camera files: should this shot be reshot?")),
            (ProfileSource::Master, t(lang, "Master").to_string(), t(lang, "Delivery files: is this file deliverable?")),
        ]
        .into_iter()
        .chain(self.custom_profiles.iter().enumerate().map(|(i, p)| (ProfileSource::Custom(i), p.name.clone(), t(lang, "Your profile (right-click to delete)"))))
        .collect();
        // Deux crans par ligne : Rushes et Master sur la première, les profils personnels dessous.
        let w = ui.available_width();
        for line in items.chunks(2) {
            egui::Frame::new().fill(INS).corner_radius(CornerRadius::same(11)).inner_margin(Margin::same(3)).show(ui, |ui| {
                ui.set_width(w - 6.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    let seg = ((w - 6.0 - 3.0) / 2.0).floor();
                    for (src, name, tip) in line {
                        let on = self.source == *src;
                        let sense = if running { Sense::hover() } else { Sense::click() };
                        let (r, resp) = ui.allocate_exact_size(Vec2::new(seg, 34.0), sense);
                        let p = ui.painter();
                        if on {
                            p.rect_filled(r, CornerRadius::same(8), RAISE);
                        } else if resp.hovered() && !running {
                            p.rect_filled(r, CornerRadius::same(8), tint(TEXT, 0.04));
                        }
                        let c = if on { TEXT } else { TEXT3 };
                        let font = egui::FontId::proportional(14.0);
                        let label = name.to_uppercase();
                        let g = p.layout_no_wrap(label, font, c);
                        let pos = r.center() - g.size() / 2.0;
                        p.galley(pos, g.clone(), c);
                        if on {
                            p.galley(pos + Vec2::new(0.4, 0.0), g, c);
                        }
                        let resp = resp.on_hover_text(*tip);
                        if resp.clicked() {
                            choose = Some(*src);
                        }
                        if let ProfileSource::Custom(i) = src {
                            resp.context_menu(|ui| {
                                if ui.button(t(lang, "Delete profile")).clicked() {
                                    delete = Some(*i);
                                    ui.close();
                                }
                            });
                        }
                    }
                });
            });
            ui.add_space(4.0);
        }
        if let Some(src) = choose {
            self.source = src;
            self.profile = self.base_profile();
        }
        if let Some(i) = delete {
            self.custom_profiles.remove(i);
            self.source = match self.source {
                ProfileSource::Custom(j) if j == i => ProfileSource::Rushes,
                ProfileSource::Custom(j) if j > i => ProfileSource::Custom(j - 1),
                s => s,
            };
        }
    }

    fn files_panel(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, running: bool) {
        let lang = self.lang;
        card(ui, |ui| {
            section(ui, t(lang, "Files"));
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.add_enabled(!running, egui::Button::new(t(lang, "Add files"))).clicked() {
                    if let Some(v) = rfd::FileDialog::new().pick_files() {
                        self.add(&v);
                    }
                }
                if ui.add_enabled(!running, egui::Button::new(t(lang, "Add folder"))).clicked() {
                    if let Some(d) = rfd::FileDialog::new().pick_folder() {
                        self.add(&[d]);
                    }
                }
                if ui.add_enabled(!running && !self.files.is_empty(), egui::Button::new(t(lang, "Clear"))).clicked() {
                    self.files.clear();
                    self.shared.lock().unwrap().reports.clear();
                    self.select_file(None);
                }
            });
            ui.add_space(6.0);
            let s = self.shared.lock().unwrap();
            let (cur, prog, reports) = (s.current, s.progress, s.reports.clone());
            drop(s);
            // Place laissée en bas : état, profil, analyse, rapport.
            let list_h = ui.available_height() - 200.0 - 41.0 * (2 + self.custom_profiles.len()).div_ceil(2) as f32;
            let mut remove = None;
            let mut clicked = None;
            egui::ScrollArea::vertical().max_height(list_h.max(80.0)).show(ui, |ui| {
                if self.files.is_empty() {
                    row(ui, false, |ui| {
                        ui.add_space(24.0);
                        ui.vertical_centered(|ui| ui.label(RichText::new(t(lang, "Drop files or folders here")).color(TEXT3)));
                        ui.add_space(24.0);
                    });
                }
                for (i, f) in self.files.iter().enumerate() {
                    let name = f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                    let resp = row(ui, self.selected == Some(i), |ui| {
                        ui.horizontal(|ui| {
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if icon_button(ui, Icon::Folder, reveal_label(lang), true, true) {
                                    reveal(f);
                                }
                                match reports.get(i).and_then(|r| r.as_ref()) {
                                    Some(r) => {
                                        let (l, c) = verdict_style(r.verdict);
                                        badge(ui, l, c);
                                    }
                                    None if running && i == cur => {
                                        ui.label(RichText::new(format!("{:.0} %", prog * 100.0)).font(mono(11.0)).color(BLUE));
                                    }
                                    None if !running => {
                                        if icon_button(ui, Icon::Remove, t(lang, "Remove"), true, true) {
                                            remove = Some(i);
                                        }
                                    }
                                    None => {}
                                }
                                ui.add_space(4.0);
                                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                    ui.add(egui::Label::new(RichText::new(&name).font(mono(11.5)).color(TEXT)).truncate()).on_hover_text(f.display().to_string());
                                });
                            });
                        });
                    });
                    if resp.interact(Sense::click()).clicked() {
                        clicked = Some(i);
                    }
                    ui.add_space(4.0);
                }
            });
            if let Some(i) = clicked {
                self.select_file(Some(i));
            }
            if let Some(i) = remove {
                self.files.remove(i);
                let mut s = self.shared.lock().unwrap();
                if i < s.reports.len() {
                    s.reports.remove(i);
                }
                drop(s);
                self.select_file(None);
            }

            if self.profile.on("compare") {
                ui.add_space(8.0);
                section(ui, t(lang, "Reference"));
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let label = self.reference.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| t(lang, "No source file").into());
                    ui.label(RichText::new(label).font(mono(11.5)).color(TEXT2)).on_hover_text(t(lang, "Source file used by the comparison check"));
                    if ui.add_enabled(!running, egui::Button::new(t(lang, "Choose source"))).clicked() {
                        self.reference = rfd::FileDialog::new().pick_file();
                    }
                });
            }

            ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                let has_reports = self.shared.lock().unwrap().reports.iter().any(|r| r.is_some());
                if has_reports && !running {
                    if ui.add_sized([ui.available_width(), 30.0], egui::Button::new(t(lang, "Save report")).fill(RAISE)).clicked() {
                        self.report_dialog = true;
                    }
                    ui.add_space(6.0);
                }
                self.analyze_buttons(ui, ctx, running);
                ui.add_space(8.0);
                // De bas en haut : sélecteur de profil, puis son titre et l'état de l'analyse.
                ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                    let h = 22.0 + 41.0 * (2 + self.custom_profiles.len()).div_ceil(2) as f32 + 20.0;
                    ui.add_space((ui.available_height() - h).max(0.0));
                    let st = self.shared.lock().unwrap().status.clone();
                    ui.add(egui::Label::new(RichText::new(st).size(11.5).color(TEXT3)).truncate());
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        section(ui, t(lang, "Profile"));
                        if self.profile != self.base_profile() {
                            badge(ui, &t(lang, "modified").to_uppercase(), ORANGE).on_hover_text(t(lang, "Checks or settings differ from the profile"));
                        }
                    });
                    ui.add_space(4.0);
                    self.profile_selector(ui, running);
                });
            });
        });
    }

    /// Bouton d'analyse (vert, respire au survol). Pendant l'analyse : Pause ou Reprendre
    /// (orange / vert) et Stop (rouge, respire), comme dans Ingesto.
    fn analyze_buttons(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, running: bool) {
        let lang = self.lang;
        let w = ui.available_width();
        let green_bg = egui::Color32::from_rgb(0x0f, 0x2c, 0x1d);
        if running {
            let paused = self.control.paused();
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let half = (w - 6.0) / 2.0;
                let (text, c, bg) = if paused {
                    (t(lang, "Resume"), GREEN, green_bg)
                } else {
                    (t(lang, "Pause"), ORANGE, egui::Color32::from_rgb(0x2b, 0x24, 0x10))
                };
                if action_button(ui, text, c, bg, half, Breathe::OnHover, true) {
                    self.control.set_paused(!paused);
                    self.shared.lock().unwrap().status = if paused { String::new() } else { t(lang, "Analysis paused").into() };
                }
                if action_button(ui, t(lang, "Stop"), RED, egui::Color32::from_rgb(0x34, 0x18, 0x19), half, Breathe::Always, true) {
                    self.control.cancel();
                    self.shared.lock().unwrap().status.clear();
                }
            });
        } else {
            let n = self.files.len();
            let text = if lang == Lang::Fr {
                format!("Analyser {} fichier{}", n, if n > 1 { "s" } else { "" })
            } else {
                format!("Analyze {} file{}", n, if n > 1 { "s" } else { "" })
            };
            let ok = n > 0 && self.tools.is_some();
            if action_button(ui, &text, GREEN, green_bg, w, Breathe::OnHover, ok) {
                self.start(ctx);
            }
        }
    }

    fn results_panel(&mut self, ui: &mut egui::Ui, report: Option<&FileReport>) {
        let lang = self.lang;
        card(ui, |ui| {
            ui.set_width(ui.available_width());
            let Some(i) = self.selected.filter(|i| *i < self.files.len()) else {
                section(ui, t(lang, "Results"));
                ui.add_space(6.0);
                ui.label(RichText::new(t(lang, "Select a file to see its issues")).color(TEXT3));
                return;
            };
            let Some(r) = report else {
                let name = self.files[i].file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                ui.label(RichText::new(&name).size(16.0).strong());
                ui.label(RichText::new(t(lang, "Not yet analyzed")).color(TEXT3));
                return;
            };
            if let Some(e) = &r.error {
                ui.label(RichText::new(e).color(RED));
            }
            // Vue et défauts en haut, infos du média en bas. La hauteur des infos (lignes coupées
            // selon la largeur) est celle mesurée à l'image précédente.
            let avail = ui.available_size();
            let top_h = (avail.y - self.media_h - 12.0).max(200.0);
            let has_player = self.player.is_some();
            let viewer_w = if has_player { (avail.x * 0.56).max(300.0) } else { 0.0 };
            ui.allocate_ui(Vec2::new(avail.x, top_h), |ui| {
                ui.horizontal_top(|ui| {
                    if has_player {
                        ui.vertical(|ui| {
                            ui.set_width(viewer_w);
                            self.viewer(ui, r, viewer_w, top_h);
                        });
                        ui.add_space(14.0);
                    }
                    ui.vertical(|ui| {
                        ui.set_height(top_h);
                        self.issues_list(ui, r);
                    });
                });
            });
            ui.add_space(12.0);
            let h = self.media_info(ui, r);
            if (h - self.media_h).abs() > 0.5 {
                self.media_h = h;
                ui.ctx().request_repaint();
            }
        });
    }

    fn issues_list(&mut self, ui: &mut egui::Ui, r: &FileReport) {
        let lang = self.lang;
        let mask = self.filter.mask(r);
        let shown_n = mask.iter().filter(|v| **v).count();
        ui.horizontal(|ui| {
            section(ui, t(lang, "Issues"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(format!("{shown_n} / {}", r.events.len())).font(mono(11.0)).color(TEXT3));
            });
        });
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
            if self.filter.ui(ui, lang, r) {
                if let Some(i) = self.selected_event {
                    if !r.events.get(i).is_some_and(|e| self.filter.visible(e)) {
                        self.selected_event = None;
                    }
                }
            }
        });
        ui.add_space(8.0);
        if r.events.is_empty() && r.error.is_none() {
            row(ui, false, |ui| {
                ui.horizontal(|ui| {
                    badge(ui, "OK", GREEN);
                    ui.label(RichText::new(t(lang, "Nothing to report for the selected checks")).color(TEXT2));
                });
            });
            return;
        }
        let n_ignored = r.events.iter().filter(|e| e.ignored).count();
        let mut clicked = None;
        let mut ignore = None;
        let bottom = if n_ignored > 0 { 34.0 } else { 0.0 };
        egui::ScrollArea::vertical().auto_shrink([false, false]).max_height(ui.available_height() - bottom).show(ui, |ui| {
            for (i, e) in r.events.iter().enumerate() {
                if !mask[i] {
                    continue;
                }
                let sel = self.selected_event == Some(i);
                let (sl, sc) = severity_style(e.severity);
                // Sélection : fond teinté de la couleur de la sévérité (orange ou rouge).
                let fill = if sel && !e.ignored { tint(sc, 0.22) } else if sel { RAISE } else { INS };
                let resp = egui::Frame::new()
                    .fill(fill)
                    .corner_radius(CornerRadius::same(11))
                    .inner_margin(Margin::symmetric(10, 7))
                    .multiply_with_opacity(if e.ignored { 0.5 } else { 1.0 })
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            ui.label(RichText::new(format!("#{}", e.id)).font(mono(11.0)).color(if sel { TEXT3 } else { TEXT4 }));
                            let (ir, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                            group_icon(ui.painter(), ir, filter::group_of(e), if sel { TEXT } else { TEXT2 });
                            let tc = if e.start_frame < 0 {
                                if e.tc_in.is_empty() { t(lang, "whole file").to_string() } else { e.tc_in.clone() }
                            } else {
                                e.tc_in.clone()
                            };
                            ui.label(RichText::new(tc).font(mono(11.5)).color(if sel { TEXT } else { TEXT2 }));
                            badge(ui, sl, sc);
                            let mut label = RichText::new(&e.label).color(TEXT);
                            if sel {
                                label = label.strong();
                            }
                            if e.ignored {
                                label = label.strikethrough().color(TEXT3);
                            }
                            ui.add(egui::Label::new(label).truncate());
                            if e.experimental {
                                badge(ui, "EXP", BLUE);
                            }
                            if e.ignored {
                                ui.label(RichText::new(t(lang, "IGNORED")).size(9.0).color(TEXT3));
                            }
                        });
                    })
                    .response;
                if sel && self.scroll_to_selected {
                    resp.scroll_to_me(Some(egui::Align::Center));
                    self.scroll_to_selected = false;
                }
                let resp = resp.interact(Sense::click());
                if resp.clicked() {
                    clicked = Some(i);
                }
                resp.context_menu(|ui| {
                    let label = if e.ignored { t(lang, "Restore") } else { t(lang, "Ignore") };
                    if ui.button(label).clicked() {
                        ignore = Some(i);
                        ui.close();
                    }
                });
                ui.add_space(4.0);
            }
            if shown_n == 0 && !r.events.is_empty() {
                ui.label(RichText::new(t(lang, "No issue matches the filter")).color(TEXT3));
            }
            ui.add_space(6.0);
            ui.label(RichText::new(t(lang, "Experimental checks are indicative: confirm by eye.")).size(11.5).color(TEXT4));
        });
        if n_ignored > 0 {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 9.0;
                let st = if self.filter.show_ignored { SwitchState::On } else { SwitchState::Off };
                if switch(ui, st, false, true, "") {
                    self.filter.show_ignored = !self.filter.show_ignored;
                }
                ui.label(RichText::new(format!("{} ({n_ignored})", t(lang, "Show ignored"))).color(TEXT2));
            });
        }
        if let Some(i) = clicked {
            self.select_event(r, i);
        }
        if let Some(i) = ignore {
            self.toggle_ignored(i);
        }
    }

    fn timeline_panel(&mut self, ui: &mut egui::Ui, r: &FileReport) {
        let lang = self.lang;
        let ctx = tc_ctx(r);
        let Some(p) = self.player.as_ref() else { return };
        let (total, playhead, track, marks) = (p.media.frames, p.frame, p.track, (p.mark_in, p.mark_out));
        let mut actions = Vec::new();
        card_with_gap(ui, 0.0, |ui| {
            let mask = self.filter.mask(r);
            actions = timeline::show(ui, lang, &mut self.timeline, r, &mask, &ctx, total, playhead, self.selected_event, track, marks);
        });
        for a in actions {
            match a {
                Action::Seek(f) => {
                    if let Some(p) = self.player.as_mut() {
                        p.seek(f);
                    }
                }
                Action::Select(i) => self.select_event(r, i),
                Action::Track(k) => {
                    if let Some(p) = self.player.as_mut() {
                        p.set_track(k);
                    }
                }
            }
        }
    }
}

/// Contexte timecode du fichier analysé.
fn tc_ctx(r: &FileReport) -> TcCtx {
    let (base, start) = r.media.as_ref().map(|m| m.tc_origin()).unwrap_or((inspecto_core::timecode::TcBase { fps: 25, drop: false }, 0));
    let rate = r.media.as_ref().and_then(|m| m.main_video()).map(|v| v.frame_rate).filter(|x| *x > 0.0).unwrap_or(25.0);
    TcCtx { base, start, rate }
}

fn main() -> eframe::Result {
    let icon = egui::IconData { rgba: include_bytes!("../../../assets/icon/icon_256.rgba").to_vec(), width: 256, height: 256 };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("inspecto")
            .with_app_id("inspecto")
            .with_icon(icon)
            .with_inner_size([1440.0, 900.0])
            .with_min_inner_size([1100.0, 680.0])
            .with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native("inspecto", options, Box::new(|cc| Ok(Box::new(App::new(cc)))))
}
