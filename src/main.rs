//! The extension's process: the node starts it (`bin/gdrive`, from the extension's folder) and talks to it over stdin
//! and stdout. It searches, lists, reads and downloads Drive's files, read only (`drive.readonly`), writes Sheets'
//! cells (`spreadsheets`), makes Docs (`drive.file`, which reaches only the files it makes) and edits them
//! (`documents`), makes and writes Slides decks (`presentations`), and signs Google accounts in from the apps, with
//! Pointman's shared Google client where core has one and the vault's `gdrive.client` where it doesn't. Nothing
//! reaches Google without a sign-in in the vault, nothing that was there is deleted, only Sheets' cells and rows,
//! Docs' text and Slides' slides and text are written, and no token or code is ever logged.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context as _};
use buffa_types::google::protobuf::ListValue;
use gdrive::accounts::{self, item};
use gdrive::drive::{self, Format, Source};
use gdrive::google::{
    access_token, agent, refusal, segment, shared_access_token, Api, Endpoints, Failure, OAuthClient,
};
use gdrive::signin::{Client, SignIns, UPGRADE};
use gdrive::v1::{
    Account, AccountsParams, AccountsResult, AddParams, AddResult, ClientParams, ClientResult, DocAppendParams,
    DocAppendResult, DocCreateParams, DocCreateResult, DocReplaceParams, DocReplaceResult, DownloadParams,
    DownloadResult, File, ListParams, ListResult, NewSlide, Problem, ReadParams, ReadResult, SearchParams,
    SearchResult, Settings, SheetAppendParams, SheetAppendResult, SheetInsertParams, SheetInsertResult,
    SheetUpdateParams, SheetUpdateResult, Slide, SlidesAddParams, SlidesAddResult, SlidesCreateParams,
    SlidesCreateResult, SlidesReplaceParams, SlidesReplaceResult,
};
use gdrive::{and, count, CLIENT_ITEM, PROVIDER, SHARED};
use gdrive::{docs, office, sheets, slides};
use pointman_extension::protocol::output_request::Role;
use pointman_extension::protocol::{CredentialsCodeRequest, CredentialsCodeResponse, CredentialsSignInRequest};
use pointman_extension::{Extension, Handle, Job};
use regex::Regex;
use serde_json::{json, Value};

struct Ext {
    h: Handle,
    agent: ureq::Agent,
    ends: Endpoints,
    /// Access tokens by vault item, until they run out.
    tokens: Mutex<HashMap<String, (String, Instant)>>,
}

impl Ext {
    /// The accounts signed in, by label.
    fn have(&self) -> anyhow::Result<Vec<String>> {
        Ok(accounts::labels(self.h.secrets("gdrive.")?))
    }

    fn setting(&self) -> String {
        self.h.typed_settings::<Settings>().map(|s| s.account).unwrap_or_default()
    }

    fn reads(&self, asked: &str) -> anyhow::Result<Vec<String>> {
        accounts::for_read(&self.have()?, asked, &self.setting())
    }

    fn writes(&self, asked: &str) -> anyhow::Result<String> {
        accounts::for_write(&self.have()?, asked, &self.setting())
    }

    /// A self-hosted Pointman's own Web application client: the vault's `gdrive.client`.
    fn client(&self) -> anyhow::Result<OAuthClient> {
        let value = self.h.secret(CLIENT_ITEM).map_err(|_| {
            anyhow!(
                "no Google OAuth client of your own yet, which a Pointman without a shared one needs: type /gdrive \
                 client in the app and paste a Web application client's ID and secret"
            )
        })?;
        OAuthClient::parse(&value).ok_or_else(|| {
            anyhow!(
                "{CLIENT_ITEM} isn't a client ID and secret (…apps.googleusercontent.com, a space, then the secret): \
                 add it again with /gdrive client"
            )
        })
    }

    /// The client a sign-in sent to `redirect` goes through: core's shared one when it has one, and only if that's
    /// where `redirect` points; the vault's `gdrive.client` when core says it has none. Anything else stops the
    /// sign-in, with no falling back to the other.
    fn sign_in_client(&self, redirect: &str) -> anyhow::Result<Client> {
        let redirect = redirect.trim();
        if redirect.is_empty() {
            bail!(UPGRADE);
        }
        let core = self.h.oauth_shared_client(PROVIDER).map_err(|e| {
            anyhow!(
                "Pointman couldn't say whether it has a shared Google client, so the sign-in stops: {}",
                refusal(&e)
            )
        })?;
        if !core.shared {
            return Ok(Client::Own(self.client()?));
        }
        if core.client_id.trim().is_empty() {
            bail!("Pointman's shared Google client came with no id, so the sign-in stops: start it again");
        }
        if core.redirect_uri.trim() != redirect {
            bail!(
                "the sign-in was given {redirect} to come back to, but Pointman's shared Google client comes back to \
                 {}, so it stops: start it again",
                core.redirect_uri
            );
        }
        Ok(Client::Shared { id: core.client_id.trim().to_string() })
    }

