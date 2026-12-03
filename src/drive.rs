//! Drive's files as the commands give them: ids from links, a search's query, each file's kind, and what its text is
//! made from (Docs exported as markdown, Sheets as .xlsx and read here tab by tab, PDFs, .docx and .pptx read here).

use std::io::Cursor;

use anyhow::{anyhow, bail};
use calamine::{Data, Reader};
use regex::Regex;
use serde_json::Value;

use crate::v1::{File, Sheet};

/// The fields every file is asked for.
pub const FIELDS: &str = "id,name,mimeType,size,modifiedTime,owners(emailAddress),driveId,webViewLink";

/// The most text a read gives back.
pub const MAX_TEXT: usize = 200_000;

/// The most bytes a read or a download fetches.
pub const MAX_BYTES: u64 = 100 << 20;

const APPS: &str = "application/vnd.google-apps.";
const XLSX: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
const DOCX: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
const PPTX: &str = "application/vnd.openxmlformats-officedocument.presentationml.presentation";

/// A file's id from its id or any Drive, Docs or Sheets link to it.
pub fn file_id(given: &str) -> anyhow::Result<String> {
    let given = given.trim();
    let re = Regex::new(r"(?:/d/|/folders/|[?&]id=)([A-Za-z0-9_-]{10,})").expect("compiles");
    let id = re.captures(given).map(|c| c[1].to_string()).unwrap_or_else(|| given.to_string());
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        bail!("{given:?} isn't a Drive file's id or a link to one");
    }
    Ok(id)
}

/// A search's `q`: Drive's own syntax as it's given, or plain words found in names and contents. Trashed files are
/// left out unless the query names `trashed`.
pub fn query(given: &str) -> String {
    let given = given.trim();
    let syntax = Regex::new(r"(?i)[=<>]|\bcontains\s+'|'\s+in\s+(parents|owners|writers|readers)\b|\bhas\s*\{")
        .expect("compiles");
    let q = if syntax.is_match(given) {
        given.to_string()
    } else {
        format!("fullText contains '{}'", given.replace('\\', "\\\\").replace('\'', "\\'"))
    };
    if q.contains("trashed") {
        q
    } else {
        format!("({q}) and trashed = false")
    }
}

/// A MIME type's kind in a word.
pub fn kind(mime: &str) -> &'static str {
    match mime.strip_prefix(APPS) {
        Some("folder") => "folder",
        Some("document") => "doc",
        Some("spreadsheet") => "sheet",
        Some("presentation") => "slides",
        Some("shortcut") => "shortcut",
        Some(_) => "google file",
        None if mime == "application/pdf" => "pdf",
        None if mime.starts_with("image/") => "image",
        None if spreadsheet(mime) => "spreadsheet",
        None => "file",
    }
}

fn spreadsheet(mime: &str) -> bool {
    [XLSX, "application/vnd.ms-excel", "application/vnd.oasis.opendocument.spreadsheet"].contains(&mime)
}

fn texty(mime: &str) -> bool {
    mime.starts_with("text/") || ["application/json", "application/xml", "application/csv"].contains(&mime)
}

/// A file as Drive's API gives it.
pub fn file(account: &str, v: &Value) -> File {
    let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
    let mime = s("mimeType");
    File {
        account: account.to_string(),
        id: s("id"),
        name: s("name"),
        kind: kind(&mime).to_string(),
        mime_type: mime,
        size: v["size"].as_str().and_then(|n| n.parse().ok()).unwrap_or_default(),
        modified: s("modifiedTime"),
        owners: v["owners"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|o| o["emailAddress"].as_str().map(String::from))
            .collect(),
        drive_id: s("driveId"),
        link: s("webViewLink"),
        ..Default::default()
    }
}

/// A file in a line: its name, kind, size, the day it changed, and its id.
pub fn line(f: &File) -> String {
    let size = if f.size > 0 { format!(", {}", bytes(f.size)) } else { String::new() };
    let day = f.modified.get(..10).unwrap_or_default();
    format!("{} ({}{size}, {day}) [{}]", f.name, f.kind, f.id)
}

