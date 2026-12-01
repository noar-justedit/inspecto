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
  --enable <check>          add a check (repeatable)
  --disable <check>         remove a check (repeatable)
  --set <setting>=<value>   change a detection setting (repeatable)
  --format <list>           report formats, comma separated: html,json,csv,pdf (default html,json,csv)
  --reference <file>        source file for the 'compare' check
  --out <folder>            report folder (default: current folder)
  --name <stem>             report file name (default: inspecto_report)
  --no-thumbnails           skip event thumbnails
  --list-checks             list check identifiers
  --list-settings           list detection settings and their defaults";

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let mut kind = ProfileKind::Rushes;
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
                kind = match args.next().as_deref() {
                    Some("master") => ProfileKind::Master,
                    Some("rushes") => ProfileKind::Rushes,
                    _ => anyhow::bail!("{USAGE}"),
                }
            }
            "--enable" => enable.extend(args.next()),
            "--disable" => disable.extend(args.next()),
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
                sets.push((k.to_string(), v.parse().map_err(|_| anyhow::anyhow!("--set {k}: not a number"))?));
            }
            "--list-settings" => {
                for d in PARAMS {
                    println!("{:22} {:>8} {:>8} {:6} {}", d.id, d.rushes, d.master, d.unit, d.label);
                }
                return Ok(());
            }
            "--reference" => reference = args.next().map(PathBuf::from),
            "--out" => out = args.next().map(PathBuf::from).unwrap_or(out),
            "--name" => name = args.next().unwrap_or(name),
            "--no-thumbnails" => thumbs = false,
            "--list-checks" => {
                for d in CATALOG {
                    println!("{:14} {:10} {}{}", d.id, d.group, d.label, if d.experimental { " (experimental)" } else { "" });
                }
                return Ok(());
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            _ => inputs.push(PathBuf::from(a)),
        }
    }
    let files = analyze::collect_media(&inputs);
    if files.is_empty() {
        eprintln!("{USAGE}");
        std::process::exit(2);
    }
    let mut profile = Profile::new(kind);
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
    std::process::exit(worst.max().unwrap_or(0));
}
