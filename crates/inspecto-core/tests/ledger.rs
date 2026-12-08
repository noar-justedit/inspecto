//! Validation du détecteur temporel sur les fichiers de mesures de Manuel López
//! (`*_transitions.csv` de son script v11.4) : chaque paire doit recevoir sa décision.
//! Même chose pour les insertions d'images unies (`*_insertions.csv` du script v11.6).
//! Ses fichiers sont confidentiels, hors dépôt :
//! `INSPECTO_LEDGER=<fichier.csv> INSPECTO_LEDGER_FPS=24 cargo test -p inspecto-core --test ledger -- --ignored`
//! `INSPECTO_INSERTIONS=<fichier.csv> cargo test -p inspecto-core --test ledger -- --ignored`

use inspecto_core::temporal::{classify, insertions, Pair, Tone, Uniform};
use std::collections::BTreeMap;

#[test]
#[ignore]
fn decisions_identiques_au_script_11_4() {
    let Ok(path) = std::env::var("INSPECTO_LEDGER") else { return };
    let fps: i64 = std::env::var("INSPECTO_LEDGER_FPS").ok().and_then(|v| v.parse().ok()).unwrap_or(25);
    let txt = std::fs::read_to_string(&path).unwrap();
    let mut lines = txt.lines();
    let hdr: Vec<&str> = lines.next().unwrap().split(',').collect();
    let col = |n: &str| hdr.iter().position(|h| *h == n).unwrap();
    let (cf, cc, cm, cch, cl, clg, cs, csh) = (col("frame"), col("cut"), col("mad"), col("changed_ge_3"), col("local_mad_max"), col("legacy_mad"), col("repeat_status"), col("shot"));
    let rows: Vec<Vec<&str>> = lines.map(|l| l.split(',').collect()).collect();
    let num = |r: &Vec<&str>, c: usize| r[c].parse::<f64>().unwrap_or(0.0);
    let base: i64 = rows[0][cf].parse::<i64>().unwrap() - 1;
    let mut pairs: Vec<Pair> = rows.iter().map(|r| Pair::new(num(r, cm), num(r, cl), num(r, cch))).collect();
    let legacy: Vec<f64> = rows.iter().map(|r| num(r, clg)).collect();
    // Plans du fichier : le premier commence au début de la plage, les autres à leur coupe.
    let mut shots: BTreeMap<i64, (i64, i64)> = BTreeMap::new();
    for r in &rows {
        let f = r[cf].parse::<i64>().unwrap() - base;
        let s: i64 = r[csh].parse().unwrap();
        let e = shots.entry(s).or_insert((if s == 1 { 0 } else { f }, f));
        if r[cc] == "1" {
            e.0 = f;
        }
        e.1 = e.1.max(f);
    }
    let shots: Vec<(i64, i64)> = shots.into_values().collect();
    classify(&mut pairs, &legacy, &shots, fps);
    let wrong: Vec<String> = rows.iter().zip(&pairs).filter(|(r, p)| r[cs] != p.status.name()).map(|(r, p)| format!("{} {} -> {}", r[cf], r[cs], p.status.name())).collect();
    assert!(wrong.is_empty(), "{} decisions differ, e.g. {:?}", wrong.len(), &wrong[..wrong.len().min(10)]);
}

#[test]
#[ignore]
fn insertions_identiques_au_script_11_6() {
    let Ok(path) = std::env::var("INSPECTO_INSERTIONS") else { return };
    let txt = std::fs::read_to_string(&path).unwrap();
    let mut lines = txt.lines();
    let hdr: Vec<&str> = lines.next().unwrap().split(',').collect();
    let col = |n: &str| hdr.iter().position(|h| *h == n).unwrap();
    let (cf, cm, cmin, cmax, csd, clo, chi, cb, ct, ck, cmad, cs) = (
        col("frame"),
        col("mean_luma"),
        col("min_luma"),
        col("max_luma"),
        col("std_luma"),
        col("tile_min_mean"),
        col("tile_max_mean"),
        col("strict_black_candidate"),
        col("tolerant_black_candidate"),
        col("uniform_kind"),
        col("entry_mad"),
        col("status"),
    );
    let rows: Vec<Vec<&str>> = lines.map(|l| l.split(',').collect()).collect();
    let num = |r: &Vec<&str>, c: usize| r[c].parse::<f64>().unwrap_or(0.0);
    let uni: Vec<Uniform> = rows.iter().map(|r| Uniform::classify(num(r, cm), r[cmin].parse().unwrap(), r[cmax].parse().unwrap(), num(r, csd), num(r, clo), num(r, chi))).collect();
    // Le classement image par image d'abord : mêmes candidats que le script.
    let tone = |t: Option<Tone>| match t {
        Some(Tone::Black) => "black",
        Some(Tone::White) => "white",
        Some(Tone::Solid) => "solid",
        None => "",
    };
    let spatial: Vec<String> = rows
        .iter()
        .zip(&uni)
        .filter(|(r, u)| (r[cb] == "1") != u.black || (r[ct] == "1") != u.flat || r[ck] != tone(u.kind))
        .map(|(r, u)| format!("{} {}/{}/{} -> {}/{}/{}", r[cf], r[cb], r[ct], r[ck], u.black, u.flat, tone(u.kind)))
        .collect();
    assert!(spatial.is_empty(), "{} classifications differ, e.g. {:?}", spatial.len(), &spatial[..spatial.len().min(10)]);
    let mads: Vec<f64> = rows.iter().skip(1).map(|r| num(r, cmad)).collect();
    let (found, status) = insertions(&uni, &mads);
    let wrong: Vec<String> = rows.iter().zip(&status).filter(|(r, s)| r[cs] != **s).map(|(r, s)| format!("{} {} -> {}", r[cf], r[cs], s)).collect();
    assert!(wrong.is_empty(), "{} statuses differ, e.g. {:?}", wrong.len(), &wrong[..wrong.len().min(10)]);
    eprintln!("{} insertion(s) accepted", found.len());
}