    /// An access token for an account, made again when it's within a minute of running out, or `fresh`: through core
    /// when Pointman's shared client signed it in (`shared:` before its refresh token), else with `gdrive.client`.
    fn token(&self, label: &str, fresh: bool) -> anyhow::Result<String> {
        let name = item(label);
        if !fresh {
            let cached = self.tokens.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((token, until)) = cached.get(&name) {
                if *until > Instant::now() + Duration::from_secs(60) {
                    return Ok(token.clone());
                }
            }
        }
        let value = self.h.secret(&name)?;
        let refresh = Regex::new(r"1//[A-Za-z0-9_-]+")
            .expect("compiles")
            .find(&value)
            .map(|m| m.as_str().to_string())
            .ok_or_else(|| anyhow!("{name} isn't a Google refresh token: sign it in again with /gdrive add {label}"))?;
        let (token, lasts) = if value.trim_start().starts_with(SHARED) {
            shared_access_token(&self.h, &refresh, &name)?
        } else {
            access_token(&self.agent, &self.ends, &self.client()?, &refresh, &name)?
        };
        self.tokens.lock().unwrap_or_else(|e| e.into_inner()).insert(name, (token.clone(), Instant::now() + lasts));
        Ok(token)
    }

    fn api<T>(&self, label: &str, f: impl FnOnce(&Api) -> anyhow::Result<T>) -> anyhow::Result<T> {
        let token = |fresh: bool| self.token(label, fresh);
        f(&Api { agent: &self.agent, ends: &self.ends, token: &token })
    }
}

fn problem(account: &str, e: &anyhow::Error) -> Problem {
    Problem { account: account.to_string(), error: format!("{e:#}"), ..Default::default() }
}

/// Each account's failure in a line, for a read's text.
fn failures(failed: &[Problem]) -> String {
    failed.iter().map(|f| format!("\nCouldn't ask {}: {}", f.account, f.error)).collect()
}

/// A call that asked every account it was given, and every one failed: the error is theirs.
fn all_failed(labels: &[String], failed: &[Problem]) -> anyhow::Result<()> {
    if !labels.is_empty() && failed.len() == labels.len() {
        let each: Vec<String> = failed.iter().map(|f| format!("{}: {}", f.account, f.error)).collect();
        bail!("{}", each.join("; "));
    }
    Ok(())
}

/// Files under a heading, each in a line, with the account when there are several.
fn listing(head: String, files: &[File], several: bool, failed: &[Problem]) -> String {
    let mut text = head;
    for f in files {
        let at = if several { format!("{}: ", f.account) } else { String::new() };
        text.push_str(&format!("\n- {at}{}", drive::line(f)));
    }
    text + &failures(failed)
}

/// Pages of `files.list` until `limit` files or the last page, across every drive; and whether there were more.
fn files_list(api: &Api, label: &str, q: &str, order: &str, limit: usize) -> anyhow::Result<(Vec<File>, bool)> {
    let url = api.drive("files");
    let fields = format!("nextPageToken,files({})", drive::FIELDS);
    let (mut found, mut page) = (Vec::new(), String::new());
    while found.len() < limit {
        let size = (limit - found.len()).min(1000).to_string();
        let mut query: Vec<(&str, &str)> = vec![
            ("q", q),
            ("fields", &fields),
            ("pageSize", &size),
            ("corpora", "allDrives"),
            ("includeItemsFromAllDrives", "true"),
            ("supportsAllDrives", "true"),
        ];
        if !order.is_empty() {
            query.push(("orderBy", order));
        }
        if !page.is_empty() {
            query.push(("pageToken", &page));
        }
        let v = api.get(&url, &query)?;
        found.extend(v["files"].as_array().into_iter().flatten().map(|f| drive::file(label, f)));
        page = v["nextPageToken"].as_str().unwrap_or_default().to_string();
        if page.is_empty() {
            return Ok((found, false));
        }
    }
    Ok((found, true))
}

fn accounts_list(x: &Ext, _: &Job, _: AccountsParams) -> anyhow::Result<AccountsResult> {
    let have = x.have()?;
    if have.is_empty() {
        return Ok(AccountsResult {
            text: "No Google account is signed in: /gdrive add <label> in the app signs one in. A self-hosted \
                   Pointman needs its own OAuth client first: /gdrive client."
                .into(),
            ..Default::default()
        });
    }
    let setting = x.setting();
    let mut out = AccountsResult::default();
    let mut lines = Vec::new();
    for label in &have {
        let mut a = Account { label: label.clone(), chosen: *label == setting, ..Default::default() };
        match x.api(label, |api| api.get(&api.drive("about"), &[("fields", "user(emailAddress)")])) {
            Ok(v) => {
                a.email = v["user"]["emailAddress"].as_str().unwrap_or_default().to_string();
                a.works = true;
                lines.push(format!("{label} ({})", a.email));
            }
            Err(e) => {
                a.error = format!("{e:#}");
                lines.push(format!("{label} (not working: {})", a.error));
            }
        }
        out.accounts.push(a);
    }
    let chosen = if setting.is_empty() { String::new() } else { format!(" The account setting uses {setting}.") };
    out.text = format!("{}: {}.{chosen}", count(have.len(), "Google account", "Google accounts"), lines.join(", "));
    Ok(out)
}