/// `812 KB`, `3.4 MB`.
pub fn bytes(n: i64) -> String {
    match n {
        n if n < 1 << 10 => format!("{n} B"),
        n if n < 1 << 20 => format!("{} KB", n >> 10),
        n => format!("{:.1} MB", n as f64 / (1 << 20) as f64),
    }
}

/// Where a read gets a file's text: an export to a MIME type, or the file's own bytes.
#[derive(Debug, PartialEq)]
pub enum Source {
    Export(&'static str, Format),
    Media(Format),
    Nothing,
}

/// What those bytes are.
#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Format {
    Markdown,
    Text,
    Pdf,
    Sheets,
    /// A Word document's (.docx) paragraphs.
    Docx,
    /// A PowerPoint deck's (.pptx) slides.
    Pptx,
}

pub fn source(mime: &str) -> Source {
    match mime.strip_prefix(APPS) {
        Some("document") => Source::Export("text/markdown", Format::Markdown),
        Some("spreadsheet") => Source::Export(XLSX, Format::Sheets),
        Some("presentation") => Source::Export("text/plain", Format::Text),
        Some(_) => Source::Nothing,
        None if mime == "application/pdf" => Source::Media(Format::Pdf),
        None if spreadsheet(mime) => Source::Media(Format::Sheets),
        None if mime == DOCX => Source::Media(Format::Docx),
        None if mime == PPTX => Source::Media(Format::Pptx),
        None if texty(mime) => Source::Media(Format::Text),
        None => Source::Nothing,
    }
}

/// What a download posts for a Google file: the export's MIME type and the name's ending. Other files come as they are.
pub fn download_as(mime: &str) -> anyhow::Result<Option<(&'static str, &'static str)>> {
    Ok(match mime.strip_prefix(APPS) {
        Some("document") | Some("presentation") => Some(("application/pdf", "pdf")),
        Some("spreadsheet") => Some((XLSX, "xlsx")),
        Some("drawing") => Some(("image/png", "png")),
        Some("folder") => bail!("it's a folder: gdrive.list shows what's in it"),
        Some(other) => bail!("Drive can't export a Google {other} as a file"),
        None => None,
    })
}

/// A file name that's safe to write in the work folder, ending in `.ext` when one is given.
pub fn safe_name(name: &str, ext: &str) -> String {
    let kept: String =
        name.chars().map(|c| if c.is_alphanumeric() || " ._-()".contains(c) { c } else { '_' }).collect();
    let mut out: String =
        kept.trim_matches(|c: char| c == '.' || c == '_' || c.is_whitespace()).chars().take(120).collect();
    if out.is_empty() {
        out = "file".into();
    }
    if !ext.is_empty() && !out.to_lowercase().ends_with(&format!(".{ext}")) {
        out = format!("{out}.{ext}");
    }
    out
}

/// A spreadsheet's tabs as CSV: an .xlsx (a Sheet's export), .xls or .ods.
pub fn sheets(data: Vec<u8>) -> anyhow::Result<Vec<Sheet>> {
    let mut book = calamine::open_workbook_auto_from_rs(Cursor::new(data))
        .map_err(|e| anyhow!("couldn't read it as a spreadsheet: {e}"))?;
    let mut out = Vec::new();
    for name in book.sheet_names() {
        let range = book.worksheet_range(&name).map_err(|e| anyhow!("couldn't read tab {name}: {e}"))?;
        let mut csv = String::new();
        for row in range.rows() {
            csv.push_str(&row.iter().map(cell).collect::<Vec<_>>().join(","));
            csv.push('\n');
        }
        out.push(Sheet { name, rows: range.height() as i32, csv, ..Default::default() });
    }
    Ok(out)
}

/// A cell as CSV writes it: quoted when it holds a comma, a quote or a line break.
fn cell(d: &Data) -> String {
    let text = match d {
        Data::Empty => String::new(),
        Data::DateTime(t) if t.is_datetime() => match t.to_ymd_hms_milli() {
            (y, mo, d, 0, 0, 0, _) => format!("{y:04}-{mo:02}-{d:02}"),
            (y, mo, d, h, mi, s, _) => format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}"),
        },
        other => other.to_string(),
    };
    if text.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text
    }
}

