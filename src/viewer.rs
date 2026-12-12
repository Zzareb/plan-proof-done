//! Turning a proof's file into terminal lines: highlighted code and config (YAML, TOML, JSON...),
//! CSV/TSV as a table, images as colored half blocks, logs with failures marked, binaries as hex.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use std::path::Path;
use syntect::easy::HighlightLines;
use syntect::highlighting::Theme;
use syntect::parsing::SyntaxSet;

/// Lines are cut at this many characters.
const MAX_LINE: usize = 2000;
/// Text files are shown up to this many lines.
const MAX_LINES: usize = 20_000;
/// Columns of a CSV table are cut at this width.
const MAX_COL: usize = 40;

pub struct Highlighter {
    ss: SyntaxSet,
    theme: Theme,
}

impl Default for Highlighter {
    fn default() -> Self {
        let themes: syntect::highlighting::ThemeSet = two_face::theme::extra().into();
        Highlighter { ss: two_face::syntax::extra_newlines(), theme: themes.themes["OneHalfDark"].clone() }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Image,
    Json,
    Table(u8),
    Log,
    Text,
    Binary,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Image => "image",
            Kind::Json => "json",
            Kind::Table(b'\t') => "tsv",
            Kind::Table(_) => "csv",
            Kind::Log => "output",
            Kind::Text => "text",
            Kind::Binary => "binary",
        }
    }
}

fn ext(name: &str) -> String {
    Path::new(name).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// What kind of file this is, from its name and its first bytes.
pub fn kind(name: &str, bytes: &[u8]) -> Kind {
    let e = ext(name);
    let magic_image = bytes.starts_with(b"\x89PNG")
        || bytes.starts_with(b"\xff\xd8\xff")
        || bytes.starts_with(b"GIF8")
        || (bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP");
    if magic_image {
        return Kind::Image;
    }
    match e.as_str() {
        "json" | "geojson" | "jsonc" => return Kind::Json,
        "csv" => return Kind::Table(b','),
        "tsv" => return Kind::Table(b'\t'),
        "log" | "out" => return Kind::Log,
        _ => {}
    }
    let sample = &bytes[..bytes.len().min(8192)];
    if sample.contains(&0)
        || std::str::from_utf8(sample).is_err()
            && std::str::from_utf8(&sample[..sample.len().saturating_sub(4)]).is_err()
    {
        Kind::Binary
    } else {
        Kind::Text
    }
}

/// Remove ANSI escape sequences (colored test output).
pub fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for c in chars.by_ref() {
                    if c.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        if c != '\r' {
            out.push(c);
        }
    }
    out
}

fn clean(s: &str) -> String {
    s.replace('\t', "    ").chars().take(MAX_LINE).collect()
}

fn gutter(n: usize, width: usize) -> Span<'static> {
    Span::styled(format!("{n:>width$} │ "), Style::default().fg(Color::DarkGray))
}

/// Render `bytes` (a file called `name`) for a pane `width` columns wide.
pub fn render(hl: &Highlighter, name: &str, bytes: &[u8], width: u16) -> Vec<Line<'static>> {
    match kind(name, bytes) {
        Kind::Image => image(bytes, width),
        Kind::Json => {
            let text = String::from_utf8_lossy(bytes);
            let pretty = serde_json::from_str::<serde_json::Value>(&text)
                .ok()
                .and_then(|v| serde_json::to_string_pretty(&v).ok())
                .unwrap_or_else(|| text.into_owned());
            code(hl, "x.json", &pretty)
        }
        Kind::Table(sep) => table(&String::from_utf8_lossy(bytes), sep),
        Kind::Log => log(&String::from_utf8_lossy(bytes)),
        Kind::Text => {
            let text = String::from_utf8_lossy(bytes);
            if ext(name).is_empty() && !text.starts_with("#!") {
                log(&text)
            } else {
                code(hl, name, &text)
            }
        }
        Kind::Binary => hex(bytes),
    }
}

