//! Tests de bout en bout avec le vrai FFmpeg : chaque test fabrique un petit fichier synthétique
//! et vérifie ce que l'analyse en dit. Sans FFmpeg dans le PATH (ou INSPECTO_FFMPEG_DIR), les
//! tests sont sautés avec un message.

use inspecto_core::analyze::{analyze_file, analyze_part, FileReport, Verdict};
use inspecto_core::control::Control;
use inspecto_core::event::Severity;
use inspecto_core::profile::{Profile, ProfileKind};
use inspecto_core::tools::{TempDir, Tools};
use std::path::{Path, PathBuf};
use std::process::Command;

fn tools() -> Option<Tools> {
    let t = Tools::locate().ok();
    if t.is_none() {
        eprintln!("SKIP: ffmpeg not found");
    }
    t
}

/// Fabrique un fichier avec FFmpeg ; échoue si FFmpeg refuse les arguments. Les fichiers de test
/// demandent des codeurs absents d'un FFmpeg LGPL (libx264) : INSPECTO_TEST_MAKER désigne un
/// autre ffmpeg pour les fabriquer, et l'analyse se fait avec le FFmpeg testé (INSPECTO_FFMPEG_DIR).
fn make(t: &Tools, dir: &TempDir, name: &str, args: &[&str]) -> PathBuf {
    let out = dir.0.join(name);
    let maker = std::env::var_os("INSPECTO_TEST_MAKER").map(PathBuf::from).unwrap_or_else(|| t.ffmpeg.clone());
    let st = Command::new(&maker).args(["-hide_banner", "-v", "error", "-y"]).args(args).arg(&out).status().unwrap();
    assert!(st.success(), "ffmpeg n'a pas pu fabriquer {name}");
    out
}

/// Mesures image par image d'un fichier (sans entrelacement ni écrans), comme la passe image de
/// l'analyse.
fn measure(t: &Tools, f: &Path, container: &str, v: &inspecto_core::probe::VideoStream) -> Vec<inspecto_core::stats::FrameStats> {
    let mut m = inspecto_core::stats::Measurer::new(v, false);
    let r = inspecto_core::frames::for_each_frame(t, f, container, v, None, &Control::new(), |_, pic| m.push(pic)).unwrap();
    assert!(r.frames > 0, "no picture decoded: {:?}", r.errors);
    m.finish(None).unwrap()
}

fn master() -> Profile {
    Profile::new(ProfileKind::Master)
}

fn run(t: &Tools, f: &Path, p: &Profile) -> FileReport {
    analyze_file(t, f, p, None, &|_| {}, &Control::new())
}

fn labels(r: &FileReport) -> Vec<String> {
    r.events.iter().map(|e| format!("{:?} {}", e.severity, e.label)).collect()
}

fn has(r: &FileReport, needle: &str) -> bool {
    r.events.iter().any(|e| e.label.contains(needle))
}

const PICTURE: &[&str] = &["-f", "lavfi", "-i", "testsrc2=s=640x360:r=25:d=3"];
const TONE: &[&str] = &["-f", "lavfi", "-i", "sine=f=440:r=48000:d=3"];

/// Tous les conteneurs courants sont décodés : images comptées, mesures faites, son entendu.
#[test]
fn conteneurs_autres_que_mov() {
    let Some(t) = tools() else { return };
    let dir = TempDir::new("it").unwrap();
    let cases: &[(&str, &[&str])] = &[
        ("a.mxf", &["-c:v", "mpeg2video", "-b:v", "8M", "-c:a", "pcm_s16le"]),
        ("a.mkv", &["-c:v", "mpeg2video", "-b:v", "8M", "-c:a", "pcm_s16le"]),
        ("a.ts", &["-c:v", "mpeg2video", "-b:v", "8M", "-c:a", "mp2"]),
        ("a.avi", &["-c:v", "mpeg4", "-b:v", "8M", "-c:a", "pcm_s16le"]),
        ("a.mov", &["-c:v", "mpeg4", "-b:v", "8M", "-c:a", "pcm_s16le"]),
    ];
    for (name, codec) in cases {
        let f = make(&t, &dir, name, &[PICTURE, TONE, codec].concat());
        let r = run(&t, &f, &master());
        assert_ne!(r.verdict, Verdict::Failed, "{name}: {:?}", r.error);
        assert!((74..=76).contains(&r.decoded_frames), "{name}: {} images", r.decoded_frames);
        assert!(r.stats.as_ref().is_some_and(|s| s.y_max > 100.0), "{name}: mesures absentes");
        assert!(!has(&r, "could not run") && !has(&r, "decoding error") && !has(&r, "muted track"), "{name}: {:?}", labels(&r));
        assert!(r.loudness.first().is_some_and(|l| l.integrated_lufs > -40.0), "{name}: loudness absente");
    }
}

