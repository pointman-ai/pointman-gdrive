//! Sheets' writes as the commands make them: the A1 range a block of values covers, a tab's name in A1, the cells a
//! range had before (in the values' shape, so writing them back undoes a write), and the rows an insert makes room for.

use regex::Regex;
use serde_json::{json, Value};

/// How cells are read for `before` and `after`: as typed (formulas, not their results), dates as shown.
pub const AS_TYPED: [(&str, &str); 2] =
    [("valueRenderOption", "FORMULA"), ("dateTimeRenderOption", "FORMATTED_STRING")];

/// How many rows a block of values has, and its widest row's cells; none is an error.
pub fn shape(values: &[Value]) -> anyhow::Result<(usize, usize)> {
    let cols = values.iter().map(|r| r.as_array().map_or(0, Vec::len)).max().unwrap_or(0);
    if cols == 0 {
        anyhow::bail!("no cells to write: give rows of cells, [[\"a\", 1]]");
    }
    Ok((values.len(), cols))
}

/// A tab's name as A1 notation has it: quoted, its quotes doubled.
pub fn tab(name: &str) -> String {
    format!("'{}'", name.replace('\'', "''"))
}

fn column(letters: &str) -> usize {
    letters.bytes().fold(0, |n, b| n * 26 + (b.to_ascii_uppercase() - b'A' + 1) as usize)
}

fn letters(mut n: usize) -> String {
    let mut out = Vec::new();
    while n > 0 {
        out.push(b'A' + ((n - 1) % 26) as u8);
        n = (n - 1) / 26;
    }
    out.reverse();
    String::from_utf8(out).expect("ASCII")
}

/// The range `rows` by `cols` values cover from `range`'s top-left cell (`Tab!B5` and 2 by 3: `Tab!B5:D6`). A range
/// with no top-left cell (a whole tab, whole columns) is as it's given: Sheets writes from its first cell.
pub fn area(range: &str, rows: usize, cols: usize) -> String {
    let re = Regex::new(r"^(.*!)?\$?([A-Za-z]{1,3})\$?([0-9]+)(:.*)?$").expect("compiles");
    let Some(c) = re.captures(range.trim()) else { return range.trim().to_string() };
    let (tab, col, row) = (c.get(1).map_or("", |m| m.as_str()), column(&c[2]), c[3].parse::<usize>().unwrap_or(1));
    let end = format!("{}{}", letters(col + cols.max(1) - 1), row + rows.max(1) - 1);
    format!("{tab}{}{row}:{end}", c[2].to_ascii_uppercase())
}

/// Sheets' rows (it leaves out trailing empty rows and cells) cut or filled with "" to `rows` by `cols`.
pub fn fill(got: &Value, rows: usize, cols: usize) -> Vec<Value> {
    let got = got.as_array().cloned().unwrap_or_default();
    (0..rows)
        .map(|r| {
            let row = got.get(r).and_then(Value::as_array).cloned().unwrap_or_default();
            Value::Array((0..cols).map(|c| row.get(c).cloned().unwrap_or_else(|| json!(""))).collect())
        })
        .collect()
}

/// batchUpdate's request for `n` rows before row `before` (from 1) of the tab `sheet_id`, formatted as the row above
/// (row 1 has none: as the row below).
pub fn insert_rows(sheet_id: i64, before: usize, n: usize) -> Value {
    json!({"requests": [{"insertDimension": {
        "range": {"sheetId": sheet_id, "dimension": "ROWS", "startIndex": before - 1, "endIndex": before - 1 + n},
        "inheritFromBefore": before > 1,
    }}]})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_range_covers_its_values_from_its_top_left_cell() {
        assert_eq!(area("Invoices!B5", 2, 3), "Invoices!B5:D6");
        assert_eq!(area("'Q4 sales'!b5:b5", 1, 2), "'Q4 sales'!B5:C5");
        assert_eq!(area("Invoices!$Z$9:AB20", 1, 3), "Invoices!Z9:AB9");
        assert_eq!(area("A1", 1, 1), "A1:A1");
        assert_eq!(area("Invoices", 2, 2), "Invoices", "a whole tab is as given");
        assert_eq!(area("Invoices!A:C", 2, 2), "Invoices!A:C");
        assert_eq!(
            (column("AA"), letters(27), letters(702), letters(703)),
            (27, "AA".into(), "ZZ".into(), "AAA".into())
        );
    }

    #[test]
    fn a_tab_is_quoted() {
        assert_eq!(tab("James's 2026"), "'James''s 2026'");
    }

    #[test]
    fn the_cells_before_are_in_the_values_shape() {
        let values = [json!(["a", 1, "=B1"]), json!(["b"])];
        assert_eq!(shape(&values).unwrap(), (2, 3));
        assert!(shape(&[]).is_err() && shape(&[json!([])]).is_err());
        // Sheets leaves out a trailing empty row and cells, and gives what's beyond the range if asked for more
        let got = json!([["x", 2], []]);
        assert_eq!(fill(&got, 2, 3), [json!(["x", 2, ""]), json!(["", "", ""])]);
        assert_eq!(fill(&json!([["x", 2, 3, 4]]), 1, 2), [json!(["x", 2])]);
        assert_eq!(fill(&Value::Null, 1, 1), [json!([""])], "an empty range has no values");
    }

    #[test]
    fn an_insert_takes_the_row_aboves_format() {
        let r = &insert_rows(7, 12, 2)["requests"][0]["insertDimension"];
        assert_eq!(r["range"], json!({"sheetId": 7, "dimension": "ROWS", "startIndex": 11, "endIndex": 13}));
        assert_eq!(r["inheritFromBefore"], true);
        assert_eq!(insert_rows(0, 1, 1)["requests"][0]["insertDimension"]["inheritFromBefore"], false);
    }
}
