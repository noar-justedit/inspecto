//! Rapport PDF (A4, fond blanc pour l'impression) : résumé du lot, puis un tableau des défauts
//! par fichier avec vignette. Même contenu que le rapport HTML.
//!
//! Police embarquée : Inter (SIL OFL), `assets/fonts/`.

use crate::analyze::{FileReport, Verdict};
use crate::event::Severity;
use crate::profile::{self, ProfileKind};
use genpdf::elements::{Break, FrameCellDecorator, Image, LinearLayout, PaddedElement, Paragraph, TableLayout};
use genpdf::style::{Color, Style, StyledString};
use genpdf::{fonts, SimplePageDecorator};

const REGULAR: &[u8] = include_bytes!("../../../assets/fonts/Inter-Regular.ttf");
const BOLD: &[u8] = include_bytes!("../../../assets/fonts/Inter-Bold.ttf");

// Couleurs des états de la charte, assombries pour rester lisibles sur papier blanc.
const RED: Color = Color::Rgb(0xd0, 0x2f, 0x35);
const ORANGE: Color = Color::Rgb(0xc9, 0x7a, 0x12);
const BLUE: Color = Color::Rgb(0x2f, 0x6f, 0xd0);
const GREEN: Color = Color::Rgb(0x1f, 0x9e, 0x68);
const GREY: Color = Color::Rgb(0x8b, 0x90, 0x9b);
const DARK: Color = Color::Rgb(0x14, 0x16, 0x1c);

fn verdict_style(v: Verdict) -> (&'static str, Color) {
    match v {
        Verdict::Ok => ("OK", GREEN),
        Verdict::Check => ("CHECK", ORANGE),
        Verdict::Problem => ("PROBLEM", RED),
        Verdict::Failed => ("FAILED", RED),
    }
}

fn severity_style(s: Severity) -> (&'static str, Color) {
    match s {
        Severity::Error => ("ERROR", RED),
        Severity::Warning => ("WARNING", ORANGE),
        Severity::Info => ("INFO", BLUE),
    }
}

fn text(s: impl Into<String>, style: Style) -> Paragraph {
    Paragraph::new(StyledString::new(s.into(), style))
}

/// Décode le base64 standard (vignettes du rapport).
/// genpdf ne coupe pas un mot plus large que sa cellule (la cellule reste vide) : on insère un
/// espace tous les `max` caractères dans les mots trop longs (noms de fichiers sans espace).
fn breakable(s: &str, max: usize) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    let mut run = 0;
    for c in s.chars() {
        if c.is_whitespace() {
            run = 0;
        } else {
            run += 1;
            if run > max {
                out.push(' ');
                run = 1;
            }
        }
        out.push(c);
    }
    out
}

fn unbase64(s: &str) -> Option<Vec<u8>> {
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    };
    let b: Vec<u8> = s.bytes().filter(|c| !c.is_ascii_whitespace()).collect();
    let mut out = Vec::with_capacity(b.len() * 3 / 4);
    for c in b.chunks(4) {
        if c.len() < 4 {
            return None;
        }
        let pad = c.iter().filter(|x| **x == b'=').count();
        let mut n = 0u32;
        for (k, x) in c.iter().enumerate() {
            n |= if *x == b'=' { 0 } else { val(*x)? } << (18 - 6 * k);
        }
        out.push((n >> 16) as u8);
        if pad < 2 {
            out.push((n >> 8) as u8);
        }
        if pad < 1 {
            out.push(n as u8);
        }
    }
    Some(out)
}

/// Vignette réduite à 160 px de large : le PDF embarque les pixels décodés, une vignette de
/// 320 px pèserait quatre fois plus.
fn pdf_thumb(jpeg: &[u8]) -> Option<Image> {
    let img = image::load_from_memory_with_format(jpeg, image::ImageFormat::Jpeg).ok()?;
    let small = img.resize(160, 160, image::imageops::FilterType::Triangle).to_rgb8();
    Image::from_dynamic_image(image::DynamicImage::ImageRgb8(small)).ok()
}

