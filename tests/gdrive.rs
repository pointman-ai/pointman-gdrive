//! The extension's commands under a stand-in node, against a fake Google (tests/common): sign-ins that come back by
//! redirect with PKCE, searches across every account that say which they used, and Docs, Sheets and PDFs read as text
//! or posted back, and Docs made and written. No real Google is called: the extension is pointed at the fake through
//! GOOGLE_DRIVE_BASE, GOOGLE_SHEETS_BASE, GOOGLE_DOCS_BASE and GOOGLE_OAUTH_BASE. A hosted Pointman's shared client and its broker are the
//! stand-in node's fakes (`hosted`); every other node here is a self-hosted one's, whose core has no shared client.

mod common;

use std::sync::{Arc, Mutex};

use common::{Fake, ALL_SCOPES, CLIENT_ID, CLIENT_SECRET, CODE, HOME_REFRESH, NEW_REFRESH, WORK_REFRESH};
use pointman_extension::protocol::{
    oauth_token_request::Grant, OauthSharedClientRequest, OauthSharedClientResponse, OauthTokenRequest,
    OauthTokenResponse,
};
use pointman_extension::testing::StandIn;
use pointman_extension::HostError;
use serde_json::{json, Value};

/// Core's own /oauth/callback: a self-hosted Pointman's sign-ins come back to it.
const REDIRECT: &str = "https://board.example.com/oauth/callback";
/// The shared client's: the cloud's callback, which sends the browser on to the workspace's core.
const CLOUD: &str = "https://api.pointman.ai/v1/oauth/google/callback";
const SHARED_ID: &str = "999-pointman.apps.googleusercontent.com";
/// Refresh tokens core's broker gave: one that works (work's), one Google revoked, one while the cloud is down.
const SHARED_REFRESH: &str = "1//0gSHAREDrefreshTOKENfrom-core";
const GONE_REFRESH: &str = "1//0gGONErefreshTOKENrevoked-at-google";
const LATER_REFRESH: &str = "1//0gLATERrefreshTOKENcloud-is-down";

/// The stand-in node, not started yet.
fn stand_in(fake: &Fake, settings: Value, secrets: Vec<(&str, String)>) -> StandIn {
    StandIn::new(env!("CARGO_MANIFEST_DIR"))
        .binary(env!("CARGO_BIN_EXE_gdrive"))
        .secrets(secrets)
        .settings(settings)
        .env("GOOGLE_DRIVE_BASE", &fake.url)
        .env("GOOGLE_OAUTH_BASE", &fake.url)
        .env("GOOGLE_SHEETS_BASE", &fake.url)
        .env("GOOGLE_DOCS_BASE", &fake.url)
        .env("GOOGLE_SLIDES_BASE", &fake.url)
}

/// A self-hosted Pointman's node: core has no shared client (its 404), so the extension uses gdrive.client.
fn node_with(fake: &Fake, settings: Value, secrets: Vec<(&str, String)>) -> StandIn {
    stand_in(fake, settings, secrets)
        .on(|_: OauthSharedClientRequest| Ok(OauthSharedClientResponse { shared: false, ..Default::default() }))
        .start()
        .unwrap()
}

/// A hosted Pointman's node: core's shared client, and its broker, which exchanges a sign-in's code sent to the cloud's
/// callback and refreshes the tokens it gave, an access token the fake Google takes being work's. The verifier the
/// exchange came with is kept, to check against the link's challenge.
fn hosted(fake: &Fake, secrets: Vec<(&str, String)>) -> (StandIn, Arc<Mutex<String>>) {
    let verifier = Arc::new(Mutex::new(String::new()));
    let (seen, google) = (verifier.clone(), fake.clone());
    let node = stand_in(fake, json!({}), secrets)
        .on(|_: OauthSharedClientRequest| {
            Ok(OauthSharedClientResponse {
                shared: true,
                client_id: SHARED_ID.into(),
                redirect_uri: CLOUD.into(),
                ..Default::default()
            })
        })
        .on(move |r: OauthTokenRequest| match r.grant {
            Some(Grant::Code(c)) if c.code == CODE && c.redirect_uri == CLOUD => {
                *seen.lock().unwrap() = c.verifier.clone();
                Ok(OauthTokenResponse {
                    access_token: "at-shared-new".into(),
                    expires_in: 3599,
                    token_type: "Bearer".into(),
                    scope: ALL_SCOPES.into(),
                    refresh_token: Some(SHARED_REFRESH.into()),
                    id_token: Some("x.y.z".into()),
                    ..Default::default()
                })
            }
            Some(Grant::RefreshToken(t)) if t == SHARED_REFRESH => {
                google.state().tokens.insert("at-shared-work".into(), "work".into());
                Ok(OauthTokenResponse {
                    access_token: "at-shared-work".into(),
                    expires_in: 3599,
                    token_type: "Bearer".into(),
                    scope: ALL_SCOPES.into(),
                    ..Default::default()
                })
            }
            Some(Grant::RefreshToken(t)) if t == LATER_REFRESH => {
                Err(HostError::with_code("api.pointman.ai didn't answer", "upstream").into())
            }
            _ => Err(HostError::with_code("Bad Request", "invalid_grant").into()),
        })
        .start()
        .unwrap();
    (node, verifier)
}

/// Whether the extension asked the node for gdrive.client.
fn read_the_client(node: &StandIn) -> bool {
    node.asked().iter().any(|(m, p)| m == "secret.get" && p.to_string().contains("gdrive.client"))
}

fn client() -> (&'static str, String) {
    ("gdrive.client", format!("{CLIENT_ID} {CLIENT_SECRET}"))
}

/// Two accounts signed in, work and home.
fn both(fake: &Fake) -> StandIn {
    node_with(
        fake,
        json!({}),
        vec![client(), ("gdrive.work", WORK_REFRESH.to_string()), ("gdrive.home", HOME_REFRESH.to_string())],
    )
}

fn query_of(url: &str, key: &str) -> String {
    let query = url.split_once('?').map(|(_, q)| q).unwrap_or_default();
    query.split('&').find_map(|kv| kv.strip_prefix(&format!("{key}="))).unwrap_or_default().to_string()
}

fn sign_in(node: &StandIn, session: &str, label: &str) -> Result<Value, pointman_extension::testing::Failed> {
    sign_in_to(node, session, label, REDIRECT)
}

/// A sign-in the node sends back to `redirect`.
fn sign_in_to(
    node: &StandIn,
    session: &str,
    label: &str,
    redirect: &str,
) -> Result<Value, pointman_extension::testing::Failed> {
    node.call(
        "credentials.sign_in",
        json!({"form": "account", "label": label, "person": {"id": "mem_1", "name": "james"},
            "session": {"id": session}, "redirectUri": redirect}),
    )
}