fn relative_to_cwd(p: &Path) -> PathBuf {
    let cwd = std::env::current_dir().unwrap();
    let (a, b): (Vec<_>, Vec<_>) = (cwd.components().collect(), p.components().collect());
    let common = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let mut out = PathBuf::new();
    for _ in common..a.len() {
        out.push("..");
    }
    for c in &b[common..] {
        out.push(c);
    }
    out
}

/// Un chemin relatif donne exactement le même résultat qu'un chemin absolu.
#[test]
fn chemin_relatif() {
    let Some(t) = tools() else { return };
    let dir = TempDir::new("it").unwrap();
    // Image hors plage légale : le contrôle « legal » doit la voir dans les deux cas.
    let f = make(&t, &dir, "hot.mov", &["-f", "lavfi", "-i", "color=white:s=320x180:r=25:d=2,format=yuv420p,lutyuv=y=250", "-c:v", "mpeg4", "-q:v", "2"]);
    let abs = run(&t, &f, &master());
    let rel = run(&t, &relative_to_cwd(&f), &master());
    assert!(has(&abs, "legal range"), "{:?}", labels(&abs));
    assert_eq!(labels(&abs), labels(&rel));
}

/// Un fichier dont la vidéo n'a pas de dimensions est refusé tout de suite, sans boucle.
#[test]
fn video_sans_dimensions() {
    let Some(t) = tools() else { return };
    let v = inspecto_core::probe::VideoStream::default();
    let r = inspecto_core::frames::for_each_frame(&t, Path::new("x.mov"), "mov", &v, None, &Control::new(), |_, _| {});
    assert!(r.is_err());
    // Début d'un flux TS : ffprobe y voit une vidéo sans taille, ou rien du tout.
    let dir = TempDir::new("it").unwrap();
    let full = make(&t, &dir, "full.ts", &[PICTURE, &["-c:v", "libx264", "-preset", "ultrafast"]].concat());
    let cut = dir.0.join("cut.ts");
    std::fs::write(&cut, &std::fs::read(&full).unwrap()[..564]).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let t2 = t.clone();
    std::thread::spawn(move || tx.send(run(&t2, &cut, &master())).ok());
    let r = rx.recv_timeout(std::time::Duration::from_secs(20)).expect("l'analyse d'un fichier tronqué ne doit pas tourner sans fin");
    assert!(r.verdict == Verdict::Failed || has(&r, "No video stream") || has(&r, "No picture decoded"), "{:?} {:?}", r.error, labels(&r));
}

/// Une source RVB ne peut pas être hors gamut RVB ; une source 16 bits garde une échelle juste.
#[test]
fn sources_rvb() {
    let Some(t) = tools() else { return };
    let dir = TempDir::new("it").unwrap();
    let red = make(&t, &dir, "red.mov", &["-f", "lavfi", "-i", "color=red:s=320x180:r=25:d=2", "-c:v", "qtrle", "-pix_fmt", "rgb24"]);
    let r = run(&t, &red, &master());
    assert!(!has(&r, "gamut"), "{:?}", labels(&r));
    let grey = make(&t, &dir, "grey.mov", &["-f", "lavfi", "-i", "color=gray:s=320x180:r=25:d=2", "-c:v", "png", "-pix_fmt", "rgb48be"]);
    let r = run(&t, &grey, &master());
    let s = r.stats.as_ref().expect("mesures");
    assert!((100.0..=160.0).contains(&s.y_avg), "luminance moyenne {} sur l'échelle 8 bits", s.y_avg);
    assert!(!has(&r, "Clipped") && !has(&r, "saturation"), "{:?}", labels(&r));
}

/// Une rotation d'affichage ne change pas l'analyse : même géométrie que le fichier sans rotation.
#[test]
fn video_avec_rotation() {
    let Some(t) = tools() else { return };
    let dir = TempDir::new("it").unwrap();
    // Bande noire de 16 px à gauche : le contrôle des bords doit la dire à gauche.
    let src = make(&t, &dir, "plain.mp4", &["-f", "lavfi", "-i", "testsrc2=s=640x360:r=25:d=2,drawbox=x=0:y=0:w=16:h=ih:color=black:t=fill", "-c:v", "mpeg4", "-q:v", "2"]);
    let rot = dir.0.join("rot.mp4");
    let st = Command::new(&t.ffmpeg).args(["-v", "error", "-y", "-display_rotation", "90", "-i"]).arg(&src).args(["-c", "copy"]).arg(&rot).status().unwrap();
    assert!(st.success());
    let (a, b) = (run(&t, &src, &master()), run(&t, &rot, &master()));
    let borders = |r: &FileReport| r.events.iter().filter(|e| e.check == "borders").map(|e| e.label.clone()).collect::<Vec<_>>();
    assert!(!borders(&a).is_empty(), "{:?}", labels(&a));
    assert_eq!(borders(&a), borders(&b));
    assert_eq!(a.decoded_frames, b.decoded_frames);
}