fn search(x: &Ext, _: &Job, p: SearchParams) -> anyhow::Result<SearchResult> {
    let q = drive::query(&p.query);
    let limit = if p.limit > 0 { p.limit as usize } else { 25 };
    // Drive can't sort a full-text search
    let order = if q.contains("fullText") { "" } else { "modifiedTime desc" };
    let labels = x.reads(&p.account)?;
    let mut out = SearchResult::default();
    for label in &labels {
        match x.api(label, |api| files_list(api, label, &q, order, limit)) {
            Ok((files, more)) => {
                out.files.extend(files);
                out.more |= more;
            }
            Err(e) => out.failed.push(problem(label, &e)),
        }
    }
    all_failed(&labels, &out.failed)?;
    let more =
        if out.more { format!(" (there are more: raise limit past {limit}, or narrow it)") } else { String::new() };
    let head = format!("{} for {q} in {}{more}:", count(out.files.len(), "file", "files"), and(&labels));
    out.text = listing(head, &out.files, labels.len() > 1, &out.failed);
    Ok(out)
}

fn list(x: &Ext, _: &Job, p: ListParams) -> anyhow::Result<ListResult> {
    let folder = if p.folder.trim().is_empty() { "root".to_string() } else { drive::file_id(&p.folder)? };
    let q = format!("'{folder}' in parents and trashed = false");
    let labels = x.reads(&p.account)?;
    let mut out = ListResult::default();
    for label in &labels {
        match x.api(label, |api| files_list(api, label, &q, "folder,name", 1000)) {
            Ok((files, more)) => {
                out.files.extend(files);
                out.more |= more;
            }
            Err(e) => out.failed.push(problem(label, &e)),
        }
    }
    all_failed(&labels, &out.failed)?;
    let place = if folder == "root" { "My Drive's top".to_string() } else { format!("folder {folder}") };
    let more = if out.more { " (the first 1,000)" } else { "" };
    let head = format!("{} in {place}{more}, {}:", count(out.files.len(), "item", "items"), and(&labels));
    out.text = listing(head, &out.files, labels.len() > 1, &out.failed);
    Ok(out)
}

/// A file's details from the first account that has it: the account and Drive's answer.
fn find(x: &Ext, asked: &str, id: &str) -> anyhow::Result<(String, Value)> {
    let labels = x.reads(asked)?;
    let mut errors = Vec::new();
    for label in &labels {
        let url = |api: &Api| api.drive(&format!("files/{}", segment(id)));
        match x.api(label, |api| api.get(&url(api), &[("fields", drive::FIELDS), ("supportsAllDrives", "true")])) {
            Ok(v) => return Ok((label.clone(), v)),
            Err(e) => errors.push(format!("{label}: {e:#}")),
        }
    }
    bail!("no file {id} in {} ({})", and(&labels), errors.join("; "))
}

/// A file's bytes: its export as `mime`, or its own.
fn fetch(x: &Ext, label: &str, id: &str, export: Option<&str>) -> anyhow::Result<Vec<u8>> {
    x.api(label, |api| match export {
        Some(mime) => {
            api.bytes(&api.drive(&format!("files/{}/export", segment(id))), &[("mimeType", mime)], drive::MAX_BYTES)
        }
        None => {
            let query = [("alt", "media"), ("supportsAllDrives", "true")];
            api.bytes(&api.drive(&format!("files/{}", segment(id))), &query, drive::MAX_BYTES)
        }
    })
}

/// A deck's slides, each with its text and notes, from Slides' API; or, when it refuses (a sign-in from before Slides
/// was asked for, or the API off in the client's project), why, for the read to fall back to Drive's plain text.
fn deck(x: &Ext, label: &str, id: &str) -> anyhow::Result<Result<Vec<Slide>, String>> {
    match x.api(label, |api| api.get(&api.slides(&segment(id)), &[("fields", slides::FIELDS)])) {
        Ok(v) => Ok(Ok(slides::deck(&v))),
        Err(e) if matches!(e.downcast_ref::<Failure>(), Some(Failure::Said { status: 403, .. })) => {
            Ok(Err(format!("{e:#}")))
        }
        Err(e) => Err(e),
    }
}

