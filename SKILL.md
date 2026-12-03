---
name: gdrive
description: How to find, read and download a person's Google Drive files on Pointman (Docs, Sheets, PDFs, folders, shared drives), and write cells and rows in their Sheets, with any number of Google accounts, through the gdrive extension's commands. Use it when a task needs something in their Drive.
---

# Google Drive

For tasks that need the person's Drive: finding a file, reading a Doc, a Sheet or a PDF, looking in a folder, posting a
file on the board, or writing a Sheet's cells. Skip it otherwise. It writes only Sheets' cells and rows, and never
deletes anything.

**The commands,** on any machine with the extension: `create_job` (or `/gdrive <verb>` in a thread).

| For | Command |
|---|---|
| Which accounts are signed in, their addresses, whether they work | `gdrive.accounts {}` |
| Find files in My Drive, shared with me and shared drives | `gdrive.search {query, account?, limit?}` |
| What's in a folder (its id or link; My Drive's top when none) | `gdrive.list {folder?, account?}` |
| A file's details and its text | `gdrive.read {id, account?}` |
| A file posted back as a board file | `gdrive.download {id, account?}` |
| Write a Sheet's cells; answers the cells before | `gdrive.sheet_update {id, range, values, account?}` |
| Add rows after a tab's last row | `gdrive.sheet_append {id, tab, rows, account?}` |
| Insert rows before a row (formatted as the row above) | `gdrive.sheet_insert {id, tab, before_row, rows, account?}` |

**Searching.** `query` is plain words, found in names and contents, or Drive's own syntax:
`name contains 'invoice' and mimeType = 'application/pdf'`, `modifiedTime > '2026-10-01'`,
`'<folder id>' in parents`. Trashed files are left out. 25 results per account unless `limit` says.

**Reading.** `id` is a file's id or any Drive, Docs or Sheets link to it. Docs come back as markdown, Sheets and
.xlsx/.ods files as CSV, one tab each (in `sheets`, and all in `content` under `## <tab>`), PDFs and text files as text.
Text over 200,000 characters is cut (`truncated`). A PDF of scans has no text: download it and look at it instead.
Images, zips and other files have no text: `gdrive.download` posts them.

**Downloading** posts the file in the job's channel: Docs and Slides as PDF, Sheets as .xlsx, other files as they are.
Files over 100 MB are refused.

**Writing a Sheet.** `values` and `rows` are rows of cells, `[["2026-12-01", "Acme", 1200]]`, taken as if typed: dates,
numbers and formulas (`=B5*2`) work, and `""` empties a cell. `range` is A1 with its tab (`Invoices!B5`): the values go
from its top-left cell. `sheet_update` answers the range it wrote and its cells `before` (formulas as formulas): write
them back to undo it. Read the Sheet first, write only what the task asked for, and say what you changed and where.

**Accounts.** Each is a label (`work`, `aurelio`): the vault's `gdrive.<label>`. Name one with `account`. Without it,
a call uses the `account` setting's, else every account, and says which each file came from; `read` and `download`
use the first account that has the file.

**Drive is private.** Use what you read to do the task, then say what's there in your own words. Post a file's text,
or the file, only where the person asked for it.

- **Not signed in?** Ask the person to run `/gdrive add <label>` in the app for each account. A self-hosted Pointman
  needs its own Google Cloud OAuth client first (`/gdrive client`, once); a hosted one uses Pointman's. Never ask for,
  paste or post a token, a code or the client's secret.
- An error that says a sign-in no longer works, or doesn't allow Sheets: ask them to run `/gdrive add <label>` again
  for that account.
