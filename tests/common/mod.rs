//! A fake Google: OAuth's token endpoint (refresh tokens, and the authorization code with its PKCE verifier) and the
//! parts of Drive's and Sheets' APIs the extension calls, on a local port, over plain HTTP/1.1. Each account has its own files,
//! picked by the access token a call carries; a call without a token it gave is a 401. It keeps every request it was
//! sent. `xlsx` and `pdf` make real files for it to serve.
#![allow(dead_code)]

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex, MutexGuard};

use serde_json::{json, Value};

pub const CLIENT_ID: &str = "123-fake.apps.googleusercontent.com";
pub const CLIENT_SECRET: &str = "GOCSPX-fakeclientsecret01";
pub const WORK_REFRESH: &str = "1//0gWORKrefreshTOKENfor-the-tests";
pub const HOME_REFRESH: &str = "1//0gHOMErefreshTOKENfor-the-tests";
pub const NEW_REFRESH: &str = "1//0gNEWrefreshTOKENfrom-a-sign-in";
pub const CODE: &str = "4/0AfakeAUTHcode-for-the-tests";
pub const ALL_SCOPES: &str = "openid https://www.googleapis.com/auth/userinfo.email \
    https://www.googleapis.com/auth/drive.readonly https://www.googleapis.com/auth/spreadsheets \
    https://www.googleapis.com/auth/documents https://www.googleapis.com/auth/presentations \
    https://www.googleapis.com/auth/drive.file";
pub const DOCX: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
pub const PPTX: &str = "application/vnd.openxmlformats-officedocument.presentationml.presentation";

/// One request it was sent.
#[derive(Debug, Clone)]
pub struct Req {
    pub method: String,
    pub path: String,
    pub query: Vec<(String, String)>,
    /// The account its token was for, if it had one.
    pub account: String,
    pub form: HashMap<String, String>,
    pub json: Value,
    /// Its body as text, and its Content-Type.
    pub body: String,
    pub content_type: String,
}

impl Req {
    pub fn q(&self, k: &str) -> Option<&str> {
        self.query.iter().find(|(key, _)| key == k).map(|(_, v)| v.as_str())
    }
}

/// One account's Drive: its files' details, their bytes, and Google files' exports (`<id> <mime>`).
#[derive(Default, Clone)]
pub struct Drive {
    pub email: String,
    pub files: Vec<Value>,
    pub media: HashMap<String, Vec<u8>>,
    pub exports: HashMap<String, Vec<u8>>,
    /// Sheets' values by A1 range, as `values.get` answers them.
    pub cells: HashMap<String, Value>,
}

#[derive(Default)]
pub struct State {
    pub requests: Vec<Req>,
    /// Each refresh token's account.
    pub refresh: HashMap<String, String>,
    pub revoked: Vec<String>,
    pub tokens: HashMap<String, String>,
    pub drives: HashMap<String, Drive>,
    /// The sign-in under way: the PKCE challenge and redirect it was started with, and the scopes the person allows.
    pub challenge: String,
    pub redirect: String,
    pub granted: String,
    pub made: u32,
    /// Folders drive.file can't add to, as the extension didn't make them.
    pub unmade: Vec<String>,
    /// What the token endpoint answers instead, as it is, when set: a status and a body that isn't JSON.
    pub garbled: Option<(u16, String)>,
    /// Slides decks by id, as presentations.get answers them; batchUpdate makes and deletes their slides.
    pub decks: HashMap<String, Value>,
    /// Whether Slides' API refuses every call, as it does a sign-in from before Slides was asked for.
    pub no_slides: bool,
}

/// A text shape.
pub fn shape(id: &str, text: &str) -> Value {
    json!({"objectId": id, "shape": {"text": {"textElements": [{"paragraphMarker": {}}, {"textRun": {"content": text}}]}}})
}