fn read(x: &Ext, _: &Job, p: ReadParams) -> anyhow::Result<ReadResult> {
    let id = drive::file_id(&p.id)?;
    let (label, v) = find(x, &p.account, &id)?;
    let file = drive::file(&label, &v);
    let mut out = ReadResult::default();
    if file.kind == "slides" {
        match deck(x, &label, &id)? {
            Ok(slides) => return Ok(read_deck(file, slides)),
            Err(why) => {
                out.note = format!(
                    "Read as plain text, without speaker notes: Slides refused ({why}). /gdrive add {label} again, \
                     allowing Slides, reads each slide with its notes."
                )
            }
        }
    }
    let (export, format) = match drive::source(&file.mime_type) {
        Source::Export(mime, f) => (Some(mime), f),
        Source::Media(f) => (None, f),
        Source::Nothing => {
            out.format = "none".into();
            out.text = format!(
                "{} in {label}: a {} with no text to read. gdrive.download posts the file itself.",
                drive::line(&file),
                file.kind
            );
            out.file = file.into();
            return Ok(out);
        }
    };
    let data = fetch(x, &label, &id, export)?;
    let (content, how) = match format {
        Format::Markdown => (String::from_utf8_lossy(&data).into_owned(), "markdown"),
        Format::Text => (String::from_utf8_lossy(&data).into_owned(), "text"),
        Format::Pdf => (drive::pdf_text(&data)?, "text"),
        Format::Docx => (office::docx_text(&data)?, "text"),
        Format::Pptx => (office::pptx_text(&data)?, "text"),
        Format::Sheets => {
            out.sheets = drive::sheets(data)?;
            let tabs: Vec<String> = out.sheets.iter().map(|s| format!("## {}\n{}", s.name, s.csv)).collect();
            (tabs.join("\n"), "csv")
        }
    };
    let (content, truncated) = drive::cut(content, drive::MAX_TEXT);
    let tabs = if out.sheets.is_empty() {
        String::new()
    } else {
        let each: Vec<String> = out.sheets.iter().map(|s| format!("{} ({} rows)", s.name, s.rows)).collect();
        format!(", {}: {}", count(out.sheets.len(), "tab", "tabs"), each.join(", "))
    };
    let cut = if truncated { ", cut at 200,000" } else { "" };
    let note = if out.note.is_empty() { String::new() } else { format!(" {}", out.note) };
    out.text = format!(
        "{} in {label}: {} of {how}{tabs}{cut}. Its text is in content.{note}",
        drive::line(&file),
        count(content.chars().count(), "character", "characters")
    );
    out.file = file.into();
    out.content = content;
    out.format = how.into();
    out.truncated = truncated;
    Ok(out)
}

/// A deck read slide by slide: `## Slide N` sections in content, each slide in slides.
fn read_deck(file: File, slides: Vec<Slide>) -> ReadResult {
    let (content, truncated) = drive::cut(slides::content(&slides), drive::MAX_TEXT);
    let noted = slides.iter().filter(|s| !s.notes.is_empty()).count();
    let cut = if truncated { ", cut at 200,000" } else { "" };
    ReadResult {
        text: format!(
            "{} in {}: {}, {} with notes, {} of markdown{cut}. Its text is in content, each slide in slides.",
            drive::line(&file),
            file.account,
            count(slides.len(), "slide", "slides"),
            noted,
            count(content.chars().count(), "character", "characters")
        ),
        file: file.into(),
        content,
        format: "markdown".into(),
        slides,
        truncated,
        ..Default::default()
    }
}

fn download(x: &Ext, job: &Job, p: DownloadParams) -> anyhow::Result<DownloadResult> {
    let id = drive::file_id(&p.id)?;
    let (label, v) = find(x, &p.account, &id)?;
    let file = drive::file(&label, &v);
    let (export, ext) = match drive::download_as(&file.mime_type)? {
        Some((mime, ext)) => (Some(mime), ext),
        None => (None, ""),
    };
    let data = fetch(x, &label, &id, export)?;
    let name = drive::safe_name(&file.name, ext);
    let path = job.work.join(&name);
    std::fs::write(&path, &data).map_err(|e| anyhow!("couldn't write {}: {e}", path.display()))?;
    let image = export == Some("image/png") || (export.is_none() && file.kind == "image");
    job.output(&path, if image { "image" } else { "document" }, Role::Main, json!({"title": file.name}));
    let bytes = data.len() as i64;
    let made = if export.is_some() { format!(", exported as .{ext}") } else { String::new() };
    Ok(DownloadResult {
        text: format!("Posted {name} ({}{made}) from {label}'s Drive.", drive::bytes(bytes)),
        file: file.into(),
        name,
        bytes,
        ..Default::default()
    })
}

/// A Sheet's id, its name and the first account that has it.
fn sheet(x: &Ext, asked: &str, id: &str) -> anyhow::Result<(String, String, String)> {
    let id = drive::file_id(id)?;
    let (label, v) = find(x, asked, &id)?;
    let file = drive::file(&label, &v);
    if file.kind != "sheet" {
        bail!("{} isn't a Google Sheet, so it can't be written: only Sheets' cells can", drive::line(&file));
    }
    Ok((id, file.name, label))
}

/// Rows as JSON, and back.
fn rows(r: &[ListValue]) -> anyhow::Result<Vec<Value>> {
    Ok(serde_json::from_value(serde_json::to_value(r)?)?)
}

fn lists(v: Vec<Value>) -> anyhow::Result<Vec<ListValue>> {
    Ok(serde_json::from_value(Value::Array(v))?)
}

