//! Spreadsheets (Excel .xlsx/.xls/.xlsm/.xlsb, OpenDocument .ods, CSV) drawn straight to slides:
//! no Office / LibreOffice needed. Each sheet becomes one or more pages: a clean table with the
//! first row as header (repeated on every page), numbers right-aligned, wide tables split into
//! column groups (first column repeated).

use ab_glyph::{point, Font, FontRef, Glyph, PxScale, ScaleFont};
use calamine::{open_workbook_auto, Data, Reader};
use image::{Rgba, RgbaImage};
use std::path::Path;

pub const EXTENSIONS: &[&str] = &["xlsx", "xlsm", "xlsb", "xls", "ods", "csv", "tsv"];

pub fn is_sheet(ext: &str) -> bool {
    EXTENSIONS.contains(&ext)
}

const NAVY: Rgba<u8> = Rgba([0x00, 0x3a, 0x70, 255]);
const ORANGE: Rgba<u8> = Rgba([0xf3, 0x70, 0x21, 255]);
const WHITE: Rgba<u8> = Rgba([255, 255, 255, 255]);
const ZEBRA: Rgba<u8> = Rgba([0xf2, 0xf5, 0xfa, 255]);
const GRID: Rgba<u8> = Rgba([0xd5, 0xdc, 0xe6, 255]);
const INK: Rgba<u8> = Rgba([0x1c, 0x24, 0x33, 255]);
const MUTED: Rgba<u8> = Rgba([0x6b, 0x78, 0x8c, 255]);

/// most pages drawn from one file (huge exports would take minutes)
const MAX_PAGES: usize = 300;

#[derive(Clone, Debug, PartialEq)]
struct Cell {
    text: String,
    number: bool,
}

struct Table {
    name: String,
    rows: Vec<Vec<Cell>>,
}

fn group_digits(int: &str) -> String {
    let (sign, digits) = int.strip_prefix('-').map(|d| ("-", d)).unwrap_or(("", int));
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push('.');
        }
        out.push(c);
    }
    format!("{sign}{out}")
}

/// Vietnamese number style: 1.234.567 and 12,5
pub fn format_number(v: f64) -> String {
    if !v.is_finite() {
        return v.to_string();
    }
    if v.fract().abs() < 1e-9 && v.abs() < 1e15 {
        return group_digits(&format!("{}", v.round() as i64));
    }
    let s = format!("{:.2}", v);
    let (int, frac) = s.split_once('.').unwrap_or((&s, ""));
    let frac = frac.trim_end_matches('0');
    if frac.is_empty() {
        group_digits(int)
    } else {
        format!("{},{frac}", group_digits(int))
    }
}

fn cell(d: &Data) -> Cell {
    let (text, number) = match d {
        Data::Empty => (String::new(), false),
        Data::String(s) => (s.trim().to_string(), false),
        Data::Int(i) => (group_digits(&i.to_string()), true),
        Data::Float(f) => (format_number(*f), true),
        Data::Bool(b) => ((if *b { "TRUE" } else { "FALSE" }).to_string(), false),
        Data::DateTime(dt) => match dt.as_datetime() {
            Some(t) if dt.is_datetime() => {
                use chrono::{Datelike, Timelike};
                let date = format!("{:02}/{:02}/{}", t.day(), t.month(), t.year());
                let s = if t.hour() == 0 && t.minute() == 0 { date } else { format!("{date} {:02}:{:02}", t.hour(), t.minute()) };
                (s, true)
            }
            _ => (format_number(dt.as_f64()), true),
        },
        Data::DateTimeIso(s) | Data::DurationIso(s) => (s.clone(), true),
        Data::Error(e) => (format!("#{e:?}"), false),
    };
    Cell { text, number }
}

/// one CSV line (quotes, doubled quotes)
fn csv_line(line: &str, sep: char) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                cur.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            c if c == sep && !quoted => out.push(std::mem::take(&mut cur)),
            c => cur.push(c),
        }
    }
    out.push(cur);
    out
}

