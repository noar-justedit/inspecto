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
  --out <folder>            report folder (default: current folder)
  --name <stem>             report file name (default: inspecto_report)
  --no-thumbnails           skip event thumbnails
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

fn run() -> anyhow::Result<i32> {
    let mut args = std::env::args().skip(1);
    let mut base = Profile::new(ProfileKind::Rushes);
    let (mut standard, mut spec): (Option<String>, Option<PathBuf>) = (None, None);
    let (mut enable, mut disable) = (Vec::new(), Vec::new());
    let mut sets: Vec<(String, f64)> = Vec::new();
    let mut formats = report::Formats::default();
    let mut reference: Option<PathBuf> = None;
    let mut out = PathBuf::from(".");
    let mut name = "inspecto_report".to_string();
    let mut thumbs = true;
    let mut inputs = Vec::new();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--profile" => {
                base = match args.next().as_deref() {
                    Some("master") => Profile::new(ProfileKind::Master),
                    Some("rushes") => Profile::new(ProfileKind::Rushes),
                    other => anyhow::bail!("unknown profile {} (rushes, master)", other.unwrap_or("")),
                }
            }
            "--enable" | "--disable" => {
                let id = args.next().unwrap_or_default();
                if !CATALOG.iter().any(|d| d.id == id) {
                    anyhow::bail!("unknown check {id} (see --list-checks)");
                }
                if a == "--enable" { enable.push(id) } else { disable.push(id) }
            }
            "--standard" => {
                let id = args.next().unwrap_or_default();
                if inspecto_core::loudness::standard(&id).is_none() {
                    anyhow::bail!("unknown loudness standard {id} (see --list-standards)");
                }
                standard = Some(id);
            }
            "--spec" => spec = args.next().map(PathBuf::from),
            "--preset" => {
                let f = PathBuf::from(args.next().unwrap_or_default());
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
                let list = args.next().unwrap_or_default();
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
                let s = args.next().unwrap_or_default();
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
            "--reference" => reference = args.next().map(PathBuf::from),
            "--out" => out = args.next().map(PathBuf::from).unwrap_or(out),
            "--name" => name = args.next().unwrap_or(name),
            "--no-thumbnails" => thumbs = false,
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
            _ => inputs.push(PathBuf::from(a)),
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
    let tools = Tools::locate()?;
    let ctl = Control::new();
    let mut reports = Vec::new();
    for f in &files {
        let r = analyze::analyze_file(&tools, f, &profile, reference.as_deref(), &|_| {}, &ctl);
        eprintln!(
            "{:<40} {:>8?}  {} errors, {} warnings, {} info  ({:.1} s){}",
            r.name,
            r.verdict,
            r.count(inspecto_core::event::Severity::Error),
            r.count(inspecto_core::event::Severity::Warning),
            r.count(inspecto_core::event::Severity::Info),
            r.seconds,
            r.error.as_ref().map(|e| format!("  {e}")).unwrap_or_default()
        );
        reports.push(r);
    }
    analyze::batch_checks(&mut reports, &profile);
    if thumbs {
        for r in reports.iter_mut() {
            report::add_thumbnails(&tools, r);
        }
    }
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