fn sheet_update(x: &Ext, _: &Job, p: SheetUpdateParams) -> anyhow::Result<SheetUpdateResult> {
    let (id, name, label) = sheet(x, &p.account, &p.id)?;
    let values = rows(&p.values)?;
    let (h, w) = sheets::shape(&values)?;
    let range = sheets::area(&p.range, h, w);
    let (before, put) = x
        .api(&label, |api| {
            let url = api.sheets(&format!("{}/values/{}", segment(&id), segment(&range)));
            let before = api.get(&url, &sheets::AS_TYPED)?;
            let query = [
                ("valueInputOption", "USER_ENTERED"),
                ("includeValuesInResponse", "true"),
                ("responseValueRenderOption", "FORMULA"),
                ("responseDateTimeRenderOption", "FORMATTED_STRING"),
            ];
            Ok((before, api.send("PUT", &url, &query, &json!({"values": values}))?))
        })
        .with_context(|| label.clone())?;
    let written = put["updatedRange"].as_str().unwrap_or(&range).to_string();
    Ok(SheetUpdateResult {
        text: format!(
            "Wrote {written} ({}) in {name}, {label}'s. Its cells before are in before: writing them back undoes it.",
            count(put["updatedCells"].as_u64().unwrap_or_default() as usize, "cell", "cells")
        ),
        range: written,
        before: lists(sheets::fill(&before["values"], h, w))?,
        after: lists(sheets::fill(&put["updatedData"]["values"], h, w))?,
        ..Default::default()
    })
}

fn sheet_append(x: &Ext, _: &Job, p: SheetAppendParams) -> anyhow::Result<SheetAppendResult> {
    let (id, name, label) = sheet(x, &p.account, &p.id)?;
    let values = rows(&p.rows)?;
    let (h, _) = sheets::shape(&values)?;
    let body = json!({"values": values});
    let v = x
        .api(&label, |api| {
            let url = api.sheets(&format!("{}/values/{}:append", segment(&id), segment(&sheets::tab(&p.tab))));
            let query = [("valueInputOption", "USER_ENTERED"), ("insertDataOption", "INSERT_ROWS")];
            api.send("POST", &url, &query, &body)
        })
        .with_context(|| label.clone())?;
    let range = v["updates"]["updatedRange"].as_str().unwrap_or_default().to_string();
    let n = count(h, "row", "rows");
    Ok(SheetAppendResult { text: format!("Appended {n} to {name}, {label}'s: {range}."), range, ..Default::default() })
}

fn sheet_insert(x: &Ext, _: &Job, p: SheetInsertParams) -> anyhow::Result<SheetInsertResult> {
    let (id, name, label) = sheet(x, &p.account, &p.id)?;
    let values = rows(&p.rows)?;
    let (h, w) = sheets::shape(&values)?;
    let before = p.before_row.max(1) as usize;
    let range = sheets::area(&format!("{}!A{before}", sheets::tab(&p.tab)), h, w);
    let put = x
        .api(&label, |api| {
            let tabs = api.get(&api.sheets(&segment(&id)), &[("fields", "sheets.properties(sheetId,title)")])?;
            let props: Vec<&Value> =
                tabs["sheets"].as_array().into_iter().flatten().map(|s| &s["properties"]).collect();
            let Some(tab) = props.iter().find(|t| t["title"] == p.tab.as_str()) else {
                let names: Vec<String> = props.iter().filter_map(|t| t["title"].as_str().map(String::from)).collect();
                bail!("{name} has no tab {:?}: its tabs are {}", p.tab, and(&names));
            };
            let insert = sheets::insert_rows(tab["sheetId"].as_i64().unwrap_or_default(), before, h);
            api.send("POST", &api.sheets(&format!("{}:batchUpdate", segment(&id))), &[], &insert)?;
            let url = api.sheets(&format!("{}/values/{}", segment(&id), segment(&range)));
            api.send("PUT", &url, &[("valueInputOption", "USER_ENTERED")], &json!({"values": values}))
        })
        .with_context(|| label.clone())?;
    let range = put["updatedRange"].as_str().unwrap_or(&range).to_string();
    let n = count(h, "row", "rows");
    Ok(SheetInsertResult {
        text: format!("Inserted {n} before row {before} of {} in {name}, {label}'s: {range}.", p.tab),
        range,
        ..Default::default()
    })
}

/// A Doc's id, its details and the first account that has it.
fn doc(x: &Ext, asked: &str, id: &str) -> anyhow::Result<(String, File)> {
    let id = drive::file_id(id)?;
    let (label, v) = find(x, asked, &id)?;
    let file = drive::file(&label, &v);
    if file.kind != "doc" {
        bail!("{} isn't a Google Doc, so it can't be written: only Google Docs' text can", drive::line(&file));
    }
    Ok((id, file))
}

