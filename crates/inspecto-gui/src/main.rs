//! inspecto : interface. Fichiers, profil et contrôles à cocher, analyse en arrière-plan,
//! résultats par fichier avec lecteur et timeline des défauts, enregistrement du rapport.

#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod checks;
mod draw;
mod eta;
mod filter;
mod i18n;
mod player;
mod shots;
mod spec_ui;
mod timeline;
mod update;
mod viewer;

use draw::*;
use checks::ProfileSource;
use inspecto_core::preset::Preset;
use eframe::egui::{self, CornerRadius, FontFamily, FontId, Key, Margin, RichText, Sense, Stroke, Vec2};
use i18n::{t, Lang};
use inspecto_core::analyze::{self, AnalysisRange, FileReport, Verdict};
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
    /// Une analyse est en cours.
    running: bool,
    /// Un rapport est en cours d'écriture (vignettes, fichiers).
    saving: bool,
    current: usize,
    progress: f32,
    /// Quantité de travail de chaque fichier (pixels d'image à lire), pour le temps restant.
    works: Vec<Option<f64>>,
    /// Temps d'analyse du fichier en cours, pauses retirées.
    clock: Option<eta::Clock>,
    /// Fichiers déjà analysés : travail et temps.
    done: eta::Done,
    reports: Vec<Option<FileReport>>,
    status: String,
}

/// Ce qui est gardé d'un lancement à l'autre (en plus des tailles de colonnes et de fenêtre).
/// Chaque champ a une valeur par défaut : un champ absent (version plus ancienne) ne fait pas
/// perdre les autres.
#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Saved {
    profile: Option<Profile>,
    source: Option<ProfileSource>,
    custom_profiles: Vec<Preset>,
    /// Défauts ignorés par fichier : chemin → clés des événements (`Event::key`).
    ignored: BTreeMap<String, BTreeSet<String>>,
    formats: Option<report::Formats>,
    /// Version dont l'avis de mise à jour a été fermé : il n'est plus proposé.
    update_dismissed: String,
    /// Langue de l'interface (anglais par défaut).
    lang: Option<Lang>,
    /// Vumètres en true peak plutôt qu'en crête des échantillons.
    meters_true_peak: bool,
    /// Zone d'analyse par fichier (chemin → zone).
    ranges: BTreeMap<String, AnalysisRange>,
}