/// Stéréo en opposition de phase à 44,1 kHz : signalée (comme à 48 kHz).
#[test]
fn phase_a_44100() {
    let Some(t) = tools() else { return };
    let dir = TempDir::new("it").unwrap();
    for rate in ["44100", "48000"] {
        let f = make(&t, &dir, &format!("phase{rate}.wav"), &["-f", "lavfi", "-i", &format!("sine=f=440:r={rate}:d=5"), "-af", "pan=stereo|c0=c0|c1=-1*c0"]);
        let r = run(&t, &f, &master());
        assert!(has(&r, "out of phase"), "{rate} Hz: {:?}", labels(&r));
    }
}

/// True peak : situé sur la timeline, seulement là où le signal dépasse.
#[test]
fn true_peak_localise() {
    let Some(t) = tools() else { return };
    let dir = TempDir::new("it").unwrap();
    // 2 s à -20 dBFS, 1 s à pleine échelle, 2 s à -20 dBFS.
    let f = make(&t, &dir, "tp.wav", &["-f", "lavfi", "-i", "sine=f=997:r=48000:d=5", "-af", "volume='if(between(t,2,3),8,0.8)':eval=frame,pan=stereo|c0=c0|c1=c0"]);
    let r = run(&t, &f, &master());
    let tp: Vec<_> = r.events.iter().filter(|e| e.check == "true_peak").collect();
    assert_eq!(tp.len(), 1, "{:?}", labels(&r));
    assert!(tp[0].severity == Severity::Error && (45..=55).contains(&tp[0].start_frame) && (70..=80).contains(&tp[0].end_frame), "{} à {}", tp[0].start_frame, tp[0].end_frame);
    // Limite relevée au-dessus de la crête : plus d'événement.
    let mut p = master();
    p.set_value("true_peak.max", 0.0);
    assert!(!run(&t, &f, &p).events.iter().any(|e| e.check == "true_peak" && e.label.contains("true peak 0.")));
}

/// Deux pistes mono voisines sont mesurées ensemble : même loudness que la stéréo équivalente.
#[test]
fn pistes_mono_mesurees_en_stereo() {
    let Some(t) = tools() else { return };
    let dir = TempDir::new("it").unwrap();
    let noise = ["-f", "lavfi", "-i", "anoisesrc=d=6:c=pink:r=48000:a=0.2:s=1"];
    let stereo = make(&t, &dir, "st.mov", &[&noise[..], &["-af", "pan=stereo|c0=c0|c1=c0", "-c:a", "pcm_s24le"]].concat());
    let dual = make(&t, &dir, "dual.mov", &[&noise[..], &["-filter_complex", "[0:a]asplit=2[l][r]", "-map", "[l]", "-map", "[r]", "-c:a", "pcm_s24le"]].concat());
    let (a, b) = (run(&t, &stereo, &master()), run(&t, &dual, &master()));
    assert_eq!((a.loudness.len(), b.loudness.len()), (1, 1));
    assert_eq!(b.loudness[0].tracks, "1-2");
    assert!((a.loudness[0].integrated_lufs - b.loudness[0].integrated_lufs).abs() < 0.3, "{} / {}", a.loudness[0].integrated_lufs, b.loudness[0].integrated_lufs);
}

/// Fichier au format PAD France : la spec ne trouve aucun écart ; un MOV progressif en trouve.
#[test]
fn spec_pad_france() {
    let Some(t) = tools() else { return };
    let dir = TempDir::new("it").unwrap();
    let mut args: Vec<&str> = vec!["-f", "lavfi", "-i", "testsrc2=s=1920x1080:r=25:d=2", "-f", "lavfi", "-i", "sine=f=440:r=48000:d=2", "-filter_complex", "[1:a]asplit=8[a0][a1][a2][a3][a4][a5][a6][a7]", "-map", "0:v"];
    for m in ["[a0]", "[a1]", "[a2]", "[a3]", "[a4]", "[a5]", "[a6]", "[a7]"] {
        args.extend(["-map", m]);
    }
    args.extend([
        "-c:v", "mpeg2video", "-pix_fmt", "yuv422p", "-b:v", "50M", "-minrate", "50M", "-maxrate", "50M", "-bufsize", "17M", "-flags", "+ildct+ilme", "-top", "1", "-color_primaries", "bt709", "-color_trc", "bt709", "-colorspace",
        "bt709", "-c:a", "pcm_s24le", "-timecode", "10:00:00:00",
    ]);
    let pad = make(&t, &dir, "pad.mxf", &args);
    let mut p = inspecto_core::preset::Preset::from_json(include_str!("../../../presets/PAD_France_CST-RT-040.json")).unwrap().profile;
    // Mire de 2 s : seuls les écarts de spec nous intéressent ici.
    let r = run(&t, &pad, &p);
    let spec: Vec<String> = r.events.iter().filter(|e| e.check == "spec").map(|e| format!("{} / {}", e.label, e.detail)).collect();
    assert!(spec.is_empty(), "{spec:?}");
    assert!(r.spec.as_ref().is_some_and(|s| s.compliant));
    assert_eq!(r.loudness.len(), 4);

    let mov = make(&t, &dir, "web.mov", &[PICTURE, TONE, &["-c:v", "mpeg4", "-c:a", "aac"]].concat());
    p.set("loudness", false);
    let r = run(&t, &mov, &p);
    for want in ["Spec: container", "Spec: resolution", "Spec: video codec", "Spec: audio tracks", "Spec: audio codec"] {
        assert!(has(&r, want), "{want} manquant : {:?}", labels(&r));
    }
    assert!(r.spec.as_ref().is_some_and(|s| !s.compliant) && r.verdict == Verdict::Problem);
}

