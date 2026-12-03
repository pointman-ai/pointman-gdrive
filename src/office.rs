//! Word's and PowerPoint's own files (.docx, .pptx: zips of XML) read as text: a document's paragraphs as lines, and a
//! deck's slides in their order as `## Slide N` sections. Only the text runs are read: no styles, images or notes.

use std::collections::HashMap;
use std::io::{Cursor, Read};

use anyhow::anyhow;
use regex::Regex;

/// The most bytes one part of the zip is read to.
const MAX_PART: u64 = 64 << 20;

/// A .docx's text: word/document.xml's paragraphs, one a line.
pub fn docx_text(data: &[u8]) -> anyhow::Result<String> {
    let mut zip = open(data, "Word document")?;
    let xml = part(&mut zip, "word/document.xml")?
        .ok_or_else(|| anyhow!("it has no word/document.xml, so it isn't a Word document gdrive can read"))?;
    Ok(paragraphs(&xml, "w"))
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
        let text = paragraphs(&xml, "a");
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
    let attr = |tag: &str, key: &str| -> Option<String> {
        let re = Regex::new(&format!(r#"\s{key}\s*=\s*"([^"]*)""#)).expect("compiles");
        re.captures(tag).map(|c| unescape(&c[1]))
    };
    let rel = Regex::new(r"<(?:\w+:)?Relationship\s[^>]*>").expect("compiles");
    let targets: HashMap<String, String> =
        rel.find_iter(rels).filter_map(|m| Some((attr(m.as_str(), "Id")?, attr(m.as_str(), "Target")?))).collect();
    let id = Regex::new(r"<(?:\w+:)?sldId\s[^>]*>").expect("compiles");
    let ordered: Vec<String> = id
        .find_iter(presentation)
        .filter_map(|m| attr(m.as_str(), "r:id"))
        .filter_map(|r| targets.get(&r))
        .map(|t| match t.strip_prefix('/') {
            Some(abs) => abs.to_string(),
            None => format!("ppt/{}", t.trim_start_matches("./")),
        })
        .filter(|p| names.contains(p))
        .collect();
    if ordered.is_empty() {
        return slides.into_iter().map(|(_, n)| n.clone()).collect();
    }
    ordered
}

/// An XML part's paragraphs (`<p:p>`, `p` the prefix: `w` in Word, `a` in DrawingML), one a line, from their text
/// runs (`<p:t>`), tabs and line breaks.
fn paragraphs(xml: &str, prefix: &str) -> String {
    let token = Regex::new(
        r#"(?s)<!\[CDATA\[(.*?)\]\]>|<!--.*?-->|<[?!][^>]*>|<(/?)([A-Za-z_][\w.:-]*)(?:[^>"']|"[^"]*"|'[^']*')*?(/?)>|([^<]+)"#,
    )
    .expect("compiles");
    let (p, t, tab, br, cr) =
        (format!("{prefix}:p"), format!("{prefix}:t"), format!("{prefix}:tab"), format!("{prefix}:br"), "w:cr");
    let mut out = String::new();
    let props = format!("{prefix}:pPr");
    let (mut line, mut in_text, mut in_para, mut in_props) = (String::new(), false, false, false);
    for c in token.captures_iter(xml) {
        if let Some(text) = c.get(5) {
            if in_text {
                line.push_str(&unescape(text.as_str()));
            }
            continue;
        }
        if let Some(cdata) = c.get(1) {
            if in_text {
                line.push_str(cdata.as_str());
            }
            continue;
        }
        let Some(name) = c.get(3).map(|m| m.as_str()) else { continue };
        let (closing, empty) = (c.get(2).is_some_and(|m| !m.is_empty()), c.get(4).is_some_and(|m| !m.is_empty()));
        match name {
            n if n == p && closing => {
                out.push_str(line.trim_end());
                out.push('\n');
                line.clear();
                in_para = false;
            }
            n if n == p => {
                in_para = !empty;
                if empty {
                    out.push('\n');
                }
            }
            // a paragraph's properties hold its tab stops (`<w:tab w:pos=…/>`), not tabs
            n if n == props => in_props = !closing && !empty,
            n if n == t => in_text = !closing && !empty,
            n if n == tab && in_para && !in_props && prefix == "w" => line.push('\t'),
            n if (n == br || n == cr) && in_para && !in_props && !closing => line.push('\n'),
            _ => {}
        }
    }
    out.push_str(line.trim_end());
    out.trim_end().to_string()
}

/// XML's entities and character references as the characters they stand for.
fn unescape(s: &str) -> String {
    let re = Regex::new(r"&(#x[0-9A-Fa-f]+|#[0-9]+|amp|lt|gt|quot|apos);").expect("compiles");
    re.replace_all(s, |c: &regex::Captures| {
        let e = &c[1];
        let ch = match e {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => match e.strip_prefix("#x") {
                Some(hex) => u32::from_str_radix(hex, 16).ok().and_then(char::from_u32),
                None => e[1..].parse().ok().and_then(char::from_u32),
            },
        };
        ch.map(String::from).unwrap_or_else(|| c[0].to_string())
    })
    .into_owned()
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
        assert_eq!(paragraphs(xml, "w"), "Board notes & plans\n\na\tb\nc €5 ☺\ncell");
    }

    #[test]
    fn a_tag_with_a_gt_in_an_attribute_is_one_tag() {
        assert_eq!(paragraphs(r#"<a:p><a:t x="1>2">hi</a:t></a:p>"#, "a"), "hi");
        assert_eq!(unescape("&lt;b&gt; &unknown; &#0;"), "<b> &unknown; \0");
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