fn read_csv(path: &Path) -> Result<Vec<Table>, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes)).to_string();
    let first = text.lines().next().unwrap_or_default();
    let sep = [',', ';', '\t', '|'].into_iter().max_by_key(|s| first.matches(*s).count()).unwrap_or(',');
    let rows = text
        .lines()
        .map(|l| {
            csv_line(l, sep)
                .into_iter()
                .map(|t| {
                    let t = t.trim().to_string();
                    let number = !t.is_empty() && t.replace(['.', ',', '%', '-', ' '], "").chars().all(|c| c.is_ascii_digit());
                    Cell { text: t, number }
                })
                .collect()
        })
        .collect();
    Ok(vec![Table { name: path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(), rows }])
}

fn read_tables(path: &Path) -> Result<Vec<Table>, String> {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if ext == "csv" || ext == "tsv" {
        return read_csv(path);
    }
    let mut wb = open_workbook_auto(path).map_err(|e| format!("Không đọc được file Excel: {e}"))?;
    let mut out = vec![];
    for name in wb.sheet_names() {
        let Ok(range) = wb.worksheet_range(&name) else { continue };
        let rows: Vec<Vec<Cell>> = range.rows().map(|r| r.iter().map(cell).collect()).collect();
        out.push(Table { name, rows });
    }
    Ok(out)
}

/// drop empty rows / columns around and inside the data (keeps the table compact)
fn tidy(rows: Vec<Vec<Cell>>) -> Vec<Vec<Cell>> {
    let rows: Vec<Vec<Cell>> = rows.into_iter().filter(|r| r.iter().any(|c| !c.text.is_empty())).collect();
    let width = rows.iter().map(|r| r.len()).max().unwrap_or(0);
    let used: Vec<usize> = (0..width).filter(|&c| rows.iter().any(|r| r.get(c).is_some_and(|x| !x.text.is_empty()))).collect();
    rows.into_iter().map(|r| used.iter().map(|&c| r.get(c).cloned().unwrap_or(Cell { text: String::new(), number: false })).collect()).collect()
}

struct Fonts<'a> {
    regular: FontRef<'a>,
    bold: FontRef<'a>,
}

fn fonts() -> Fonts<'static> {
    Fonts {
        regular: FontRef::try_from_slice(include_bytes!("../assets/fonts/Inter-Regular.otf")).expect("font"),
        bold: FontRef::try_from_slice(include_bytes!("../assets/fonts/Inter-SemiBold.otf")).expect("font"),
    }
}

fn text_width(font: &FontRef, px: f32, text: &str) -> f32 {
    let f = font.as_scaled(PxScale::from(px));
    let mut w = 0.0;
    let mut prev = None;
    for c in text.chars() {
        let id = f.glyph_id(c);
        if let Some(p) = prev {
            w += f.kern(p, id);
        }
        w += f.h_advance(id);
        prev = Some(id);
    }
    w
}

/// `text` cut with "…" to fit `max` pixels
fn fit_text(font: &FontRef, px: f32, text: &str, max: f32) -> String {
    if text_width(font, px, text) <= max {
        return text.to_string();
    }
    let mut chars: Vec<char> = text.chars().collect();
    while !chars.is_empty() {
        chars.pop();
        let t: String = chars.iter().collect::<String>() + "…";
        if text_width(font, px, &t) <= max {
            return t;
        }
    }
    String::new()
}

fn blend(img: &mut RgbaImage, x: i32, y: i32, color: Rgba<u8>, a: f32) {
    if x < 0 || y < 0 || x >= img.width() as i32 || y >= img.height() as i32 || a <= 0.0 {
        return;
    }
    let p = img.get_pixel_mut(x as u32, y as u32);
    let a = a.min(1.0);
    for i in 0..3 {
        p.0[i] = (p.0[i] as f32 * (1.0 - a) + color.0[i] as f32 * a).round() as u8;
    }
}

/// draw `text` with its baseline at `y`
fn draw_text(img: &mut RgbaImage, font: &FontRef, px: f32, x: f32, y: f32, text: &str, color: Rgba<u8>) {
    let f = font.as_scaled(PxScale::from(px));
    let mut caret = x;
    let mut prev = None;
    for c in text.chars() {
        let id = f.glyph_id(c);
        if let Some(p) = prev {
            caret += f.kern(p, id);
        }
        let glyph: Glyph = id.with_scale_and_position(PxScale::from(px), point(caret, y));
        caret += f.h_advance(id);
        prev = Some(id);
        if let Some(outline) = font.outline_glyph(glyph) {
            let b = outline.px_bounds();
            outline.draw(|gx, gy, cov| blend(img, b.min.x as i32 + gx as i32, b.min.y as i32 + gy as i32, color, cov));
        }
    }
}