/// Bandes noires dont la taille change : signalées, et la hauteur utile est mesurée.
#[test]
fn variation_de_letterbox() {
    let Some(t) = tools() else { return };
    let dir = TempDir::new("it").unwrap();
    // Barres de 60 px, sauf entre 2 s et 3 s où celle du haut passe à 30 px.
    let vf = "testsrc2=s=640x360:r=25:d=5,drawbox=x=0:y=0:w=iw:h=60:color=black:t=fill:enable='not(between(t,2,3))',drawbox=x=0:y=0:w=iw:h=30:color=black:t=fill:enable='between(t,2,3)',drawbox=x=0:y=300:w=iw:h=60:color=black:t=fill";
    let f = make(&t, &dir, "lb.mov", &["-f", "lavfi", "-i", vf, "-c:v", "mpeg4", "-q:v", "2"]);
    let r = run(&t, &f, &master());
    let lb: Vec<_> = r.events.iter().filter(|e| e.check == "letterbox").collect();
    assert_eq!(lb.len(), 1, "{:?}", labels(&r));
    assert!((48..=52).contains(&lb[0].start_frame) && (73..=77).contains(&lb[0].end_frame) && lb[0].experimental);
    assert!(r.stats.as_ref().and_then(|s| s.active_height).is_some_and(|h| (236..=244).contains(&h)));
    // Letterbox constant : rien.
    let ok = make(&t, &dir, "ok.mov", &["-f", "lavfi", "-i", "testsrc2=s=640x360:r=25:d=3,drawbox=x=0:y=0:w=iw:h=60:color=black:t=fill,drawbox=x=0:y=300:w=iw:h=60:color=black:t=fill", "-c:v", "mpeg4", "-q:v", "2"]);
    assert!(!run(&t, &ok, &master()).events.iter().any(|e| e.check == "letterbox"));
}

/// Détecteur temporel (méthode 11.4) de bout en bout : un arrêt de 19 copies dans un plan qui
/// bouge est un seul « Freeze » (avertissement) ; le reste du plan ne donne rien. `loop` rend les
/// images 49 à 68 identiques (vérifié avec framemd5) : les copies sont 50 à 68.
#[test]
fn arret_sur_image_de_bout_en_bout() {
    let Some(t) = tools() else { return };
    let dir = TempDir::new("it").unwrap();
    let vf = "testsrc2=s=1280x720:r=25:d=4,loop=loop=19:size=1:start=50,format=yuv420p";
    let f = make(&t, &dir, "freeze.mkv", &["-f", "lavfi", "-i", vf, "-c:v", "ffv1"]);
    let r = run(&t, &f, &master());
    let temporal: Vec<_> = r.events.iter().filter(|e| e.check.starts_with("temporal.")).collect();
    assert_eq!(temporal.len(), 1, "{temporal:?}");
    let e = temporal[0];
    assert_eq!(e.check, "temporal.hold");
    assert_eq!(e.severity, inspecto_core::event::Severity::Warning);
    assert_eq!((e.start_frame, e.end_frame), (50, 68), "{e:?}");

    // Portion : le même arrêt, aux mêmes images et au même TC que sur le fichier entier ; rien
    // si la portion commence après lui.
    let part = analyze_part(&t, &f, &master(), None, Some((30, 90)), &|_| {}, &Control::new());
    let held: Vec<_> = part.events.iter().filter(|x| x.check.starts_with("temporal.")).collect();
    assert_eq!(held.len(), 1, "{held:?}");
    assert_eq!((held[0].start_frame, held[0].end_frame, &held[0].tc_in), (50, 68, &e.tc_in));
    assert_eq!(part.decoded_frames, 61);
    assert_eq!(part.part.as_ref().map(|z| (z.start, z.end)), Some((30, 90)));
    assert_eq!(part.total_frames(), r.total_frames());
    let after = analyze_part(&t, &f, &master(), None, Some((75, 110)), &|_| {}, &Control::new());
    assert!(!after.events.iter().any(|x| x.check.starts_with("temporal.")), "{:?}", labels(&after));
}