/// Highlighted with the syntax for `name` (by extension, file name or `#!` line), with line numbers.
pub fn code(hl: &Highlighter, name: &str, text: &str) -> Vec<Line<'static>> {
    let p = Path::new(name);
    let first = text.lines().next().unwrap_or_default();
    let syntax = p
        .extension()
        .and_then(|e| hl.ss.find_syntax_by_extension(&e.to_string_lossy()))
        .or_else(|| p.file_name().and_then(|n| hl.ss.find_syntax_by_extension(&n.to_string_lossy())))
        .or_else(|| hl.ss.find_syntax_by_first_line(first))
        .unwrap_or_else(|| hl.ss.find_syntax_plain_text());
    let mut h = HighlightLines::new(syntax, &hl.theme);
    let lines: Vec<&str> = text.lines().take(MAX_LINES).collect();
    let w = lines.len().to_string().len();
    let mut out: Vec<Line<'static>> = lines
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let l = clean(l);
            let mut spans = vec![gutter(i + 1, w)];
            match h.highlight_line(&format!("{l}\n"), &hl.ss) {
                Ok(parts) => spans.extend(parts.into_iter().map(|(st, t)| {
                    let c = st.foreground;
                    Span::styled(t.trim_end_matches('\n').to_string(), Style::default().fg(Color::Rgb(c.r, c.g, c.b)))
                })),
                Err(_) => spans.push(Span::raw(l)),
            }
            Line::from(spans)
        })
        .collect();
    if text.lines().count() > MAX_LINES {
        out.push(Line::styled(format!("… cut at {MAX_LINES} lines"), Style::default().fg(Color::DarkGray)));
    }
    out
}

/// Command output: failures in red, passes in green, everything else plain.
pub fn log(text: &str) -> Vec<Line<'static>> {
    let text = strip_ansi(text);
    let lines: Vec<&str> = text.lines().take(MAX_LINES).collect();
    let w = lines.len().to_string().len();
    lines
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let low = l.to_lowercase();
            let style = if l.starts_with("[ppd:") {
                Style::default().fg(Color::Yellow)
            } else if ["error", "fail", "panicked", "traceback", "exception", "fatal"].iter().any(|k| low.contains(k)) {
                Style::default().fg(Color::Red)
            } else if [" ok", "passed", "success", "✓"].iter().any(|k| low.contains(k)) || low == "ok" {
                Style::default().fg(Color::Green)
            } else {
                Style::default()
            };
            Line::from(vec![gutter(i + 1, w), Span::styled(clean(l), style)])
        })
        .collect()
}

/// Split one CSV/TSV record, honoring double quotes.
fn fields(line: &str, sep: u8) -> Vec<String> {
    let sep = sep as char;
    let mut out = vec![String::new()];
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                out.last_mut().unwrap().push('"');
            }
            '"' => quoted = !quoted,
            c if c == sep && !quoted => out.push(String::new()),
            c => out.last_mut().unwrap().push(c),
        }
    }
    out
}

/// A CSV/TSV file as an aligned table, the first row as header.
pub fn table(text: &str, sep: u8) -> Vec<Line<'static>> {
    let rows: Vec<Vec<String>> =
        text.lines().take(MAX_LINES).filter(|l| !l.is_empty()).map(|l| fields(l, sep)).collect();
    let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    let widths: Vec<usize> = (0..cols)
        .map(|c| rows.iter().filter_map(|r| r.get(c)).map(|f| f.chars().count()).max().unwrap_or(0).min(MAX_COL))
        .collect();
    let numeric = |s: &str| !s.is_empty() && s.trim().parse::<f64>().is_ok();
    let mut out = Vec::new();
    for (i, r) in rows.iter().enumerate() {
        let mut spans = Vec::new();
        for (c, w) in widths.iter().enumerate() {
            let f = r.get(c).map(String::as_str).unwrap_or("");
            let mut cell: String = f.chars().take(*w).collect();
            if f.chars().count() > *w {
                cell.pop();
                cell.push('…');
            }
            let cell = if i > 0 && numeric(f) { format!("{cell:>w$}") } else { format!("{cell:<w$}") };
            let style =
                if i == 0 { Style::default().add_modifier(Modifier::BOLD).fg(Color::Cyan) } else { Style::default() };
            spans.push(Span::styled(cell, style));
            spans.push(Span::styled(" │ ", Style::default().fg(Color::DarkGray)));
        }
        spans.pop();
        out.push(Line::from(spans));
        if i == 0 {
            let rule = widths.iter().map(|w| "─".repeat(*w)).collect::<Vec<_>>().join("─┼─");
            out.push(Line::styled(rule, Style::default().fg(Color::Gray)));
        }
    }
    out.push(Line::styled(
        format!("{} rows × {cols} columns", rows.len().saturating_sub(1)),
        Style::default().fg(Color::DarkGray),
    ));
    out
}

