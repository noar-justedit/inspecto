//! Validation du détecteur temporel sur les fichiers de mesures de Manuel López (script v11.11) :
//! - `*_transitions.csv` : chaque paire doit recevoir sa décision ;
//! - `*_insertions.csv` : mêmes images unies, mêmes insertions ;
//! - `*_markers.txt` : mêmes repères finaux, texte compris.
//!
//! Ses fichiers sont confidentiels, hors dépôt :
//! `INSPECTO_LEDGER=<transitions.csv> INSPECTO_LEDGER_FPS=24 cargo test -p inspecto-core --test ledger -- --ignored`
//! `INSPECTO_INSERTIONS=<insertions.csv> cargo test -p inspecto-core --test ledger -- --ignored`
//! Avec les trois variables (`INSPECTO_MARKERS=<markers.txt>` en plus), les repères sont comparés.

use inspecto_core::temporal::{classify, final_markers, insertions, Pair, Rate, Tone, Uniform};
use inspecto_core::timecode::TcBase;
use std::collections::BTreeMap;

struct Ledger {
    rows: Vec<Vec<String>>,
    frame: usize,
    status: usize,
    pairs: Vec<Pair>,
    legacy: Vec<f64>,
    shots: Vec<(i64, i64)>,
}

fn read_csv(path: &str) -> (Vec<String>, Vec<Vec<String>>) {
    let txt = std::fs::read_to_string(path).unwrap();
    let mut lines = txt.lines();
    let hdr = lines.next().unwrap().split(',').map(String::from).collect();
    (hdr, lines.map(|l| l.split(',').map(String::from).collect()).collect())
}

fn col(hdr: &[String], n: &str) -> usize {
    hdr.iter().position(|h| h == n).unwrap_or_else(|| panic!("column {n}"))
}

fn num(r: &[String], c: usize) -> f64 {
    r[c].parse::<f64>().unwrap_or(0.0)
}

fn ledger(path: &str) -> Ledger {
    let (hdr, rows) = read_csv(path);
    let (cf, cc, cm, cch, cl, clg, cs, csh) = (col(&hdr, "frame"), col(&hdr, "cut"), col(&hdr, "mad"), col(&hdr, "changed_ge_3"), col(&hdr, "local_mad_max"), col(&hdr, "legacy_mad"), col(&hdr, "repeat_status"), col(&hdr, "shot"));
    let base: i64 = rows[0][cf].parse::<i64>().unwrap() - 1;
    let pairs = rows.iter().map(|r| Pair::new(num(r, cm), num(r, cl), num(r, cch))).collect();
    let legacy = rows.iter().map(|r| num(r, clg)).collect();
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
    Ledger { rows, frame: cf, status: cs, pairs, legacy, shots: shots.into_values().collect() }
}

/// Mesures d'uniformité par image et écarts d'entrée du fichier `_insertions.csv`.
fn uniform(path: &str) -> (Vec<Vec<String>>, Vec<Uniform>, Vec<f64>, [usize; 6]) {
    let (hdr, rows) = read_csv(path);
    let c = |n| col(&hdr, n);
    let (cm, cmin, cmax, csd, clo, chi) = (c("mean_luma"), c("min_luma"), c("max_luma"), c("std_luma"), c("tile_min_mean"), c("tile_max_mean"));
    let uni = rows.iter().map(|r| Uniform::classify(num(r, cm), r[cmin].parse().unwrap(), r[cmax].parse().unwrap(), num(r, csd), num(r, clo), num(r, chi))).collect();
    let mads = rows.iter().skip(1).map(|r| num(r, c("entry_mad"))).collect();
    (rows, uni, mads, [c("frame"), c("strict_black_candidate"), c("tolerant_black_candidate"), c("uniform_kind"), c("status"), 0])
}

fn fps_env() -> i64 {
    std::env::var("INSPECTO_LEDGER_FPS").ok().and_then(|v| v.parse().ok()).unwrap_or(25)
}

#[test]
#[ignore]
fn decisions_identiques_au_script_11_11() {
    let Ok(path) = std::env::var("INSPECTO_LEDGER") else { return };
    let mut l = ledger(&path);
    classify(&mut l.pairs, &l.legacy, &l.shots, fps_env());
    let wrong: Vec<String> = l.rows.iter().zip(&l.pairs).filter(|(r, p)| r[l.status] != p.status.name()).map(|(r, p)| format!("{} {} -> {}", r[l.frame], r[l.status], p.status.name())).collect();
    assert!(wrong.is_empty(), "{} decisions differ, e.g. {:?}", wrong.len(), &wrong[..wrong.len().min(10)]);
}

#[test]
#[ignore]
fn insertions_identiques_au_script_11_11() {
    let Ok(path) = std::env::var("INSPECTO_INSERTIONS") else { return };
    let (rows, uni, mads, [cf, cb, ct, ck, cs, _]) = uniform(&path);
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
    let (found, status) = insertions(&uni, &mads);
    let wrong: Vec<String> = rows.iter().zip(&status).filter(|(r, s)| r[cs] != **s).map(|(r, s)| format!("{} {} -> {}", r[cf], r[cs], s)).collect();
    assert!(wrong.is_empty(), "{} statuses differ, e.g. {:?}", wrong.len(), &wrong[..wrong.len().min(10)]);
    eprintln!("{} insertion(s) accepted", found.len());
}

fn url_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            out.push(u8::from_str_radix(&s[i + 1..i + 3], 16).unwrap());
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap()
}

#[test]
#[ignore]
fn reperes_identiques_au_script_11_11() {
    let (Ok(tr), Ok(ins), Ok(mk)) = (std::env::var("INSPECTO_LEDGER"), std::env::var("INSPECTO_INSERTIONS"), std::env::var("INSPECTO_MARKERS")) else { return };
    let txt = std::fs::read_to_string(&mk).unwrap();
    let mut lines = txt.lines();
    let rate_txt = lines.next().unwrap().split('\t').nth(1).unwrap().to_string();
    let rate = Rate::of(rate_txt.parse().unwrap());
    let fps = (rate.num as f64 / rate.den as f64).round() as i64;
    let want: Vec<String> = lines
        .filter(|l| !l.is_empty())
        .map(|l| {
            let c: Vec<&str> = l.split('\t').collect();
            format!("{}\t{}\t{}\t{}", c[0], c[1], c[2], url_decode(c[3]))
        })
        .collect();
    let mut l = ledger(&tr);
    let (_, uni, _, _) = uniform(&ins);
    let phases = classify(&mut l.pairs, &l.legacy, &l.shots, fps);
    let base = TcBase { fps: fps as u32, drop: false };
    let got: Vec<String> = final_markers(&l.pairs, &uni, &l.shots, &phases, fps, rate, &|f| base.format(f)).into_iter().map(|m| format!("{}\t{}\t{}\t{}", m.start, m.end, m.kind, m.detail)).collect();
    let missing: Vec<&String> = want.iter().filter(|w| !got.contains(w)).collect();
    let extra: Vec<&String> = got.iter().filter(|g| !want.contains(g)).collect();
    assert!(missing.is_empty() && extra.is_empty() && got.len() == want.len(), "{} expected, {} found\nmissing: {:#?}\nextra: {:#?}", want.len(), got.len(), &missing[..missing.len().min(8)], &extra[..extra.len().min(8)]);
    eprintln!("{} markers identical", got.len());
}