/// Une image noire insérée au milieu d'un plan est signalée, une ouverture au noir (fondu) non.
#[test]
fn image_noire_inseree_de_bout_en_bout() {
    let Some(t) = tools() else { return };
    let dir = TempDir::new("it").unwrap();
    let vf = "testsrc2=s=1280x720:r=25:d=4,fade=in:st=0:d=1,drawbox=x=0:y=0:w=iw:h=ih:color=black:t=fill:enable='eq(n,60)',format=yuv420p";
    let f = make(&t, &dir, "noir.mkv", &["-f", "lavfi", "-i", vf, "-c:v", "ffv1"]);
    let r = run(&t, &f, &master());
    let ins: Vec<_> = r.events.iter().filter(|e| e.check == "temporal.single_frame").collect();
    assert_eq!(ins.len(), 1, "{:?}", labels(&r));
    assert_eq!((ins[0].start_frame, ins[0].end_frame, ins[0].label.as_str()), (60, 60, "Black frame insertion"));
    assert!(!ins[0].experimental);
}

/// Zone non noire image par image en 1080p, après une amorce noire : les barres sont lues sur la
/// bonne image, et un bord sombre (Y=28) n'est pas pris pour une barre.
#[test]
fn zone_active_apres_amorce_noire() {
    let Some(t) = tools() else { return };
    let dir = TempDir::new("it").unwrap();
    let vf = "testsrc2=s=1920x1080:r=25:d=1,drawbox=x=0:y=0:w=iw:h=100:color=0x1c1c1c:t=fill,drawbox=x=0:y=960:w=iw:h=120:color=black:t=fill,format=yuv420p,lutyuv=y='if(between(val,26,30),28,val)',fade=in:st=0:d=0.4:color=black";
    let f = make(&t, &dir, "am.mkv", &["-f", "lavfi", "-i", vf, "-c:v", "ffv1", "-color_range", "tv"]);
    let m = inspecto_core::probe::probe(&t, &f).unwrap();
    let st = measure(&t, &f, &m.container, &m.video[0]);
    assert_eq!(st.len(), 25);
    assert!(st[0].crop.is_none(), "{:?}", st[0].crop);
    // Fin du fondu : barre du bas de 120 px, le bord sombre du haut compte comme image.
    let (_, _, y1, y2) = st[24].crop.expect("zone active");
    assert!(y1 <= 2 && (956..=962).contains(&y2), "{y1} {y2}");
    // Toutes les images non noires ont la même zone (pas de décalage).
    let lit: Vec<_> = st.iter().filter_map(|f| f.crop).collect();
    assert!(lit.iter().all(|c| c.3 == y2), "{lit:?}");
}

/// Une piste audio illisible n'est pas une « piste muette », et un fichier sans son le dit.
#[test]
fn passes_en_echec_visibles() {
    let Some(t) = tools() else { return };
    let dir = TempDir::new("it").unwrap();
    let mute = make(&t, &dir, "mos.mov", &[PICTURE, &["-c:v", "mpeg4"]].concat());
    let r = run(&t, &mute, &master());
    assert!(has(&r, "No audio stream"), "{:?}", labels(&r));
    let wav = make(&t, &dir, "son.wav", TONE);
    let r = run(&t, &wav, &master());
    assert!(has(&r, "No video stream") && r.verdict != Verdict::Failed, "{:?}", labels(&r));
}

/// Arrêt demandé : l'analyse rend la main vite et le dit.
#[test]
fn arret_rapide() {
    let Some(t) = tools() else { return };
    let dir = TempDir::new("it").unwrap();
    let f = make(&t, &dir, "long.mov", &["-f", "lavfi", "-i", "testsrc2=s=1280x720:r=25:d=40", "-f", "lavfi", "-i", "sine=f=440:r=48000:d=40", "-c:v", "libx264", "-preset", "ultrafast", "-c:a", "pcm_s16le"]);
    let ctl = std::sync::Arc::new(Control::new());
    let c2 = ctl.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(400));
        c2.cancel();
    });
    let t0 = std::time::Instant::now();
    let mut p = master();
    p.set("compare", false);
    let r = analyze_file(&t, &f, &p, None, &|_| {}, &ctl);
    assert!(t0.elapsed() < std::time::Duration::from_secs(5), "arrêt en {:?}", t0.elapsed());
    assert_eq!(r.error.as_deref(), Some("cancelled"));
}

