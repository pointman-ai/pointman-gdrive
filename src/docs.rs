//! Docs' writes as the commands make them: a new Doc's upload (its details and its markdown, which Drive converts into
//! the Doc), and Docs' batchUpdate requests that add text at a body's end or replace text everywhere in it.

use std::path::Path;

use anyhow::{bail, Context as _};
use serde_json::{json, Value};

use crate::google::Failure;

/// A Google Doc's MIME type: a file uploaded as it is converted into one.
pub const DOC: &str = "application/vnd.google-apps.document";

/// The fields a new Doc is answered with.
pub const FIELDS: &str = "id,name,mimeType,webViewLink";

/// A new Doc's details, in `folder` when one is given.
pub fn metadata(title: &str, folder: Option<&str>) -> Value {
    let mut v = json!({"name": title, "mimeType": DOC});
    if let Some(folder) = folder {
        v["parents"] = json!([folder]);
    }
    v
}

/// Markdown's and a Word file's Content-Type, as Drive converts them.
pub const MARKDOWN: &str = "text/markdown; charset=UTF-8";
pub const WORD: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";

/// The most Drive's multipart upload takes.
const MAX_WORD: u64 = 5_000_000;

/// Drive's multipart upload of a new file's details and its content (of `kind`): the body's Content-Type and the body.
pub fn multipart(meta: &Value, kind: &str, content: &[u8], boundary: &str) -> (String, Vec<u8>) {
    let mut body = format!(
        "--{boundary}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n{meta}\r\n--{boundary}\r\nContent-Type: \
         {kind}\r\n\r\n"
    )
    .into_bytes();
    body.extend_from_slice(content);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (format!("multipart/related; boundary={boundary}"), body)
}

/// The Word file at `path`: a board file the node fetched into `inside`, after links and `..` are resolved.
pub fn word(path: &str, inside: &Path) -> anyhow::Result<Vec<u8>> {
    let real = Path::new(path).canonicalize().unwrap_or_default();
    if !inside.canonicalize().is_ok_and(|root| real.starts_with(root)) || !real.is_file() {
        bail!("file: {path} isn't a board file: share it on the board and give its pointman://asset/<id>?v=<n>");
    }
    if !real.extension().is_some_and(|e| e.eq_ignore_ascii_case("docx")) {
        bail!("file: a Doc is made from a Word file (.docx) only");
    }
    if real.metadata()?.len() > MAX_WORD {
        bail!("file: over 5 MB, the most Drive takes this way: make its pictures smaller");
    }
    std::fs::read(&real).context("file: can't read it")
}

/// Where a Doc's body ends (Docs' index, in UTF-16 code units), from documents.get's `body.content(endIndex)`: its last
/// element's end. An empty Doc still has its last newline, so 2.
pub fn end(doc: &Value) -> i64 {
    doc["body"]["content"].as_array().and_then(|c| c.last()).and_then(|e| e["endIndex"].as_i64()).unwrap_or(1)
}

/// The length Docs counts in `text`: UTF-16 code units.
pub fn units(text: &str) -> i64 {
    text.encode_utf16().count() as i64
}

/// batchUpdate's request that adds `text` at the end of the body (before its last newline), only while the Doc is
/// still at `revision`, so the end it was read at is where the text goes.
pub fn append(text: &str, revision: &str) -> Value {
    let mut v = json!({"requests": [{"insertText": {"text": text, "endOfSegmentLocation": {}}}]});
    if !revision.is_empty() {
        v["writeControl"] = json!({"requiredRevisionId": revision});
    }
    v
}

/// batchUpdate's request that replaces every `find` with `replace`.
pub fn replace(find: &str, replace: &str, match_case: bool) -> Value {
    json!({"requests": [{"replaceAllText": {
        "containsText": {"text": find, "matchCase": match_case},
        "replaceText": replace,
    }}]})
}

/// How many places a replaceAllText changed, from batchUpdate's answer.
pub fn occurrences(answer: &Value) -> i32 {
    answer["replies"][0]["replaceAllText"]["occurrencesChanged"].as_i64().unwrap_or(0) as i32
}

/// Whether Drive refused a new file's folder: a 404 for it (drive.file can't see a folder the extension didn't make), or
/// a 403 that isn't about scopes, quotas or an API that's off.
pub fn refused_parent(e: &anyhow::Error) -> bool {
    e.chain().filter_map(|c| c.downcast_ref::<Failure>()).any(|f| match f {
        Failure::Said { status: 404, .. } => true,
        Failure::Said { status: 403, reason, message } => {
            let other = ["rateLimitExceeded", "userRateLimitExceeded", "RESOURCE_EXHAUSTED", "accessNotConfigured"];
            !other.contains(&reason.as_str()) && reason != "SERVICE_DISABLED" && !message.contains("scope")
        }
        _ => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_doc_is_its_details_then_its_markdown() {
        assert_eq!(metadata("Plan", None), json!({"name": "Plan", "mimeType": DOC}));
        assert_eq!(metadata("Plan", Some("f1"))["parents"], json!(["f1"]));
        let (kind, body) = multipart(&metadata("Plan", None), MARKDOWN, b"# Hi", "b0und");
        assert_eq!(kind, "multipart/related; boundary=b0und");
        let body = String::from_utf8(body).unwrap();
        assert!(body.starts_with("--b0und\r\nContent-Type: application/json"), "{body}");
        assert!(body.contains("\r\nContent-Type: text/markdown; charset=UTF-8\r\n\r\n# Hi\r\n--b0und--\r\n"), "{body}");
    }

    #[test]
    fn the_end_is_the_last_elements_and_counted_in_utf16() {
        let doc = json!({"body": {"content": [{"endIndex": 1}, {"startIndex": 1, "endIndex": 42}]}});
        assert_eq!(end(&doc), 42);
        assert_eq!(end(&json!({})), 1);
        assert_eq!((units("abc"), units("é"), units("😀")), (3, 1, 2));
    }

    #[test]
    fn a_folder_refused_is_a_404_or_a_403_about_it() {
        let said = |status, reason: &str, message: &str| {
            anyhow::Error::from(Failure::Said { status, reason: reason.into(), message: message.into() })
                .context("work")
        };
        assert!(refused_parent(&said(404, "notFound", "File not found: f1.")));
        assert!(refused_parent(&said(
            403,
            "insufficientFilePermissions",
            "The user does not have sufficient permissions"
        )));
        assert!(!refused_parent(&said(
            403,
            "insufficientPermissions",
            "Request had insufficient authentication scopes."
        )));
        assert!(!refused_parent(&said(403, "userRateLimitExceeded", "slow down")));
        assert!(!refused_parent(&said(500, "backendError", "")));
        assert!(!refused_parent(&anyhow::anyhow!("no answer")));
    }

    #[test]
    fn requests_are_docs_own() {
        let a = append("\nMore", "rev7");
        assert_eq!(a["requests"][0]["insertText"], json!({"text": "\nMore", "endOfSegmentLocation": {}}));
        assert_eq!(a["writeControl"]["requiredRevisionId"], "rev7");
        assert!(append("x", "").get("writeControl").is_none());
        let r = replace("Q3", "Q4", true);
        assert_eq!(r["requests"][0]["replaceAllText"]["containsText"], json!({"text": "Q3", "matchCase": true}));
        assert_eq!(occurrences(&json!({"replies": [{"replaceAllText": {"occurrencesChanged": 3}}]})), 3);
        assert_eq!(occurrences(&json!({"replies": [{"replaceAllText": {}}]})), 0, "none changed leaves it out");
    }
}
