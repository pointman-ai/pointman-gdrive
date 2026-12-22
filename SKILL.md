---
name: gdrive
description: How to find, read and download a person's Google Drive files on Pointman (Docs, Sheets, Slides, Word and PowerPoint files, PDFs, folders, shared drives), write cells and rows in their Sheets, make Docs and edit their text, and make Slides decks and add to them, with any number of Google accounts, through the gdrive extension's commands. Use it when a task needs something in their Drive.
---

# Google Drive

For tasks that need the person's Drive: finding a file, reading a Doc, a Sheet, a deck, a Word or PowerPoint file or a
PDF, looking in a folder, posting a file on the board, writing a Sheet's cells, or making or editing a Doc or a deck.
Skip it otherwise. It writes only Sheets' cells and rows, Docs' text and Slides decks, and never deletes anything.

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
| A new Doc from markdown or a Word file, in a folder (id or link) when given | `gdrive.doc_create {title, markdown? or file?, folder?, account?}` |
| Add text at a Doc's end; answers where it began | `gdrive.doc_append {id, text, account?}` |
| Replace text everywhere in a Doc; answers its markdown before | `gdrive.doc_replace {id, find, replace, match_case?, account?}` |
| A new Slides deck, its slides each a title, a body and notes | `gdrive.slides_create {title, slides?, folder?, account?}` |
| Add slides to a deck, at the end or before a slide | `gdrive.slides_add {id, slides, before?, account?}` |
| Replace text everywhere in a deck; answers its text before | `gdrive.slides_replace {id, find, replace, match_case?, account?}` |

**Searching.** `query` is plain words, found in names and contents, or Drive's own syntax:
`name contains 'invoice' and mimeType = 'application/pdf'`, `modifiedTime > '2026-10-01'`,
`'<folder id>' in parents`. Trashed files are left out. 25 results per account unless `limit` says.

**Reading.** `id` is a file's id or any Drive, Docs or Sheets link to it. Docs come back as markdown, Sheets and
.xlsx/.ods files as CSV, one tab each (in `sheets`, and all in `content` under `## <tab>`), Word files (.docx) as their
paragraphs, Google Slides decks slide by slide with their speaker notes (in `slides`, and in `content` under
`## Slide N`, notes on a `Notes:` line), PowerPoint files (.pptx) as `## Slide N` sections in the deck's order, PDFs and
text files as text. A sign-in from before gdrive 0.3.0 reads a deck as plain text without notes, and `note` says so.
Text over 200,000 characters is cut (`truncated`). A PDF of scans has no text: download it and look at it instead.
Images, zips and other files have no text: `gdrive.download` posts them.

**Downloading** posts the file in the job's channel: Docs and Slides as PDF, Sheets as .xlsx, other files as they are.
Files over 100 MB are refused.

**Writing a Sheet.** `values` and `rows` are rows of cells, `[["2026-12-01", "Acme", 1200]]`, taken as if typed: dates,
numbers and formulas (`=B5*2`) work, and `""` empties a cell. `range` is A1 with its tab (`Invoices!B5`): the values go
from its top-left cell. `sheet_update` answers the range it wrote and its cells `before` (formulas as formulas): write
them back to undo it. Read the Sheet first, write only what the task asked for, and say what you changed and where.

**Writing a Doc.** `doc_create` turns `markdown` (headings, lists, bold, links, tables) into a new Doc and answers its
`id` and `link`. Markdown can't style a Doc: for one that must look right (a contract, a proposal), build a .docx, share it
on the board and pass `file: pointman://asset/<id>?v=<n>` instead (at most 5 MB). Its fonts, tables and highlights are kept. Google ignores
Word's "keep with next" across tables, so put a page break before a heading whose table must stay whole (signatures),
then check the pages with `gdrive.download`, which gives a PDF. Google may refuse a `folder` the extension didn't make: then say so, and make it without one only if
the person agrees. `doc_append` adds `text` as it is at the end of the last paragraph: start it with a line break (`\n`)
for a new paragraph. It answers `before_end`; deleting from `before_end - 1` for the text's length undoes it.
`doc_replace` changes every match of `find` (any capitals unless `match_case`) and answers how many (`occurrences`) and
the Doc's markdown `before`, to put it back. Only Google Docs are written: a Word file has to be read, not edited. Read
the Doc first, change only what the task asked for, and say what you changed, with the link.

**Writing Slides.** Each slide is `{title, body, notes?}` on the Title and body layout; a body's lines are its
paragraphs (`"Hire two\nShip in May"`). `slides_create` makes the deck in My Drive, or in `folder` (an id or link), and
answers its `id` and `link`; with no `slides` it's one blank title slide. A refused `folder` is as for a Doc: say so,
and make it without one only if the person agrees. `slides_add` puts the slides at the end, or
from slide `before` (from 1) on. `slides_replace` changes every match of `find` on every slide and in the notes (any
capitals unless `match_case`), and answers how many (`occurrences`) and each slide's text and notes `before`. Only
Google Slides decks are written, not PowerPoint files. Read the deck first, change only what the task asked for, and
say what you changed, with the link.

**Accounts.** Each is a label (`work`, `aurelio`): the vault's `gdrive.<label>`. Name one with `account`. Without it,
a call uses the `account` setting's, else every account, and says which each file came from; `read`, `download` and
the writes use the first account that has the file. `doc_create` and `slides_create` use the folder's, else the only
account signed in: with several, they stop and list them, so ask the person which.

**Drive is private.** Use what you read to do the task, then say what's there in your own words. Post a file's text,
or the file, only where the person asked for it.

- **Not signed in?** Ask the person to run `/gdrive add <label>` in the app for each account. A self-hosted Pointman
  needs its own Google Cloud OAuth client first (`/gdrive client`, once); a hosted one uses Pointman's. Never ask for,
  paste or post a token, a code or the client's secret.
- An error that says a sign-in no longer works, or doesn't allow Sheets, Docs or Slides (accounts signed in before
  gdrive 0.3.0 can't write Docs or Slides): ask them to run `/gdrive add <label>` again for that account.
