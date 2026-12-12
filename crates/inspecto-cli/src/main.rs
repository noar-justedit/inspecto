//! inspecto en ligne de commande : analyse des fichiers ou des dossiers et écrit le rapport.
//! Sert aux tests et au traitement sans interface.

use inspecto_core::analyze::{self, Verdict};
use inspecto_core::profile::{param, Profile, ProfileKind, CATALOG, PARAMS};
use inspecto_core::report;
use inspecto_core::tools::Tools;
use std::path::PathBuf;
use inspecto_core::control::Control;

const USAGE: &str = "usage: inspecto [options] <files or folders>...
  --profile rushes|master   ready-made profile (default: rushes)
  --preset <file.json>      preset exported from inspecto (replaces --profile)
  --standard <id>           loudness standard (see --list-standards)
  --spec <file.json>        delivery spec to compare the files with (turns the 'spec' check on)
  --enable <check>          add a check (repeatable)
  --disable <check>         remove a check (repeatable)
  --set <setting>=<value>   change a detection setting (repeatable)
  --format <list>           report formats, comma separated: html,json,csv,pdf (default html,json,csv)
  --reference <file>        source file for the 'compare' check
  --range <in>-<out>        analyse only this part of each file: source timecodes
                            (01:00:10:00-01:02:00:00) or frame numbers from the first frame
                            (250-3000), both included
  --out <folder>            report folder (default: current folder)
  --name <stem>             report file name (default: inspecto_<file>_<UTC date-time>;
                            an existing report with that name is replaced)
  --no-thumbnails           skip event thumbnails
  --dump-sharpness          also write the sharpness of every measured frame, area by area
                            (<report name>_sharpness_<file>.csv: numbers only, no picture)
  --list-checks             list check identifiers
  --list-settings           list detection settings and their defaults
  --list-standards          list loudness standards

exit code: 0 all OK, 1 something to check, 2 a problem or an unreadable file, 3 wrong usage or FFmpeg not found";

fn main() {
    match run() {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("inspecto: {e}");
            std::process::exit(3);
        }
    }
}

/// Valeur obligatoire d'une option (texte).
fn value(args: &mut impl Iterator<Item = std::ffi::OsString>, opt: &str) -> anyhow::Result<String> {
    let v = args.next().ok_or_else(|| anyhow::anyhow!("{opt} expects a value"))?;
    v.into_string().map_err(|_| anyhow::anyhow!("{opt}: value is not valid text"))
}

/// Valeur obligatoire d'une option (chemin : accepte les noms non UTF-8).
fn path_value(args: &mut impl Iterator<Item = std::ffi::OsString>, opt: &str) -> anyhow::Result<PathBuf> {
    args.next().map(PathBuf::from).ok_or_else(|| anyhow::anyhow!("{opt} expects a path"))
}

