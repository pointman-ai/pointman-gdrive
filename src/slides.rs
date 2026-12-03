//! Google Slides as the commands read and write them: a deck's text and speaker notes slide by slide (from
//! presentations.get), and the batchUpdate requests that add slides with a title, a body and notes.

use serde_json::{json, Value};

use crate::v1::{NewSlide, Slide};

/// A Google Slides deck's MIME type, for Drive's files.create.
pub const MIME: &str = "application/vnd.google-apps.presentation";

/// What a read asks presentations.get for: each slide's shapes, and its notes page's.
pub const FIELDS: &str =
    "presentationId,title,slides(objectId,pageElements,slideProperties(notesPage(notesProperties,pageElements)))";

/// The text of a shape, a table or a group, each paragraph in a line.
fn text_of(element: &Value, out: &mut Vec<String>) {
    let runs = |t: &Value| -> String {
        t["textElements"].as_array().into_iter().flatten().filter_map(|e| e["textRun"]["content"].as_str()).collect()
    };
    if let Some(t) = element.get("shape").and_then(|s| s.get("text")) {
        out.push(runs(t));
    }
    for row in element["table"]["tableRows"].as_array().into_iter().flatten() {
        let cells: Vec<String> = row["tableCells"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|c| runs(&c["text"]).trim().replace('\n', " "))
            .collect();
        out.push(cells.join(" | "));
    }
    for child in element["elementGroup"]["children"].as_array().into_iter().flatten() {
        text_of(child, out);
    }
}

/// Elements' text, empty ones left out, trailing line breaks trimmed.
fn texts(elements: &Value) -> String {
    let mut out = Vec::new();
    for e in elements.as_array().into_iter().flatten() {
        text_of(e, &mut out);
    }
    out.iter().map(|t| t.trim_end()).filter(|t| !t.trim().is_empty()).collect::<Vec<_>>().join("\n")
}

/// A deck's slides, from presentations.get: each one's text and its speaker notes (the notes page's shape that
/// `speakerNotesObjectId` names).
pub fn deck(v: &Value) -> Vec<Slide> {
    v["slides"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(i, s)| {
            let page = &s["slideProperties"]["notesPage"];
            let id = &page["notesProperties"]["speakerNotesObjectId"];
            let shape: Vec<Value> = page["pageElements"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|e| &e["objectId"] == id)
                .cloned()
                .collect();
            Slide {
                number: i as i32 + 1,
                text: texts(&s["pageElements"]),
                notes: texts(&Value::Array(shape)),
                ..Default::default()
            }
        })
        .collect()
}

/// The slides as markdown: a `## Slide N` section each, its notes on a `Notes:` line.
pub fn content(slides: &[Slide]) -> String {
    let each: Vec<String> = slides
        .iter()
        .map(|s| {
            let mut out = format!("## Slide {}\n", s.number);
            if !s.text.is_empty() {
                out.push_str(&s.text);
                out.push('\n');
            }
            if !s.notes.is_empty() {
                out.push_str(&format!("Notes: {}\n", s.notes));
            }
            out
        })
        .collect();
    each.join("\n")
}

/// Ids for the objects one call makes: Slides takes 5 to 50 of `[A-Za-z0-9_-:]`, starting with a letter, digit or `_`,
/// unique in the deck.
pub fn ids() -> String {
    let mut b = [0u8; 6];
    let _ = getrandom::getrandom(&mut b);
    format!("pm_{}", b.iter().map(|x| format!("{x:02x}")).collect::<String>())
}

/// The id of the `i`th new slide (from 0), and of its title and body.
pub fn slide_id(prefix: &str, i: usize) -> String {
    format!("{prefix}_{i}")
}

fn insert(object: &str, text: &str) -> Option<Value> {
    (!text.is_empty()).then(|| json!({"insertText": {"objectId": object, "insertionIndex": 0, "text": text}}))
}

/// batchUpdate's requests for new slides, each TITLE_AND_BODY with its title and body: at the end, or from slide
/// `before` (from 1) on. Notes go in once Slides has made each one's notes page (`notes`).
pub fn add_requests(new: &[NewSlide], before: Option<usize>, prefix: &str) -> Vec<Value> {
    let mut out = Vec::new();
    for (i, s) in new.iter().enumerate() {
        let id = slide_id(prefix, i);
        let (title, body) = (format!("{id}_t"), format!("{id}_b"));
        let mut create = json!({
            "objectId": id,
            "slideLayoutReference": {"predefinedLayout": "TITLE_AND_BODY"},
            "placeholderIdMappings": [
                {"layoutPlaceholder": {"type": "TITLE", "index": 0}, "objectId": title},
                {"layoutPlaceholder": {"type": "BODY", "index": 0}, "objectId": body},
            ],
        });
        if let Some(b) = before {
            create["insertionIndex"] = json!(b - 1 + i);
        }
        out.push(json!({"createSlide": create}));
        out.extend(insert(&title, &s.title));
        out.extend(insert(&body, &s.body));
    }
    out
}