fn doc_create(x: &Ext, _: &Job, p: DocCreateParams) -> anyhow::Result<DocCreateResult> {
    let title = p.title.trim();
    if title.is_empty() {
        bail!("a Doc needs a title");
    }
    let (from, content) = match (p.file.trim(), p.markdown.trim()) {
        ("", "") => ("empty", None),
        ("", _) => ("from the markdown", Some((docs::MARKDOWN, p.markdown.into_bytes()))),
        (f, "") => ("from the Word file", Some((docs::WORD, docs::word(f, &x.h.state_dir().join("files"))?))),
        _ => bail!("a Doc is made from markdown or a file, not both"),
    };
    // a folder's account is the one that has it; else the one named, or the only one
    let (label, folder) = if p.folder.trim().is_empty() {
        (x.writes(&p.account)?, None)
    } else {
        let id = drive::file_id(&p.folder)?;
        let (label, v) = find(x, &p.account, &id)?;
        let f = drive::file(&label, &v);
        if f.kind != "folder" {
            bail!("{} isn't a folder, so a Doc can't go in it", drive::line(&f));
        }
        (label, Some(f))
    };
    let meta = docs::metadata(title, folder.as_ref().map(|f| f.id.as_str()));
    let query = [("fields", docs::FIELDS), ("supportsAllDrives", "true")];
    let v = x
        .api(&label, |api| {
            let Some((kind, content)) = &content else {
                return api.send("POST", &api.drive("files"), &query, &meta);
            };
            let boundary = format!("gdrive-{}", gdrive::signin::random(12)?);
            let (kind, body) = docs::multipart(&meta, kind, content, &boundary);
            let query = [query[0], query[1], ("uploadType", "multipart")];
            api.upload(&query, &kind, &body)
        })
        .map_err(|e| match &folder {
            Some(f) if docs::refused_parent(&e) => anyhow!(
                "Google won't let this sign-in add files to {}: with drive.file it can only use folders it made. Leave \
                 folder out to make the Doc in My Drive. ({e:#})",
                f.name
            ),
            _ => e,
        })
        .with_context(|| label.clone())?;
    let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
    let (id, name, link) = (s("id"), s("name"), s("webViewLink"));
    if id.is_empty() {
        bail!("Google made no Doc: it answered without an id");
    }
    let place = folder.map_or("My Drive".to_string(), |f| format!("folder {}", f.name));
    Ok(DocCreateResult {
        text: format!("Made Doc {name} [{id}] in {place}, {label}'s, {from}: {link}"),
        account: label,
        id,
        title: name,
        link,
        ..Default::default()
    })
}

fn doc_append(x: &Ext, _: &Job, p: DocAppendParams) -> anyhow::Result<DocAppendResult> {
    if p.text.is_empty() {
        bail!("no text to add");
    }
    let (id, file) = doc(x, &p.account, &p.id)?;
    let label = file.account.clone();
    let end = x
        .api(&label, |api| {
            let now = api.get(&api.docs(&segment(&id)), &[("fields", "revisionId,body(content(endIndex))")])?;
            let end = docs::end(&now);
            let rev = now["revisionId"].as_str().unwrap_or_default();
            api.send("POST", &api.docs(&format!("{}:batchUpdate", segment(&id))), &[], &docs::append(&p.text, rev))?;
            Ok(end)
        })
        .with_context(|| label.clone())?;
    let from = end - 1;
    let to = from + docs::units(&p.text);
    Ok(DocAppendResult {
        text: format!(
            "Added {} at the end of {}, {label}'s (Docs' indexes {from} to {to}: deleting that range undoes it).",
            count(p.text.chars().count(), "character", "characters"),
            file.name
        ),
        account: label,
        id,
        link: file.link,
        before_end: end,
        ..Default::default()
    })
}

fn doc_replace(x: &Ext, _: &Job, p: DocReplaceParams) -> anyhow::Result<DocReplaceResult> {
    if p.find.is_empty() {
        bail!("no text to find");
    }
    let (id, file) = doc(x, &p.account, &p.id)?;
    let label = file.account.clone();
    let (before, answer) = x
        .api(&label, |api| {
            let url = api.drive(&format!("files/{}/export", segment(&id)));
            let before = api.bytes(&url, &[("mimeType", "text/markdown")], drive::MAX_BYTES)?;
            let request = docs::replace(&p.find, &p.replace, p.match_case);
            Ok((before, api.send("POST", &api.docs(&format!("{}:batchUpdate", segment(&id))), &[], &request)?))
        })
        .with_context(|| label.clone())?;
    let (before, truncated) = drive::cut(String::from_utf8_lossy(&before).into_owned(), drive::MAX_TEXT);
    let n = docs::occurrences(&answer);
    let cut = if truncated { " (cut at 200,000 characters)" } else { "" };
    let text = if n == 0 {
        format!("{} has no {:?}, so nothing changed, {label}'s.", file.name, p.find)
    } else {
        format!(
            "Replaced {} of {:?} in {}, {label}'s. Its markdown before is in before{cut}.",
            count(n as usize, "place", "places"),
            p.find,
            file.name
        )
    };
    Ok(DocReplaceResult {
        text,
        account: label,
        id,
        link: file.link,
        occurrences: n,
        before,
        truncated,
        ..Default::default()
    })
}

/// Where a person opens a deck.
fn deck_link(id: &str) -> String {
    format!("https://docs.google.com/presentation/d/{id}/edit")
}

/// A Google Slides deck's id and its file, from the first account that has it.
fn deck_file(x: &Ext, asked: &str, id: &str) -> anyhow::Result<(String, File)> {
    let id = drive::file_id(id)?;
    let (label, v) = find(x, asked, &id)?;
    let file = drive::file(&label, &v);
    if file.kind != "slides" {
        bail!("{} isn't a Google Slides deck, so slides can't be written to it", drive::line(&file));
    }
    Ok((id, file))
}

/// One batchUpdate of a deck.
fn batch(api: &Api, id: &str, requests: Vec<Value>) -> anyhow::Result<Value> {
    api.send("POST", &api.slides(&format!("{}:batchUpdate", segment(id))), &[], &json!({"requests": requests}))
}

