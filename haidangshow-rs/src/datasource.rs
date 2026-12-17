//! Data sources for titles and the ticker: a file (Excel, CSV, JSON, XML/RSS, text)
//! or a link (Google Sheets, RSS feed, JSON API, published CSV), read into a table.

use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// where the rows come from and how they are used
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DataSource {
    /// file path or http(s) link; empty = no data source
    pub source: String,
    /// worksheet of an Excel file (empty = the first)
    pub sheet: String,
    /// columns used: lower third name/title, ticker text (index into the headers)
    pub col_a: usize,
    pub col_b: Option<usize>,
    /// row shown now (0 = first data row)
    pub row: usize,
    /// seconds before the next row (0 = only by hand)
    pub auto_next: f32,
    /// after the last row start again (else stop on it)
    pub looping: bool,
    /// re-read the source every N seconds (0 = only when asked)
    pub refresh: f32,
}

impl Default for DataSource {
    fn default() -> Self {
        Self { source: String::new(), sheet: String::new(), col_a: 0, col_b: Some(1), row: 0, auto_next: 0.0, looping: true, refresh: 0.0 }
    }
}

impl DataSource {
    pub fn active(&self) -> bool {
        !self.source.trim().is_empty()
    }
}

/// rows with a header line
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Table {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
    /// worksheets of an Excel file
    pub sheets: Vec<String>,
}

impl Table {
    pub fn cell(&self, row: usize, col: usize) -> &str {
        self.rows.get(row).and_then(|r| r.get(col)).map(|s| s.as_str()).unwrap_or("")
    }

    /// one column, empty cells left out
    pub fn column(&self, col: usize) -> Vec<&str> {
        self.rows.iter().filter_map(|r| r.get(col)).map(|s| s.trim()).filter(|s| !s.is_empty()).collect()
    }

    fn from_rows(mut rows: Vec<Vec<String>>, header: bool) -> Self {
        rows.retain(|r| r.iter().any(|c| !c.trim().is_empty()));
        let width = rows.iter().map(|r| r.len()).max().unwrap_or(0);
        for r in &mut rows {
            r.resize(width, String::new());
        }
        let headers = if header && !rows.is_empty() {
            rows.remove(0).into_iter().enumerate().map(|(i, h)| if h.trim().is_empty() { column_name(i) } else { h.trim().to_string() }).collect()
        } else {
            (0..width).map(column_name).collect()
        };
        Self { headers, rows, sheets: vec![] }
    }
}

/// A, B, … Z, AA …
pub fn column_name(i: usize) -> String {
    let mut n = i + 1;
    let mut s = String::new();
    while n > 0 {
        let r = (n - 1) % 26;
        s.insert(0, (b'A' + r as u8) as char);
        n = (n - 1) / 26;
    }
    s
}

/// Google Sheets edit / share link → CSV export link of the same tab
pub fn sheets_csv_url(url: &str) -> Option<String> {
    let u = url.trim();
    let rest = u.split("docs.google.com/spreadsheets/d/").nth(1)?;
    let id = rest.split(['/', '?', '#']).next().filter(|s| !s.is_empty())?;
    if id == "e" {
        // "publish to the web" link: /d/e/<id>/pubhtml → /pub?output=csv
        let pid = rest.split('/').nth(1)?;
        let gid = param(u, "gid").map(|g| format!("&gid={g}")).unwrap_or_default();
        return Some(format!("https://docs.google.com/spreadsheets/d/e/{pid}/pub?output=csv{gid}"));
    }
    let gid = param(u, "gid").unwrap_or("0");
    Some(format!("https://docs.google.com/spreadsheets/d/{id}/export?format=csv&gid={gid}"))
}

fn param<'a>(url: &'a str, key: &str) -> Option<&'a str> {
    url.split(['?', '#', '&']).find_map(|p| p.strip_prefix(key).and_then(|v| v.strip_prefix('='))).map(|v| v.split(['&', '#']).next().unwrap_or(v)).filter(|v| !v.is_empty())
}

