# gdrive

A Pointman extension that gives every agent Google Drive, and writes to Google Sheets and Docs, with any number of Google accounts. Each account
is signed in from the Pointman apps and kept in the vault as `gdrive.<label>`, so every machine with the extension uses
the same sign-ins, and no agent depends on one person's own connectors. Agents search, list folders, read Docs, Sheets,
Word and PowerPoint files and PDFs as text, post files back to the board, write Sheets' cells and rows, and make Docs
and edit their text. The sign-in asks for `drive.readonly`, `spreadsheets`, `documents`, `presentations` and
`drive.file` (which reaches only the files the extension makes): only Sheets, Docs and Slides are written, and nothing
is deleted.

| File | What |
|---|---|
| `SKILL.md` | The agents' guidance: the commands, accounts, privacy |
| `proto/gdrive/v1/gdrive.proto` | The commands' params and results, and the settings |
| `src/` | The process: `signin` (authorization code + PKCE, shared or own client), `accounts` (which account a call uses), `drive` (ids, queries, and Docs, Sheets and PDFs as text), `office` (.docx and .pptx as text), `sheets` (Sheets' writes), `docs` (Docs' writes), `slides` (Slides decks read per slide, and the requests that add slides), `google` (the HTTP calls, and refreshes through core) |

## Install

```
pointman add pointman-ai/pointman-gdrive
```

## Sign accounts in

**`/gdrive add <label>`** in the app for each account (`/gdrive add work`, `/gdrive add personal`), and tap Sign in. Google's
page opens; pick the account and allow it. Pointman finishes the sign-in by itself: nothing to paste.

On a hosted Pointman that's all: the sign-in goes through Pointman's own Google client, core's shared client, whose
redirect URI is `https://api.pointman.ai/v1/oauth/google/callback`. The extension never holds that client's secret:
it exchanges the code and refreshes the account's token through core. The vault keeps the refresh token with `shared:`
before it, so its refreshes keep going through core.

The sign-in asks for `openid email`, `drive.readonly` and `spreadsheets`. An account signed in before 0.2.0 has no
`spreadsheets`: run `/gdrive add <label>` again for it. It's Google's authorization-code flow with PKCE, coming back by
redirect; Google's device flow can't grant Drive. It needs node 0.4.12 or later.

### A self-hosted Pointman: your own OAuth client, once

A Pointman with no shared client (its core says it has none) signs in with a client of yours, before the first
`/gdrive add`:

1. In [Google Cloud console](https://console.cloud.google.com/), in a project of yours:
   - APIs & Services › Library: turn on the **Google Drive API**, the **Google Sheets API**, the **Google Docs API** and the **Google Slides API**.
   - OAuth consent screen: add the scopes above, and publish it **In production** (or make it **Internal** for a
     Google Workspace organisation). While it's in Testing, Google's refresh tokens run out after 7 days.
   - Credentials › Create OAuth client ID › **Web application**, with the authorised redirect URI
     `https://<your Pointman>/oauth/callback`: your core's own callback, not the shared client's.

   gmail and gcal can use the same client: each sign-in asks only for its own extension's scopes.
2. **`/gdrive client`** in the app: paste the client's ID, a space, then its secret.

An account is refreshed with the client that signed it in, so accounts signed in before a Pointman had a shared client
keep using `gdrive.client`.

## The commands

| Command | What it does |
|---|---|
| `gdrive.accounts {}` | Each account's label and address, and whether its sign-in works |
| `gdrive.search {query, account?, limit?}` | Files across My Drive, shared with me and shared drives: Drive's query syntax, or plain words |
| `gdrive.list {folder?, account?}` | A folder's children (its id or link), folders first; My Drive's top by default |
| `gdrive.read {id, account?}` | A file's details and text: Docs as markdown, Sheets and .xlsx as CSV per tab, Slides per slide with speaker notes (`presentations.get`; Drive's plain text, said in `note`, when Slides refuses), .docx as paragraphs, .pptx as `## Slide N` sections, PDFs and text files as text |
| `gdrive.download {id, account?}` | The file posted back as a board file: Docs and Slides as PDF, Sheets as .xlsx |
| `gdrive.sheet_update {id, range, values, account?}` | Values written to an A1 range as typed (`USER_ENTERED`); answers the range and its cells before and after |
| `gdrive.sheet_append {id, tab, rows, account?}` | Rows added after a tab's last row (`INSERT_ROWS`); answers the range |
| `gdrive.sheet_insert {id, tab, before_row, rows, account?}` | Rows inserted before a row, formatted as the row above, then written; answers the range |
| `gdrive.doc_create {title, markdown? or file?, folder?, account?}` | A new Doc uploaded from markdown, or from a Word file on the board (`file`, .docx, at most 5 MB), and converted (`files.create`, multipart), in a folder when given; answers its id and link |
| `gdrive.doc_append {id, text, account?}` | Text inserted at the body's end (`insertText`, `endOfSegmentLocation`, at the revision it read); answers `before_end` |
| `gdrive.doc_replace {id, find, replace, match_case?, account?}` | Every match replaced (`replaceAllText`); answers the count and the Doc's markdown before |
| `gdrive.slides_create {title, slides?, folder?, account?}` | A new deck (Drive's `files.create`, in `folder` when given), its slides added in place of the blank starter slide; answers its id and link |
| `gdrive.slides_add {id, slides, before?, account?}` | Slides added (`createSlide`, Title and body, with `insertText`), then their speaker notes; at the end or from slide `before` |
| `gdrive.slides_replace {id, find, replace, match_case?, account?}` | `replaceAllText` across the deck and its notes; answers the matches changed and each slide's text before |
| `/gdrive add`, `/gdrive client` | Open the forms for an account's sign-in and for a self-hosted Pointman's OAuth client, in the app |

**Which account.** A call may name one with `account`; the `account` setting is the default. With neither, a call uses
every account signed in and says which each result came from; `read`, `download` and the Sheets and Docs writes use the
first that has the file, and `doc_create` the folder's, else the only one signed in (with several, it asks for one).

A PDF's text is read here (`pdf-extract`), so a PDF of scans has none: `gdrive.download` posts it instead. Text is
cut at 200,000 characters, and a file over 100 MB is refused.

## Develop

`cargo test` runs the commands under the SDK's stand-in node against a fake Google on a local port (`tests/common`):
no real account is called. Change a command's params in the proto, then `pointman-extension manifest write` to write
extension.toml's schemas again; `tests/manifest.rs` fails while they differ. A release is a tag that's
extension.toml's version (`git tag v0.1.0 && git push origin v0.1.0`): `release.yml` builds each platform.