/// New slides with their titles and bodies, then their notes, once Slides has made each one's notes page.
fn add_slides(api: &Api, id: &str, new: &[NewSlide], before: Option<usize>, also: Vec<Value>) -> anyhow::Result<()> {
    let prefix = slides::ids();
    let mut requests = slides::add_requests(new, before, &prefix);
    requests.extend(also);
    batch(api, id, requests)?;
    if new.iter().any(|s| !s.notes.is_empty()) {
        let after = api.get(&api.slides(&segment(id)), &[("fields", slides::NOTES_FIELDS)])?;
        let notes = slides::notes_requests(new, &prefix, &after);
        if !notes.is_empty() {
            batch(api, id, notes)?;
        }
    }
    Ok(())
}

fn slides_create(x: &Ext, _: &Job, p: SlidesCreateParams) -> anyhow::Result<SlidesCreateResult> {
    // a folder's account is the one that has it; else the one named, or the only one
    let (label, folder) = if p.folder.trim().is_empty() {
        (x.writes(&p.account)?, None)
    } else {
        let id = drive::file_id(&p.folder)?;
        let (label, v) = find(x, &p.account, &id)?;
        let f = drive::file(&label, &v);
        if f.kind != "folder" {
            bail!("{} isn't a folder, so a deck can't go in it", drive::line(&f));
        }
        (label, Some(f))
    };
    let (id, n) = x
        .api(&label, |api| {
            // made by Drive, not presentations.create, so a folder that refuses it leaves nothing made elsewhere
            let mut meta = json!({"name": p.title, "mimeType": slides::MIME});
            if let Some(f) = &folder {
                meta["parents"] = json!([f.id]);
            }
            let query = [("fields", "id"), ("supportsAllDrives", "true")];
            let made = api.send("POST", &api.drive("files"), &query, &meta).map_err(|e| match &folder {
                Some(f) if docs::refused_parent(&e) => anyhow!(
                    "Google won't let this sign-in add files to {}: with drive.file it can only use folders it \
                     made. Leave folder out to make the deck in My Drive. ({e:#})",
                    f.name
                ),
                _ => e,
            })?;
            let id = made["id"].as_str().filter(|i| !i.is_empty()).ok_or_else(|| anyhow!("Drive made no deck"))?;
            let deck = api.get(&api.slides(&segment(id)), &[("fields", "slides.objectId")])?;
            let starter: Vec<Value> = deck["slides"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|s| s["objectId"].as_str())
                .map(|o| json!({"deleteObject": {"objectId": o}}))
                .collect();
            let mut n = starter.len();
            if !p.slides.is_empty() {
                // the blank title slide Google starts a new deck with gives way to the slides given
                add_slides(api, id, &p.slides, None, starter).with_context(|| {
                    format!("made {} ({}), but its slides didn't all go in", p.title, deck_link(id))
                })?;
                n = p.slides.len();
            }
            Ok((id.to_string(), n))
        })
        .with_context(|| label.clone())?;
    let link = deck_link(&id);
    let place = folder.map_or("My Drive".to_string(), |f| format!("folder {}", f.name));
    Ok(SlidesCreateResult {
        text: format!("Made {} in {label}'s {place}, {}: {link}", p.title, count(n, "slide", "slides")),
        account: label,
        id,
        title: p.title,
        link,
        slides: n as i32,
        ..Default::default()
    })
}

fn slides_add(x: &Ext, _: &Job, p: SlidesAddParams) -> anyhow::Result<SlidesAddResult> {
    if p.slides.is_empty() {
        bail!("no slides to add: give slides, [{{\"title\": \"Plan\", \"body\": \"One\\nTwo\", \"notes\": \"…\"}}]");
    }
    let (id, file) = deck_file(x, &p.account, &p.id)?;
    let label = file.account.clone();
    x.api(&label, |api| {
        let before = if p.before > 0 {
            let v = api.get(&api.slides(&segment(&id)), &[("fields", "slides.objectId")])?;
            let have = v["slides"].as_array().map_or(0, Vec::len);
            if p.before as usize > have + 1 {
                bail!(
                    "{} has {}: before is 1 to {}, or 0 for the end",
                    file.name,
                    count(have, "slide", "slides"),
                    have + 1
                );
            }
            Some(p.before as usize)
        } else {
            None
        };
        add_slides(api, &id, &p.slides, before, vec![])
    })
    .with_context(|| label.clone())?;
    let at = if p.before > 0 { format!("from slide {}", p.before) } else { "at the end".into() };
    let n = p.slides.len();
    Ok(SlidesAddResult {
        text: format!("Added {} to {}, {label}'s, {at}.", count(n, "slide", "slides"), file.name),
        account: label,
        link: deck_link(&id),
        id,
        added: n as i32,
        ..Default::default()
    })
}