/// one CSV record from a stream of characters (quotes, doubled quotes, newlines in quotes)
fn csv_records(text: &str, sep: char) -> Vec<Vec<String>> {
    let mut out = vec![];
    let mut row = vec![];
    let mut cur = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                cur.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            c if c == sep && !quoted => row.push(std::mem::take(&mut cur)),
            '\r' if !quoted => {}
            '\n' if !quoted => {
                row.push(std::mem::take(&mut cur));
                out.push(std::mem::take(&mut row));
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() || !row.is_empty() {
        row.push(cur);
        out.push(row);
    }
    out
}

pub fn parse_csv(text: &str) -> Table {
    let text = text.trim_start_matches('\u{feff}');
    let first = text.lines().next().unwrap_or_default();
    let sep = [',', ';', '\t', '|'].into_iter().max_by_key(|s| first.matches(*s).count()).unwrap_or(',');
    let rows = csv_records(text, sep).into_iter().map(|r| r.into_iter().map(|c| crate::files::nfc(c.trim())).collect()).collect();
    Table::from_rows(rows, true)
}

/// one line = one row (a single column "Nội dung")
pub fn parse_lines(text: &str) -> Table {
    let rows = text.trim_start_matches('\u{feff}').lines().map(|l| vec![crate::files::nfc(l.trim())]).collect();
    let mut t = Table::from_rows(rows, false);
    t.headers = vec!["Nội dung".into()];
    t
}

fn json_text(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::Null => String::new(),
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::Bool(b) => b.to_string(),
        other => other.to_string(),
    }
}

/// an array of objects (or of arrays, or of plain values), found at the top or one level down
pub fn parse_json(text: &str) -> Result<Table, String> {
    let v: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| format!("JSON không hợp lệ: {e}"))?;
    let list = match &v {
        serde_json::Value::Array(a) => a.clone(),
        serde_json::Value::Object(o) => {
            // the first (or the longest) array inside: {"items": [...]}, {"data": [...]}
            let arr = o.values().filter_map(|x| x.as_array()).max_by_key(|a| a.len()).cloned();
            match arr {
                Some(a) => a,
                None => vec![v.clone()],
            }
        }
        other => vec![other.clone()],
    };
    if list.iter().all(|x| x.is_object()) && !list.is_empty() {
        let mut headers: Vec<String> = vec![];
        for x in &list {
            for k in x.as_object().unwrap().keys() {
                if !headers.contains(k) {
                    headers.push(k.clone());
                }
            }
        }
        let rows = list.iter().map(|x| headers.iter().map(|h| json_text(&x[h.as_str()])).collect()).collect();
        let mut t = Table::from_rows(rows, false);
        t.headers = headers;
        return Ok(t);
    }
    if list.iter().all(|x| x.is_array()) {
        let rows = list.iter().map(|x| x.as_array().unwrap().iter().map(json_text).collect()).collect();
        return Ok(Table::from_rows(rows, true));
    }
    let mut t = Table::from_rows(list.iter().map(|x| vec![json_text(x)]).collect(), false);
    t.headers = vec!["Nội dung".into()];
    Ok(t)
}

fn unescape_xml(s: &str) -> String {
    let s = s.trim();
    let s = s.strip_prefix("<![CDATA[").and_then(|x| x.strip_suffix("]]>")).unwrap_or(s);
    let mut out = s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&#39;", "'").replace("&nbsp;", " ");
    // numeric entities
    while let Some(i) = out.find("&#") {
        let Some(j) = out[i..].find(';') else { break };
        let code = &out[i + 2..i + j];
        let ch = if let Some(h) = code.strip_prefix('x').or_else(|| code.strip_prefix('X')) { u32::from_str_radix(h, 16).ok() } else { code.parse().ok() };
        let rep = ch.and_then(char::from_u32).map(String::from).unwrap_or_default();
        out.replace_range(i..i + j + 1, &rep);
    }
    let out = out.replace("&amp;", "&");
    // tags inside descriptions (<p>, <b>…)
    let mut plain = String::new();
    let mut in_tag = false;
    for c in out.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            c if !in_tag => plain.push(c),
            _ => {}
        }
    }
    plain.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// children elements of a block: (name, text)