pub struct App {
    lang: Lang,
    tools: Option<Tools>,
    files: Vec<PathBuf>,
    profile: Profile,
    /// Profil choisi en haut de la fenêtre (le profil courant peut s'en écarter).
    source: ProfileSource,
    custom_profiles: Vec<Preset>,
    /// Presets fournis avec inspecto (non enregistrés : relus à chaque lancement).
    builtin_presets: Vec<Preset>,
    /// Nom en cours de saisie dans la fenêtre « Enregistrer comme profil ».
    profile_name: Option<String>,
    /// Groupes de contrôles repliés, et contrôle dont les réglages sont ouverts.
    collapsed: BTreeSet<&'static str>,
    open_settings: Option<&'static str>,
    ignored: BTreeMap<String, BTreeSet<String>>,
    /// Zone d'analyse par fichier (chemin → zone) : seule cette portion est lue à l'analyse
    /// suivante, et les défauts hors zone ne comptent pas.
    ranges: BTreeMap<String, AnalysisRange>,
    /// Fichier sélectionné pas encore analysé, lu par ffprobe en arrière-plan : on peut le
    /// regarder et choisir la zone d'analyse avant l'analyse.
    preview: Arc<Mutex<Option<FileReport>>>,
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
    /// Vignettes des plans du fichier affiché (piste « Shots »).
    shot_thumbs: Option<shots::ShotThumbs>,
    timeline: TimelineState,
    view: viewer::View,
    /// Largeur de l'image « ajustée » dans l'aperçu (sert au bouton 1:1).
    preview_fit_w: f32,
    /// Zébra des niveaux : (image du lecteur, niveau, texture), refait quand l'image change.
    zebra: Option<(u64, viewer::Level, egui::TextureHandle)>,
    /// Hauteur des infos du média, mesurée à l'image précédente.
    media_h: f32,
    /// Formats du rapport, choisis dans la fenêtre « Enregistrer le rapport ».
    formats: report::Formats,
    report_dialog: bool,
    about: bool,
    update: Arc<Mutex<Option<update::Available>>>,
    update_dismissed: String,
    /// Avis de mise à jour fermé pour cette session (après « Télécharger »).
    update_closed: bool,
    /// Fenêtre des réglages généraux (langue).
    settings: bool,
    pub meters_true_peak: bool,
    /// Le pointeur est sur l'image (pour Cmd + et Cmd −).
    pub viewer_hovered: bool,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> App {
        setup_style(&cc.egui_ctx);
        let tools = Tools::locate().ok();
        let saved: Saved = cc.storage.and_then(|s| s.get_string("inspecto")).and_then(|j| serde_json::from_str::<serde_json::Value>(&j).ok()).map(saved_state).unwrap_or_default();
        let lang = saved.lang.unwrap_or(Lang::En);
        let shared = Shared { status: if tools.is_none() { t(lang, "FFmpeg not found").into() } else { String::new() }, ..Default::default() };
        let mut app = App {
            lang,
            tools,
            files: Vec::new(),
            profile: saved.profile.unwrap_or_else(|| Profile::new(ProfileKind::Rushes)),
            source: saved.source.unwrap_or(ProfileSource::Rushes),
            custom_profiles: saved.custom_profiles,
            builtin_presets: inspecto_core::preset::builtin(),
            profile_name: None,
            collapsed: BTreeSet::new(),
            open_settings: None,
            ignored: saved.ignored,
            ranges: saved.ranges,
            preview: Arc::new(Mutex::new(None)),
            reference: None,
            shared: Arc::new(Mutex::new(shared)),
            control: Arc::new(Control::new()),
            selected: None,
            selected_event: None,
            scroll_to_selected: false,
            filter: filter::IssueFilter::default(),
            player: None,
            shot_thumbs: None,
            timeline: TimelineState::default(),
            view: viewer::View::default(),
            preview_fit_w: 1.0,
            zebra: None,
            media_h: 130.0,
            formats: saved.formats.unwrap_or_default(),
            report_dialog: false,
            about: false,
            update: Arc::new(Mutex::new(None)),
            update_dismissed: saved.update_dismissed,
            update_closed: false,
            settings: false,
            meters_true_peak: saved.meters_true_peak,
            viewer_hovered: false,
        };
        update::check(inspecto_core::VERSION, app.update.clone(), cc.egui_ctx.clone());
        let gone = match app.source {
            ProfileSource::Custom(i) => i >= app.custom_profiles.len(),
            ProfileSource::Builtin(i) => i >= app.builtin_presets.len(),
            _ => false,
        };
        if gone {
            app.source = ProfileSource::Rushes;
        }
        // Fichiers passés en argument (ligne de commande, « Ouvrir avec » sous Windows).
        let args: Vec<PathBuf> = std::env::args().skip(1).map(|a| inspecto_core::tools::absolute(Path::new(&a))).collect();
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
            // L'extraction des vignettes du fichier précédent s'arrête (et son FFmpeg avec).
            self.shot_thumbs = None;
            self.timeline = TimelineState::default();
            self.view = viewer::View::default();
            *self.preview.lock().unwrap() = None;
            self.load_preview();
        }
    }

    /// Lit le fichier sélectionné avec ffprobe (en arrière-plan) s'il n'a pas encore de rapport.
    fn load_preview(&mut self) {
        let (Some(i), Some(tools)) = (self.selected, self.tools.clone()) else { return };
        let Some(f) = self.files.get(i).cloned() else { return };
        if self.shared.lock().unwrap().reports.get(i).is_some_and(|r| r.is_some()) {
            return;
        }
        let (slot, kind) = (self.preview.clone(), self.profile.kind);
        std::thread::spawn(move || {
            if let Ok(r) = FileReport::probed(&tools, &f, kind) {
                *slot.lock().unwrap() = Some(r);
            }
        });
    }

    /// Le fichier sélectionné n'a pas de rapport (aperçu avant l'analyse).
    fn is_preview(&self) -> bool {
        self.selected.is_some_and(|i| !self.shared.lock().unwrap().reports.get(i).is_some_and(|r| r.is_some()))
    }

    fn start(&mut self, ctx: &egui::Context) {
        // FFmpeg a pu disparaître depuis l'ouverture (appli lancée depuis le DMG puis éjecté,
        // appli remplacée pendant qu'elle tournait) : on le cherche de nouveau.
        if self.tools.as_ref().is_some_and(|t| !t.ffmpeg.is_file() || !t.ffprobe.is_file()) {
            self.tools = Tools::locate().ok();
        }
        let Some(tools) = self.tools.clone() else { return };
        self.player = None;
        self.shot_thumbs = None;
        self.selected_event = None;
        let files = self.files.clone();
        let profile = self.profile.clone();
        let reference = self.reference.clone();
        let shared = self.shared.clone();
        let control = self.control.clone();
        control.reset();
        let ignored = self.ignored.clone();
        let ranges = self.ranges.clone();
        {
            let mut s = shared.lock().unwrap();
            s.running = true;
            s.reports = vec![None; files.len()];
            s.works = vec![None; files.len()];
            s.done = eta::Done::default();
            s.clock = None;
            s.status.clear();
        }
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            // Quoi qu'il arrive dans ce fil, l'interface retrouve ses boutons.
            struct Finish(Arc<Mutex<Shared>>, egui::Context);
            impl Drop for Finish {
                fn drop(&mut self) {
                    if let Ok(mut s) = self.0.lock() {
                        s.running = false;
                    }
                    self.1.request_repaint();
                }
            }
            let _finish = Finish(shared.clone(), ctx.clone());
            // Quantité de travail de chaque fichier, pour le temps restant du lot.
            let works: Vec<Option<f64>> = files.iter().map(|f| work_of(&tools, f, ranges.get(&inspecto_core::tools::absolute(f).display().to_string()))).collect();
            shared.lock().unwrap().works = works.clone();
            let mut done = Vec::new();
            for (i, f) in files.iter().enumerate() {
                if control.cancelled() {
                    break;
                }
                {
                    let mut s = shared.lock().unwrap();
                    s.current = i;
                    s.progress = 0.0;
                    s.clock = Some(eta::Clock::new(control.paused()));
                }
                let sh = shared.clone();
                let c2 = ctx.clone();
                let progress = move |p: f32| {
                    sh.lock().unwrap().progress = p;
                    c2.request_repaint();
                };
                // Zone d'analyse retenue pour ce fichier : seule cette portion est lue.
                let part = ranges.get(&inspecto_core::tools::absolute(f).display().to_string()).map(|z| (z.start, z.end));
                let mut r = analyze::analyze_part(&tools, f, &profile, reference.as_deref(), part, &progress, &control);
                if control.cancelled() {
                    break;
                }
                if let Some(keys) = ignored.get(&r.path) {
                    r.apply_ignored(keys);
                }
                r.set_range(ranges.get(&r.path).cloned());
                {
                    let mut s = shared.lock().unwrap();
                    if let (Some(w), Some(c)) = (works[i], s.clock) {
                        s.done.work += w;
                        s.done.active += c.active();
                    }
                    if let Some(slot) = s.reports.get_mut(i) {
                        *slot = Some(r.clone());
                    }
                }
                done.push((i, r));
                ctx.request_repaint();
            }
            // Contrôles sur le lot (doublons de TC, prises plus molles).
            let mut reports: Vec<FileReport> = done.iter().map(|(_, r)| r.clone()).collect();
            analyze::batch_checks(&mut reports, &profile);
            let mut s = shared.lock().unwrap();
            for ((i, _), mut r) in done.iter().zip(reports) {
                // Les contrôles sur le lot renumérotent : on réapplique les défauts ignorés, tels
                // qu'ils sont à l'écran (l'utilisateur a pu en ignorer pendant que le lot tournait).
                // Même chose pour la zone d'analyse : celle de l'écran, pas celle du début du lot.
                let (keys, range): (BTreeSet<String>, Option<AnalysisRange>) = match s.reports.get(*i).and_then(|x| x.as_ref()) {
                    Some(shown) => (shown.events.iter().filter(|e| e.ignored).map(|e| e.key()).collect(), shown.range.clone()),
                    None => (ignored.get(&r.path).cloned().unwrap_or_default(), ranges.get(&r.path).cloned()),
                };
                r.apply_ignored(&keys);
                r.set_range(range);
                if let Some(slot) = s.reports.get_mut(*i) {
                    *slot = Some(r);
                }
            }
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
            s.saving = true;
            s.status = t(lang, "Preparing thumbnails").into();
        }
        std::thread::spawn(move || {
            // Les défauts hors de la zone d'analyse de chaque fichier ne vont pas dans le rapport.
            let mut reports: Vec<FileReport> = shared.lock().unwrap().reports.iter().flatten().map(|r| r.for_report()).collect();
            let progress = |done: usize, total: usize| {
                shared.lock().unwrap().status = format!("{} {done} / {total}", t(lang, "Preparing thumbnails"));
                ctx.request_repaint();
            };
            report::add_thumbnails(&tools, &mut reports, &Control::new(), &progress);
            shared.lock().unwrap().status = t(lang, "Writing report").into();
            ctx.request_repaint();
            // Nom : fichier analysé, date et heure ; un rapport déjà présent n'est pas écrasé (« … 2 »).
            let stem = report::free_stem(&dir, &report::default_stem(&reports), formats);
            let res = report::write_all(&reports, &dir, &stem, formats);
            let mut s = shared.lock().unwrap();
            s.saving = false;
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
        if let Some(r) = self.shared.lock().unwrap().reports.get(i).cloned().flatten() {
            return Some(r);
        }
        // Aperçu : seulement celui du fichier sélectionné (la lecture a pu finir après un
        // changement de sélection).
        let want = inspecto_core::tools::absolute(self.files.get(i)?);
        let mut p = self.preview.lock().unwrap().clone()?;
        if Path::new(&p.path) != want {
            return None;
        }
        p.set_range(self.ranges.get(&p.path).cloned());
        Some(p)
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

    /// Défauts visibles placés dans le temps, triés par image de début : (index, première image).
    fn positioned(&self, r: &FileReport) -> Vec<(usize, i64)> {
        let mut v: Vec<(usize, i64)> = r
            .events
            .iter()
            .enumerate()
            .filter(|(_, e)| e.start_frame >= 0 && self.filter.visible(e) && r.in_range(e))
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

    /// Change la zone d'analyse du fichier affiché (`None` : tout le fichier).
    fn set_range(&mut self, range: Option<AnalysisRange>) {
        let Some(f) = self.selected else { return };
        let mut s = self.shared.lock().unwrap();
        let Some(Some(r)) = s.reports.get_mut(f) else {
            // Avant l'analyse : la zone est retenue pour l'analyse à venir.
            if let Some(p) = self.preview.lock().unwrap().as_ref() {
                match range {
                    Some(z) => self.ranges.insert(p.path.clone(), z),
                    None => self.ranges.remove(&p.path),
                };
            }
            return;
        };
        match &range {
            Some(z) => {
                self.ranges.insert(r.path.clone(), z.clone());
            }
            None => {
                self.ranges.remove(&r.path);
            }
        }
        r.set_range(range);
        if let Some(i) = self.selected_event {
            if !r.events.get(i).is_some_and(|e| r.in_range(e)) {
                self.selected_event = None;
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

    /// Défaut suivant ou précédent dans l'ordre du fichier. À partir du défaut sélectionné s'il
    /// y en a un (deux défauts sur la même image restent tous deux accessibles), sinon à partir
    /// de la tête de lecture.
    fn jump_issue(&mut self, r: &FileReport, forward: bool) {
        let Some(p) = &self.player else { return };
        let here = p.frame;
        let list = self.positioned(r);
        let at = self.selected_event.and_then(|sel| list.iter().position(|(i, _)| *i == sel));
        let target = match (at, forward) {
            (Some(k), true) => list.get(k + 1),
            (Some(k), false) => k.checked_sub(1).and_then(|k| list.get(k)),
            (None, true) => list.iter().find(|(_, f)| *f >= here),
            (None, false) => list.iter().rev().find(|(_, f)| *f <= here),
        };
        if let Some(&(i, _)) = target {
            self.select_event(r, i);
        }
    }

    /// Une fenêtre (À propos, rapport, réglages, profil, mise à jour) ou un menu est ouvert.
    fn modal_open(&self, ctx: &egui::Context) -> bool {
        let update = self.update.lock().unwrap().as_ref().is_some_and(|a| !self.update_closed && a.version != self.update_dismissed);
        self.about || self.settings || self.report_dialog || self.profile_name.is_some() || update || egui::Popup::is_any_open(ctx)
    }

    /// Cmd + / Cmd − / Cmd 0 (Ctrl sous Windows) : zoom de la zone sous le pointeur, la
    /// timeline si le pointeur est dessus, sinon l'image.
    fn zoom_shortcuts(&mut self, ctx: &egui::Context) {
        let (zin, zout, fit) = ctx.input_mut(|i| (take_command(i, &[Key::Plus, Key::Equals]), take_command(i, &[Key::Minus]), take_command(i, &[Key::Num0])));
        if !(zin || zout || fit) {
            return;
        }
        let Some(p) = &self.player else { return };
        if self.timeline.hovered && !self.viewer_hovered {
            if fit {
                self.timeline.reset_zoom();
            } else {
                self.timeline.zoom_step(zin, p.frame, p.media.frames);
            }
        } else if fit {
            self.view.fit();
        } else {
            self.view.zoom_by(if zin { 1.5 } else { 1.0 / 1.5 });
        }
    }

    fn shortcuts(&mut self, ctx: &egui::Context, r: &FileReport) {
        // Seule une saisie de texte garde le clavier. Les touches sont consommées ici, avant les
        // boutons : Espace ne déclenche pas en plus le bouton qui a le focus.
        // Rien non plus sous une fenêtre ou un menu ouvert : ses touches lui appartiennent.
        if self.player.is_none() || ctx.text_edit_focused() || self.modal_open(ctx) {
            return;
        }
        self.zoom_shortcuts(ctx);
        // Seules les flèches se répètent quand la touche reste enfoncée ; Espace, M, J, K, L, I
        // et O ne comptent qu'une fois par appui.
        let keys = [Key::Space, Key::ArrowLeft, Key::ArrowRight, Key::ArrowUp, Key::ArrowDown, Key::M, Key::J, Key::K, Key::L, Key::I, Key::O];
        let hit: Vec<bool> = ctx.input_mut(|i| keys.iter().map(|k| take_key(i, *k, matches!(k, Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown))).collect());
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

/// Appui sur `key` sans modificateur, retiré des événements. `repeat` : la répétition
/// automatique compte aussi ; sinon elle est retirée sans effet.
fn take_key(i: &mut egui::InputState, key: Key, repeat: bool) -> bool {
    let mut hit = false;
    i.events.retain(|e| match e {
        egui::Event::Key { key: k, pressed: true, repeat: r, modifiers, .. } if *k == key && modifiers.is_none() => {
            hit |= repeat || !*r;
            false
        }
        _ => true,
    });
    hit
}

/// Appui sur l'une des touches avec Cmd (Ctrl sous Windows), Maj. permise (le « + » de
/// certains claviers).
fn take_command(i: &mut egui::InputState, keys: &[Key]) -> bool {
    let mut hit = false;
    i.events.retain(|e| match e {
        egui::Event::Key { key: k, pressed: true, modifiers, .. } if keys.contains(k) && modifiers.command && !modifiers.alt => {
            hit = true;
            false
        }
        _ => true,
    });
    hit
}

/// Lit l'état enregistré. Un profil de base qui n'existe plus (« PadFrance », version de test de la
/// 0.4.0) est oublié ; les presets enregistrés sont repassés par les bornes des réglages.
fn saved_state(mut v: serde_json::Value) -> Saved {
    if v.get("source").and_then(|s| s.as_str()) == Some("PadFrance") {
        v["source"] = serde_json::Value::Null;
    }
    let mut s: Saved = serde_json::from_value(v).unwrap_or_default();
    s.custom_profiles = s.custom_profiles.into_iter().map(Preset::sanitized).collect();
    s
}

fn open_path(p: &Path) {
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(p).spawn();
    #[cfg(target_os = "windows")]
    // L'Explorateur ouvre le fichier avec son programme par défaut. Pas d'interpréteur de
    // commandes : un dossier nommé « R&D » y serait lu comme deux commandes.
    let _ = std::process::Command::new("explorer").arg(p).spawn();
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
    } else if cfg!(target_os = "macos") {
        t(lang, "Reveal in Finder")
    } else {
        t(lang, "Open folder")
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
    // Cmd + et Cmd − zooment l'image ou la timeline (voir `zoom_shortcuts`), pas toute l'interface.
    ctx.options_mut(|o| o.zoom_with_keyboard = false);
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
            lang: Some(self.lang),
            meters_true_peak: self.meters_true_peak,
            ranges: self.ranges.clone(),
        };
        if let Ok(j) = serde_json::to_string(&saved) {
            storage.set_string("inspecto", j);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // « Occupé » : une analyse tourne, ou un rapport s'écrit. La liste des fichiers et le
        // profil ne changent pas pendant ce temps.
        let running = {
            let s = self.shared.lock().unwrap();
            s.running || s.saving
        };

        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        if !dropped.is_empty() {
            if running {
                self.shared.lock().unwrap().status = t(self.lang, "Files can be added once the analysis is finished").into();
            } else {
                self.add(&dropped);
            }
        }

        let report = self.current_report();
        // Aperçu en cours de lecture par ffprobe : on repasse jusqu'à ce qu'il arrive.
        if report.is_none() && self.selected.is_some() && self.tools.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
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
        self.settings_window(&ctx);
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
        if a.version == self.update_dismissed || self.update_closed {
            return;
        }
        let lang = self.lang;
        // « Télécharger » ferme l'avis pour cette session ; « Annuler » ne le propose plus.
        let (mut download, mut done) = (false, false);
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
                        download = true;
                    }
                    if ui.button(t(lang, "Cancel")).clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                        done = true;
                    }
                });
            });
        if download {
            self.update_closed = true;
        } else if done {
            self.update_dismissed = a.version;
        }
    }

    /// Réglages généraux, ouverts par la roue dentée du pied de fenêtre.
    fn settings_window(&mut self, ctx: &egui::Context) {
        if !self.settings {
            return;
        }
        let lang = self.lang;
        let mut close = false;
        egui::Modal::new(egui::Id::NULL.with("settings"))
            .frame(egui::Frame::new().fill(RAISE).corner_radius(CornerRadius::same(14)).inner_margin(Margin::same(18)))
            .show(ctx, |ui| {
                ui.set_width(320.0);
                ui.label(RichText::new(t(lang, "Settings")).size(16.0).strong());
                ui.add_space(12.0);
                section(ui, t(lang, "Language"));
                ui.add_space(6.0);
                egui::Frame::new().fill(INS).corner_radius(CornerRadius::same(11)).inner_margin(Margin::same(3)).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 3.0;
                        let seg = ((ui.available_width() - 3.0) / 2.0).floor();
                        for (l, name) in [(Lang::En, "English"), (Lang::Fr, "Français")] {
                            let on = self.lang == l;
                            let (r, resp) = ui.allocate_exact_size(Vec2::new(seg, 30.0), Sense::click());
                            if on {
                                ui.painter().rect_filled(r, CornerRadius::same(8), CARD);
                            }
                            let c = if on { TEXT } else if resp.hovered() { TEXT2 } else { TEXT3 };
                            ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, name, FontId::proportional(13.0), c);
                            if resp.clicked() {
                                self.lang = l;
                            }
                        }
                    });
                });
                ui.add_space(6.0);
                ui.label(RichText::new(t(lang, "Issue names and reports stay in English.")).size(11.5).color(TEXT4));
                ui.add_space(14.0);
                if ui.button(t(lang, "Close")).clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                    close = true;
                }
            });
        if close {
            self.settings = false;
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
                line(ui, "FFmpeg", t(lang, "LGPL, separate programme next to the app"));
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
            // Réglages en haut à droite, comme dans les autres applis de Noar.
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icon_button_sized(ui, Icon::Settings, t(self.lang, "Settings"), 32.0, false, true, false) {
                    self.settings = true;
                }
            });
        });
    }

    /// Choix du profil de base, au-dessus du bouton d'analyse : Rushes ou Master. Les presets se
    /// chargent dans la zone Presets de la colonne des contrôles.
    fn profile_selector(&mut self, ui: &mut egui::Ui, running: bool) {
        let lang = self.lang;
        let mut choose: Option<ProfileSource> = None;
        let items: Vec<(ProfileSource, String, &str)> = vec![
            (ProfileSource::Rushes, t(lang, "Rushes").to_string(), t(lang, "Proxies and camera files: should this shot be reshot?")),
            (ProfileSource::Master, t(lang, "Master").to_string(), t(lang, "Delivery files: is this file deliverable?")),
        ];
        let w = ui.available_width();
        for line in items.chunks(2) {
            egui::Frame::new().fill(INS).corner_radius(CornerRadius::same(11)).inner_margin(Margin::same(3)).show(ui, |ui| {
                ui.set_width(w - 6.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    let seg = ((w - 6.0 - 3.0) / 2.0).floor();
                    for (src, name, tip) in line {
                        // Un preset chargé allume son profil de base (Rushes ou Master).
                        let on = match src {
                            ProfileSource::Rushes => self.profile.kind == inspecto_core::profile::ProfileKind::Rushes,
                            _ => self.profile.kind == inspecto_core::profile::ProfileKind::Master,
                        };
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
                        // Un nom trop long pour son cran est coupé (points de suspension).
                        let mut g = p.layout_no_wrap(name.to_uppercase(), font.clone(), c);
                        if g.size().x > seg - 12.0 {
                            let mut job = egui::text::LayoutJob::simple_singleline(name.to_uppercase(), font, c);
                            job.wrap = egui::text::TextWrapping::truncate_at_width(seg - 12.0);
                            g = p.layout_job(job);
                        }
                        let pos = r.center() - g.size() / 2.0;
                        p.galley(pos, g.clone(), c);
                        if on {
                            p.galley(pos + Vec2::new(0.4, 0.0), g, c);
                        }
                        let resp = resp.on_hover_text(*tip);
                        if resp.clicked() {
                            choose = Some(*src);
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
    }

    /// Choix de clips dans le sélecteur de fichiers du système.
    fn browse(&mut self) {
        if let Some(v) = rfd::FileDialog::new().pick_files() {
            self.add(&v);
        }
    }

    fn files_panel(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, running: bool) {
        let lang = self.lang;
        card(ui, |ui| {
            section(ui, t(lang, "Files"));
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.add_enabled(!running, egui::Button::new(t(lang, "Browse"))).on_hover_text(t(lang, "Choose clips to add")).clicked() {
                    self.browse();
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
            // Pour la liste, le verdict de chaque fichier suffit (pas de copie des rapports).
            let (cur, prog, analysing) = (s.current, s.progress, s.running);
            let file_left = s.clock.and_then(|c| eta::file_left(prog, c.active()));
            let reports: Vec<Option<Verdict>> = s.reports.iter().map(|r| r.as_ref().map(|r| r.verdict)).collect();
            drop(s);
            // Place laissée en bas : état, profil, analyse, rapport.
            let list_h = ui.available_height() - 200.0 - 44.0;
            let mut remove = None;
            let mut clicked = None;
            let mut browse = false;
            egui::ScrollArea::vertical().max_height(list_h.max(80.0)).show(ui, |ui| {
                if self.files.is_empty() {
                    row(ui, false, |ui| {
                        ui.add_space(20.0);
                        ui.vertical_centered(|ui| {
                            ui.label(RichText::new(t(lang, "Drop files or folders here")).color(TEXT3));
                            ui.add_space(8.0);
                            if ui.add_enabled(!running, egui::Button::new(t(lang, "Browse"))).clicked() {
                                browse = true;
                            }
                        });
                        ui.add_space(20.0);
                    });
                }
                for (i, f) in self.files.iter().enumerate() {
                    let name = f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                    let fill = (analysing && i == cur && reports.get(i).copied().flatten().is_none()).then_some(prog);
                    let resp = row_progress(ui, self.selected == Some(i), fill, |ui| {
                        ui.horizontal(|ui| {
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if icon_button(ui, Icon::Folder, reveal_label(lang), true, true) {
                                    reveal(f);
                                }
                                if !running && icon_button(ui, Icon::Remove, t(lang, "Remove"), true, true) {
                                    remove = Some(i);
                                }
                                match reports.get(i).copied().flatten() {
                                    Some(v) => {
                                        let (l, c) = verdict_style(v);
                                        badge(ui, l, c);
                                    }
                                    None if analysing && i == cur => {
                                        // Lectures finies : l'étape en cours plutôt qu'un 100 % muet.
                                        let stage = self.control.stage();
                                        let text = match (prog >= 0.999 && !stage.is_empty(), file_left) {
                                            (true, _) => format!("{}…", t(lang, stage)),
                                            (false, Some(l)) if !self.control.paused() => format!("{:.0} % · {}", prog * 100.0, eta::format(l)),
                                            _ => format!("{:.0} %", prog * 100.0),
                                        };
                                        ui.label(RichText::new(text).font(mono(11.0)).color(BLUE));
                                    }
                                    None => {}
                                }
                                ui.add_space(4.0);
                                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                    // Texte non sélectionnable : un clic sur le nom sélectionne la ligne.
                                    ui.add(egui::Label::new(RichText::new(&name).font(mono(11.5)).color(TEXT)).truncate().selectable(false)).on_hover_text(f.display().to_string());
                                });
                            });
                        });
                    });
                    if resp.clicked() {
                        clicked = Some(i);
                    }
                    ui.add_space(4.0);
                }
            });
            if let Some(i) = clicked {
                self.select_file(Some(i));
            }
            if browse {
                self.browse();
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
                        // Annuler le choix garde la source déjà choisie.
                        if let Some(f) = rfd::FileDialog::new().pick_file() {
                            self.reference = Some(f);
                        }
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
                self.analyze_buttons(ui, ctx);
                ui.add_space(8.0);
                // De bas en haut : sélecteur de profil, puis son titre et l'état de l'analyse.
                ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                    let h = 22.0 + 44.0 + 20.0;
                    ui.add_space((ui.available_height() - h).max(0.0));
                    let st = {
                        let s = self.shared.lock().unwrap();
                        if s.status.is_empty() && s.running && !self.control.paused() { time_left(&s, lang).unwrap_or_default() } else { s.status.clone() }
                    };
                    ui.add(egui::Label::new(RichText::new(st).size(11.5).color(TEXT3)).truncate());
                    ui.add_space(4.0);
                    section(ui, t(lang, "Profile"));
                    ui.add_space(4.0);
                    self.profile_selector(ui, running);
                });
            });
        });
    }

    /// Bouton d'analyse (vert, respire au survol). Pendant l'analyse : Pause ou Reprendre
    /// (orange / vert) et Stop (rouge, respire), comme dans Ingesto.
    fn analyze_buttons(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let lang = self.lang;
        let w = ui.available_width();
        let green_bg = egui::Color32::from_rgb(0x0f, 0x2c, 0x1d);
        let (analysing, saving) = {
            let s = self.shared.lock().unwrap();
            (s.running, s.saving)
        };
        if saving {
            action_button(ui, t(lang, "Saving report…"), TEXT3, INS, w, Breathe::OnHover, false);
        } else if analysing {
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
                    let mut s = self.shared.lock().unwrap();
                    if let Some(c) = s.clock.as_mut() {
                        if paused {
                            c.resume();
                        } else {
                            c.pause();
                        }
                    }
                    s.status = if paused { String::new() } else { t(lang, "Analysis paused").into() };
                }
                if action_button(ui, t(lang, "Stop"), RED, egui::Color32::from_rgb(0x34, 0x18, 0x19), half, Breathe::Always, !self.control.cancelled()) {
                    self.control.cancel();
                    self.shared.lock().unwrap().status = t(lang, "Stopping…").into();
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
            let preview = self.is_preview();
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
                        if preview {
                            section(ui, t(lang, "Issues"));
                            ui.add_space(6.0);
                            ui.label(RichText::new(t(lang, "Not yet analyzed")).color(TEXT3));
                            ui.add_space(4.0);
                            ui.label(RichText::new(t(lang, "To analyse only part of the file, set Range in and Range out on the timeline first.")).size(11.5).color(TEXT3));
                        } else {
                            self.issues_list(ui, r);
                        }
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
                // Total : les défauts de la zone d'analyse (ceux d'en dehors ne comptent pas).
                let total = r.events.iter().filter(|e| r.in_range(e)).count();
                ui.label(RichText::new(format!("{shown_n} / {total}")).font(mono(11.0)).color(TEXT3));
            });
        });
        // Analyse d'une portion : rien n'a été vérifié en dehors.
        if let Some(z) = &r.part {
            ui.add_space(4.0);
            ui.label(RichText::new(format!("{} {} – {}", t(lang, "Part analysed:"), z.tc_in, z.tc_out)).font(mono(11.0)).color(ORANGE));
            if r.range.as_ref().is_none_or(|g| g.start < z.start || g.end > z.end) {
                ui.label(RichText::new(t(lang, "The range goes beyond it: run the analysis again to check the rest.")).size(11.5).color(TEXT3));
            }
        }
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
            if self.filter.ui(ui, lang, r) {
                if let Some(i) = self.selected_event {
                    if !r.events.get(i).is_some_and(|e| self.filter.visible(e) && r.in_range(e)) {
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
                    .inner_margin(Margin::symmetric(10, 4))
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
                ui.add_space(-3.0);
            }
            if shown_n == 0 && !r.events.is_empty() {
                let msg = if r.events.iter().all(|e| !r.in_range(e)) { "Every issue is outside the analysis range" } else { "No issue matches the filter" };
                ui.label(RichText::new(t(lang, msg)).color(TEXT3));
            }
            ui.add_space(6.0);
            ui.label(RichText::new(t(lang, "Experimental checks are indicative: confirm by eye.")).size(11.5).color(TEXT4));
        });
        if n_ignored > 0 {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 9.0;
                let st = if self.filter.show_ignored { SwitchState::On } else { SwitchState::Off };
                if switch(ui, st, false, true, t(lang, "Show ignored")) {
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
        // Un défaut masqué (filtre, « ignorés » cachés) ne reste pas sélectionné.
        if let Some(i) = self.selected_event {
            let ignored_now = ignore == Some(i) && !r.events.get(i).is_some_and(|e| e.ignored);
            if !r.events.get(i).is_some_and(|e| self.filter.visible(e) && r.in_range(e)) || (ignored_now && !self.filter.show_ignored) {
                self.selected_event = None;
            }
        }
    }

    fn timeline_panel(&mut self, ui: &mut egui::Ui, r: &FileReport) {
        let lang = self.lang;
        let ctx = tc_ctx(r);
        let Some(p) = self.player.as_ref() else { return };
        let (total, playhead, track, marks) = (p.media.frames, p.frame, p.track, (p.mark_in, p.mark_out));
        // Vignettes des plans : relancées quand le fichier ou son découpage change.
        let stale = self.shot_thumbs.as_ref().is_none_or(|s| s.path.as_path() != Path::new(&r.path) || s.shots() != r.shot_list.as_slice());
        if stale {
            self.shot_thumbs = match (self.tools.clone(), r.media.as_ref().and_then(|m| m.main_video().map(|v| (m.container_short(), v.index)))) {
                (Some(tools), Some((container, index))) if !r.shot_list.is_empty() => {
                    Some(shots::ShotThumbs::start(tools, Path::new(&r.path), container, index, ctx.rate, r.shot_list.clone(), ui.ctx().clone()))
                }
                _ => None,
            };
        }
        let thumbs = self.shot_thumbs.as_mut().map(|s| s.textures(ui.ctx())).unwrap_or_default();
        let mut actions = Vec::new();
        card_with_gap(ui, 0.0, |ui| {
            let mask = self.filter.mask(r);
            let range = r.range.as_ref().map(|z| (z.start, z.end));
            actions = timeline::show(ui, lang, &mut self.timeline, r, &mask, &ctx, total, playhead, self.selected_event, track, marks, &thumbs, range);
        });
        for action in actions {
            match action {
                Action::Seek(f) => {
                    if let Some(p) = self.player.as_mut() {
                        p.seek(f);
                    }
                }
                Action::Scrub(f) => {
                    if let Some(p) = self.player.as_mut() {
                        p.scrub(f);
                    }
                }
                Action::Select(i) => self.select_event(r, i),
                Action::Track(k) => {
                    if let Some(p) = self.player.as_mut() {
                        p.set_track(k);
                    }
                }
                Action::RangeIn | Action::RangeOut => {
                    let last = total.max(1) - 1;
                    let (a, b) = r.range.as_ref().map(|z| (z.start, z.end)).unwrap_or((0, last));
                    // Un début placé après la fin repousse la fin au bout du fichier (et l'inverse).
                    let (a, b) = match action {
                        Action::RangeIn if playhead > b => (playhead, last),
                        Action::RangeIn => (playhead, b),
                        _ if playhead < a => (0, playhead),
                        _ => (a, playhead),
                    };
                    self.set_range(Some(AnalysisRange { start: a, end: b, tc_in: ctx.tc(a), tc_out: ctx.tc(b) }));
                }
                Action::RangeClear => self.set_range(None),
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

/// Quantité de travail d'un fichier pour le temps restant : pixels d'image à lire (zone d'analyse
/// comprise). Sans image, la durée compte comme une petite image. None si le fichier ne se lit pas.
fn work_of(tools: &Tools, path: &Path, range: Option<&AnalysisRange>) -> Option<f64> {
    let info = inspecto_core::probe::probe(tools, path).ok()?;
    match info.main_video() {
        Some(v) => {
            let fps = if v.frame_rate > 0.0 { v.frame_rate } else { 25.0 };
            let frames = match range {
                Some(r) => (r.end - r.start + 1).max(1) as f64,
                None => v.nb_frames.map(|n| n as f64).unwrap_or(v.duration_s.unwrap_or(info.duration_s) * fps),
            };
            Some(frames * (v.width as f64 * v.height as f64).max(1.0))
        }
        None => Some(info.duration_s * 25.0 * 100_000.0),
    }
}

/// « Temps restant » du fichier en cours et, s'il en reste d'autres, de tout le lot.
fn time_left(s: &Shared, lang: Lang) -> Option<String> {
    let c = s.clock?;
    let file = eta::file_left(s.progress, c.active())?;
    let pending = s.works.get(s.current + 1..).unwrap_or(&[]);
    let label = t(lang, "Time left");
    // Deux-points : espace insécable avant en français.
    let sep = if lang == Lang::Fr { "\u{a0}: " } else { ": " };
    if pending.is_empty() {
        return Some(format!("{label}{sep}{}", eta::format(file)));
    }
    let all = eta::batch_left(Some(file), s.done, (s.works.get(s.current).copied().flatten(), s.progress, c.active()), pending);
    Some(match all {
        Some(a) => format!("{label}{sep}{} ({}{sep}{})", eta::format(file), t(lang, "all files"), eta::format(a)),
        None => format!("{label}{sep}{}", eta::format(file)),
    })
}
