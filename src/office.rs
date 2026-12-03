//! Word's and PowerPoint's own files (.docx, .pptx: zips of XML) read as text: a document's paragraphs as lines, and a
//! deck's slides in their order as `## Slide N` sections. Only the text runs are read: no styles, images or notes.

use std::collections::HashMap;
use std::io::{Cursor, Read};

use anyhow::anyhow;
use quick_xml::escape::resolve_predefined_entity;
use quick_xml::events::{BytesStart, Event};
use quick_xml::name::QName;
use quick_xml::{Reader, XmlVersion};
use regex::Regex;

/// The most bytes one part of the zip is read to.
const MAX_PART: u64 = 64 << 20;

/// A .docx's text: word/document.xml's paragraphs, one a line.
pub fn docx_text(data: &[u8]) -> anyhow::Result<String> {
    let mut zip = open(data, "Word document")?;
    let xml = part(&mut zip, "word/document.xml")?
        .ok_or_else(|| anyhow!("it has no word/document.xml, so it isn't a Word document gdrive can read"))?;
    paragraphs(&xml, "w")
}

/// A .pptx's text: each slide's paragraphs under `## Slide N`, in the deck's order.
pub fn pptx_text(data: &[u8]) -> anyhow::Result<String> {
    let mut zip = open(data, "PowerPoint deck")?;
    let names: Vec<String> = zip.file_names().filter_map(|n| n.ok().map(String::from)).collect();
    let presentation = part(&mut zip, "ppt/presentation.xml")?.unwrap_or_default();
    let rels = part(&mut zip, "ppt/_rels/presentation.xml.rels")?.unwrap_or_default();
    let mut out = Vec::new();
    for (i, name) in slide_order(&presentation, &rels, &names).iter().enumerate() {
        let xml = part(&mut zip, name)?.unwrap_or_default();
        let text = paragraphs(&xml, "a")?;
        out.push(format!("## Slide {}\n{}", i + 1, text.trim_end()));
    }
    Ok(out.join("\n\n"))
}

fn open<'a>(data: &'a [u8], what: &str) -> anyhow::Result<zip::ZipArchive<Cursor<&'a [u8]>>> {
    zip::ZipArchive::new(Cursor::new(data)).map_err(|e| anyhow!("couldn't open it as a {what} ({e})"))
}

/// A part of the zip as text, if it has it.
fn part(zip: &mut zip::ZipArchive<Cursor<&[u8]>>, name: &str) -> anyhow::Result<Option<String>> {
    let mut f = match zip.by_name(name) {
        Ok(f) => f,
        Err(zip::result::ZipError::FileNotFound) => return Ok(None),
        Err(e) => return Err(anyhow!("couldn't read {name} in it ({e})")),
    };
    let mut bytes = Vec::new();
    f.by_ref().take(MAX_PART).read_to_end(&mut bytes).map_err(|e| anyhow!("couldn't read {name} in it ({e})"))?;
    Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
}

/// The slides' parts in the deck's order: presentation.xml's list of slide ids, each a relationship to its part. A
/// deck without one (or a part it doesn't name) has its slides in their names' numbers' order.
fn slide_order(presentation: &str, rels: &str, names: &[String]) -> Vec<String> {
    let numbered = Regex::new(r"^ppt/slides/slide([0-9]+)\.xml$").expect("compiles");
    let mut slides: Vec<(u32, &String)> =
        names.iter().filter_map(|n| numbered.captures(n).and_then(|c| c[1].parse().ok()).map(|i| (i, n))).collect();
    slides.sort();
    // each relationship's id and target, and each slide's relationship (`r:id`, the one id with a prefix)
    let mut targets = HashMap::new();
    tags(rels, |tag| {
        if tag.local_name().as_ref() == "Relationship" {
            if let (Some(id), Some(target)) = (attr(tag, |k| k.as_ref() == "Id"), attr(tag, |k| k.as_ref() == "Target"))
            {
                targets.insert(id, target);
            }
        }
    });
    let mut ordered = Vec::new();
    tags(presentation, |tag| {
        if tag.local_name().as_ref() == "sldId" {
            let rel = attr(tag, |k| k.prefix().is_some() && k.local_name().as_ref() == "id");
            if let Some(target) = rel.and_then(|r| targets.get(&r)) {
                let part = match target.strip_prefix('/') {
                    Some(abs) => abs.to_string(),
                    None => format!("ppt/{}", target.trim_start_matches("./")),
                };
                if names.contains(&part) {
                    ordered.push(part);
                }
            }
        }
    });
    if ordered.is_empty() {
        return slides.into_iter().map(|(_, n)| n.clone()).collect();
    }
    ordered
}

/// Each opening or empty tag in `xml`, until its end or the first thing it can't read.
fn tags(xml: &str, mut each: impl FnMut(&BytesStart)) {
    let mut reader = Reader::from_str(xml);
    loop {
        match reader.read_event() {
            Ok(Event::Start(tag) | Event::Empty(tag)) => each(&tag),
            Ok(Event::Eof) | Err(_) => return,
            Ok(_) => {}
        }
    }
}