fn children(block: &str) -> Vec<(String, String)> {
    let mut out = vec![];
    let mut rest = block;
    while let Some(i) = rest.find('<') {
        rest = &rest[i + 1..];
        if rest.starts_with('/') || rest.starts_with('!') || rest.starts_with('?') {
            continue;
        }
        let name_end = rest.find(|c: char| c.is_whitespace() || c == '>' || c == '/').unwrap_or(rest.len());
        let name = rest[..name_end].to_string();
        let Some(gt) = rest.find('>') else { break };
        if rest[..gt].ends_with('/') {
            // <link href="..."/> (Atom)
            if let Some(h) = rest[..gt].split("href=\"").nth(1).and_then(|x| x.split('"').next()) {
                out.push((name, h.to_string()));
            }
            rest = &rest[gt + 1..];
            continue;
        }
        let body = &rest[gt + 1..];
        let close = format!("</{name}>");
        let Some(end) = find_close(body, &name, &close) else {
            rest = body;
            continue;
        };
        out.push((name, unescape_xml(&body[..end])));
        rest = &body[end + close.len()..];
    }
    out
}

/// end of an element's body, skipping a CDATA section (which may hold "</")
fn find_close(body: &str, _name: &str, close: &str) -> Option<usize> {
    let mut from = 0;
    loop {
        let c = body[from..].find(close)? + from;
        let cdata = body[from..c].rfind("<![CDATA[").map(|i| i + from);
        match cdata {
            Some(i) if body[i..c].find("]]>").is_none() => {
                from = body[c..].find("]]>").map(|j| c + j + 3)?;
            }
            _ => return Some(c),
        }
    }
}

/// RSS (<item>), Atom (<entry>) or a plain XML list of repeated records
pub fn parse_xml(text: &str) -> Result<Table, String> {
    let lower = text.to_ascii_lowercase();
    let tag = ["item", "entry", "row", "record"]
        .into_iter()
        .find(|t| lower.contains(&format!("<{t}>")) || lower.contains(&format!("<{t} ")))
        .map(String::from)
        .or_else(|| repeated_tag(text))
        .ok_or("Không tìm thấy danh sách bản ghi trong XML")?;
    let mut records: Vec<Vec<(String, String)>> = vec![];
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut rest = text;
    while let Some(i) = rest.find(&open) {
        let after = &rest[i + open.len()..];
        if !after.starts_with(|c: char| c == '>' || c.is_whitespace()) {
            rest = after;
            continue;
        }
        let Some(gt) = after.find('>') else { break };
        let body = &after[gt + 1..];
        let Some(end) = body.find(&close) else { break };
        let kids = children(&body[..end]);
        if kids.is_empty() {
            records.push(vec![("text".into(), unescape_xml(&body[..end]))]);
        } else {
            records.push(kids);
        }
        rest = &body[end + close.len()..];
    }
    if records.is_empty() {
        return Err("XML không có bản ghi".into());
    }
    let mut headers: Vec<String> = vec![];
    for r in &records {
        for (k, _) in r {
            if !headers.contains(k) {
                headers.push(k.clone());
            }
        }
    }
    // the title first (what a ticker wants)
    if let Some(p) = headers.iter().position(|h| h == "title") {
        let t = headers.remove(p);
        headers.insert(0, t);
    }
    let rows = records.iter().map(|r| headers.iter().map(|h| r.iter().find(|(k, _)| k == h).map(|(_, v)| v.clone()).unwrap_or_default()).collect()).collect();
    let mut t = Table::from_rows(rows, false);
    t.headers = headers;
    Ok(t)
}

/// the child tag of the root that repeats most (a generic XML list)
fn repeated_tag(text: &str) -> Option<String> {
    // (tag, count, has child elements) in order of first appearance
    let mut counts: Vec<(String, usize, bool)> = vec![];
    let mut rest = text;
    while let Some(i) = rest.find('<') {
        rest = &rest[i + 1..];
        if rest.starts_with(['/', '!', '?']) {
            continue;
        }
        let end = rest.find(|c: char| c.is_whitespace() || c == '>' || c == '/').unwrap_or(rest.len());
        let name = &rest[..end];
        if name.is_empty() {
            continue;
        }
        // a record holds fields: after its start tag (not self-closing) comes another start tag
        let kids = rest.find('>').is_some_and(|gt| !rest[..gt].ends_with('/') && {
            let after = rest[gt + 1..].trim_start();
            after.starts_with('<') && after[1..].starts_with(|c: char| c.is_alphabetic() || c == '_')
        });
        match counts.iter_mut().find(|(k, _, _)| k == name) {
            Some((_, n, k)) => {
                *n += 1;
                *k |= kids;
            }
            None => counts.push((name.to_string(), 1, kids)),
        }
    }
    // the most repeated tag that holds fields (a field such as <title> can repeat as often or
    // more), then any repeated tag; on a tie the outer one, which comes first
    let pick = |need_kids: bool| {
        let best = counts.iter().filter(|(_, n, k)| *n > 1 && (*k || !need_kids)).map(|(_, n, _)| *n).max()?;
        counts.iter().find(|(_, n, k)| *n == best && (*k || !need_kids)).map(|(t, _, _)| t.clone())
    };
    pick(true).or_else(|| pick(false))
}