fn slides_replace(x: &Ext, _: &Job, p: SlidesReplaceParams) -> anyhow::Result<SlidesReplaceResult> {
    let (id, file) = deck_file(x, &p.account, &p.id)?;
    let label = file.account.clone();
    let (before, v) = x
        .api(&label, |api| {
            let before = api.get(&api.slides(&segment(&id)), &[("fields", slides::FIELDS)])?;
            let replace = json!({"replaceAllText": {
                "containsText": {"text": p.find, "matchCase": p.match_case}, "replaceText": p.replace}});
            Ok((before, batch(api, &id, vec![replace])?))
        })
        .with_context(|| label.clone())?;
    let n = v["replies"][0]["replaceAllText"]["occurrencesChanged"].as_i64().unwrap_or_default();
    let text = if n == 0 {
        format!("No match of {:?} in {}, {label}'s: nothing changed.", p.find, file.name)
    } else {
        format!(
            "Replaced {} of {:?} with {:?} in {}, {label}'s. Each slide's text before is in before.",
            count(n as usize, "match", "matches"),
            p.find,
            p.replace,
            file.name
        )
    };
    Ok(SlidesReplaceResult {
        text,
        account: label,
        link: deck_link(&id),
        id,
        occurrences: n as i32,
        before: slides::deck(&before),
        ..Default::default()
    })
}

fn main() -> anyhow::Result<()> {
    let mut ext = Extension::new()?;
    let x = Arc::new(Ext { h: ext.handle(), agent: agent(), ends: Endpoints::from_env(), tokens: Mutex::default() });
    let signins = Arc::new(SignIns::default());

    let xx = x.clone();
    ext.typed_command(move |job: &Job, p: AccountsParams| accounts_list(&xx, job, p));
    let xx = x.clone();
    ext.typed_command(move |job: &Job, p: SearchParams| search(&xx, job, p));
    let xx = x.clone();
    ext.typed_command(move |job: &Job, p: ListParams| list(&xx, job, p));
    let xx = x.clone();
    ext.typed_command(move |job: &Job, p: ReadParams| read(&xx, job, p));
    let xx = x.clone();
    ext.typed_command(move |job: &Job, p: DownloadParams| download(&xx, job, p));
    let xx = x.clone();
    ext.typed_command(move |job: &Job, p: SheetUpdateParams| sheet_update(&xx, job, p));
    let xx = x.clone();
    ext.typed_command(move |job: &Job, p: SheetAppendParams| sheet_append(&xx, job, p));
    let xx = x.clone();
    ext.typed_command(move |job: &Job, p: SheetInsertParams| sheet_insert(&xx, job, p));
    let xx = x.clone();
    ext.typed_command(move |job: &Job, p: DocCreateParams| doc_create(&xx, job, p));
    let xx = x.clone();
    ext.typed_command(move |job: &Job, p: DocAppendParams| doc_append(&xx, job, p));
    let xx = x.clone();
    ext.typed_command(move |job: &Job, p: DocReplaceParams| doc_replace(&xx, job, p));
    let xx = x.clone();
    ext.typed_command(move |job: &Job, p: SlidesCreateParams| slides_create(&xx, job, p));
    let xx = x.clone();
    ext.typed_command(move |job: &Job, p: SlidesAddParams| slides_add(&xx, job, p));
    let xx = x.clone();
    ext.typed_command(move |job: &Job, p: SlidesReplaceParams| slides_replace(&xx, job, p));

    // `/gdrive add` and `/gdrive client` posted (an agent, an older app): the apps open the forms for them
    ext.typed_command(|_: &Job, _: AddParams| {
        Ok(AddResult {
            text: "A Google account is signed in from the Pointman app, so its token never goes in a post: type \
                   `/gdrive add <label>` there and tap Sign in."
                .into(),
            ..Default::default()
        })
    });
    ext.typed_command(|_: &Job, _: ClientParams| {
        Ok(ClientResult {
            text: "A self-hosted Pointman's own Google OAuth client is added in the Pointman app, so its secret never \
                   goes in a post: type `/gdrive client` there and paste its client ID and secret. A hosted Pointman \
                   needs none: its sign-ins use Pointman's shared client."
                .into(),
            ..Default::default()
        })
    });

    // Sign in from the apps: Google's authorization-code flow with PKCE, back by redirect, with the shared client where
    // core has one
    let (xx, si) = (x.clone(), signins.clone());
    ext.on(move |p: CredentialsSignInRequest| {
        if p.form != "account" {
            bail!("gdrive signs in accounts only (form: account); the OAuth client is pasted with /gdrive client");
        }
        let label = p.label.trim();
        if label == CLIENT_ITEM.trim_start_matches("gdrive.") {
            bail!("{CLIENT_ITEM} is the OAuth client's place in the vault: call the account something else");
        }
        let session = p.session.as_option().map(|s| s.id.as_str()).unwrap_or_default();
        si.start(&xx.ends, xx.sign_in_client(&p.redirect_uri)?, session, &p.redirect_uri, label)
    });
    let (xx, si) = (x.clone(), signins);
    ext.on(move |p: CredentialsCodeRequest| {
        let session = p.session.as_option().map(|s| s.id.as_str()).unwrap_or_default();
        let value = si.code(&xx.h, &xx.agent, &xx.ends, session, &p.code)?;
        Ok(CredentialsCodeResponse { value, ..Default::default() })
    });

    ext.run()
}