/// A slide with its shapes' text and speaker notes, whose notes shape is `<id>_n`.
pub fn slide(id: &str, texts: &[&str], notes: &str) -> Value {
    let shapes: Vec<Value> = texts.iter().enumerate().map(|(i, t)| shape(&format!("{id}_{i}"), t)).collect();
    let n = format!("{id}_n");
    let mut page = json!({"notesProperties": {"speakerNotesObjectId": n}, "pageElements": []});
    if !notes.is_empty() {
        page["pageElements"] = json!([shape(&n, notes)]);
    }
    json!({"objectId": id, "pageElements": shapes, "slideProperties": {"notesPage": page}})
}

#[derive(Clone)]
pub struct Fake {
    pub url: String,
    state: Arc<Mutex<State>>,
}

pub const XLSX: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";

pub fn file(id: &str, name: &str, mime: &str) -> Value {
    json!({"id": id, "name": name, "mimeType": mime, "modifiedTime": "2026-11-30T10:00:00.000Z",
        "owners": [{"emailAddress": "james@aurelio.example.com"}], "webViewLink": format!("https://drive.google.com/file/d/{id}/view")})
}

/// A real .xlsx: one tab per (name, rows), each cell an inline string, or a number when it parses as one.
pub fn xlsx(tabs: &[(&str, &[&[&str]])]) -> Vec<u8> {
    use zip::write::SimpleFileOptions;
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let mut put = |name: &str, body: String| {
        z.start_file(name, SimpleFileOptions::default()).unwrap();
        z.write_all(body.as_bytes()).unwrap();
    };
    let n = tabs.len();
    let sheets: String = (1..=n).map(|i| format!(r#"<Override PartName="/xl/worksheets/sheet{i}.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>"#)).collect();
    put(
        "[Content_Types].xml",
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>{sheets}</Types>"#
        ),
    );
    put("_rels/.rels", r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#.into());
    let names: String = tabs
        .iter()
        .enumerate()
        .map(|(i, (name, _))| format!(r#"<sheet name="{name}" sheetId="{}" r:id="rId{}"/>"#, i + 1, i + 1))
        .collect();
    put(
        "xl/workbook.xml",
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets>{names}</sheets></workbook>"#
        ),
    );
    let rels: String = (1..=n).map(|i| format!(r#"<Relationship Id="rId{i}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet{i}.xml"/>"#)).collect();
    put(
        "xl/_rels/workbook.xml.rels",
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{rels}</Relationships>"#
        ),
    );
    for (i, (_, rows)) in tabs.iter().enumerate() {
        let mut data = String::new();
        for (r, row) in rows.iter().enumerate() {
            data.push_str(&format!(r#"<row r="{}">"#, r + 1));
            for (c, v) in row.iter().enumerate() {
                let at = format!("{}{}", (b'A' + c as u8) as char, r + 1);
                if v.parse::<f64>().is_ok() {
                    data.push_str(&format!(r#"<c r="{at}"><v>{v}</v></c>"#));
                } else {
                    data.push_str(&format!(r#"<c r="{at}" t="inlineStr"><is><t>{v}</t></is></c>"#));
                }
            }
            data.push_str("</row>");
        }
        put(
            &format!("xl/worksheets/sheet{}.xml", i + 1),
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>{data}</sheetData></worksheet>"#
            ),
        );
    }
    z.finish().unwrap().into_inner()
}

/// A zip of (name, text) parts.
pub fn zipped(parts: &[(&str, String)]) -> Vec<u8> {
    use zip::write::SimpleFileOptions;
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, body) in parts {
        z.start_file(*name, SimpleFileOptions::default()).unwrap();
        z.write_all(body.as_bytes()).unwrap();
    }
    z.finish().unwrap().into_inner()
}

/// A real .docx: one paragraph per line, its runs split at each `|`.
pub fn docx(lines: &[&str]) -> Vec<u8> {
    let body: String = lines
        .iter()
        .map(|l| {
            let runs: String =
                l.split('|').map(|r| format!(r#"<w:r><w:t xml:space="preserve">{r}</w:t></w:r>"#)).collect();
            format!("<w:p>{runs}</w:p>")
        })
        .collect();
    zipped(&[
        ("[Content_Types].xml", r#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#.into()),
        ("word/document.xml", format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>{body}<w:sectPr/></w:body></w:document>"#)),
    ])
}

/// A real .pptx's parts: each slide's paragraphs, its part named for its place in `files` (slide1.xml, …), and the deck
/// listing them in `order` (indexes into `slides`).
pub fn pptx(slides: &[&[&str]], order: &[usize]) -> Vec<u8> {
    let mut parts = Vec::new();
    for (i, paras) in slides.iter().enumerate() {
        let ps: String = paras.iter().map(|p| format!("<a:p><a:r><a:t>{p}</a:t></a:r></a:p>")).collect();
        parts.push((
            format!("ppt/slides/slide{}.xml", i + 1),
            format!(r#"<?xml version="1.0"?><p:sld xmlns:a="a" xmlns:p="p"><p:cSld><p:spTree><p:sp><p:txBody><a:bodyPr/>{ps}</p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#),
        ));
    }
    let ids: String =
        order.iter().enumerate().map(|(n, i)| format!(r#"<p:sldId id="{}" r:id="rId{}"/>"#, 256 + n, i + 10)).collect();
    let rels: String = (0..slides.len()).map(|i| format!(r#"<Relationship Id="rId{}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide{}.xml"/>"#, i + 10, i + 1)).collect();
    parts.push(("ppt/presentation.xml".into(), format!(r#"<?xml version="1.0"?><p:presentation xmlns:p="p" xmlns:r="r"><p:sldIdLst>{ids}</p:sldIdLst></p:presentation>"#)));
    parts.push(("ppt/_rels/presentation.xml.rels".into(), format!(r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{rels}</Relationships>"#)));
    let named: Vec<(&str, String)> = parts.iter().map(|(n, b)| (n.as_str(), b.clone())).collect();
    zipped(&named)
}

/// A real one-page PDF that says `text`, its cross-reference table's offsets counted.
pub fn pdf(text: &str) -> Vec<u8> {
    let stream = format!("BT /F1 12 Tf 72 720 Td ({text}) Tj ET");
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_string(),
        format!("<< /Length {} >>\nstream\n{stream}\nendstream", stream.len()),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".to_string(),
    ];
    let mut out = String::from("%PDF-1.4\n");
    let mut offsets = Vec::new();
    for (i, o) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.push_str(&format!("{} 0 obj\n{o}\nendobj\n", i + 1));
    }
    let xref = out.len();
    out.push_str(&format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1));
    for o in offsets {
        out.push_str(&format!("{o:010} 00000 n \n"));
    }
    out.push_str(&format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objects.len() + 1));
    out.into_bytes()
}

impl Fake {
    /// A fake with two accounts: work, with a Doc, a Sheet, a PDF, an image and a folder; home, with a text file.
    pub fn start() -> Fake {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let fake =
            Fake { url, state: Arc::new(Mutex::new(State { granted: ALL_SCOPES.into(), ..Default::default() })) };
        {
            let mut s = fake.state();
            s.refresh.insert(WORK_REFRESH.into(), "work".into());
            s.refresh.insert(HOME_REFRESH.into(), "home".into());
            s.refresh.insert(NEW_REFRESH.into(), "new".into());
            let mut work = Drive { email: "james@aurelio.example.com".into(), ..Default::default() };
            work.files = vec![
                file("doc1", "Board notes", "application/vnd.google-apps.document"),
                file("sheet1", "Budget 2026", "application/vnd.google-apps.spreadsheet"),
                file("pdf1", "Invoice 42.pdf", "application/pdf"),
                file("img1", "Receipt.jpg", "image/jpeg"),
                file("folder1", "Finance", "application/vnd.google-apps.folder"),
                file("docx1", "Lease.docx", DOCX),
                file("pptx1", "Pitch.pptx", PPTX),
                file("deck1", "Q4 review", "application/vnd.google-apps.presentation"),
            ];
            work.exports.insert("deck1 text/plain".into(), b"Q4 review\nRunway 18 months".to_vec());
            s.decks.insert(
                "deck1".into(),
                json!({"presentationId": "deck1", "title": "Q4 review", "slides": [
                    slide("s1", &["Q4 review\n", "Runway 18 months\n"], "Say the runway.\n"),
                    slide("s2", &["Hiring\n"], ""),
                ]}),
            );
            work.media.insert("docx1".into(), docx(&["Lease &amp; terms", "", "Rent is |900 a month."]));
            // the deck's second slide part is its first slide
            let slides: &[&[&str]] = &[&["Ask", "2 million"], &["Acme", "Pitch deck"], &["Thanks"]];
            work.media.insert("pptx1".into(), pptx(slides, &[1, 0, 2]));
            work.exports.insert("doc1 text/markdown".into(), b"# Board notes\n\nRunway is 18 months.".to_vec());
            let budget: &[&[&str]] = &[&["Month", "Spend"], &["Jan", "1200.5"], &["Feb", "a, b"]];
            let staff: &[&[&str]] = &[&["Name"], &["Ada"]];
            work.exports.insert(format!("sheet1 {XLSX}"), xlsx(&[("Budget", budget), ("Staff", staff)]));
            work.media.insert("pdf1".into(), pdf("Invoice 42 total 300 USD"));
            work.media.insert("img1".into(), b"\xff\xd8\xff fake jpeg".to_vec());
            s.drives.insert("work".into(), work);
            let mut home = Drive { email: "james@home.example.com".into(), ..Default::default() };
            home.files = vec![file("home1", "Budget holiday", "text/plain")];
            home.media.insert("home1".into(), b"flights 900".to_vec());
            s.drives.insert("home".into(), home);
        }
        let f = fake.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let f = f.clone();
                std::thread::spawn(move || f.serve(stream));
            }
        });
        fake
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn requests(&self) -> Vec<Req> {
        self.state().requests.clone()
    }

    /// The requests to Drive (not OAuth's).
    pub fn api_requests(&self) -> Vec<Req> {
        self.requests().into_iter().filter(|r| r.path != "/token").collect()
    }

    fn serve(&self, mut stream: TcpStream) {
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        let mut words = line.split_whitespace();
        let method = words.next().unwrap_or_default().to_string();
        let target = words.next().unwrap_or_default().to_string();
        let mut headers = HashMap::new();
        loop {
            let mut h = String::new();
            if reader.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                break;
            }
            if let Some((k, v)) = h.split_once(':') {
                headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
            }
        }
        let (path, query) = match target.split_once('?') {
            Some((p, q)) => (unescape(p), pairs(q)),
            None => (unescape(&target), vec![]),
        };
        let length: usize = headers.get("content-length").and_then(|l| l.parse().ok()).unwrap_or(0);
        let mut body = vec![0u8; length];
        if reader.read_exact(&mut body).is_err() {
            return;
        }
        let text = String::from_utf8_lossy(&body).into_owned();
        let as_json: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        let form: HashMap<String, String> =
            if path == "/token" { pairs(&text).into_iter().collect() } else { HashMap::new() };
        let token = headers.get("authorization").and_then(|a| a.strip_prefix("Bearer ")).unwrap_or_default();
        let account = self.state().tokens.get(token).cloned().unwrap_or_default();
        self.state().requests.push(Req {
            method: method.clone(),
            path: path.clone(),
            query: query.clone(),
            account: account.clone(),
            form: form.clone(),
            json: as_json.clone(),
            body: text.clone(),
            content_type: headers.get("content-type").cloned().unwrap_or_default(),
        });
        let garbled = if path == "/token" { self.state().garbled.clone() } else { None };
        let (status, text) = match garbled {
            Some((status, text)) => (status, text.into_bytes()),
            None => {
                let (status, out) = if path == "/token" {
                    let (status, v) = self.oauth(&form);
                    (status, Body::Json(v))
                } else if account.is_empty() {
                    let (status, v) = error(401, "authError", "Invalid Credentials");
                    (status, Body::Json(v))
                } else {
                    self.api(&account, &method, &path, &query, &as_json, &text)
                };
                match out {
                    Body::Json(v) => (status, if v.is_null() { String::new() } else { v.to_string() }.into_bytes()),
                    Body::Raw(b) => (status, b),
                }
            }
        };
        let head = format!(
            "HTTP/1.1 {status} {}\r\nContent-Type: application/json; charset=UTF-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            if status < 400 { "OK" } else { "Error" },
            text.len()
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(&text);
        let _ = stream.flush();
    }

    fn oauth(&self, form: &HashMap<String, String>) -> (u16, Value) {
        let get = |k: &str| form.get(k).cloned().unwrap_or_default();
        let oauth_error =
            |status: u16, e: &str| (status, json!({"error": e, "error_description": format!("fake: {e}")}));
        if get("client_id") != CLIENT_ID || get("client_secret") != CLIENT_SECRET {
            return oauth_error(401, "invalid_client");
        }
        let mut s = self.state();
        s.made += 1;
        let n = s.made;
        match get("grant_type").as_str() {
            "refresh_token" => {
                let refresh = get("refresh_token");
                if s.revoked.contains(&refresh) {
                    return oauth_error(400, "invalid_grant");
                }
                let Some(account) = s.refresh.get(&refresh).cloned() else { return oauth_error(400, "invalid_grant") };
                let token = format!("at-{account}-{n}");
                s.tokens.insert(token.clone(), account);
                (200, json!({"access_token": token, "expires_in": 3599, "token_type": "Bearer"}))
            }
            "authorization_code" => {
                let verifier = get("code_verifier");
                if get("code") != CODE
                    || get("redirect_uri") != s.redirect
                    || gdrive::signin::challenge(&verifier) != s.challenge
                {
                    return oauth_error(400, "invalid_grant");
                }
                let token = format!("at-new-{n}");
                s.tokens.insert(token.clone(), "new".into());
                (
                    200,
                    json!({"access_token": token, "refresh_token": NEW_REFRESH, "expires_in": 3599,
                        "scope": s.granted, "token_type": "Bearer", "id_token": "x.y.z"}),
                )
            }
            _ => oauth_error(400, "unsupported_grant_type"),
        }
    }

    fn api(
        &self,
        account: &str,
        method: &str,
        path: &str,
        query: &[(String, String)],
        body: &Value,
        raw: &str,
    ) -> (u16, Body) {
        let q = |k: &str| query.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone()).unwrap_or_default();
        let mut s = self.state();
        let d = s.drives.get(account).cloned().unwrap_or_default();
        let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
        let json = |(status, v): (u16, Value)| (status, Body::Json(v));
        let missing = || json(error(404, "notFound", "File not found."));
        match (method, parts.as_slice()) {
            ("GET", ["drive", "v3", "about"]) => json((200, json!({"user": {"emailAddress": d.email}}))),
            ("GET", ["drive", "v3", "files"]) => {
                let query = q("q");
                let found: Vec<&Value> = d
                    .files
                    .iter()
                    .filter(|f| {
                        let name = f["name"].as_str().unwrap_or_default().to_lowercase();
                        match query.split_once("contains '") {
                            Some((_, rest)) => {
                                name.contains(&rest[..rest.find('\'').unwrap_or(rest.len())].to_lowercase())
                            }
                            None => true,
                        }
                    })
                    .collect();
                json((200, json!({"files": found})))
            }
            ("GET", ["drive", "v3", "files", id]) => match d.files.iter().find(|f| f["id"] == *id) {
                None => missing(),
                Some(_) if q("alt") == "media" => match d.media.get(*id) {
                    Some(b) => (200, Body::Raw(b.clone())),
                    None => {
                        json(error(403, "fileNotDownloadable", "Only files with binary content can be downloaded."))
                    }
                },
                Some(f) => json((200, f.clone())),
            },
            ("GET", ["drive", "v3", "files", id, "export"]) => {
                match d.exports.get(&format!("{id} {}", q("mimeType"))) {
                    Some(b) => (200, Body::Raw(b.clone())),
                    None => missing(),
                }
            }
            // Drive's new files: an upload's details are its first part's JSON
            ("POST", ["drive", "v3", "files"]) | ("POST", ["upload", "drive", "v3", "files"]) => {
                let meta = if parts[0] == "upload" {
                    let json_part = raw.split("\r\n\r\n").nth(1).unwrap_or_default();
                    serde_json::from_str(json_part.split("\r\n--").next().unwrap_or_default()).unwrap_or(Value::Null)
                } else {
                    body.clone()
                };
                // drive.file: a folder the app didn't make is one Drive won't show it
                if let Some(parent) = meta["parents"][0].as_str() {
                    if !d.files.iter().any(|f| f["id"] == parent) || s.unmade.iter().any(|u| u == parent) {
                        return json(error(404, "notFound", &format!("File not found: {parent}.")));
                    }
                }
                json((
                    200,
                    json!({"id": "newdoc1", "name": meta["name"], "mimeType": meta["mimeType"],
                        "webViewLink": "https://docs.google.com/document/d/newdoc1/edit"}),
                ))
            }
            // Docs: work's Board notes, whose body ends at 42
            ("GET", ["v1", "documents", "doc1"]) => json((
                200,
                json!({"revisionId": "rev-1", "body": {"content": [{"endIndex": 1}, {"startIndex": 1, "endIndex": 42}]}}),
            )),
            ("POST", ["v1", "documents", "doc1:batchUpdate"]) => {
                let replaced = &body["requests"][0]["replaceAllText"];
                let reply = if replaced.is_null() {
                    json!({})
                } else {
                    let find = replaced["containsText"]["text"].as_str().unwrap_or_default().to_string();
                    let text = String::from_utf8_lossy(&d.exports["doc1 text/markdown"]).into_owned();
                    let n = if replaced["containsText"]["matchCase"] == true {
                        text.matches(&find).count()
                    } else {
                        text.to_lowercase().matches(&find.to_lowercase()).count()
                    };
                    if n == 0 {
                        json!({"replaceAllText": {}})
                    } else {
                        json!({"replaceAllText": {"occurrencesChanged": n}})
                    }
                };
                json((200, json!({"documentId": "doc1", "replies": [reply]})))
            }
            // Sheets: work's Budget 2026, its tabs Budget (0) and Staff (7)
            ("GET", ["v4", "spreadsheets", "sheet1"]) => json((
                200,
                json!({"sheets": [{"properties": {"sheetId": 0, "title": "Budget"}},
                    {"properties": {"sheetId": 7, "title": "Staff"}}]}),
            )),
            ("POST", ["v4", "spreadsheets", "sheet1:batchUpdate"]) => json((200, json!({"replies": [{}]}))),
            ("GET", ["v4", "spreadsheets", "sheet1", "values", range]) => {
                json((200, json!({"range": range, "values": d.cells.get(*range)})))
            }
            ("PUT", ["v4", "spreadsheets", "sheet1", "values", range]) => json((
                200,
                json!({"updatedRange": range, "updatedCells": body["values"].as_array().map(|r| r.iter().map(|c| c.as_array().map_or(0, Vec::len)).sum::<usize>()),
                    "updatedData": {"range": range, "values": body["values"]}}),
            )),
            ("POST", ["v4", "spreadsheets", "sheet1", "values", range]) if range.ends_with(":append") => {
                json((200, json!({"updates": {"updatedRange": "Budget!A4:B5"}})))
            }
            ("PATCH", ["drive", "v3", "files", id]) => json((200, json!({"id": id}))),
            // Slides
            (_, ["v1", "presentations", ..]) if s.no_slides => {
                json(error(403, "ACCESS_TOKEN_SCOPE_INSUFFICIENT", "Request had insufficient authentication scopes."))
            }
            ("POST", ["v1", "presentations"]) => {
                let (id, title) = ("new1", body["title"].as_str().unwrap_or_default());
                let deck = json!({"presentationId": id, "title": title, "slides": [slide("p", &[], "")]});
                s.decks.insert(id.into(), deck.clone());
                let mut f = file(id, title, "application/vnd.google-apps.presentation");
                f["parents"] = json!(["root0"]);
                s.drives.get_mut(account).unwrap().files.push(f);
                json((200, deck))
            }
            ("GET", ["v1", "presentations", id]) => match s.decks.get(*id) {
                Some(deck) => json((200, deck.clone())),
                None => missing(),
            },
            ("POST", ["v1", "presentations", batch]) if batch.ends_with(":batchUpdate") => {
                let id = batch.trim_end_matches(":batchUpdate");
                let Some(deck) = s.decks.get_mut(id) else { return missing() };
                let mut replies = Vec::new();
                for r in body["requests"].as_array().into_iter().flatten() {
                    let slides = deck["slides"].as_array_mut().unwrap();
                    if let Some(c) = r.get("createSlide") {
                        let new = slide(c["objectId"].as_str().unwrap(), &[], "");
                        let at = c["insertionIndex"].as_u64().map_or(slides.len(), |i| i as usize);
                        if at > slides.len() {
                            return json(error(400, "badRequest", "insertion index out of range"));
                        }
                        slides.insert(at, new);
                        replies.push(json!({"createSlide": {"objectId": c["objectId"]}}));
                    } else if let Some(d) = r.get("deleteObject") {
                        slides.retain(|s| s["objectId"] != d["objectId"]);
                        replies.push(json!({}));
                    } else if let Some(t) = r.get("replaceAllText") {
                        // as Slides does: no occurrencesChanged when nothing matched
                        let find = t["containsText"]["text"].as_str().unwrap_or_default().to_string();
                        let n = if t["containsText"]["matchCase"] == true {
                            deck.to_string().matches(&find).count()
                        } else {
                            deck.to_string().to_lowercase().matches(&find.to_lowercase()).count()
                        };
                        replies.push(if n == 0 {
                            json!({"replaceAllText": {}})
                        } else {
                            json!({"replaceAllText": {"occurrencesChanged": n}})
                        });
                    } else {
                        replies.push(json!({}));
                    }
                }
                json((200, json!({"presentationId": id, "replies": replies})))
            }
            _ => json(error(404, "notFound", &format!("the fake has no {method} {path}"))),
        }
    }
}

pub enum Body {
    Json(Value),
    Raw(Vec<u8>),
}

fn error(status: u16, reason: &str, message: &str) -> (u16, Value) {
    (status, json!({"error": {"code": status, "message": message, "errors": [{"reason": reason}]}}))
}

fn pairs(q: &str) -> Vec<(String, String)> {
    q.split('&')
        .filter(|kv| !kv.is_empty())
        .map(|kv| {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            (unescape(k), unescape(v))
        })
        .collect()
}

fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let hex = b.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok());
        match (b[i], hex.and_then(|h| u8::from_str_radix(h, 16).ok())) {
            (b'%', Some(v)) => {
                out.push(v);
                i += 3;
                continue;
            }
            (b'+', _) => out.push(b' '),
            (c, _) => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