fn read_excel(path: &Path, sheet: &str) -> Result<Table, String> {
    use calamine::{open_workbook_auto, Data, Reader};
    let mut wb = open_workbook_auto(path).map_err(|e| format!("Không đọc được file Excel: {e}"))?;
    let names = wb.sheet_names();
    let name = names.iter().find(|n| n.as_str() == sheet).or(names.first()).cloned().ok_or("File Excel không có trang tính")?;
    let range = wb.worksheet_range(&name).map_err(|e| e.to_string())?;
    let text = |d: &Data| match d {
        Data::Empty => String::new(),
        Data::String(s) => crate::files::nfc(s.trim()),
        Data::Float(f) if f.fract() == 0.0 && f.abs() < 1e15 => format!("{}", *f as i64),
        Data::DateTime(dt) => match dt.as_datetime() {
            Some(t) => {
                use chrono::{Datelike, Timelike};
                if t.hour() == 0 && t.minute() == 0 {
                    format!("{:02}/{:02}/{}", t.day(), t.month(), t.year())
                } else {
                    format!("{:02}/{:02}/{} {:02}:{:02}", t.day(), t.month(), t.year(), t.hour(), t.minute())
                }
            }
            None => dt.to_string(),
        },
        other => other.to_string(),
    };
    let rows = range.rows().map(|r| r.iter().map(text).collect()).collect();
    let mut t = Table::from_rows(rows, true);
    t.sheets = names;
    Ok(t)
}

/// what the text looks like (when a link does not say)
fn parse_text(text: &str, hint: &str) -> Result<Table, String> {
    let t = text.trim_start_matches('\u{feff}').trim_start();
    let hint = hint.to_ascii_lowercase();
    if hint.contains("json") || t.starts_with('{') || t.starts_with('[') {
        return parse_json(t);
    }
    if hint.contains("xml") || hint.contains("rss") || hint.contains("atom") || t.starts_with('<') {
        return parse_xml(t);
    }
    if hint.contains("csv") || hint.contains("tab-separated") || t.lines().next().is_some_and(|l| l.contains([',', ';', '\t'])) {
        return Ok(parse_csv(t));
    }
    Ok(parse_lines(t))
}

/// read a source now (blocking: call it off the UI thread for links)
pub fn load(source: &str, sheet: &str) -> Result<Table, String> {
    let s = source.trim();
    if s.starts_with("http://") || s.starts_with("https://") {
        let url = sheets_csv_url(s).unwrap_or_else(|| s.to_string());
        let resp = ureq::get(&url).timeout(Duration::from_secs(12)).set("User-Agent", "Haidangshow").call().map_err(|e| match e {
            ureq::Error::Status(401 | 403, _) => "Link không cho đọc: với Google Sheets hãy chia sẻ \"Bất kỳ ai có đường liên kết\"".to_string(),
            ureq::Error::Status(c, _) => format!("Máy chủ trả lỗi {c}"),
            e => format!("Không tải được link: {e}"),
        })?;
        let ctype = resp.content_type().to_string();
        let mut buf = vec![];
        std::io::Read::read_to_end(&mut resp.into_reader().take(8 << 20), &mut buf).map_err(|e| e.to_string())?;
        let text = String::from_utf8_lossy(&buf).to_string();
        if ctype.contains("html") && url.contains("docs.google.com") {
            return Err("Google Sheets chưa chia sẻ công khai (\"Bất kỳ ai có đường liên kết\")".into());
        }
        let hint = if url.contains("format=csv") || url.contains("output=csv") { "csv".to_string() } else { format!("{ctype} {url}") };
        return parse_text(&text, &hint);
    }
    let path = Path::new(s);
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "xlsx" | "xlsm" | "xls" | "xlsb" | "ods" => read_excel(path, sheet),
        _ => {
            let bytes = std::fs::read(path).map_err(|e| format!("Không mở được file: {e}"))?;
            let text = String::from_utf8_lossy(&bytes).to_string();
            match ext.as_str() {
                "csv" | "tsv" => Ok(parse_csv(&text)),
                "json" => parse_json(&text),
                "xml" | "rss" | "atom" => parse_xml(&text),
                "txt" | "text" => Ok(parse_lines(&text)),
                _ => parse_text(&text, &ext),
            }
        }
    }
}