pub fn to_pdf(reports: &[FileReport]) -> anyhow::Result<Vec<u8>> {
    let font = |b: &[u8]| fonts::FontData::new(b.to_vec(), None);
    let family = fonts::FontFamily { regular: font(REGULAR)?, bold: font(BOLD)?, italic: font(REGULAR)?, bold_italic: font(BOLD)? };
    let mut doc = genpdf::Document::new(family);
    doc.set_title("inspecto report");
    doc.set_paper_size(genpdf::PaperSize::A4);
    doc.set_font_size(9);
    doc.set_line_spacing(1.2);
    let mut deco = SimplePageDecorator::new();
    deco.set_margins(14);
    doc.set_page_decorator(deco);

    let profile = reports.first().map(|r| r.profile).unwrap_or(ProfileKind::Rushes);
    doc.push(text("inspecto", Style::new().bold().with_font_size(20).with_color(DARK)));
    doc.push(text(
        format!("QC report · profile {profile:?} · {} · inspecto {}", crate::report::now_iso(), crate::VERSION),
        Style::new().with_color(GREY),
    ));
    doc.push(Break::new(1.5));

    // Résumé du lot.
    doc.push(text("SUMMARY", Style::new().bold().with_font_size(8).with_color(GREY)));
    doc.push(Break::new(0.4));
    let mut t = TableLayout::new(vec![7, 3, 2, 3, 2, 7]);
    t.set_cell_decorator(FrameCellDecorator::new(true, true, false));
    let head = Style::new().bold().with_font_size(8);
    let cell = |e: Paragraph| PaddedElement::new(e, 1.5);
    t.row()
        .element(cell(text("File", head)))
        .element(cell(text("Verdict", head)))
        .element(cell(text("Errors", head)))
        .element(cell(text("Warnings", head)))
        .element(cell(text("Info", head)))
        .element(cell(text("Format", head)))
        .push()?;
    for r in reports {
        let (vl, vc) = verdict_style(r.verdict);
        let fmt = r
            .media
            .as_ref()
            .and_then(|m| m.main_video().map(|v| format!("{} {} {}x{} {:.3} fps", v.codec, v.profile, v.width, v.height, v.frame_rate)))
            .unwrap_or_default();
        t.row()
            .element(cell(text(breakable(&r.name, 24), Style::new())))
            .element(cell(text(vl, Style::new().bold().with_color(vc))))
            .element(cell(text(r.count(Severity::Error).to_string(), Style::new())))
            .element(cell(text(r.count(Severity::Warning).to_string(), Style::new())))
            .element(cell(text(r.count(Severity::Info).to_string(), Style::new())))
            .element(cell(text(fmt, Style::new().with_font_size(8))))
            .push()?;
    }
    doc.push(t);

    // Un tableau des défauts par fichier.
    for r in reports {
        doc.push(Break::new(2.0));
        let (vl, vc) = verdict_style(r.verdict);
        let mut title = Paragraph::default();
        title.push_styled(breakable(&r.name, 48), Style::new().bold().with_font_size(13).with_color(DARK));
        title.push_styled(format!("   {vl}"), Style::new().bold().with_font_size(10).with_color(vc));
        doc.push(title);
        if let Some(sp) = &r.spec {
            let (l, c) = if sp.compliant { ("COMPLIANT", verdict_style(Verdict::Ok).1) } else { ("NOT COMPLIANT", verdict_style(Verdict::Problem).1) };
            let mut line = Paragraph::default();
            line.push_styled(format!("Delivery spec: {}   ", sp.name), Style::new().with_color(DARK));
            line.push_styled(l, Style::new().bold().with_color(c));
            doc.push(line);
        }
        if let Some(m) = &r.media {
            let tc = m.start_tc.clone().unwrap_or_else(|| "-".into());
            doc.push(text(format!("{:.2} s · TC {tc} · {:.1} MB", m.duration_s, m.size_bytes as f64 / 1e6), Style::new().with_color(GREY)));
        }
        if let Some(e) = &r.error {
            doc.push(text(e.clone(), Style::new().with_color(RED)));
        }
        doc.push(Break::new(0.6));
        if r.events.is_empty() {
            doc.push(text("Nothing to report for the selected checks.", Style::new().with_color(GREY)));
            continue;
        }
        let mut t = TableLayout::new(vec![1, 6, 4, 3, 12]);
        t.set_cell_decorator(FrameCellDecorator::new(true, true, false));
        t.row()
            .element(cell(text("#", head)))
            .element(cell(text("Frame", head)))
            .element(cell(text("TC", head)))
            .element(cell(text("Level", head)))
            .element(cell(text("Issue", head)))
            .push()?;
        for e in &r.events {
            let (sl, sc) = severity_style(e.severity);
            let dim = |s: Style| if e.ignored { s.with_color(GREY) } else { s };
            // Vignette JPEG (320 px de large) imprimée sur environ 34 mm.
            let mut thumb = LinearLayout::vertical();
            if let Some(img) = e.thumbnail.as_deref().and_then(unbase64).and_then(|j| pdf_thumb(&j)) {
                thumb.push(PaddedElement::new(img.with_dpi(120.0), 1.0));
            }
            let mut tc = LinearLayout::vertical();
            if e.start_frame < 0 {
                tc.push(text("whole file", dim(Style::new().with_font_size(8))));
            } else {
                tc.push(text(e.tc_in.clone(), dim(Style::new().with_font_size(8))));
                if e.tc_out != e.tc_in {
                    tc.push(text(e.tc_out.clone(), dim(Style::new().with_font_size(8).with_color(GREY))));
                }
            }
            let mut issue = Paragraph::default();
            issue.push_styled(breakable(&e.label, 40), dim(Style::new().bold()));
            if e.experimental {
                issue.push_styled("  EXPERIMENTAL", Style::new().bold().with_font_size(7).with_color(BLUE));
            }
            if e.ignored {
                issue.push_styled("  IGNORED", Style::new().bold().with_font_size(7).with_color(GREY));
            }
            let check = profile::def(profile::check_of(&e.check)).map(|d| d.label).unwrap_or("");
            let mut row = t.row();
            row.push_element(cell(text(e.id.to_string(), dim(Style::new()))));
            row.push_element(thumb);
            row.push_element(PaddedElement::new(tc, 1.5));
            row.push_element(cell(text(sl, if e.ignored { Style::new().bold().with_color(GREY) } else { Style::new().bold().with_color(sc) })));
            let mut col = LinearLayout::vertical();
            col.push(issue);
            if !e.detail.is_empty() {
                col.push(text(breakable(&e.detail, 48), dim(Style::new().with_font_size(8))));
            }
            col.push(text(check, Style::new().with_font_size(7).with_color(GREY)));
            row.push_element(PaddedElement::new(col, 1.5));
            row.push()?;
        }
        doc.push(t);
    }
    doc.push(Break::new(2.0));
    doc.push(text(
        "Experimental checks are indicative: confirm by eye. This report contains images of the analysed media.",
        Style::new().with_font_size(8).with_color(GREY),
    ));
    let mut out = Vec::new();
    doc.render(&mut out)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_aller_retour() {
        for s in [&b"Man"[..], b"Ma", b"M", b"inspecto 0.3"] {
            assert_eq!(unbase64(&crate::report::base64(s)).unwrap(), s);
        }
    }

    #[test]
    fn pdf_produit() {
        let r = FileReport::failed(std::path::Path::new("a.mov"), ProfileKind::Rushes, "unreadable".into());
        let pdf = to_pdf(&[r]).unwrap();
        assert!(pdf.starts_with(b"%PDF"));
    }
}

#[cfg(test)]
mod breakable_tests {
    #[test]
    fn mot_long_coupe() {
        assert_eq!(super::breakable("abcdefgh ij", 3), "abc def gh ij");
        assert_eq!(super::breakable("court", 24), "court");
    }
}