#[test]
fn a_sign_in_comes_back_by_redirect_and_is_exchanged_with_its_pkce_verifier() {
    let fake = Fake::start();
    let node = node_with(&fake, json!({}), vec![client()]);
    let started = sign_in(&node, "sgn_1", "work").unwrap();
    let url = started["url"].as_str().unwrap();
    assert!(url.starts_with("https://accounts.google.com/o/oauth2/v2/auth?"), "{url}");
    assert_eq!(query_of(url, "client_id"), CLIENT_ID);
    assert_eq!(query_of(url, "redirect_uri"), "https%3A%2F%2Fboard.example.com%2Foauth%2Fcallback");
    assert_eq!(query_of(url, "access_type"), "offline");
    assert_eq!(query_of(url, "code_challenge_method"), "S256");
    let scope = query_of(url, "scope");
    for s in ["openid", "email", "auth%2Fdrive.readonly"] {
        assert!(scope.contains(s), "{s} in {scope}");
    }
    assert!(!scope.contains("gmail") && !scope.contains("drive%20"), "Drive, read only: {scope}");
    assert!(query_of(url, "prompt").contains("consent"));
    let state = started["state"].as_str().unwrap();
    assert!((16..=128).contains(&state.len()), "core takes 16 to 128 characters: {state}");
    assert!(state.chars().all(|c| c.is_ascii_alphanumeric() || "._~-".contains(c)), "{state}");
    assert_eq!(query_of(url, "state"), state);
    // proto's JSON leaves a false out
    assert!(!started["waits"].as_bool().unwrap_or(false), "a redirect sign-in doesn't wait: {started}");
    assert!(started.get("code").is_none(), "nothing to show or paste");

    // core's callback gives the node Google's code: exchanged with the verifier whose challenge was in the link
    {
        let mut s = fake.state();
        s.challenge = query_of(url, "code_challenge");
        s.redirect = REDIRECT.into();
    }
    let got =
        node.call("credentials.code", json!({"form": "account", "session": {"id": "sgn_1"}, "code": CODE})).unwrap();
    assert_eq!(got["value"], NEW_REFRESH, "the vault's value is the refresh token alone");
    let exchange = fake
        .requests()
        .into_iter()
        .find(|r| r.form.get("grant_type").map(String::as_str) == Some("authorization_code"));
    let exchange = exchange.expect("the code was exchanged");
    assert_eq!(exchange.form["redirect_uri"], REDIRECT, "with the same redirect");
    assert_eq!(exchange.form["code"], CODE);

    // used once: the sign-in is over
    let e = node
        .call("credentials.code", json!({"form": "account", "session": {"id": "sgn_1"}, "code": CODE}))
        .unwrap_err();
    assert!(e.message.contains("ended"), "{e:?}");

    // nothing about the code, the verifier or the token in its log
    let log = node.log();
    for secret in [CODE, NEW_REFRESH, CLIENT_SECRET, exchange.form["code_verifier"].as_str()] {
        assert!(!log.contains(secret), "{secret} in the log: {log}");
    }
}

#[test]
fn a_code_with_another_verifier_or_redirect_is_refused() {
    let fake = Fake::start();
    let node = node_with(&fake, json!({}), vec![client()]);
    sign_in(&node, "sgn_1", "work").unwrap();
    // the fake expects another sign-in's challenge: Google says invalid_grant
    {
        let mut s = fake.state();
        s.challenge = "not-this-one".into();
        s.redirect = REDIRECT.into();
    }
    let e = node
        .call("credentials.code", json!({"form": "account", "session": {"id": "sgn_1"}, "code": CODE}))
        .unwrap_err();
    assert!(e.message.contains("start the sign-in again"), "{e:?}");
    assert!(!e.message.contains(CODE), "the code isn't in the error");
    // a session it never started
    let e = node
        .call("credentials.code", json!({"form": "account", "session": {"id": "sgn_9"}, "code": CODE}))
        .unwrap_err();
    assert!(e.message.contains("ended"), "{e:?}");
}