fn fill(img: &mut RgbaImage, x: f32, y: f32, w: f32, h: f32, color: Rgba<u8>) {
    let (x0, y0) = (x.max(0.0) as u32, y.max(0.0) as u32);
    let (x1, y1) = (((x + w) as u32).min(img.width()), ((y + h) as u32).min(img.height()));
    for yy in y0..y1 {
        for xx in x0..x1 {
            img.put_pixel(xx, yy, color);
        }
    }
}

/// columns that fit side by side: each group starts with column 0 (the row label)
fn column_groups(widths: &[f32], avail: f32) -> Vec<Vec<usize>> {
    let mut groups = vec![];
    let mut cur = vec![0];
    let mut used = widths[0];
    for (c, &w) in widths.iter().enumerate().skip(1) {
        if used + w > avail && cur.len() > 1 {
            groups.push(std::mem::replace(&mut cur, vec![0]));
            used = widths[0];
        }
        cur.push(c);
        used += w;
    }
    groups.push(cur);
    groups
}

/// draw every sheet of the file as pages of `w`x`h`
pub fn render(path: &Path, w: u32, h: u32) -> Result<Vec<RgbaImage>, String> {
    let fonts = fonts();
    let tables: Vec<Table> = read_tables(path)?.into_iter().map(|t| Table { rows: tidy(t.rows), ..t }).filter(|t| !t.rows.is_empty()).collect();
    if tables.is_empty() {
        return Err("File bảng tính trống".into());
    }
    let several = tables.len() > 1;
    let (wf, hf) = (w as f32, h as f32);
    let margin = (wf * 0.035).round();
    let title_px = hf * 0.042;
    let top = margin + title_px * 1.9;
    let mut pages = vec![];
    for t in &tables {
        let ncols = t.rows.iter().map(|r| r.len()).max().unwrap_or(1);
        let avail_w = wf - margin * 2.0;
        // font size: as big as reads well, smaller for wide tables
        let mut px = hf / 26.0;
        let pad = |px: f32| px * 0.7;
        let widths_at = |px: f32| -> Vec<f32> {
            (0..ncols)
                .map(|c| {
                    let m = t.rows.iter().enumerate().map(|(i, r)| r.get(c).map(|x| text_width(if i == 0 || c == 0 { &fonts.bold } else { &fonts.regular }, px, &x.text)).unwrap_or(0.0)).fold(0.0, f32::max);
                    // small slack so measured text never gets cut by rounding
                    (m + pad(px) * 2.0 + px * 0.25).clamp(px * 2.5, avail_w * 0.45)
                })
                .collect()
        };
        let mut widths = widths_at(px);
        while widths.iter().sum::<f32>() > avail_w && px > hf / 54.0 {
            px *= 0.92;
            widths = widths_at(px);
        }
        let row_h = (px * 1.75).round();
        // a column is numeric when most of its filled cells are numbers (header aligns with them)
        let numeric: Vec<bool> = (0..ncols)
            .map(|c| {
                let cells: Vec<&Cell> = t.rows.iter().skip(1).filter_map(|r| r.get(c)).filter(|x| !x.text.is_empty()).collect();
                !cells.is_empty() && cells.iter().filter(|x| x.number).count() * 2 > cells.len()
            })
            .collect();
        let rows_per_page = (((hf - top - margin) / row_h).floor() as usize).saturating_sub(1).max(3);
        let header = &t.rows[0];
        let body = &t.rows[1..];
        let chunks: Vec<&[Vec<Cell>]> = if body.is_empty() { vec![&[][..]] } else { body.chunks(rows_per_page).collect() };
        let groups = column_groups(&widths, avail_w);
        let total = chunks.len() * groups.len();
        for (gi, group) in groups.iter().enumerate() {
            // stretch the group to the page width when it is narrower
            let used: f32 = group.iter().map(|&c| widths[c]).sum();
            let k = if used < avail_w * 0.8 { (avail_w * 0.8 / used).min(1.6) } else { 1.0 };
            let table_w = used * k;
            let x0 = margin + (avail_w - table_w) / 2.0;
            for (ci, rows) in chunks.iter().enumerate() {
                if pages.len() >= MAX_PAGES {
                    return Ok(pages);
                }
                let mut img = RgbaImage::from_pixel(w, h, WHITE);
                // title
                let n = gi * chunks.len() + ci + 1;
                let title = if several { t.name.clone() } else { path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default() };
                draw_text(&mut img, &fonts.bold, title_px, margin, margin + title_px, &fit_text(&fonts.bold, title_px, &title, wf * 0.7), NAVY);
                if total > 1 {
                    let pg = format!("{n}/{total}");
                    let pw = text_width(&fonts.regular, title_px * 0.6, &pg);
                    draw_text(&mut img, &fonts.regular, title_px * 0.6, wf - margin - pw, margin + title_px, &pg, MUTED);
                }
                fill(&mut img, margin, margin + title_px * 1.35, title_px * 2.2, (title_px * 0.12).max(3.0), ORANGE);
                // rows: header + body
                let mut y = top;
                for (ri, row) in std::iter::once(header).chain(rows.iter()).enumerate() {
                    let is_header = ri == 0;
                    let bg = if is_header { NAVY } else if ri % 2 == 0 { ZEBRA } else { WHITE };
                    fill(&mut img, x0, y, table_w, row_h, bg);
                    let mut x = x0;
                    for &c in group {
                        let cw = widths[c] * k;
                        if let Some(cell) = row.get(c) {
                            let font = if is_header || c == 0 { &fonts.bold } else { &fonts.regular };
                            let text = fit_text(font, px, &cell.text, cw - pad(px) * 2.0);
                            let tw = text_width(font, px, &text);
                            let right = if is_header { numeric[c] && c > 0 } else { cell.number };
                            let tx = if right { x + cw - pad(px) - tw } else { x + pad(px) };
                            draw_text(&mut img, font, px, tx, y + row_h * 0.5 + px * 0.36, &text, if is_header { WHITE } else { INK });
                        }
                        x += cw;
                    }
                    if !is_header {
                        fill(&mut img, x0, y + row_h - 1.0, table_w, 1.0, GRID);
                    }
                    y += row_h;
                }
                if groups.len() > 1 {
                    let note = format!("Cột {} – {} / {}", group[1.min(group.len() - 1)] + 1, group[group.len() - 1] + 1, ncols);
                    draw_text(&mut img, &fonts.regular, px * 0.8, x0, (y + px * 1.4).min(hf - margin * 0.4), &note, MUTED);
                }
                pages.push(img);
            }
        }
    }
    Ok(pages)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vietnamese_numbers() {
        assert_eq!(format_number(1234567.0), "1.234.567");
        assert_eq!(format_number(-1500.0), "-1.500");
        assert_eq!(format_number(12.5), "12,5");
        assert_eq!(format_number(0.25), "0,25");
        assert_eq!(format_number(999.0), "999");
    }

    #[test]
    fn csv_quotes() {
        assert_eq!(csv_line(r#"a,"b, c","d ""x""""#, ','), vec!["a", "b, c", r#"d "x""#]);
    }

    #[test]
    fn wide_tables_split_into_groups() {
        let g = column_groups(&[100.0, 300.0, 300.0, 300.0], 750.0);
        assert_eq!(g, vec![vec![0, 1, 2], vec![0, 3]]);
    }

    #[test]
    fn csv_renders_pages() {
        let dir = std::env::temp_dir().join(format!("hds-sheet-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("kpi.csv");
        let mut s = String::from("Kênh;Form;Lead;Sale\n");
        for i in 0..80 {
            s += &format!("PGD Bình Dương {i};{};{};{}\n", 1000 + i, 200 + i, 30 + i);
        }
        std::fs::write(&p, s).unwrap();
        let pages = render(&p, 1280, 720).unwrap();
        assert!(pages.len() >= 3, "{} pages", pages.len());
        // header row is navy
        let top = (1280.0f32 * 0.035).round() + 720.0 * 0.042 * 1.9 + 5.0;
        let px = pages[0].get_pixel(640, top as u32);
        assert_eq!(*px, NAVY);
        std::fs::remove_dir_all(&dir).ok();
    }
}