/// La barre de progression suit la passe la plus lente : elle monte, n'atteint 100 % qu'à la fin,
/// et ne reste pas bloquée près de 100 % pendant que les mesures tournent encore.
#[test]
fn progression_suit_la_passe_la_plus_lente() {
    let Some(t) = tools() else { return };
    let dir = TempDir::new("prog").unwrap();
    let f = make(&t, &dir, "p.mov", &["-f", "lavfi", "-i", "testsrc2=s=1280x720:r=25:d=8", "-f", "lavfi", "-i", "sine=r=48000:d=8", "-c:v", "prores_ks", "-c:a", "pcm_s16le"]);
    let seen = std::sync::Mutex::new(Vec::new());
    let r = analyze_file(&t, &f, &master(), None, &|p| seen.lock().unwrap().push(p), &Control::new());
    assert!(r.error.is_none(), "{:?}", r.error);
    let v = seen.into_inner().unwrap();
    assert_eq!(v.last().copied(), Some(1.0));
    assert!(v.windows(2).all(|w| w[1] + 1e-6 >= w[0]), "{v:?}");
    // Pas plus d'un tiers des relevés à 99 % ou plus avant la fin.
    let high = v[..v.len() - 1].iter().filter(|p| **p >= 0.99).count();
    assert!(high * 3 <= v.len(), "{v:?}");
}

/// Échantillons aberrants au début du son (vu sur un rush de téléphone) : un défaut à part, et ni
/// la crête, ni le clipping, ni la loudness ne les comptent.
#[test]
fn echantillons_corrompus() {
    let Some(t) = tools() else { return };
    let dir = TempDir::new("corrupt").unwrap();
    let mut raw = Vec::new();
    for i in 0..48000 * 4 {
        let x = if i < 4800 { if i % 2 == 0 { 90000.0f32 } else { -90000.0 } } else { 0.3 * (i as f32 * 440.0 * std::f32::consts::TAU / 48000.0).sin() };
        raw.extend_from_slice(&x.to_le_bytes());
    }
    let rawp = dir.0.join("a.raw");
    std::fs::write(&rawp, raw).unwrap();
    let f = make(&t, &dir, "c.mov", &["-f", "f32le", "-ar", "48000", "-ac", "1", "-i", rawp.to_str().unwrap(), "-c:a", "pcm_f32le"]);
    let r = run(&t, &f, &master());
    assert!(has(&r, "corrupted audio samples"), "{:?}", labels(&r));
    assert!(!has(&r, "clipping"), "{:?}", labels(&r));
    let c = &r.audio[0];
    assert_eq!(c.corrupted_samples, 4800);
    assert!(c.peak_dbfs < -10.0 && c.peak_dbfs > -11.0, "crête {}", c.peak_dbfs);
    let l = &r.loudness[0];
    assert!(l.true_peak_dbtp < -9.0, "true peak {}", l.true_peak_dbtp);
}

/// Avertissements du logiciel de montage (contrôle optionnel) : bandeau bleu en travers du milieu
/// (Warp Stabilizer « Click Analyze to begin. ») et écran rouge fixe entre deux plans (Media
/// Offline), comme sur les exports Premiere de Noar ; rien sur une image normale ni sur un synthé
/// qui entre et sort dans le plan.
#[test]
fn avertissements_du_logiciel_de_montage() {
    let Some(t) = tools() else { return };
    let dir = TempDir::new("it").unwrap();
    let mut p = master();
    p.set("edit_warning", true);
    let warn = |r: &FileReport| r.events.iter().filter(|e| e.check == "edit_warning").map(|e| (e.label.clone(), e.start_frame, e.end_frame, e.experimental)).collect::<Vec<_>>();
    // Bandeau un peu transparent, texte blanc au centre.
    let vf = "testsrc2=s=640x360:r=25:d=2,drawbox=x=0:y=166:w=iw:h=22:color=0x1946DC@0.9:t=fill,drawbox=x=284:y=172:w=72:h=8:color=white:t=fill,format=yuv420p";
    let f = make(&t, &dir, "bandeau.mkv", &["-f", "lavfi", "-i", vf, "-c:v", "ffv1"]);
    assert_eq!(warn(&run(&t, &f, &p)), vec![("Editing software warning banner".to_string(), 0, 49, true)]);
    // Synthé de la même forme qui entre et sort au milieu du plan : pas un bandeau d'analyse.
    let vf = "testsrc2=s=640x360:r=25:d=2,drawbox=x=0:y=166:w=iw:h=22:color=0x1946DC@0.9:t=fill:enable='between(t,0.6,1.4)',format=yuv420p";
    let f = make(&t, &dir, "synthe.mkv", &["-f", "lavfi", "-i", vf, "-c:v", "ffv1"]);
    assert!(warn(&run(&t, &f, &p)).is_empty());
    // Plan, écran rouge en dégradé avec texte (12 images), plan.
    let red = "color=c=0xE24A4C:s=640x360:r=25:d=0.48,drawbox=x=0:y=180:w=iw:h=180:color=0x80282E@0.6:t=fill,drawbox=x=120:y=110:w=200:h=10:color=white:t=fill,drawbox=x=120:y=140:w=260:h=10:color=white:t=fill";
    let vf = format!("testsrc2=s=640x360:r=25:d=1[a];{red}[b];testsrc2=s=640x360:r=25:d=1[c];[a][b][c]concat=n=3,format=yuv420p");
    let f = make(&t, &dir, "offline.mkv", &["-f", "lavfi", "-i", &vf, "-c:v", "ffv1"]);
    assert_eq!(warn(&run(&t, &f, &p)), vec![("Media offline screen".to_string(), 25, 36, true)]);
    // Image normale (mire en mouvement) : rien.
    let f = make(&t, &dir, "mire.mkv", &["-f", "lavfi", "-i", "testsrc2=s=640x360:r=25:d=2,format=yuv420p", "-c:v", "ffv1"]);
    assert!(warn(&run(&t, &f, &p)).is_empty());
}