#[test]
fn a_token_answer_that_isnt_json_is_left_out_of_the_error() {
    // a cut-off answer and an error page, each holding tokens: a sign-in's exchange and a refresh say neither
    let leaked = "ya29.LEAKEDaccessTOKENfor-the-tests";
    let answers = [
        (200, format!(r#"{{"access_token": "{leaked}", "refresh_token": "{NEW_REFRESH}", "expires_in": 35"#)),
        (502, format!("<html><body>upstream: {leaked} {NEW_REFRESH}</body></html>")),
    ];
    for (status, body) in answers {
        let fake = Fake::start();
        fake.state().garbled = Some((status, body));
        let node = node_with(&fake, json!({}), vec![client(), ("gdrive.work", WORK_REFRESH.to_string())]);
        sign_in(&node, "sgn_1", "work").unwrap();
        let exchange = node
            .call("credentials.code", json!({"form": "account", "session": {"id": "sgn_1"}, "code": CODE}))
            .unwrap_err();
        let refresh = node.run("gdrive.search", json!({"query": "budget", "account": "work"})).unwrap_err();
        for e in [exchange.message, refresh.message] {
            assert!(e.contains(&format!("Google said {status}")) && e.contains("left out"), "{e}");
            for secret in [leaked, NEW_REFRESH, WORK_REFRESH, CODE] {
                assert!(!e.contains(secret), "{secret} in the error: {e}");
            }
        }
        let log = node.log();
        assert!(!log.contains(leaked) && !log.contains(NEW_REFRESH), "a token in the log: {log}");
    }
}

#[test]
fn a_sign_in_that_leaves_out_a_scope_is_refused() {
    let fake = Fake::start();
    let node = node_with(&fake, json!({}), vec![client()]);
    let url = sign_in(&node, "sgn_1", "home").unwrap()["url"].as_str().unwrap().to_string();
    {
        let mut s = fake.state();
        s.challenge = query_of(&url, "code_challenge");
        s.redirect = REDIRECT.into();
        s.granted = "openid https://www.googleapis.com/auth/userinfo.email".into();
    }
    let e = node
        .call("credentials.code", json!({"form": "account", "session": {"id": "sgn_1"}, "code": CODE}))
        .unwrap_err();
    assert!(e.message.contains("allow drive.readonly") && e.message.contains("sign home in again"), "{e:?}");
    assert!(e.message.contains("spreadsheets"), "Sheets is needed too: {e:?}");
    for s in ["documents", "presentations", "drive.file"] {
        assert!(e.message.contains(s), "{s} is needed too: {e:?}");
    }
}

#[test]
fn a_sign_in_needs_a_redirect_the_client_and_a_label_thats_not_the_clients() {
    let fake = Fake::start();
    let node = node_with(&fake, json!({}), vec![client()]);
    // an older node sends no redirect
    let e = node
        .call("credentials.sign_in", json!({"form": "account", "label": "work", "session": {"id": "sgn_1"}}))
        .unwrap_err();
    assert!(e.message.contains("pointman upgrade"), "{e:?}");
    // the field's own name is read too
    let ok = node.call(
        "credentials.sign_in",
        json!({"form": "account", "label": "work", "session": {"id": "sgn_2"}, "redirect_uri": REDIRECT}),
    );
    assert!(ok.is_ok(), "{ok:?}");
    let e = sign_in(&node, "sgn_3", "client").unwrap_err();
    assert!(e.message.contains("gdrive.client"), "{e:?}");
    let e = node
        .call("credentials.sign_in", json!({"form": "client", "session": {"id": "sgn_4"}, "redirectUri": REDIRECT}))
        .unwrap_err();
    assert!(e.message.contains("/gdrive client"), "{e:?}");

    let bare = node_with(&fake, json!({}), vec![]);
    let e = sign_in(&bare, "sgn_1", "work").unwrap_err();
    assert!(e.message.contains("/gdrive client"), "{e:?}");
    assert!(fake.requests().is_empty(), "no call to Google: {:?}", fake.requests());
}

#[test]
fn a_hosted_pointman_signs_in_with_its_shared_client_and_never_reads_gdrive_client() {
    let fake = Fake::start();
    // gdrive.client is in the vault too: the shared client is used all the same
    let (node, verifier) = hosted(&fake, vec![client()]);
    let started = sign_in_to(&node, "sgn_1", "work", CLOUD).unwrap();
    let url = started["url"].as_str().unwrap();
    assert!(url.starts_with("https://accounts.google.com/o/oauth2/v2/auth?"), "{url}");
    assert_eq!(query_of(url, "client_id"), SHARED_ID);
    assert_eq!(query_of(url, "redirect_uri"), "https%3A%2F%2Fapi.pointman.ai%2Fv1%2Foauth%2Fgoogle%2Fcallback");
    assert_eq!(query_of(url, "state"), started["state"].as_str().unwrap(), "the extension still makes the state");

    // core's broker exchanges the code, with the verifier whose challenge the link sent, and the cloud's callback
    let got =
        node.call("credentials.code", json!({"form": "account", "session": {"id": "sgn_1"}, "code": CODE})).unwrap();
    assert_eq!(got["value"], format!("shared:{SHARED_REFRESH}"), "the vault's value says the shared client gave it");
    let verifier = verifier.lock().unwrap().clone();
    assert_eq!(gdrive::signin::challenge(&verifier), query_of(url, "code_challenge"));
    assert!(fake.requests().is_empty(), "Google's token endpoint isn't called: {:?}", fake.requests());
    assert!(!read_the_client(&node), "gdrive.client isn't read: {:?}", node.asked());

    let log = node.log();
    for secret in [CODE, SHARED_REFRESH, verifier.as_str()] {
        assert!(!log.contains(secret), "{secret} in the log: {log}");
    }
}

#[test]
fn an_account_the_shared_client_signed_in_refreshes_through_core() {
    let fake = Fake::start();
    let (node, _) = hosted(&fake, vec![("gdrive.work", format!("shared:{SHARED_REFRESH}"))]);
    let done = node.run("gdrive.search", json!({"query": "budget"})).unwrap();
    assert_eq!(done.result["files"][0]["name"], "Budget 2026", "{}", done.result);
    let asked: Vec<Value> = node.asked().into_iter().filter(|(m, _)| m == "oauth.token").map(|(_, p)| p).collect();
    assert_eq!(asked, [json!({"provider": "google", "refreshToken": SHARED_REFRESH})], "the token alone, no prefix");
    assert!(fake.requests().iter().all(|r| r.path != "/token"), "Google's token endpoint isn't called");
    assert!(!read_the_client(&node), "gdrive.client isn't read");
}

#[test]
fn core_refusing_a_shared_refresh_says_what_to_do() {
    let fake = Fake::start();
    let (node, _) = hosted(
        &fake,
        vec![("gdrive.work", format!("shared:{GONE_REFRESH}")), ("gdrive.home", format!("shared:{LATER_REFRESH}"))],
    );
    let e = node.run("gdrive.search", json!({"query": "budget"})).unwrap_err();
    assert!(e.message.contains("invalid_grant") && e.message.contains("/gdrive add work"), "sign in again: {e:?}");
    assert!(e.message.contains("didn't answer") && e.message.contains("kept"), "try later: {e:?}");
    for token in [GONE_REFRESH, LATER_REFRESH] {
        assert!(!e.message.contains(token), "{token} in the error: {e:?}");
    }
}

#[test]
fn a_sign_in_stops_rather_than_fall_back_to_another_client() {
    let fake = Fake::start();
    // the node's redirect isn't the shared client's: refused, and gdrive.client isn't used instead
    let (node, _) = hosted(&fake, vec![client()]);
    let e = sign_in_to(&node, "sgn_1", "work", REDIRECT).unwrap_err();
    assert!(e.message.contains("stops") && e.message.contains(CLOUD), "{e:?}");
    assert!(!read_the_client(&node), "gdrive.client isn't read");

    // core can't say whether it has one: refused too
    let unsure = stand_in(&fake, json!({}), vec![client()])
        .on(|_: OauthSharedClientRequest| -> anyhow::Result<OauthSharedClientResponse> {
            Err(HostError::with_code("core didn't answer", "upstream").into())
        })
        .start()
        .unwrap();
    let e = sign_in(&unsure, "sgn_1", "work").unwrap_err();
    assert!(e.message.contains("stops") && e.message.contains("core didn't answer"), "{e:?}");
    assert!(!read_the_client(&unsure), "gdrive.client isn't read");

    // a code core's broker won't take: start again
    let (node, _) = hosted(&fake, vec![]);
    sign_in_to(&node, "sgn_2", "work", CLOUD).unwrap();
    let used = json!({"form": "account", "session": {"id": "sgn_2"}, "code": "4/0AusedALREADY"});
    let e = node.call("credentials.code", used).unwrap_err();
    assert!(e.message.contains("start the sign-in again") && !e.message.contains("4/0Aused"), "{e:?}");
    assert!(fake.requests().is_empty(), "Google is never called: {:?}", fake.requests());
}

#[test]
fn accounts_say_each_address_and_whether_its_sign_in_works() {
    let fake = Fake::start();
    fake.state().revoked.push(HOME_REFRESH.into());
    let node = node_with(
        &fake,
        json!({"account": "work"}),
        vec![client(), ("gdrive.work", WORK_REFRESH.to_string()), ("gdrive.home", HOME_REFRESH.to_string())],
    );
    let done = node.run("gdrive.accounts", json!({})).unwrap();
    let accounts = done.result["accounts"].as_array().unwrap();
    assert_eq!(accounts.len(), 2, "the client isn't an account: {accounts:?}");
    let home = &accounts[0];
    // proto's JSON leaves a false out
    assert_eq!((home["label"].as_str(), home["works"].as_bool().unwrap_or(false)), (Some("home"), false));
    assert!(home["error"].as_str().unwrap().contains("/gdrive add home"), "{home}");
    let work = &accounts[1];
    assert_eq!(work["email"], "james@aurelio.example.com");
    assert_eq!((work["works"].as_bool(), work["chosen"].as_bool()), (Some(true), Some(true)));
    let text = done.result["text"].as_str().unwrap();
    assert!(text.contains("work (james@aurelio.example.com)") && text.contains("home (not working"), "{text}");
    assert!(!text.contains(HOME_REFRESH) && !text.contains(WORK_REFRESH));
}

#[test]
fn a_search_asks_every_drive_of_every_account_and_says_whose() {
    let fake = Fake::start();
    let node = both(&fake);
    let done = node.run("gdrive.search", json!({"query": "budget"})).unwrap();
    let names: Vec<(&str, &str)> = done.result["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| (f["account"].as_str().unwrap(), f["name"].as_str().unwrap()))
        .collect();
    assert_eq!(names, [("home", "Budget holiday"), ("work", "Budget 2026")]);
    let asked = fake.api_requests().into_iter().find(|r| r.path == "/drive/v3/files").unwrap();
    assert_eq!(asked.q("q"), Some("(fullText contains 'budget') and trashed = false"));
    assert_eq!(asked.q("corpora"), Some("allDrives"), "shared drives too");
    assert_eq!(asked.q("includeItemsFromAllDrives"), Some("true"));
    assert_eq!(asked.q("orderBy"), None, "Drive can't sort a full-text search");
    let text = done.result["text"].as_str().unwrap();
    assert!(text.contains("home: Budget holiday") && text.contains("work: Budget 2026 (sheet"), "{text}");

    let done =
        node.run("gdrive.search", json!({"query": "name contains 'invoice'", "account": "work", "limit": 5})).unwrap();
    assert_eq!(done.result["files"][0]["id"], "pdf1");
    let asked = fake.api_requests().into_iter().rfind(|r| r.path == "/drive/v3/files").unwrap();
    assert_eq!(
        (asked.account.as_str(), asked.q("pageSize"), asked.q("orderBy")),
        ("work", Some("5"), Some("modifiedTime desc"))
    );
}

#[test]
fn a_folder_is_listed_by_its_id_or_link_and_my_drive_by_default() {
    let fake = Fake::start();
    let node = both(&fake);
    node.run("gdrive.list", json!({"account": "work"})).unwrap();
    let link = "https://drive.google.com/drive/folders/1AbCdEfGhIjK?usp=sharing";
    let done = node.run("gdrive.list", json!({"folder": link, "account": "work"})).unwrap();
    let asked: Vec<String> = fake
        .api_requests()
        .into_iter()
        .filter(|r| r.path == "/drive/v3/files")
        .map(|r| r.q("q").unwrap().to_string())
        .collect();
    assert_eq!(asked, ["'root' in parents and trashed = false", "'1AbCdEfGhIjK' in parents and trashed = false"]);
    let text = done.result["text"].as_str().unwrap();
    assert!(text.starts_with("8 items in folder 1AbCdEfGhIjK, work:") && text.contains("Finance (folder"), "{text}");
}

#[test]
fn a_doc_is_read_as_markdown() {
    let fake = Fake::start();
    let node = both(&fake);
    let done = node.run("gdrive.read", json!({"id": "doc1"})).unwrap();
    assert_eq!(done.result["content"], "# Board notes\n\nRunway is 18 months.");
    assert_eq!(
        (done.result["format"].as_str(), done.result["file"]["account"].as_str()),
        (Some("markdown"), Some("work"))
    );
    let export = fake.api_requests().into_iter().find(|r| r.path == "/drive/v3/files/doc1/export").unwrap();
    assert_eq!(export.q("mimeType"), Some("text/markdown"));
    let text = done.result["text"].as_str().unwrap();
    assert!(text.contains("Board notes (doc") && text.contains("of markdown") && !text.contains("Runway"), "{text}");
}

#[test]
fn a_sheet_is_read_as_csv_per_tab() {
    let fake = Fake::start();
    let node = both(&fake);
    let done = node.run("gdrive.read", json!({"id": "sheet1", "account": "work"})).unwrap();
    let sheets = done.result["sheets"].as_array().unwrap();
    assert_eq!(sheets[0]["name"], "Budget");
    assert_eq!(sheets[0]["csv"], "Month,Spend\nJan,1200.5\nFeb,\"a, b\"\n");
    assert_eq!((sheets[1]["name"].as_str(), sheets[1]["rows"].as_i64()), (Some("Staff"), Some(2)));
    assert!(done.result["content"].as_str().unwrap().contains("## Staff\nName\nAda\n"));
    assert_eq!(done.result["format"], "csv");
    assert!(done.result["text"].as_str().unwrap().contains("2 tabs: Budget (3 rows), Staff (2 rows)"));
}

#[test]
fn a_pdf_is_read_as_text_and_an_image_has_none() {
    let fake = Fake::start();
    let node = both(&fake);
    let done = node.run("gdrive.read", json!({"id": "pdf1"})).unwrap();
    assert!(done.result["content"].as_str().unwrap().contains("Invoice 42 total 300 USD"), "{}", done.result);
    let media = fake.api_requests().into_iter().find(|r| r.path == "/drive/v3/files/pdf1" && r.q("alt").is_some());
    assert_eq!(media.unwrap().q("supportsAllDrives"), Some("true"));
    let done = node.run("gdrive.read", json!({"id": "img1"})).unwrap();
    assert_eq!(done.result["format"], "none");
    assert!(done.result["text"].as_str().unwrap().contains("gdrive.download"));
    let e = node.run("gdrive.read", json!({"id": "nothing1"})).unwrap_err();
    assert!(e.message.contains("no file nothing1 in home and work"), "{e:?}");
}

#[test]
fn a_download_posts_the_file_and_a_sheet_comes_as_xlsx() {
    let fake = Fake::start();
    let node = both(&fake);
    let done = node.run("gdrive.download", json!({"id": "sheet1"})).unwrap();
    assert_eq!(done.result["name"], "Budget 2026.xlsx");
    let out = &done.outputs[0];
    assert_eq!(out.kind, "document");
    assert!(out.path.ends_with("/Budget 2026.xlsx"), "{}", out.path);
    let written = std::fs::read(&out.path).unwrap();
    assert_eq!(written, fake.state().drives["work"].exports[&format!("sheet1 {}", common::XLSX)]);
    assert!(done.result["text"].as_str().unwrap().contains("exported as .xlsx"));

    let done = node.run("gdrive.download", json!({"id": "img1"})).unwrap();
    assert_eq!((done.outputs[0].kind.as_str(), done.result["name"].as_str()), ("image", Some("Receipt.jpg")));
    let e = node.run("gdrive.download", json!({"id": "folder1"})).unwrap_err();
    assert!(e.message.contains("it's a folder"), "{e:?}");
}

/// The requests to Sheets.
fn sheets_requests(fake: &Fake) -> Vec<common::Req> {
    fake.api_requests().into_iter().filter(|r| r.path.starts_with("/v4/")).collect()
}

#[test]
fn a_sheet_update_writes_as_typed_and_answers_the_cells_before() {
    let fake = Fake::start();
    fake.state().drives.get_mut("work").unwrap().cells.insert("Budget!B2:C3".into(), json!([["Jan", 1200.5]]));
    let node = both(&fake);
    let values = json!([["Jan", 1300.5], ["Feb", "=B2*2"]]);
    let done =
        node.run("gdrive.sheet_update", json!({"id": "sheet1", "range": "Budget!B2", "values": values})).unwrap();
    assert_eq!(done.result["range"], "Budget!B2:C3", "the range covers the values");
    assert_eq!(done.result["before"], json!([["Jan", 1200.5], ["", ""]]), "in the values' shape, to write back");
    assert_eq!(done.result["after"], values);
    assert!(done.result["text"].as_str().unwrap().contains("Wrote Budget!B2:C3 (4 cells) in Budget 2026, work's"));
    let r = sheets_requests(&fake);
    assert_eq!((r[0].method.as_str(), r[0].path.as_str()), ("GET", "/v4/spreadsheets/sheet1/values/Budget!B2:C3"));
    assert_eq!((r[0].q("valueRenderOption"), r[0].account.as_str()), (Some("FORMULA"), "work"));
    assert_eq!((r[1].method.as_str(), r[1].q("valueInputOption")), ("PUT", Some("USER_ENTERED")));
    assert_eq!(r[1].json["values"], values);
}

#[test]
fn rows_are_appended_or_inserted_before_a_row() {
    let fake = Fake::start();
    let node = both(&fake);
    let done =
        node.run("gdrive.sheet_append", json!({"id": "sheet1", "tab": "Budget", "rows": [["Mar", 900]]})).unwrap();
    assert_eq!(done.result["range"], "Budget!A4:B5");
    let r = sheets_requests(&fake);
    assert_eq!((r[0].method.as_str(), r[0].path.as_str()), ("POST", "/v4/spreadsheets/sheet1/values/'Budget':append"));
    assert_eq!((r[0].q("valueInputOption"), r[0].q("insertDataOption")), (Some("USER_ENTERED"), Some("INSERT_ROWS")));

    let rows = json!([["Bo", "x"], ["Cy"]]);
    let done = node
        .run("gdrive.sheet_insert", json!({"id": "sheet1", "tab": "Staff", "before_row": 3, "rows": rows}))
        .unwrap();
    assert_eq!(done.result["range"], "'Staff'!A3:B4");
    let r = &sheets_requests(&fake)[1..];
    assert_eq!(r[1].path, "/v4/spreadsheets/sheet1:batchUpdate");
    let insert = &r[1].json["requests"][0]["insertDimension"];
    assert_eq!(insert["range"], json!({"sheetId": 7, "dimension": "ROWS", "startIndex": 2, "endIndex": 4}));
    assert_eq!(insert["inheritFromBefore"], true);
    assert_eq!((r[2].method.as_str(), r[2].path.as_str()), ("PUT", "/v4/spreadsheets/sheet1/values/'Staff'!A3:B4"));
    assert_eq!(r[2].json["values"], rows);

    let e = node.run("gdrive.sheet_insert", json!({"id": "sheet1", "tab": "Nope", "before_row": 2, "rows": [["a"]]}));
    assert!(e.unwrap_err().message.contains("no tab \"Nope\": its tabs are Budget and Staff"));
}

#[test]
fn only_a_sheet_is_written() {
    let fake = Fake::start();
    let node = both(&fake);
    let e = node.run("gdrive.sheet_append", json!({"id": "doc1", "tab": "x", "rows": [["a"]]})).unwrap_err();
    assert!(e.message.contains("isn't a Google Sheet"), "{e:?}");
    let e = node.run("gdrive.sheet_update", json!({"id": "sheet1", "range": "A1", "values": []})).unwrap_err();
    assert!(e.message.contains("no cells to write"), "{e:?}");
    assert!(sheets_requests(&fake).is_empty());
}

#[test]
fn word_and_powerpoint_files_are_read_as_text() {
    let fake = Fake::start();
    let node = both(&fake);
    let done = node.run("gdrive.read", json!({"id": "docx1"})).unwrap();
    assert_eq!(done.result["content"], "Lease & terms\n\nRent is 900 a month.");
    assert_eq!(done.result["format"], "text");
    let media = fake.api_requests().into_iter().find(|r| r.path == "/drive/v3/files/docx1" && r.q("alt").is_some());
    assert!(media.is_some(), "the file's own bytes, not an export");
    let done = node.run("gdrive.read", json!({"id": "pptx1"})).unwrap();
    assert_eq!(
        done.result["content"], "## Slide 1\nAcme\nPitch deck\n\n## Slide 2\nAsk\n2 million\n\n## Slide 3\nThanks",
        "in the deck's order, not its parts' names'"
    );
    assert!(done.result["text"].as_str().unwrap().contains("Pitch.pptx (file"), "{}", done.result);
}

/// The requests to Docs and Drive's new files.
fn docs_requests(fake: &Fake) -> Vec<common::Req> {
    fake.api_requests()
        .into_iter()
        .filter(|r| r.path.starts_with("/v1/documents/") || (r.method == "POST" && r.path.ends_with("/drive/v3/files")))
        .collect()
}

#[test]
fn a_doc_is_made_from_markdown_in_a_folder() {
    let fake = Fake::start();
    let node = both(&fake);
    let markdown = "# Plan\n\n- one\n- **two**";
    let done =
        node.run("gdrive.doc_create", json!({"title": "Plan", "markdown": markdown, "folder": "folder1"})).unwrap();
    assert_eq!(done.result["id"], "newdoc1");
    assert_eq!(done.result["account"], "work", "the folder's account");
    assert_eq!(done.result["link"], "https://docs.google.com/document/d/newdoc1/edit");
    let text = done.result["text"].as_str().unwrap();
    assert!(text.contains("Made Doc Plan [newdoc1] in folder Finance, work's, from the markdown"), "{text}");
    let r = docs_requests(&fake);
    assert_eq!((r[0].method.as_str(), r[0].path.as_str()), ("POST", "/upload/drive/v3/files"));
    assert_eq!((r[0].q("uploadType"), r[0].q("supportsAllDrives")), (Some("multipart"), Some("true")));
    let boundary = r[0].content_type.strip_prefix("multipart/related; boundary=").expect(&r[0].content_type);
    let body = &r[0].body;
    let meta = r#"{"mimeType":"application/vnd.google-apps.document","name":"Plan","parents":["folder1"]}"#;
    assert!(
        body.starts_with(&format!("--{boundary}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n{meta}\r\n")),
        "{body}"
    );
    assert!(
        body.ends_with(&format!("Content-Type: text/markdown; charset=UTF-8\r\n\r\n{markdown}\r\n--{boundary}--\r\n")),
        "{body}"
    );

    // no markdown: an empty Doc, its details alone; no folder: the account named
    let done = node.run("gdrive.doc_create", json!({"title": "Blank", "account": "home"})).unwrap();
    assert_eq!(done.result["account"], "home");
    let r = docs_requests(&fake);
    assert_eq!((r[1].path.as_str(), r[1].account.as_str()), ("/drive/v3/files", "home"));
    assert_eq!(r[1].json, json!({"name": "Blank", "mimeType": "application/vnd.google-apps.document"}));
}

#[test]
fn a_doc_is_made_from_a_word_file_on_the_board() {
    let fake = Fake::start();
    let dir = std::env::temp_dir().join(format!("gdrive-test-word-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let files = dir.join("extensions/gdrive/files/0a");
    std::fs::create_dir_all(&files).unwrap();
    for (path, data) in
        [(files.join("SOW.docx"), "PK word"), (files.join("a.pdf"), "%PDF"), (dir.join("mine.docx"), "PK")]
    {
        std::fs::write(path, data).unwrap();
    }
    let node = stand_in(&fake, json!({}), vec![client(), ("gdrive.work", WORK_REFRESH.to_string())])
        .state_dir(&dir)
        .on(|_: OauthSharedClientRequest| Ok(OauthSharedClientResponse { shared: false, ..Default::default() }))
        .start()
        .unwrap();
    let make = |file: std::path::PathBuf, markdown: &str| {
        node.run("gdrive.doc_create", json!({"title": "SOW", "file": file, "markdown": markdown}))
    };

    let done = make(files.join("SOW.docx"), "").unwrap();
    assert!(done.result["text"].as_str().unwrap().contains("work's, from the Word file"), "{:?}", done.result);
    let r = docs_requests(&fake);
    assert_eq!((r[0].path.as_str(), r[0].q("uploadType")), ("/upload/drive/v3/files", Some("multipart")));
    let boundary = r[0].content_type.strip_prefix("multipart/related; boundary=").unwrap();
    assert!(r[0].body.contains(r#""mimeType":"application/vnd.google-apps.document""#), "converted: {}", r[0].body);
    assert!(
        r[0].body.ends_with(&format!(
            "Content-Type: application/vnd.openxmlformats-officedocument.wordprocessingml.document\r\n\r\nPK word\r\n--{boundary}--\r\n"
        )),
        "{}",
        r[0].body
    );

    // only a Word file, only one the node fetched, and not beside markdown: nothing reaches Google
    assert!(make(files.join("a.pdf"), "").unwrap_err().message.contains("(.docx) only"));
    assert!(make(dir.join("mine.docx"), "").unwrap_err().message.contains("isn't a board file"));
    assert!(make(files.join("../../../../mine.docx"), "").unwrap_err().message.contains("isn't a board file"));
    assert!(make(files.join("SOW.docx"), "# Hi").unwrap_err().message.contains("not both"));
    assert_eq!(docs_requests(&fake).len(), 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_new_doc_needs_an_account_and_a_folder_to_go_in() {
    let fake = Fake::start();
    let node = both(&fake);
    let e = node.run("gdrive.doc_create", json!({"title": "Plan"})).unwrap_err();
    assert!(e.message.contains("2 Google accounts are signed in (home, work)"), "it doesn't guess: {e:?}");
    let e = node.run("gdrive.doc_create", json!({"title": "Plan", "folder": "sheet1"})).unwrap_err();
    assert!(e.message.contains("isn't a folder"), "{e:?}");
    assert!(docs_requests(&fake).is_empty());

    // a folder the sign-in can see but not add to: said, and no Doc made anywhere else
    fake.state().unmade.push("folder1".into());
    let e =
        node.run("gdrive.doc_create", json!({"title": "Plan", "markdown": "# Hi", "folder": "folder1"})).unwrap_err();
    assert!(
        e.message.contains("Google won't let this sign-in add files to Finance: with drive.file it can only use folders it made. Leave folder out to make the Doc in My Drive."),
        "{e:?}"
    );
    assert_eq!(docs_requests(&fake).len(), 1, "one try, no fallback");
}

#[test]
fn text_is_added_at_a_docs_end_while_its_unchanged() {
    let fake = Fake::start();
    let node = both(&fake);
    let done = node.run("gdrive.doc_append", json!({"id": "doc1", "text": "\nRunway is 20 months 😀"})).unwrap();
    assert_eq!(done.result["before_end"], 42);
    assert_eq!((done.result["id"].as_str(), done.result["account"].as_str()), (Some("doc1"), Some("work")));
    assert_eq!(done.result["link"], "https://drive.google.com/file/d/doc1/view");
    let text = done.result["text"].as_str().unwrap();
    assert!(
        text.contains("Added 22 characters at the end of Board notes, work's (Docs' indexes 41 to 64"),
        "UTF-16: {text}"
    );
    let r = docs_requests(&fake);
    assert_eq!((r[0].method.as_str(), r[0].path.as_str()), ("GET", "/v1/documents/doc1"));
    assert_eq!(r[0].q("fields"), Some("revisionId,body(content(endIndex))"));
    assert_eq!((r[1].method.as_str(), r[1].path.as_str()), ("POST", "/v1/documents/doc1:batchUpdate"));
    assert_eq!(
        r[1].json,
        json!({"requests": [{"insertText": {"text": "\nRunway is 20 months 😀", "endOfSegmentLocation": {}}}],
            "writeControl": {"requiredRevisionId": "rev-1"}})
    );
}

#[test]
fn text_is_replaced_everywhere_with_the_markdown_before() {
    let fake = Fake::start();
    let node = both(&fake);
    let done = node.run("gdrive.doc_replace", json!({"id": "doc1", "find": "runway", "replace": "Cash"})).unwrap();
    assert_eq!(done.result["occurrences"], 1);
    assert_eq!(done.result["before"], "# Board notes\n\nRunway is 18 months.");
    assert!(done.result["text"].as_str().unwrap().contains("Replaced 1 place of \"runway\" in Board notes, work's"));
    let r = docs_requests(&fake);
    assert_eq!(
        r[0].json["requests"][0]["replaceAllText"],
        json!({"containsText": {"text": "runway", "matchCase": false}, "replaceText": "Cash"})
    );
    let export = fake.api_requests().into_iter().filter(|r| r.path == "/drive/v3/files/doc1/export").count();
    assert_eq!(export, 1, "the markdown before is read before the change");

    let done = node
        .run("gdrive.doc_replace", json!({"id": "doc1", "find": "runway", "replace": "x", "match_case": true}))
        .unwrap();
    assert_eq!(done.result["occurrences"].as_i64().unwrap_or(0), 0);
    assert!(done.result["text"].as_str().unwrap().contains("has no \"runway\", so nothing changed"));
}

#[test]
fn only_a_doc_is_written() {
    let fake = Fake::start();
    let node = both(&fake);
    let e = node.run("gdrive.doc_append", json!({"id": "sheet1", "text": "x"})).unwrap_err();
    assert!(e.message.contains("Budget 2026 (sheet") && e.message.contains("isn't a Google Doc"), "{e:?}");
    let e = node.run("gdrive.doc_replace", json!({"id": "docx1", "find": "a", "replace": "b"})).unwrap_err();
    assert!(e.message.contains("isn't a Google Doc"), "a Word file isn't one: {e:?}");
    let e = node.run("gdrive.doc_append", json!({"id": "doc1", "text": ""})).unwrap_err();
    assert!(e.message.contains("text"), "{e:?}");
    assert!(docs_requests(&fake).is_empty());
}

#[test]
fn params_it_doesnt_take_fail_before_anything_runs() {
    let fake = Fake::start();
    let node = both(&fake);
    let e = node.run("gdrive.read", json!({})).unwrap_err();
    assert_eq!(e.message, "id is missing");
    let e = node.run("gdrive.search", json!({"query": "x", "acount": "work"})).unwrap_err();
    assert!(e.message.contains("acount isn't a field"), "{e:?}");
    let e = node.run("gdrive.read", json!({"id": "a/../b"})).unwrap_err();
    assert!(e.message.contains("isn't a Drive file's id"), "{e:?}");
    assert!(fake.api_requests().is_empty(), "{:?}", fake.api_requests());
}

/// The requests to Slides.
fn slides_requests(fake: &Fake) -> Vec<common::Req> {
    fake.api_requests().into_iter().filter(|r| r.path.starts_with("/v1/presentations")).collect()
}

#[test]
fn a_deck_is_read_slide_by_slide_with_its_notes() {
    let fake = Fake::start();
    let node = both(&fake);
    let done = node.run("gdrive.read", json!({"id": "deck1"})).unwrap();
    assert_eq!(
        done.result["slides"],
        json!([{"number": 1, "text": "Q4 review\nRunway 18 months", "notes": "Say the runway."},
            {"number": 2, "text": "Hiring"}])
    );
    assert_eq!(
        done.result["content"],
        "## Slide 1\nQ4 review\nRunway 18 months\nNotes: Say the runway.\n\n## Slide 2\nHiring\n"
    );
    assert_eq!(done.result["format"], "markdown");
    let text = done.result["text"].as_str().unwrap();
    assert!(text.contains("Q4 review (slides") && text.contains("2 slides, 1 with notes"), "{text}");
    let get = slides_requests(&fake).into_iter().find(|r| r.path == "/v1/presentations/deck1").unwrap();
    assert!(get.q("fields").unwrap().contains("notesPage"), "{get:?}");
    assert!(fake.api_requests().iter().all(|r| !r.path.ends_with("/export")), "no export when Slides answers");
}

#[test]
fn a_sign_in_without_slides_reads_a_deck_as_plain_text_and_says_so() {
    let fake = Fake::start();
    fake.state().no_slides = true;
    let node = both(&fake);
    let done = node.run("gdrive.read", json!({"id": "deck1"})).unwrap();
    assert_eq!(done.result["content"], "Q4 review\nRunway 18 months");
    assert_eq!((done.result["format"].as_str(), done.result.get("slides")), (Some("text"), None));
    let note = done.result["note"].as_str().unwrap();
    assert!(note.contains("without speaker notes") && note.contains("/gdrive add work"), "{note}");
    assert!(done.result["text"].as_str().unwrap().contains(note));
    let export = fake.api_requests().into_iter().find(|r| r.path == "/drive/v3/files/deck1/export").unwrap();
    assert_eq!(export.q("mimeType"), Some("text/plain"));
}

#[test]
fn a_deck_is_made_with_its_slides_and_notes_in_a_folder() {
    let fake = Fake::start();
    let node = node_with(&fake, json!({}), vec![client(), ("gdrive.work", WORK_REFRESH.to_string())]);
    let slides = json!([{"title": "Plan", "body": "Hire\nShip"}, {"title": "Ask", "body": "", "notes": "Pause."}]);
    let done =
        node.run("gdrive.slides_create", json!({"title": "Q1 plan", "slides": slides, "folder": "folder1"})).unwrap();
    assert_eq!(
        (done.result["account"].as_str(), done.result["id"].as_str(), done.result["slides"].as_i64()),
        (Some("work"), Some("new1"), Some(2))
    );
    assert_eq!(done.result["link"], "https://docs.google.com/presentation/d/new1/edit");
    assert!(done.result["text"].as_str().unwrap().contains("Made Q1 plan in work's folder Finance, 2 slides"));
    let r: Vec<common::Req> =
        fake.api_requests().into_iter().filter(|r| r.method == "POST" || r.path.starts_with("/v1/")).collect();
    assert_eq!((r[0].method.as_str(), r[0].path.as_str()), ("POST", "/drive/v3/files"));
    assert_eq!(
        r[0].json,
        json!({"name": "Q1 plan", "mimeType": "application/vnd.google-apps.presentation", "parents": ["folder1"]})
    );
    assert_eq!((r[1].method.as_str(), r[1].path.as_str()), ("GET", "/v1/presentations/new1"));
    let made = &r[2].json["requests"];
    assert_eq!(r[2].path, "/v1/presentations/new1:batchUpdate");
    let creates: Vec<&Value> = made.as_array().unwrap().iter().filter(|q| q.get("createSlide").is_some()).collect();
    assert_eq!(creates.len(), 2);
    assert_eq!(creates[0]["createSlide"]["slideLayoutReference"]["predefinedLayout"], "TITLE_AND_BODY");
    let texts: Vec<&str> = made.as_array().unwrap().iter().filter_map(|q| q["insertText"]["text"].as_str()).collect();
    assert_eq!(texts, ["Plan", "Hire\nShip", "Ask"], "nothing inserted for an empty body");
    assert_eq!(made.as_array().unwrap().last().unwrap(), &json!({"deleteObject": {"objectId": "p"}}));
    // the notes go in the new slide's speaker-notes shape, which Slides names once it's made
    let second = creates[1]["createSlide"]["objectId"].as_str().unwrap();
    assert_eq!(r[3].method, "GET");
    assert_eq!(
        r[4].json["requests"],
        json!([{"insertText": {"objectId": format!("{second}_n"), "insertionIndex": 0, "text": "Pause."}}])
    );
    assert_eq!(r.len(), 5);
    let deck = fake.state().decks["new1"]["slides"].clone();
    assert_eq!(deck.as_array().unwrap().len(), 2, "the blank starter slide gave way: {deck}");
}

#[test]
fn a_folder_that_refuses_a_new_deck_leaves_nothing_made() {
    let fake = Fake::start();
    let node = node_with(&fake, json!({}), vec![client(), ("gdrive.work", WORK_REFRESH.to_string())]);
    fake.state().unmade.push("folder1".into());
    let e = node.run("gdrive.slides_create", json!({"title": "x", "folder": "folder1"})).unwrap_err();
    assert!(e.message.contains("Google won't let this sign-in add files to Finance"), "{e:?}");
    assert!(e.message.contains("Leave folder out"), "{e:?}");
    assert!(!fake.state().decks.contains_key("new1"), "no deck anywhere else");
    let e = node.run("gdrive.slides_create", json!({"title": "x", "folder": "doc1"})).unwrap_err();
    assert!(e.message.contains("isn't a folder"), "{e:?}");
}

#[test]
fn a_new_deck_needs_one_account_when_several_are_signed_in() {
    let fake = Fake::start();
    let node = both(&fake);
    let e = node.run("gdrive.slides_create", json!({"title": "x"})).unwrap_err();
    assert!(e.message.contains("2 Google accounts are signed in (home, work)"), "{e:?}");
    let done = node.run("gdrive.slides_create", json!({"title": "x", "account": "home"})).unwrap();
    assert_eq!((done.result["account"].as_str(), done.result["slides"].as_i64()), (Some("home"), Some(1)));
    assert_eq!(slides_requests(&fake).len(), 1, "no slides given: the deck is only looked at");
}

#[test]
fn slides_are_added_before_a_slide_or_at_the_end() {
    let fake = Fake::start();
    let node = both(&fake);
    let slides = json!([{"title": "Costs", "body": "Flat", "notes": "Quick."}]);
    let done = node.run("gdrive.slides_add", json!({"id": "deck1", "slides": slides, "before": 2})).unwrap();
    assert_eq!((done.result["added"].as_i64(), done.result["account"].as_str()), (Some(1), Some("work")));
    assert!(done.result["text"].as_str().unwrap().contains("Added 1 slide to Q4 review, work's, from slide 2"));
    let r = slides_requests(&fake);
    assert_eq!(r[0].q("fields"), Some("slides.objectId"));
    assert_eq!(r[1].json["requests"][0]["createSlide"]["insertionIndex"], 1);
    let ids: Vec<String> = fake.state().decks["deck1"]["slides"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["objectId"].as_str().unwrap().to_string())
        .collect();
    assert_eq!((ids.len(), ids[0].as_str(), ids[2].as_str()), (3, "s1", "s2"), "{ids:?}");
    assert_eq!(r[3].json["requests"][0]["insertText"]["objectId"], format!("{}_n", ids[1]));

    let at_end = node.run("gdrive.slides_add", json!({"id": "deck1", "slides": [{"title": "End"}]})).unwrap();
    assert!(at_end.result["text"].as_str().unwrap().contains("at the end"));
    let e = node.run("gdrive.slides_add", json!({"id": "deck1", "slides": [{"title": "x"}], "before": 9})).unwrap_err();
    assert!(e.message.contains("Q4 review has 4 slides: before is 1 to 5"), "{e:?}");
}

#[test]
fn a_replace_answers_each_slides_text_before() {
    let fake = Fake::start();
    let node = both(&fake);
    let done = node
        .run(
            "gdrive.slides_replace",
            json!({"id": "deck1", "find": "18 months", "replace": "20 months", "match_case": true}),
        )
        .unwrap();
    assert_eq!(done.result["occurrences"], 1);
    assert_eq!(done.result["before"][0]["text"], "Q4 review\nRunway 18 months");
    assert_eq!(done.result["before"][0]["notes"], "Say the runway.");
    let r = slides_requests(&fake);
    assert_eq!(
        r[1].json["requests"][0]["replaceAllText"],
        json!({"containsText": {"text": "18 months", "matchCase": true}, "replaceText": "20 months"})
    );
    let none = node.run("gdrive.slides_replace", json!({"id": "deck1", "find": "nowhere", "replace": "x"})).unwrap();
    assert!(none.result["text"].as_str().unwrap().contains("nothing changed"));
}

#[test]
fn only_a_deck_gets_slides_and_a_refused_write_says_why() {
    let fake = Fake::start();
    let node = both(&fake);
    let e = node.run("gdrive.slides_add", json!({"id": "doc1", "slides": [{"title": "x"}]})).unwrap_err();
    assert!(e.message.contains("isn't a Google Slides deck"), "{e:?}");
    let e = node.run("gdrive.slides_add", json!({"id": "deck1", "slides": []})).unwrap_err();
    assert!(e.message.contains("no slides to add"), "{e:?}");
    assert!(slides_requests(&fake).is_empty());
    fake.state().no_slides = true;
    let e = node.run("gdrive.slides_replace", json!({"id": "deck1", "find": "a", "replace": "b"})).unwrap_err();
    assert!(e.message.starts_with("work: ") && e.message.contains("403 ACCESS_TOKEN_SCOPE_INSUFFICIENT"), "{e:?}");
}