/// A PDF's text. A PDF of scans has none: that's said, not answered empty.
pub fn pdf_text(data: &[u8]) -> anyhow::Result<String> {
    let instead = "gdrive.download posts the file itself";
    let got = std::panic::catch_unwind(|| pdf_extract::extract_text_from_mem(data))
        .map_err(|_| anyhow!("couldn't read the PDF's text: {instead}"))?;
    let text = got.map_err(|e| anyhow!("couldn't read the PDF's text ({e}): {instead}"))?;
    if text.trim().is_empty() {
        bail!("the PDF has no text to read (a scan?): {instead}, to look at");
    }
    Ok(text)
}

/// Text cut at `max` characters, and whether it was.
pub fn cut(text: String, max: usize) -> (String, bool) {
    match text.char_indices().nth(max) {
        Some((at, _)) => (text[..at].to_string(), true),
        None => (text, false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_id_comes_from_a_link_or_as_it_is() {
        let id = "1AbC_dEf-123456789xyz";
        assert_eq!(file_id(id).unwrap(), id);
        assert_eq!(file_id(&format!("https://docs.google.com/spreadsheets/d/{id}/edit#gid=0")).unwrap(), id);
        assert_eq!(file_id(&format!("https://drive.google.com/drive/folders/{id}?usp=sharing")).unwrap(), id);
        assert_eq!(file_id(&format!("https://drive.google.com/open?id={id}")).unwrap(), id);
        assert!(file_id("not an id").is_err());
    }

    #[test]
    fn plain_words_search_names_and_contents() {
        assert_eq!(query("Q3 invoices"), "(fullText contains 'Q3 invoices') and trashed = false");
        assert_eq!(query("James's"), r"(fullText contains 'James\'s') and trashed = false");
        assert_eq!(
            query("name contains 'budget' and mimeType = 'application/pdf'"),
            "(name contains 'budget' and mimeType = 'application/pdf') and trashed = false"
        );
        assert_eq!(query("'abc' in parents"), "('abc' in parents) and trashed = false");
        assert_eq!(query("trashed = true"), "trashed = true", "a query that names trashed is left as it is");
    }

    #[test]
    fn each_kind_is_read_its_own_way() {
        assert_eq!(source("application/vnd.google-apps.document"), Source::Export("text/markdown", Format::Markdown));
        assert_eq!(source("application/vnd.google-apps.spreadsheet"), Source::Export(XLSX, Format::Sheets));
        assert_eq!(source("application/pdf"), Source::Media(Format::Pdf));
        assert_eq!(source(XLSX), Source::Media(Format::Sheets));
        assert_eq!(source("text/csv"), Source::Media(Format::Text));
        assert_eq!(source(DOCX), Source::Media(Format::Docx));
        assert_eq!(source(PPTX), Source::Media(Format::Pptx));
        assert_eq!(source("image/png"), Source::Nothing);
        assert_eq!(source("application/vnd.google-apps.folder"), Source::Nothing);
        assert_eq!(download_as("application/vnd.google-apps.spreadsheet").unwrap(), Some((XLSX, "xlsx")));
        assert_eq!(download_as("application/pdf").unwrap(), None);
        assert!(download_as("application/vnd.google-apps.folder").is_err());
    }

    #[test]
    fn names_are_safe_and_end_right() {
        assert_eq!(safe_name("Q3 / budget: v2", "xlsx"), "Q3 _ budget_ v2.xlsx");
        assert_eq!(safe_name("receipt.PDF", "pdf"), "receipt.PDF");
        assert_eq!(safe_name("../..", ""), "file");
    }

    #[test]
    fn text_is_cut_on_a_character() {
        assert_eq!(cut("héllo".into(), 2), ("hé".to_string(), true));
        assert_eq!(cut("hi".into(), 2), ("hi".to_string(), false));
    }

    #[test]
    fn cells_are_csv() {
        assert_eq!(cell(&Data::String("a, b".into())), "\"a, b\"");
        assert_eq!(cell(&Data::String("say \"hi\"".into())), "\"say \"\"hi\"\"\"");
        assert_eq!(cell(&Data::Float(12.5)), "12.5");
        assert_eq!(cell(&Data::Empty), "");
        let day = calamine::ExcelDateTime::new(46000.0, calamine::ExcelDateTimeType::DateTime, false);
        assert_eq!(cell(&Data::DateTime(day)), "2025-12-09");
    }
}