/// Les mesures de niveau calculées par inspecto (0.10.0) sont celles du filtre `signalstats` de
/// FFmpeg, image par image, sur des formats variés : 4:2:2 10 bits en 1080p (calcul en bandes),
/// 4:2:0 8 bits, 4:4:4 avec alpha, RVB, 4:2:2 12 bits de taille impaire, JPEG plage pleine, 4:1:1.
#[test]
fn niveaux_identiques_a_signalstats() {
    let Some(t) = tools() else { return };
    let dir = TempDir::new("it").unwrap();
    // Valeurs poussées hors plage, aplats (lignes répétées) et couleurs saturées.
    let src = "testsrc2=s=1920x1080:r=25:d=0.4,noise=alls=12:allf=t,lutyuv=y='val*1.25-20':u='val*1.4-50',drawbox=x=0:y=600:w=iw:h=200:color=0x20e040:t=fill";
    let cases: Vec<(&str, String, Vec<&str>)> = vec![
        ("hq.mov", src.into(), vec!["-c:v", "prores_ks", "-profile:v", "3", "-pix_fmt", "yuv422p10le"]),
        ("h.mp4", src.replace("1920x1080", "1280x720"), vec!["-c:v", "libx264", "-pix_fmt", "yuv420p", "-crf", "10"]),
        ("a.mov", src.replace("1920x1080", "640x360"), vec!["-c:v", "prores_ks", "-profile:v", "4", "-pix_fmt", "yuva444p10le"]),
        ("rgb.mov", src.replace("1920x1080", "640x360"), vec!["-c:v", "png", "-pix_fmt", "rgb24"]),
        ("p12.mkv", src.replace("1920x1080", "723x405"), vec!["-c:v", "ffv1", "-pix_fmt", "yuv422p12le"]),
        ("j.avi", src.replace("1920x1080", "640x360"), vec!["-c:v", "mjpeg", "-pix_fmt", "yuvj420p", "-q:v", "2"]),
        ("dv.mov", src.replace("1920x1080", "720x480").replace("r=25", "r=30000/1001"), vec!["-c:v", "dvvideo", "-pix_fmt", "yuv411p"]),
        // 16 bits, chroma à 0 : écart de chroma maximal (somme des carrés au-delà de 2^31).
        ("p16.mkv", format!("{},format=yuv444p16le,lutyuv=u=0:v=0", src.replace("1920x1080", "320x180")), vec!["-c:v", "ffv1", "-pix_fmt", "yuv444p16le"]),
    ];
    let mut tame = true;
    for (name, vf, codec) in &cases {
        let mut args = vec!["-f", "lavfi", "-i", vf.as_str()];
        args.extend(codec.iter());
        let f = make(&t, &dir, name, &args);
        let m = inspecto_core::probe::probe(&t, &f).unwrap();
        let v = &m.video[0];
        let got = measure(&t, &f, &m.container, v);
        let pre = inspecto_core::stats::measure_format(v).convert;
        let meta = dir.0.join(format!("{name}.txt"));
        let graph = format!("[0:{}]{pre}signalstats=stat=vrep+brng,metadata=mode=print:file='{}'[o]", v.index, meta.display());
        let st = Command::new(&t.ffmpeg).args(["-v", "error", "-i"]).arg(&f).args(["-filter_complex", &graph, "-map", "[o]", "-f", "null", "-"]).status().unwrap();
        assert!(st.success());
        let txt = std::fs::read_to_string(&meta).unwrap();
        let want = inspecto_core::stats::parse(txt.lines().map(String::from));
        assert_eq!(got.len(), want.len(), "{name}");
        for (i, (g, w)) in got.iter().zip(&want).enumerate() {
            let a = (g.ymin, g.ylow, g.yavg, g.yhigh, g.ymax, g.satavg, g.sathigh, g.satmax, g.brng, g.vrep);
            let b = (w.ymin, w.ylow, w.yavg, w.yhigh, w.ymax, w.satavg, w.sathigh, w.satmax, w.brng, w.vrep);
            assert_eq!(a, b, "{name} frame {i}");
        }
        tame &= !(want.iter().any(|w| w.brng > 0.0) && want.iter().any(|w| w.vrep > 0.0));
    }
    assert!(!tame, "test values too tame: no out-of-range pixel or repeated line anywhere");
}