/// A tag's attribute whose name `is`, its entities resolved.
fn attr(tag: &BytesStart, is: impl Fn(QName) -> bool) -> Option<String> {
    tag.attributes()
        .flatten()
        .find(|a| is(a.key))
        .and_then(|a| a.normalized_value(XmlVersion::Implicit1_0).ok().map(|v| v.into_owned()))
}

/// An XML part's paragraphs (`<p:p>`, `p` the prefix: `w` in Word, `a` in DrawingML), one a line, from their text
/// runs (`<p:t>`), tabs and line breaks.
fn paragraphs(xml: &str, prefix: &str) -> anyhow::Result<String> {
    let name = |local: &str| format!("{prefix}:{local}");
    let (p, props, t, tab, br) = (name("p"), name("pPr"), name("t"), name("tab"), name("br"));
    let mut reader = Reader::from_str(xml);
    let mut out = String::new();
    let (mut line, mut in_text, mut in_para, mut in_props) = (String::new(), false, false, false);
    loop {
        let event = reader.read_event().map_err(|e| anyhow!("couldn't read its XML ({e})"))?;
        let (tag, opens, closes) = match &event {
            Event::Start(e) => (e.name().as_ref().to_string(), true, false),
            Event::Empty(e) => (e.name().as_ref().to_string(), true, true),
            Event::End(e) => (e.name().as_ref().to_string(), false, true),
            Event::Text(e) if in_text => {
                line.push_str(&e.xml10_content());
                continue;
            }
            Event::CData(e) if in_text => {
                line.push_str(&e.xml10_content());
                continue;
            }
            Event::GeneralRef(e) if in_text => {
                let name = e.xml10_content();
                match e.resolve_char_ref() {
                    Ok(Some(c)) => line.push(c),
                    _ => line.push_str(resolve_predefined_entity(&name).unwrap_or_default()),
                }
                continue;
            }
            Event::Eof => break,
            _ => continue,
        };
        if tag == p {
            if opens {
                in_para = true;
            }
            if closes {
                out.push_str(line.trim_end());
                out.push('\n');
                line.clear();
                in_para = false;
            }
        } else if tag == props {
            // a paragraph's properties hold its tab stops (`<w:tab w:pos=…/>`), not tabs
            in_props = opens && !closes;
        } else if tag == t {
            in_text = opens && !closes;
        } else if in_para && !in_props && opens && (tag == br || tag == "w:cr") {
            line.push('\n');
        } else if in_para && !in_props && opens && tag == tab && prefix == "w" {
            line.push('\t');
        }
    }
    out.push_str(line.trim_end());
    Ok(out.trim_end().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_documents_paragraphs_are_lines() {
        let xml = r#"<?xml version="1.0"?><w:document xmlns:w="x"><w:body>
            <w:p><w:pPr><w:pStyle w:val="Title"/><w:tabs><w:tab w:val="left" w:pos="720"/></w:tabs></w:pPr><w:r><w:t>Board </w:t></w:r><w:r><w:t xml:space="preserve">notes &amp; plans</w:t></w:r></w:p>
            <w:p/>
            <w:p><w:r><w:t>a</w:t><w:tab/><w:t>b</w:t><w:br/><w:t>c &#8364;5 &#x263A;</w:t></w:r></w:p>
            <w:tbl><w:tr><w:tc><w:p><w:r><w:t>cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
            <w:sectPr><w:pgSz w:w="12240"/></w:sectPr></w:body></w:document>"#;
        assert_eq!(paragraphs(xml, "w").unwrap(), "Board notes & plans\n\na\tb\nc €5 ☺\ncell");
    }

    #[test]
    fn a_tag_with_a_gt_in_an_attribute_is_one_tag_and_bad_xml_is_said() {
        assert_eq!(
            paragraphs(r#"<a:p><a:t x="1>2">hi <![CDATA[a<b]]> &lt;b&gt;</a:t></a:p>"#, "a").unwrap(),
            "hi a<b <b>"
        );
        let e = paragraphs("<a:p><a:t>hi</a:x></a:p>", "a").unwrap_err().to_string();
        assert!(e.contains("couldn't read its XML"), "{e}");
    }

    #[test]
    fn slides_are_in_the_decks_order() {
        let names: Vec<String> =
            ["ppt/slides/slide1.xml", "ppt/slides/slide2.xml", "ppt/slides/slide10.xml"].map(String::from).to_vec();
        let presentation = r#"<p:sldIdLst><p:sldId id="256" r:id="rId3"/><p:sldId id="257" r:id="rId2"/></p:sldIdLst>"#;
        let rels = r#"<Relationships><Relationship Id="rId2" Type="…/slide" Target="slides/slide1.xml"/><Relationship Target="slides/slide2.xml" Id="rId3" Type="…/slide"/></Relationships>"#;
        assert_eq!(slide_order(presentation, rels, &names), ["ppt/slides/slide2.xml", "ppt/slides/slide1.xml"]);
        assert_eq!(
            slide_order("", "", &names),
            ["ppt/slides/slide1.xml", "ppt/slides/slide2.xml", "ppt/slides/slide10.xml"],
            "by their numbers without a list"
        );
    }
}