use std::io::Read as _;

/// a data source read in the background, with Auto Next timing
#[derive(Default)]
pub struct Feed {
    pub key: (String, String),
    pub table: Option<Table>,
    pub error: Option<String>,
    pub loaded_at: Option<Instant>,
    slot: Arc<Mutex<Option<Result<Table, String>>>>,
    busy: bool,
    /// when the current row went on air (Auto Next counts from here)
    pub row_since: Option<Instant>,
    /// goes up each time a different table arrives
    pub version: u64,
}

impl Feed {
    /// keep the table in step with the source; returns true when a new table arrived
    pub fn poll(&mut self, ds: &DataSource) -> bool {
        let key = (ds.source.trim().to_string(), ds.sheet.clone());
        if !ds.active() {
            if !self.key.0.is_empty() || self.table.is_some() {
                *self = Feed { version: self.version + 1, ..Feed::default() };
            }
            return false;
        }
        if self.key != key {
            self.key = key;
            self.table = None;
            self.error = None;
            self.loaded_at = None;
            // a fresh slot: a read still running for the old source (a link typed letter by
            // letter) cannot land here after the new one
            self.slot = Default::default();
            self.start();
        }
        let refresh = ds.refresh > 0.0 && self.loaded_at.is_some_and(|t| t.elapsed().as_secs_f32() > ds.refresh.max(5.0));
        let retry = self.error.is_some() && self.loaded_at.is_some_and(|t| t.elapsed() > Duration::from_secs(30));
        if (refresh || retry) && !self.busy {
            self.start();
        }
        let got = self.slot.lock().unwrap().take();
        match got {
            Some(Ok(t)) => {
                self.busy = false;
                self.loaded_at = Some(Instant::now());
                self.error = None;
                let changed = self.table.as_ref() != Some(&t);
                if changed {
                    self.version += 1;
                }
                self.table = Some(t);
                changed
            }
            Some(Err(e)) => {
                self.busy = false;
                self.loaded_at = Some(Instant::now());
                self.error = Some(e);
                false
            }
            None => false,
        }
    }

    /// read the source again now
    pub fn reload(&mut self) {
        if !self.busy && !self.key.0.is_empty() {
            self.start();
        }
    }

    pub fn busy(&self) -> bool {
        self.busy
    }

    fn start(&mut self) {
        self.busy = true;
        let slot = self.slot.clone();
        let (src, sheet) = self.key.clone();
        std::thread::spawn(move || {
            let r = load(&src, &sheet);
            *slot.lock().unwrap() = Some(r);
        });
    }

    pub fn rows(&self) -> usize {
        self.table.as_ref().map(|t| t.rows.len()).unwrap_or(0)
    }
}

/// row after `row` (None at the end without looping)
pub fn next_row(row: usize, rows: usize, looping: bool) -> Option<usize> {
    if rows == 0 {
        return None;
    }
    if row + 1 < rows {
        Some(row + 1)
    } else if looping {
        Some(0)
    } else {
        None
    }
}