fn run() -> anyhow::Result<i32> {
    // args_os : un chemin dont le nom n'est pas en UTF-8 (vieux volume, Windows) reste utilisable.
    let mut args = std::env::args_os().skip(1);
    let mut preset_given = false;
    let mut profile_given = false;
    let mut base = Profile::new(ProfileKind::Rushes);
    let (mut standard, mut spec): (Option<String>, Option<PathBuf>) = (None, None);
    let (mut enable, mut disable) = (Vec::new(), Vec::new());
    let mut sets: Vec<(String, f64)> = Vec::new();
    let mut formats = report::Formats::default();
    let mut reference: Option<PathBuf> = None;
    let mut out = PathBuf::from(".");
    let mut name: Option<String> = None;
    let mut range: Option<String> = None;
    let mut thumbs = true;
    let mut dump = false;
    let mut inputs = Vec::new();
    while let Some(raw) = args.next() {
        let Some(a) = raw.to_str().map(str::to_owned) else {
            inputs.push(PathBuf::from(raw));
            continue;
        };
        match a.as_str() {
            "--profile" => {
                // Un préréglage contient déjà son profil : les deux ensemble seraient ambigus.
                anyhow::ensure!(!preset_given, "--profile and --preset cannot be combined");
                profile_given = true;
                base = match value(&mut args, &a)?.as_str() {
                    "master" => Profile::new(ProfileKind::Master),
                    "rushes" => Profile::new(ProfileKind::Rushes),
                    other => anyhow::bail!("unknown profile {other} (rushes, master)"),
                }
            }
            "--enable" | "--disable" => {
                let id = value(&mut args, &a)?;
                if !CATALOG.iter().any(|d| d.id == id) {
                    anyhow::bail!("unknown check {id} (see --list-checks)");
                }
                if a == "--enable" { enable.push(id) } else { disable.push(id) }
            }
            "--standard" => {
                let id = value(&mut args, &a)?;
                if inspecto_core::loudness::standard(&id).is_none() {
                    anyhow::bail!("unknown loudness standard {id} (see --list-standards)");
                }
                standard = Some(id);
            }
            "--spec" => spec = Some(path_value(&mut args, &a)?),
            "--preset" => {
                anyhow::ensure!(!profile_given, "--profile and --preset cannot be combined");
                preset_given = true;
                let f = path_value(&mut args, &a)?;
                let txt = std::fs::read_to_string(&f).map_err(|e| anyhow::anyhow!("{}: {e}", f.display()))?;
                base = inspecto_core::preset::Preset::from_json(&txt).map_err(|e| anyhow::anyhow!("{}: {e}", f.display()))?.profile;
            }
            "--list-standards" => {
                for s in inspecto_core::loudness::STANDARDS {
                    println!("{:14} {:6.1} LUFS {:>5}  {:5.1} dBTP  {}", s.id, s.target, s.tolerance.map(|t| format!("±{t}")).unwrap_or_default(), s.true_peak, s.label);
                }
                return Ok(0);
            }
            "--format" => {
                let list = value(&mut args, &a)?;
                formats = report::Formats { html: false, json: false, csv: false, pdf: false };
                for f in list.split(',') {
                    match f.trim() {
                        "html" => formats.html = true,
                        "json" => formats.json = true,
                        "csv" => formats.csv = true,
                        "pdf" => formats.pdf = true,
                        other => anyhow::bail!("unknown report format {other} (html, json, csv, pdf)"),
                    }
                }
            }
            "--set" => {
                let s = value(&mut args, &a)?;
                let (k, v) = s.split_once('=').ok_or_else(|| anyhow::anyhow!("--set expects setting=value"))?;
                if param(k).is_none() {
                    anyhow::bail!("unknown setting {k} (see --list-settings)");
                }
                let v: f64 = v.parse().map_err(|_| anyhow::anyhow!("--set {k}: not a number"))?;
                anyhow::ensure!(v.is_finite(), "--set {k}: not a number");
                sets.push((k.to_string(), v));
            }
            "--list-settings" => {
                for d in PARAMS {
                    println!("{:22} {:>8} {:>8} {:6} {}", d.id, d.rushes, d.master, d.unit, d.label);
                }
                return Ok(0);
            }
            "--reference" => reference = Some(path_value(&mut args, &a)?),
            "--out" => out = path_value(&mut args, &a)?,
            "--name" => name = Some(value(&mut args, &a)?),
            "--range" => {
                let v = value(&mut args, &a)?;
                anyhow::ensure!(v.split_once('-').is_some(), "--range expects <in>-<out>");
                range = Some(v);
            }
            "--no-thumbnails" => thumbs = false,
            "--dump-sharpness" => dump = true,
            "--list-checks" => {
                for d in CATALOG {
                    println!("{:14} {:10} {}{}", d.id, d.group, d.label, if d.experimental { " (experimental)" } else { "" });
                }
                return Ok(0);
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(0);
            }
            opt if opt.starts_with("--") => anyhow::bail!("unknown option {opt}\n{USAGE}"),
            _ => inputs.push(PathBuf::from(raw)),
        }
    }
    for i in &inputs {
        if !i.exists() {
            eprintln!("inspecto: {} not found, skipped", i.display());
        }
    }
    let files = analyze::collect_media(&inputs);
    if files.is_empty() {
        anyhow::bail!("no media file to analyse\n{USAGE}");
    }
    let mut profile = base;
    if let Some(id) = &standard {
        profile.apply_standard(id);
    }
    if let Some(f) = &spec {
        let txt = std::fs::read_to_string(f).map_err(|e| anyhow::anyhow!("{}: {e}", f.display()))?;
        profile.spec = Some(inspecto_core::spec::DeliverySpec::from_json(&txt).map_err(|e| anyhow::anyhow!("{}: {e}", f.display()))?);
        profile.set("spec", true);
    }
    for e in &enable {
        profile.set(e, true);
    }
    for d in &disable {
        profile.set(d, false);
    }
    for (k, v) in &sets {
        profile.set_value(k, *v);
    }
    if reference.is_some() {
        profile.set("compare", true);
    }
    if dump {
        inspecto_core::sharpness::DUMP.store(true, std::sync::atomic::Ordering::Relaxed);
        std::fs::create_dir_all(&out)?;
    }
    let tools = Tools::locate()?;
    let ctl = Control::new();
    let mut reports = Vec::new();
    for f in &files {
        let part = match &range {
            Some(spec) => match part_of(&tools, f, spec) {
                Ok(p) => Some(p),
                Err(e) => anyhow::bail!("{}: {e}", f.display()),
            },
            None => None,
        };
        let r = analyze::analyze_part(&tools, f, &profile, reference.as_deref(), part, &|_| {}, &ctl);
        eprintln!(
            "{:<40} {:>8}  {} errors, {} warnings, {} info  ({:.1} s){}",
            r.name,
            format!("{:?}", r.verdict),
            r.count(inspecto_core::event::Severity::Error),
            r.count(inspecto_core::event::Severity::Warning),
            r.count(inspecto_core::event::Severity::Info),
            r.seconds,
            r.error.as_ref().map(|e| format!("  {e}")).unwrap_or_default()
        );
        for t in &r.timings {
            eprintln!("  {:<52} {:>7.1} s  {}", t.step, t.seconds, t.detail);
        }
        if let Some(csv) = &r.sharpness_dump {
            let stem = std::path::Path::new(&r.name).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            let csv_only = report::Formats { html: false, json: false, csv: true, pdf: false };
            let p = out.join(format!("{}.csv", report::free_stem(&out, &format!("{}_sharpness_{stem}", name.as_deref().unwrap_or("inspecto")), csv_only)));
            // Une mesure qui ne s'écrit pas ne doit pas faire perdre l'analyse du lot.
            match p.parent().map(std::fs::create_dir_all).unwrap_or(Ok(())).and_then(|_| std::fs::write(&p, csv)) {
                Ok(()) => eprintln!("sharpness: {}", p.display()),
                Err(e) => eprintln!("sharpness: could not write {}: {e}", p.display()),
            }
        }
        reports.push(r);
    }
    analyze::batch_checks(&mut reports, &profile);
    if thumbs {
        report::add_thumbnails(&tools, &mut reports, &inspecto_core::control::Control::new(), &|_, _| {});
    }
    let name = name.unwrap_or_else(|| report::default_stem(&reports));
    for p in report::write_all(&reports, &out, &name, formats)? {
        eprintln!("report: {}", p.display());
    }
    let worst = reports.iter().map(|r| match r.verdict {
        Verdict::Ok => 0,
        Verdict::Check => 1,
        Verdict::Problem | Verdict::Failed => 2,
    });
    Ok(worst.max().unwrap_or(0))
}

/// Portion `<in>-<out>` d'un fichier : TC source ou numéros d'image depuis la première image,
/// bornes comprises. Rend les images relatives au début du fichier.
fn part_of(tools: &Tools, f: &std::path::Path, spec: &str) -> anyhow::Result<(i64, i64)> {
    let (a, b) = spec.split_once('-').ok_or_else(|| anyhow::anyhow!("--range expects <in>-<out>"))?;
    let (a, b) = (a.trim(), b.trim());
    let frame = |s: &str| -> anyhow::Result<i64> {
        if s.chars().all(|c| c.is_ascii_digit()) {
            return Ok(s.parse()?);
        }
        let info = inspecto_core::probe::probe(tools, f)?;
        let (base, start) = info.tc_origin();
        let n = base.parse(s).ok_or_else(|| anyhow::anyhow!("--range: {s} is not a timecode at {} fps", base.fps))?;
        anyhow::ensure!(n >= start, "--range: {s} is before the start of the file");
        Ok(n - start)
    };
    let (a, b) = (frame(a)?, frame(b)?);
    anyhow::ensure!(a <= b, "--range: the end is before the start");
    Ok((a, b))
}