/// La luminance livrée aux détecteurs, calculée depuis le plan Y, est celle du `format=gray` de
/// FFmpeg, image par image et dans l'ordre, sur des formats variés dont une source entrelacée.
/// Seule exception voulue : une source étiquetée BT.709 sans primaires, pour laquelle FFmpeg passe
/// par le RVB (identique sur une image sans couleur).
#[test]
fn luminance_comme_format_gray() {
    let Some(t) = tools() else { return };
    let dir = TempDir::new("it").unwrap();
    let src = "testsrc2=s=1920x1080:r=25:d=0.2,noise=alls=12:allf=t,lutyuv=y='val*1.25-20'";
    let cases: Vec<(&str, String, Vec<&str>)> = vec![
        ("hq.mov", src.into(), vec!["-c:v", "prores_ks", "-profile:v", "3", "-pix_fmt", "yuv422p10le"]),
        ("h.mp4", src.replace("1920x1080", "1280x720"), vec!["-c:v", "libx264", "-pix_fmt", "yuv420p", "-crf", "10"]),
        ("a.mov", src.replace("1920x1080", "640x360"), vec!["-c:v", "prores_ks", "-profile:v", "4", "-pix_fmt", "yuva444p10le"]),
        ("p12.mkv", src.replace("1920x1080", "723x405"), vec!["-c:v", "ffv1", "-pix_fmt", "yuv422p12le"]),
        ("j.avi", src.replace("1920x1080", "640x360"), vec!["-c:v", "mjpeg", "-pix_fmt", "yuvj420p", "-q:v", "2"]),
        ("pc.mkv", src.replace("1920x1080", "640x360"), vec!["-c:v", "ffv1", "-pix_fmt", "yuv420p", "-color_range", "pc"]),
        ("dv.mov", src.replace("1920x1080", "720x480").replace("r=25", "r=30000/1001"), vec!["-c:v", "dvvideo", "-pix_fmt", "yuv411p"]),
        ("p16.mkv", src.replace("1920x1080", "320x180"), vec!["-c:v", "ffv1", "-pix_fmt", "yuv444p16le"]),
        ("709.mov", src.replace("1920x1080", "1280x720"), vec!["-c:v", "prores_ks", "-pix_fmt", "yuv422p10le", "-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709"]),
        ("i.mxf", src.replace("d=0.2", "d=0.4"), vec!["-c:v", "mpeg2video", "-pix_fmt", "yuv422p", "-flags", "+ilme+ildct", "-top", "1", "-colorspace", "bt709", "-b:v", "30M"]),
        ("ig.mxf", format!("{src},hue=s=0"), vec!["-c:v", "mpeg2video", "-pix_fmt", "yuv422p", "-colorspace", "bt709", "-b:v", "30M"]),
    ];
    for (name, vf, codec) in &cases {
        let mut args = vec!["-f", "lavfi", "-i", vf.as_str()];
        args.extend(codec.iter());
        let f = make(&t, &dir, name, &args);
        let m = inspecto_core::probe::probe(&t, &f).unwrap();
        let v = &m.video[0];
        let mut got: Vec<u8> = Vec::new();
        inspecto_core::frames::for_each_frame(&t, &f, &m.container, v, None, &Control::new(), |_, pic| got.extend_from_slice(pic.gray)).unwrap();
        let out = Command::new(&t.ffmpeg).args(["-v", "error", "-i"]).arg(&f).args(["-map", &format!("0:{}", v.index), "-vf", "format=gray", "-f", "rawvideo", "-pix_fmt", "gray", "-"]).output().unwrap();
        assert!(out.status.success());
        assert_eq!(got.len(), out.stdout.len(), "{name}");
        let diff = got.iter().zip(&out.stdout).filter(|(a, b)| a != b).count();
        let max = got.iter().zip(&out.stdout).map(|(a, b)| a.abs_diff(*b)).max().unwrap_or(0);
        eprintln!("{name}: {diff} / {} pixels differ, max {max}", got.len());
        if name.starts_with("i") {
            // Source étiquetée BT.709 sans primaires : FFmpeg passe par le RVB, la luminance
            // dépend de la chroma (écart sur les couleurs saturées, voir `frames`). Sur une image
            // sans couleur (`ig.mxf`), l'écart reste dans l'arrondi.
            assert!(*name != "ig.mxf" || max <= 2, "{name}: max {max}");
        } else {
            assert_eq!(diff, 0, "{name}: {diff} pixels differ");
        }
    }
}
