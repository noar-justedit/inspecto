//! Le FFmpeg livré avec inspecto est compilé sans `--enable-gpl` : un filtre réservé à la GPL
//! ferait échouer la passe sur Mac et Windows, alors qu'il marche avec un FFmpeg GPL (celui de
//! Linux ou de Homebrew). Ce test relit les sources et refuse ces filtres.

/// Filtres qui demandent `--enable-gpl` (FFmpeg 8.1, fichier `configure`, `*_filter_deps="gpl"`).
const GPL_FILTERS: &[&str] = &[
    "blackframe", "boxblur", "colormatrix", "cover_rect", "cropdetect", "delogo", "eq", "find_rect",
    "fspp", "histeq", "hqdn3d", "interlace", "kerndeint", "mcdeint", "mpdecimate", "mptestsrc",
    "nnedi", "owdenoise", "perspective", "phase", "pp7", "pullup", "repeatfields", "sab",
    "signature", "smartblur", "spp", "stereo3d", "super2xsai", "tinterlace", "uspp", "vaguedenoiser",
];

fn sources(dir: &std::path::Path, out: &mut Vec<(String, String)>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            sources(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push((p.display().to_string(), std::fs::read_to_string(&p).unwrap()));
        }
    }
}

#[test]
fn aucun_filtre_gpl() {
    let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut files = Vec::new();
    for c in ["inspecto-core/src", "inspecto-gui/src", "inspecto-cli/src"] {
        sources(&crates.join(c), &mut files);
    }
    let mut found = Vec::new();
    for (path, text) in &files {
        for (n, line) in text.lines().enumerate() {
            let code = line.split("//").next().unwrap_or("");
            for f in GPL_FILTERS {
                // Un filtre dans un graphe : précédé de « " », « , », « ; » ou « ] », suivi de
                // « = », « , », « ; » ou « [ » (un identifiant de contrôle entre guillemets,
                // comme "interlace", ne compte pas).
                for pre in ['"', ',', ';', ']'] {
                    for post in ['=', ',', ';', '['] {
                        if code.contains(&format!("{pre}{f}{post}")) {
                            found.push(format!("{path}:{}: {f}", n + 1));
                        }
                    }
                }
                // Dernier filtre d'un graphe (« …,mpdecimate" »), ou filtre seul après -vf / -af.
                let alone = format!("\"{f}\"");
                let last = [',', ';', ']'].iter().any(|p| code.contains(&format!("{p}{f}\"")));
                let after_opt = code.contains(&alone) && ["\"-vf\"", "\"-af\"", "\"-filter", "\"-lavfi\""].iter().any(|o| code.contains(o));
                if last || after_opt {
                    found.push(format!("{path}:{}: {f}", n + 1));
                }
            }
        }
    }
    found.dedup();
    assert!(found.is_empty(), "GPL-only FFmpeg filters: {found:?}");
}