/// batchUpdate's requests for the new slides' notes, from presentations.get's answer after they were made: each one's
/// text into its notes page's speaker-notes shape (Slides makes the shape if it isn't there yet).
pub fn notes_requests(new: &[NewSlide], prefix: &str, deck: &Value) -> Vec<Value> {
    let notes_id = |id: &str| -> Option<String> {
        let slides = deck["slides"].as_array()?;
        let s = slides.iter().find(|s| s["objectId"] == id)?;
        s["slideProperties"]["notesPage"]["notesProperties"]["speakerNotesObjectId"].as_str().map(String::from)
    };
    new.iter()
        .enumerate()
        .filter(|(_, s)| !s.notes.is_empty())
        .filter_map(|(i, s)| insert(&notes_id(&slide_id(prefix, i))?, &s.notes))
        .collect()
}

/// What presentations.get is asked for to find new slides' speaker-notes shapes.
pub const NOTES_FIELDS: &str = "slides(objectId,slideProperties(notesPage(notesProperties)))";

#[cfg(test)]
mod tests {
    use super::*;

    fn run(t: &str) -> Value {
        json!({"textRun": {"content": t}})
    }

    #[test]
    fn a_decks_slides_are_their_text_and_notes() {
        let v = json!({"slides": [
            {"objectId": "s1", "pageElements": [
                {"objectId": "t", "shape": {"text": {"textElements": [{"paragraphMarker": {}}, run("Q4 plan\n")]}}},
                {"objectId": "pic", "image": {}},
                {"objectId": "g", "elementGroup": {"children": [
                    {"shape": {"text": {"textElements": [run("Hire "), run("two\n"), run("Ship\n")]}}}]}},
                {"objectId": "tb", "table": {"tableRows": [{"tableCells": [
                    {"text": {"textElements": [run("Month\n")]}}, {"text": {"textElements": [run("Spend\n")]}}]}]}},
            ],
             "slideProperties": {"notesPage": {"notesProperties": {"speakerNotesObjectId": "n1"}, "pageElements": [
                {"objectId": "n0", "shape": {"text": {"textElements": [run("slide image's text\n")]}}},
                {"objectId": "n1", "shape": {"text": {"textElements": [run("Say the runway.\n")]}}}]}}},
            {"objectId": "s2", "pageElements": [{"shape": {}}],
             "slideProperties": {"notesPage": {"notesProperties": {"speakerNotesObjectId": "n2"}}}},
        ]});
        let slides = deck(&v);
        assert_eq!(slides.len(), 2);
        assert_eq!(slides[0].number, 1);
        assert_eq!(slides[0].text, "Q4 plan\nHire two\nShip\nMonth | Spend");
        assert_eq!(slides[0].notes, "Say the runway.", "only the speaker-notes shape");
        assert_eq!((slides[1].text.as_str(), slides[1].notes.as_str()), ("", ""));
        assert_eq!(
            content(&slides),
            "## Slide 1\nQ4 plan\nHire two\nShip\nMonth | Spend\nNotes: Say the runway.\n\n## Slide 2\n"
        );
    }

    fn new(title: &str, body: &str, notes: &str) -> NewSlide {
        NewSlide { title: title.into(), body: body.into(), notes: notes.into(), ..Default::default() }
    }

    #[test]
    fn new_slides_have_a_title_and_a_body_at_their_place() {
        let r = add_requests(&[new("Plan", "One\nTwo", ""), new("", "Only body", "")], Some(3), "pm_x");
        assert_eq!(r.len(), 5, "no insertText for an empty title: {r:#?}");
        let create = &r[0]["createSlide"];
        assert_eq!((create["objectId"].as_str(), create["insertionIndex"].as_u64()), (Some("pm_x_0"), Some(2)));
        assert_eq!(create["slideLayoutReference"]["predefinedLayout"], "TITLE_AND_BODY");
        assert_eq!(create["placeholderIdMappings"][1]["layoutPlaceholder"]["type"], "BODY");
        assert_eq!(r[1]["insertText"], json!({"objectId": "pm_x_0_t", "insertionIndex": 0, "text": "Plan"}));
        assert_eq!(r[2]["insertText"]["objectId"], "pm_x_0_b");
        assert_eq!(r[3]["createSlide"]["insertionIndex"], 3);
        assert_eq!(r[4]["insertText"], json!({"objectId": "pm_x_1_b", "insertionIndex": 0, "text": "Only body"}));
        let end = add_requests(&[new("a", "", "")], None, "pm_x");
        assert!(end[0]["createSlide"].get("insertionIndex").is_none(), "at the end");
        let id = ids();
        assert!(id.len() >= 5 && id.starts_with("pm_") && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
    }

    #[test]
    fn notes_go_in_each_new_slides_speaker_notes_shape() {
        let after = json!({"slides": [
            {"objectId": "old", "slideProperties": {"notesPage": {"notesProperties": {"speakerNotesObjectId": "n0"}}}},
            {"objectId": "pm_x_0", "slideProperties": {"notesPage": {"notesProperties": {"speakerNotesObjectId": "n1"}}}},
            {"objectId": "pm_x_1", "slideProperties": {"notesPage": {"notesProperties": {"speakerNotesObjectId": "n2"}}}},
        ]});
        let r = notes_requests(&[new("a", "", ""), new("b", "", "Pause here.")], "pm_x", &after);
        assert_eq!(r, [json!({"insertText": {"objectId": "n2", "insertionIndex": 0, "text": "Pause here."}})]);
    }
}