/// The image scaled to `width` columns, two pixels per cell (upper half block).
pub fn image(bytes: &[u8], width: u16) -> Vec<Line<'static>> {
    let img = match image::load_from_memory(bytes) {
        Ok(i) => i.to_rgba8(),
        Err(e) => return vec![Line::raw(format!("cannot decode the image: {e}"))],
    };
    let (w, h) = img.dimensions();
    let cols = (width.max(4) as u32).min(w.max(1));
    let rows = ((h as f64 * cols as f64 / w.max(1) as f64).round() as u32).max(2);
    let small = image::imageops::resize(&img, cols, rows + rows % 2, image::imageops::FilterType::Triangle);
    // Transparent pixels are drawn over a dark checker-free background.
    let px = |x: u32, y: u32| {
        let p = small.get_pixel(x, y).0;
        let a = p[3] as u16;
        let mix = |c: u8| ((c as u16 * a + 24 * (255 - a)) / 255) as u8;
        Color::Rgb(mix(p[0]), mix(p[1]), mix(p[2]))
    };
    let mut out: Vec<Line<'static>> = (0..small.height() / 2)
        .map(|r| {
            Line::from(
                (0..cols)
                    .map(|x| Span::styled("▀", Style::default().fg(px(x, r * 2)).bg(px(x, r * 2 + 1))))
                    .collect::<Vec<_>>(),
            )
        })
        .collect();
    out.push(Line::styled(format!("{w}×{h} px"), Style::default().fg(Color::DarkGray)));
    out
}

/// The first 4 KB as a hex dump.
pub fn hex(bytes: &[u8]) -> Vec<Line<'static>> {
    let mut out = vec![Line::styled(
        format!("binary file, {} — first 4 KB:", crate::plan::human_bytes(bytes.len() as u64)),
        Style::default().fg(Color::DarkGray),
    )];
    for (i, chunk) in bytes[..bytes.len().min(4096)].chunks(16).enumerate() {
        let hexs: Vec<String> = chunk.iter().map(|b| format!("{b:02x}")).collect();
        let ascii: String = chunk.iter().map(|&b| if (0x20..0x7f).contains(&b) { b as char } else { '.' }).collect();
        out.push(Line::from(vec![
            Span::styled(format!("{:08x}  ", i * 16), Style::default().fg(Color::DarkGray)),
            Span::raw(format!("{:<48} ", hexs.join(" "))),
            Span::styled(ascii, Style::default().fg(Color::Cyan)),
        ]));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds() {
        assert_eq!(kind("a.json", b"{}"), Kind::Json);
        assert_eq!(kind("a.csv", b"a,b"), Kind::Table(b','));
        assert_eq!(kind("a.yaml", b"a: 1"), Kind::Text);
        assert_eq!(kind("x.bin", b"\x00\x01"), Kind::Binary);
        assert_eq!(kind("shot", b"\x89PNG\r\n"), Kind::Image);
    }

    #[test]
    fn csv_quotes() {
        assert_eq!(fields(r#"a,"b,c","d""e""#, b','), vec!["a", "b,c", "d\"e"]);
    }

    #[test]
    fn ansi() {
        assert_eq!(strip_ansi("\x1b[31mred\x1b[0m ok"), "red ok");
    }

    #[test]
    fn renders_png() {
        let mut png = Vec::new();
        let img = image::RgbaImage::from_pixel(8, 8, image::Rgba([255, 0, 0, 255]));
        img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let lines = image(&png, 8);
        assert_eq!(lines.len(), 5, "4 rows of half blocks and the size");
    }
}