pub fn prev_row(row: usize, rows: usize, looping: bool) -> Option<usize> {
    if rows == 0 {
        return None;
    }
    if row > 0 {
        Some(row.min(rows) - 1)
    } else if looping {
        Some(rows - 1)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn google_sheets_links() {
        assert_eq!(sheets_csv_url("https://docs.google.com/spreadsheets/d/1AbC_x-9/edit#gid=123").as_deref(), Some("https://docs.google.com/spreadsheets/d/1AbC_x-9/export?format=csv&gid=123"));
        assert_eq!(sheets_csv_url("https://docs.google.com/spreadsheets/d/1AbC/edit?usp=sharing").as_deref(), Some("https://docs.google.com/spreadsheets/d/1AbC/export?format=csv&gid=0"));
        assert_eq!(sheets_csv_url("https://docs.google.com/spreadsheets/d/e/2PACX-1v/pubhtml?gid=5&single=true").as_deref(), Some("https://docs.google.com/spreadsheets/d/e/2PACX-1v/pub?output=csv&gid=5"));
        assert_eq!(sheets_csv_url("https://example.com/a.csv"), None);
    }

    #[test]
    fn csv_with_quotes_and_semicolons() {
        let t = parse_csv("\u{feff}Họ tên;Chức danh\n\"Nguyễn Văn A\";\"Giám đốc; chi nhánh\"\n\nTrần B;\"Nói \"\"xin chào\"\"\"\n");
        assert_eq!(t.headers, vec!["Họ tên", "Chức danh"]);
        assert_eq!(t.rows.len(), 2);
        assert_eq!(t.cell(0, 1), "Giám đốc; chi nhánh");
        assert_eq!(t.cell(1, 1), "Nói \"xin chào\"");
        let t = parse_csv("a,b\n\"line1\nline2\",x\n");
        assert_eq!(t.cell(0, 0), "line1\nline2");
    }

    #[test]
    fn json_lists() {
        let t = parse_json(r#"{"data":[{"name":"A","title":"X"},{"name":"B","score":3}]}"#).unwrap();
        assert_eq!(t.headers, vec!["name", "title", "score"]);
        assert_eq!(t.cell(1, 2), "3");
        let t = parse_json(r#"[["Tên","Đội"],["An","Đỏ"]]"#).unwrap();
        assert_eq!(t.headers, vec!["Tên", "Đội"]);
        assert_eq!(t.cell(0, 1), "Đỏ");
        let t = parse_json(r#"["tin 1","tin 2"]"#).unwrap();
        assert_eq!(t.column(0), vec!["tin 1", "tin 2"]);
    }

    #[test]
    fn rss_and_atom() {
        let rss = r#"<?xml version="1.0"?><rss><channel><title>Báo</title>
            <item><title><![CDATA[Tin <b>một</b> & hai]]></title><link>https://a/1</link><description>&lt;p&gt;Mô tả&lt;/p&gt;</description></item>
            <item><title>Tin hai &amp; ba &#7841;</title><link>https://a/2</link></item></channel></rss>"#;
        let t = parse_xml(rss).unwrap();
        assert_eq!(t.headers[0], "title");
        assert_eq!(t.column(0), vec!["Tin một & hai", "Tin hai & ba ạ"]);
        let d = t.headers.iter().position(|h| h == "description").unwrap();
        assert_eq!(t.cell(0, d), "Mô tả");
        let atom = r#"<feed><entry><title>E1</title><link href="https://x/1"/></entry><entry><title>E2</title></entry></feed>"#;
        let t = parse_xml(atom).unwrap();
        assert_eq!(t.column(0), vec!["E1", "E2"]);
        let generic = "<list><player><name>An</name><no>7</no></player><player><name>Bình</name><no>9</no></player></list>";
        let t = parse_xml(generic).unwrap();
        assert_eq!(t.rows.len(), 2);
        assert_eq!(t.cell(1, 0), "Bình");
        // a field repeated more often than the records (a title for the list and for each record)
        let titled = "<list><title>Đội hình</title><player>\n <title>An</title><no>7</no></player><player><title>Bình</title><no>9</no></player></list>";
        let t = parse_xml(titled).unwrap();
        assert_eq!(t.rows.len(), 2);
        assert_eq!((t.cell(1, 0), t.cell(1, 1)), ("Bình", "9"));
        // a plain list of values still works
        let t = parse_xml("<names><name>An</name><name>Bình</name></names>").unwrap();
        assert_eq!(t.column(0), vec!["An", "Bình"]);
    }

    #[test]
    fn text_lines_and_rows() {
        let t = parse_text("dòng 1\n\ndòng 2\n", "txt").unwrap();
        assert_eq!(t.column(0), vec!["dòng 1", "dòng 2"]);
        assert_eq!(next_row(1, 2, true), Some(0));
        assert_eq!(next_row(1, 2, false), None);
        assert_eq!(prev_row(0, 3, true), Some(2));
        assert_eq!(column_name(0), "A");
        assert_eq!(column_name(27), "AB");
    }

    #[test]
    fn excel_file() {
        let dir = std::env::temp_dir().join(format!("hds-ds-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let csv = dir.join("khach.csv");
        std::fs::write(&csv, "Tên,Chức danh\nAn,CEO\n").unwrap();
        let t = load(csv.to_str().unwrap(), "").unwrap();
        assert_eq!(t.cell(0, 1), "CEO");
        std::fs::remove_dir_all(&dir).ok();
    }
}
