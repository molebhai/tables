//! What a local agent can do to the tables. Each call is one step a person can undo.

use std::collections::BTreeMap;

use rune::Tx;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value as Json, json};

use crate::app::{App, now_serial};
use crate::edit::tidy;
use crate::engine::functions::FUNCTIONS;
use crate::engine::refs::{MAX_COLS, MAX_ROWS, col_index, tab_prefix};
use crate::engine::sheet::gaps;
use crate::engine::{
    Book, Calc, Format, HAlign, Pos, Rect, Sheet, Splice, Style, Tint, Value, col_name, parse,
};

/// The most cells one read returns.
const READ_LIMIT: u32 = 5_000;
/// The most cells one call may format beyond the ones in use, each of which it creates.
const FORMAT_LIMIT: u64 = 20_000;
/// The most formula results or errors one edit reports.
const REPORT_LIMIT: usize = 100;

type Reply = Result<Json, String>;

pub fn instructions() -> String {
    let names: Vec<&str> = FUNCTIONS.iter().map(|f| f.name).collect();
    format!(
        "GuacTables is a small spreadsheet app on this computer. Edits appear in its window at once, \
         and the person can undo each call with Command-Z. Cells are named as in Excel: B2, A1:C9, \
         A:A. Use formulas for anything computed, so the table stays live. Right after \
         create_table, call open_table, so the person watches it take shape. The title already \
         shows above the cells, so leave it out of them. =SPARK(B2:M2) draws a small trend line \
         inside its cell; there are no other charts, merged cells, or formulas that read other \
         tables. A table has one or more tabs, each its own grid of cells. Tools work in the first \
         tab unless given another's name, and ranges never include one. Formulas read another tab \
         of the same table as Jan!B2 or 'Q1 plan'!A1:B9. Functions: {}.",
        names.join(", ")
    )
}

pub fn tools() -> Vec<Json> {
    let table = json!({"type": "string", "description": "The table's id, from list_tables or create_table."});
    let tab =
        json!({"type": "string", "description": "The tab's name. Default: the table's first tab."});
    let rows = json!({
        "type": "array",
        "items": {"type": "array", "items": {"type": ["string", "number", "boolean", "null"]}},
        "description": "Rows of cells, entered as if typed. \"=SUM(B2:B9)\" is a formula; \"$1,200\", \
            \"12%\" and \"2026-03-01\" also set the cell's format. Start text with ' to keep it as \
            text. null leaves a cell as it is and \"\" empties it."
    });
    let named = Tint::ALL.map(Tint::name).join(", ");
    let tint = |what: &str, shades: &str| {
        json!({
            "type": ["string", "null"],
            "description": format!(
                "{what} color: {named}, which suit light and dark mode.{shades} Black and White \
                 stay the same in both."
            ),
        })
    };
    let tool = |name: &str, about: &str, reads: bool, required: &[&str], properties: Json| {
        json!({
            "name": name,
            "description": about,
            "inputSchema": {
                "type": "object",
                "properties": properties,
                "required": required,
                "additionalProperties": false,
            },
            "annotations": {"readOnlyHint": reads, "openWorldHint": false},
        })
    };
    vec![
        tool(
            "list_tables",
            "List every table's id, name and tabs, most recently edited first, and which is on screen.",
            true,
            &[],
            json!({}),
        ),
        tool(
            "read_table",
            "Read a table's cells. `rows` holds what each cell shows. `inputs` holds what was \
             entered, such as the formula, for cells where that differs. `frozen` lists imported \
             cells that only show the value they came with, and why.",
            true,
            &["table"],
            json!({
                "table": table,
                "tab": tab,
                "range": {"type": "string", "description": "Such as A1:D20. Default: every cell in use."},
                "styles": {"type": "boolean", "description": "Also return formatting. Default: false."},
            }),
        ),
        tool(
            "missing_functions",
            "List what formulas in imported spreadsheets have needed that this app doesn’t have, \
             most used first, to choose what to build next.",
            true,
            &[],
            json!({}),
        ),
        tool(
            "create_table",
            "Make a new table, optionally with cells from A1 of its first tab.",
            false,
            &["title"],
            json!({
                "title": {"type": "string"},
                "tab": {"type": "string", "description": "The first tab's name. Default: Sheet1."},
                "rows": rows,
                "header": {"type": "boolean", "description": "Keep the first row in view and out of sorting. Default: false."},
            }),
        ),
        tool(
            "write_cells",
            "Write a block of cells. Returns the results of the formulas written and any errors \
             now in the table.",
            false,
            &["table", "start", "rows"],
            json!({
                "table": table,
                "tab": tab,
                "start": {"type": "string", "description": "The block's top left cell, such as B2."},
                "rows": rows,
            }),
        ),
        tool(
            "format_cells",
            "Change how cells look. Only the properties given change; null clears one.",
            false,
            &["table", "range"],
            json!({
                "table": table,
                "tab": tab,
                "range": {"type": "string", "description": "Such as A1:D1, or B:B for a column's cells in use. Separate several with commas, such as A2:D2,A4:D4,A6:D6, to format them all in one step."},
                "bold": {"type": "boolean"},
                "italic": {"type": "boolean"},
                "align": {"enum": ["Left", "Center", "Right", null]},
                "color": tint("Text", ""),
                "fill": tint(
                    "Background",
                    " Each also comes Pale, Medium or Deep, such as \"Deep Blue\"; the plain name \
                     is the Light shade.",
                ),
                "format": {"enum": ["Auto", "Number", "Currency", "Percent", "Date", "Text"]},
                "decimals": {"type": ["integer", "null"], "minimum": 0, "maximum": 10},
            }),
        ),
        tool(
            "insert_rows_or_columns",
            "Insert empty rows or columns. Formulas follow the cells they name.",
            false,
            &["table", "at"],
            json!({
                "table": table,
                "tab": tab,
                "at": {"type": "string", "description": "A row number such as \"3\" or a column letter such as \"C\". The new ones go before it."},
                "count": {"type": "integer", "minimum": 1, "description": "Default: 1."},
            }),
        ),
        tool(
            "delete_rows_or_columns",
            "Delete whole rows or columns with everything in them. Formulas follow the cells they \
             name.",
            false,
            &["table", "at"],
            json!({
                "table": table,
                "tab": tab,
                "at": {"type": "string", "description": "The first one to delete: a row number such as \"3\" or a column letter such as \"C\"."},
                "count": {"type": "integer", "minimum": 1, "description": "Default: 1."},
            }),
        ),
        tool(
            "sort_rows",
            "Sort rows by one column.",
            false,
            &["table", "column"],
            json!({
                "table": table,
                "tab": tab,
                "column": {"type": "string", "description": "Such as C."},
                "descending": {"type": "boolean", "description": "Default: false."},
                "range": {"type": "string", "description": "The cells to reorder, such as A2:D20. Default: the rows filled in from the top of the column, without the header or a total beneath them."},
            }),
        ),
        tool(
            "update_table",
            "Rename a table, keep a tab's first row in view, or set its column widths.",
            false,
            &["table"],
            json!({
                "table": table,
                "title": {"type": "string"},
                "tab": tab,
                "header": {"type": "boolean", "description": "Keep the first row in view and out of sorting."},
                "widths": {
                    "type": "object",
                    "additionalProperties": {"type": "number", "minimum": 32, "maximum": 800},
                    "description": "Points by column, such as {\"A\": 180}. New columns are 104.",
                },
            }),
        ),
        tool(
            "add_tab",
            "Add a tab after a table's others, optionally with cells from A1.",
            false,
            &["table", "name"],
            json!({
                "table": table,
                "name": {"type": "string"},
                "rows": rows,
                "header": {"type": "boolean", "description": "Keep the first row in view and out of sorting. Default: false."},
            }),
        ),
        tool(
            "duplicate_tab",
            "Copy a tab with its cells, formatting and column widths, right after it. Good for a \
             new month laid out like the last.",
            false,
            &["table", "tab"],
            json!({
                "table": table,
                "tab": {"type": "string", "description": "The name of the tab to copy."},
                "name": {"type": "string", "description": "The copy's name. Default: one like the original's."},
            }),
        ),
        tool(
            "update_tab",
            "Rename or move a tab. Formulas that name it follow.",
            false,
            &["table", "tab"],
            json!({
                "table": table,
                "tab": {"type": "string", "description": "The tab's name now."},
                "name": {"type": "string", "description": "Its new name."},
                "position": {"type": "integer", "minimum": 1, "description": "Its new place, where 1 is first."},
            }),
        ),
        tool(
            "delete_tab",
            "Delete a tab with everything in it. A table keeps at least one. Formulas that read it \
             become #REF!.",
            false,
            &["table", "tab"],
            json!({
                "table": table,
                "tab": {"type": "string", "description": "The tab's name."},
            }),
        ),
        tool(
            "open_table",
            "Show a table in the window.",
            false,
            &["table"],
            json!({
                "table": table,
                "tab": {"type": "string", "description": "The tab to show. Default: the one it was left on."},
            }),
        ),
    ]
}

type Rows = Vec<Vec<Json>>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Read {
    table: String,
    tab: Option<String>,
    range: Option<String>,
    #[serde(default)]
    styles: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    title: String,
    tab: Option<String>,
    #[serde(default)]
    rows: Rows,
    #[serde(default)]
    header: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Write {
    table: String,
    tab: Option<String>,
    start: String,
    rows: Rows,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Restyle {
    table: String,
    tab: Option<String>,
    range: String,
    bold: Option<bool>,
    italic: Option<bool>,
    #[serde(default, deserialize_with = "given")]
    align: Option<Option<HAlign>>,
    #[serde(default, deserialize_with = "given")]
    color: Option<Option<Tint>>,
    #[serde(default, deserialize_with = "given")]
    fill: Option<Option<Tint>>,
    format: Option<Format>,
    #[serde(default, deserialize_with = "given")]
    decimals: Option<Option<u8>>,
}

/// Tells a property set to null from one left out.
fn given<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Lines {
    table: String,
    tab: Option<String>,
    at: String,
    count: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sort {
    table: String,
    tab: Option<String>,
    column: String,
    #[serde(default)]
    descending: bool,
    range: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    table: String,
    tab: Option<String>,
    title: Option<String>,
    header: Option<bool>,
    #[serde(default)]
    widths: BTreeMap<String, f32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Open {
    table: String,
    tab: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AddTab {
    table: String,
    name: String,
    #[serde(default)]
    rows: Rows,
    #[serde(default)]
    header: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DuplicateTab {
    table: String,
    tab: String,
    name: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateTab {
    table: String,
    tab: String,
    name: Option<String>,
    position: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteTab {
    table: String,
    tab: String,
}

/// Runs one tool.
pub fn call(app: &mut App, tool: &str, args: Json, tx: &mut Tx) -> Reply {
    match tool {
        "list_tables" => Ok(list(app)),
        "read_table" => read(app, from(args)?),
        "missing_functions" => Ok(missing(app)),
        "create_table" => create(app, from(args)?, tx),
        "write_cells" => write(app, from(args)?, tx),
        "format_cells" => format(app, from(args)?, tx),
        "insert_rows_or_columns" => lines(app, from(args)?, false, tx),
        "delete_rows_or_columns" => lines(app, from(args)?, true, tx),
        "sort_rows" => sort(app, from(args)?, tx),
        "update_table" => update(app, from(args)?, tx),
        "add_tab" => add_tab(app, from(args)?, tx),
        "duplicate_tab" => duplicate_tab(app, from(args)?, tx),
        "update_tab" => update_tab(app, from(args)?, tx),
        "delete_tab" => delete_tab(app, from(args)?, tx),
        "open_table" => open(app, from(args)?, tx),
        _ => Err(format!("There is no tool named {tool}.")),
    }
}

fn from<T: DeserializeOwned>(args: Json) -> Result<T, String> {
    serde_json::from_value(args).map_err(|e| e.to_string())
}

/// The index of a table. Names repeat, so only an id will do.
fn find(app: &App, id: &str) -> Result<usize, String> {
    app.docs
        .iter()
        .position(|d| d.id == id)
        .ok_or_else(|| format!("There is no table with the id {id:?}. Call list_tables for ids."))
}

/// The id of a tab of the table at `i`, the first when none is named.
fn find_tab(app: &App, i: usize, name: Option<&str>) -> Result<u32, String> {
    let book = &app.docs[i].book;
    let Some(name) = name else {
        return Ok(book.tabs()[0].id);
    };
    book.named(name.trim()).map(|t| t.id).ok_or_else(|| {
        let names: Vec<&str> = book.tabs().iter().map(|t| &*t.name).collect();
        format!(
            "This table has no tab named {name:?}. It has {}.",
            names.join(", ")
        )
    })
}

/// A tab's cells. The id comes from `find_tab`.
fn sheet_of(app: &App, i: usize, tab: u32) -> &Sheet {
    let book = &app.docs[i].book;
    &book.tabs()[book.index(tab).unwrap_or(0)].sheet
}

/// Refuses to move cells around under a half-typed entry, which would land in the wrong place.
fn not_typing(app: &App, i: usize) -> Result<(), String> {
    if i == app.open && app.editing.is_some() {
        return Err("The person is typing in a cell of this table. Try again shortly.".into());
    }
    Ok(())
}

fn rect(range: &str) -> Result<Rect, String> {
    let input = format!("={}", range.trim());
    match &parse::references(&input)[..] {
        [(r, _)] if r.tab.is_some() => Err(format!(
            "{range:?} names a tab. Give the tab by itself in \"tab\"."
        )),
        [(r, span)] if *span == (1..input.len()) => Ok(r.rect()),
        _ => Err(format!(
            "{range:?} isn’t a range. Write one like B2 or A1:D20."
        )),
    }
}

fn cell(name: &str) -> Result<Pos, String> {
    let r = rect(name)?;
    if r.is_single() {
        Ok(r.min)
    } else {
        Err(format!("{name:?} isn’t a single cell."))
    }
}

fn column(name: &str) -> Result<u32, String> {
    col_index(name.trim()).ok_or_else(|| format!("{name:?} isn’t a column. Write one like C."))
}

/// The cells from A1 to the last one in use.
fn used(sheet: &Sheet) -> Option<Rect> {
    let (cols, rows) = sheet.used();
    (cols > 0).then(|| Rect::new(Pos::new(0, 0), Pos::new(cols - 1, rows - 1)))
}

/// Runs `f` with what the cells of every tab in a table come to.
fn with_results<T>(app: &App, i: usize, f: impl FnOnce(&Calc) -> T) -> T {
    if i == app.open {
        return f(app.calc());
    }
    let mut calc = Calc::default();
    calc.run(&app.docs[i].book, now_serial());
    f(&calc)
}

fn list(app: &App) -> Json {
    let tables = app.docs.iter().enumerate().map(|(i, d)| {
        json!({
            "id": d.id,
            "title": d.title,
            "tabs": (d.book.tabs().iter())
                .map(|t| {
                    json!({
                        "name": &*t.name,
                        "used": used(&t.sheet).map(|r| r.to_string()),
                        "on_screen": i == app.open && t.id == d.tab,
                    })
                })
                .collect::<Vec<_>>(),
            "on_screen": i == app.open,
        })
    });
    json!({"tables": tables.collect::<Vec<_>>()})
}

fn missing(app: &App) -> Json {
    let all = app.missing().into_iter();
    let all = all
        .map(|(what, imports, cells)| json!({"needs": what, "imports": imports, "cells": cells}));
    json!({"missing": all.collect::<Vec<_>>()})
}

fn read(app: &App, a: Read) -> Reply {
    let i = find(app, &a.table)?;
    let tab = find_tab(app, i, a.tab.as_deref())?;
    let asked = a.range.as_deref().map(rect).transpose()?;
    Ok(with_results(app, i, |calc| {
        let doc = &app.docs[i];
        let at = doc.book.index(tab).unwrap_or(0);
        let (sheet, results) = (&doc.book.tabs()[at].sheet, calc.tab(at));
        let mut out = json!({
            "id": doc.id,
            "title": doc.title,
            "tab": &*doc.book.tabs()[at].name,
            "header": sheet.header,
            "used": used(sheet).map(|r| r.to_string()),
        });
        let wanted = used(sheet).and_then(|u| {
            let r = asked.unwrap_or(u);
            (r.min.col <= u.max.col && r.min.row <= u.max.row).then(|| {
                let max = Pos::new(r.max.col.min(u.max.col), r.max.row.min(u.max.row));
                Rect::new(r.min, max)
            })
        });
        let Some(mut r) = wanted else {
            out["rows"] = json!([]);
            return out;
        };
        let last = r.max.row;
        r.max.row = last.min(r.min.row + (READ_LIMIT / r.cols()).max(1) - 1);
        let (mut inputs, mut styles) = (Map::new(), Map::new());
        let mut frozen = Map::new();
        let rows: Vec<Vec<String>> = (r.min.row..=r.max.row)
            .map(|row| {
                (r.min.col..=r.max.col)
                    .map(|col| {
                        let p = Pos::new(col, row);
                        let shown = results.display(sheet, p);
                        if sheet.input(p) != shown {
                            inputs.insert(p.to_string(), json!(sheet.input(p)));
                        }
                        if results.is_frozen(p) {
                            let missing = gaps(sheet.input(p));
                            let why = if missing.is_empty() {
                                "Doesn’t work here".into()
                            } else {
                                format!("Not built: {}", missing.join(", "))
                            };
                            frozen.insert(p.to_string(), json!(why));
                        }
                        if a.styles && sheet.style(p) != Style::default() {
                            styles.insert(p.to_string(), json!(sheet.style(p)));
                        }
                        shown
                    })
                    .collect()
            })
            .collect();
        out["range"] = json!(r.to_string());
        out["rows"] = json!(rows);
        out["inputs"] = Json::Object(inputs);
        if !frozen.is_empty() {
            out["frozen"] = Json::Object(frozen);
        }
        if a.styles {
            out["styles"] = Json::Object(styles);
        }
        if r.max.row < last {
            let rest = Rect::new(
                Pos::new(r.min.col, r.max.row + 1),
                Pos::new(r.max.col, last),
            );
            out["more"] = json!(format!("Read {rest} for the rest."));
        }
        out
    }))
}

/// The cells `rows` covers from `start`, or `None` when there are none.
fn block(start: Pos, rows: &Rows) -> Result<Option<Rect>, String> {
    let (w, h) = (rows.iter().map(Vec::len).max().unwrap_or(0), rows.len());
    if w == 0 {
        return Ok(None);
    }
    if start.col as usize + w > MAX_COLS as usize || start.row as usize + h > MAX_ROWS as usize {
        return Err(format!(
            "That runs past the last cell a table can have, {}.",
            Pos::new(MAX_COLS - 1, MAX_ROWS - 1)
        ));
    }
    let max = Pos::new(start.col + w as u32 - 1, start.row + h as u32 - 1);
    Ok(Some(Rect::new(start, max)))
}

fn enter(sheet: &mut Sheet, start: Pos, rows: &Rows) {
    for (r, row) in rows.iter().enumerate() {
        for (c, value) in row.iter().enumerate() {
            let input = match value {
                Json::Null => continue,
                Json::String(s) => tidy(s),
                Json::Bool(b) => b.to_string().to_uppercase(),
                other => other.to_string(),
            };
            sheet.enter(Pos::new(start.col + c as u32, start.row + r as u32), &input);
        }
    }
}

/// What an agent needs to check an edit to a tab: the formulas it wrote, and every error in the
/// table, since other tabs may read this one.
fn report(app: &App, id: &str, tab: u32, wrote: Option<Rect>) -> Reply {
    let i = find(app, id)?;
    Ok(with_results(app, i, |calc| {
        let doc = &app.docs[i];
        let at = doc.book.index(tab).unwrap_or(0);
        let here = &doc.book.tabs()[at];
        let mut out = json!({"id": id, "title": doc.title, "tab": &*here.name});
        if let Some(r) = wrote {
            let (sheet, results) = (&here.sheet, calc.tab(at));
            let shown: Map<String, Json> = sheet
                .filled(r)
                .into_iter()
                .filter(|p| sheet.cell(*p).is_some_and(|c| c.is_formula()))
                .take(REPORT_LIMIT)
                .map(|p| (p.to_string(), json!(results.display(sheet, p))))
                .collect();
            out["range"] = json!(r.to_string());
            out["results"] = Json::Object(shown);
        }
        let mut errors = Map::new();
        for (t, other) in doc.book.tabs().iter().enumerate() {
            let prefix = if t == at {
                String::new()
            } else {
                tab_prefix(&other.name)
            };
            for (p, c) in calc.tab(t).values() {
                if let Value::Err(e) = c.value
                    && errors.len() < REPORT_LIMIT
                {
                    let why = format!("{} {}", e.text(), e.explain());
                    errors.insert(format!("{prefix}{p}"), json!(why));
                }
            }
        }
        if !errors.is_empty() {
            out["errors"] = Json::Object(errors);
        }
        out
    }))
}

fn create(app: &mut App, a: Create, tx: &mut Tx) -> Reply {
    let start = Pos::new(0, 0);
    let wrote = block(start, &a.rows)?;
    let mut sheet = Sheet::default();
    sheet.header = a.header;
    enter(&mut sheet, start, &a.rows);
    let mut book = Book::from(sheet);
    let tab = book.tabs()[0].id;
    if let Some(name) = &a.tab {
        book.rename(tab, name)?;
    }
    app.add_doc(a.title.trim(), book);
    app.touched_at(0, tx);
    let id = app.docs[0].id.clone();
    report(app, &id, tab, wrote)
}

fn write(app: &mut App, a: Write, tx: &mut Tx) -> Reply {
    let i = find(app, &a.table)?;
    let tab = find_tab(app, i, a.tab.as_deref())?;
    let start = cell(&a.start)?;
    let wrote = block(start, &a.rows)?;
    let id = app.docs[i].id.clone();
    app.change_at(i, tab, tx, |s| enter(s, start, &a.rows));
    report(app, &id, tab, wrote)
}

fn format(app: &mut App, a: Restyle, tx: &mut Tx) -> Reply {
    let i = find(app, &a.table)?;
    let tab = find_tab(app, i, a.tab.as_deref())?;
    let sheet = sheet_of(app, i, tab);
    let rects = a
        .range
        .split(',')
        .map(|range| Ok(sheet.trim(rect(range.trim())?)))
        .collect::<Result<Vec<_>, String>>()?;
    let u = used(sheet);
    let new: u64 = rects
        .iter()
        .filter(|r| !u.is_some_and(|u| u.contains(r.max)))
        .map(|r| u64::from(r.cols()) * u64::from(r.rows()))
        .sum();
    if new > FORMAT_LIMIT {
        return Err(format!(
            "{} is too many cells to format at once.",
            a.range.trim()
        ));
    }
    let tailwind = |t: Option<Option<Tint>>| matches!(t, Some(Some(Tint::Tailwind { .. })));
    if tailwind(a.color) || tailwind(a.fill) {
        return Err(
            "Tailwind colors are only kept on cells that already had them. Use one like \
                    Green or Deep Blue."
                .into(),
        );
    }
    if a.decimals.flatten().is_some_and(|d| d > 10) {
        return Err("decimals goes up to 10.".into());
    }
    let id = app.docs[i].id.clone();
    app.change_at(i, tab, tx, |s| {
        for &r in &rects {
            s.restyle(r, |st| {
                st.bold = a.bold.unwrap_or(st.bold);
                st.italic = a.italic.unwrap_or(st.italic);
                st.align = a.align.unwrap_or(st.align);
                st.color = a.color.unwrap_or(st.color);
                st.fill = a.fill.unwrap_or(st.fill);
                if let Some(format) = a.format {
                    st.format = format;
                    st.decimals = None;
                }
                st.decimals = a.decimals.unwrap_or(st.decimals);
            })
        }
    });
    report(app, &id, tab, None)
}

fn lines(app: &mut App, a: Lines, delete: bool, tx: &mut Tx) -> Reply {
    let i = find(app, &a.table)?;
    let tab = find_tab(app, i, a.tab.as_deref())?;
    not_typing(app, i)?;
    let row = a.at.trim().parse::<u32>().ok();
    let (cols, at) = match row {
        Some(n) if (1..=MAX_ROWS).contains(&n) => (false, n - 1),
        Some(n) => return Err(format!("There is no row {n}.")),
        None => (true, column(&a.at)?),
    };
    let max = if cols { MAX_COLS } else { MAX_ROWS };
    let count = a.count.unwrap_or(1).min(max);
    let in_use = sheet_of(app, i, tab).used();
    let in_use = if cols { in_use.0 } else { in_use.1 };
    if !delete && in_use + count > max {
        return Err("That would push cells off the end of the table.".into());
    }
    let count = i64::from(count) * if delete { -1 } else { 1 };
    let id = app.docs[i].id.clone();
    app.change_book(i, tx, |b| b.splice(tab, Splice { cols, at, count }));
    report(app, &id, tab, None)
}

fn sort(app: &mut App, a: Sort, tx: &mut Tx) -> Reply {
    let i = find(app, &a.table)?;
    let tab = find_tab(app, i, a.tab.as_deref())?;
    not_typing(app, i)?;
    let col = column(&a.column)?;
    let sheet = sheet_of(app, i, tab);
    let region = match &a.range {
        Some(range) => {
            let r = rect(range)?;
            let (cols, rows) = sheet.used();
            if !(r.min.col..=r.max.col).contains(&col) {
                return Err(format!("{r} doesn’t include column {}.", col_name(col)));
            }
            let max = Pos::new(
                r.max.col.min(cols.max(1) - 1),
                r.max.row.min(rows.max(1) - 1),
            );
            (r.min.col <= max.col && r.min.row < max.row).then(|| Rect::new(r.min, max))
        }
        None => sheet.sort_region(Pos::new(col, u32::from(sheet.header))),
    };
    let region = region.ok_or("There aren’t two filled rows there to sort.")?;
    let at = app.docs[i].book.index(tab).unwrap_or(0);
    let values = with_results(app, i, |calc| calc.tab(at).values().clone());
    let id = app.docs[i].id.clone();
    app.change_at(i, tab, tx, |s| s.sort(region, col, a.descending, &values));
    let mut out = report(app, &id, tab, None)?;
    out["sorted"] = json!(region.to_string());
    Ok(out)
}

fn update(app: &mut App, a: Update, tx: &mut Tx) -> Reply {
    let i = find(app, &a.table)?;
    let tab = find_tab(app, i, a.tab.as_deref())?;
    let id = app.docs[i].id.clone();
    let widths = a
        .widths
        .iter()
        .map(|(name, w)| Ok((column(name)?, *w)))
        .collect::<Result<Vec<_>, String>>()?;
    if let Some(title) = &a.title {
        app.rename_at(i, title.trim(), tx)?;
    }
    let i = find(app, &id)?;
    app.change_at(i, tab, tx, |s| {
        s.header = a.header.unwrap_or(s.header);
        for (col, w) in widths {
            s.set_width(col, w);
        }
    });
    report(app, &id, tab, None)
}

fn add_tab(app: &mut App, a: AddTab, tx: &mut Tx) -> Reply {
    let i = find(app, &a.table)?;
    let start = Pos::new(0, 0);
    let wrote = block(start, &a.rows)?;
    let mut sheet = Sheet::default();
    sheet.header = a.header;
    enter(&mut sheet, start, &a.rows);
    let id = app.docs[i].id.clone();
    let mut made = Err(String::new());
    app.change_book(i, tx, |b| made = b.add(usize::MAX, Some(&a.name), sheet));
    report(app, &id, made?, wrote)
}

fn duplicate_tab(app: &mut App, a: DuplicateTab, tx: &mut Tx) -> Reply {
    let i = find(app, &a.table)?;
    let tab = find_tab(app, i, Some(&a.tab))?;
    // Tried on a copy, so a name that can't be used changes nothing.
    let mut book = app.docs[i].book.clone();
    let made = book.duplicate(tab).ok_or("That tab can’t be copied.")?;
    if let Some(name) = &a.name {
        book.rename(made, name)?;
    }
    let id = app.docs[i].id.clone();
    app.change_book(i, tx, |b| *b = book);
    report(app, &id, made, None)
}

fn update_tab(app: &mut App, a: UpdateTab, tx: &mut Tx) -> Reply {
    let i = find(app, &a.table)?;
    let tab = find_tab(app, i, Some(&a.tab))?;
    not_typing(app, i)?;
    let id = app.docs[i].id.clone();
    let mut renamed = Ok(());
    app.change_book(i, tx, |b| {
        if let Some(name) = &a.name {
            renamed = b.rename(tab, name);
        }
        if let Some(position) = a.position.filter(|_| renamed.is_ok()) {
            b.move_to(tab, position.max(1) - 1);
        }
    });
    renamed?;
    report(app, &id, tab, None)
}

fn delete_tab(app: &mut App, a: DeleteTab, tx: &mut Tx) -> Reply {
    let i = find(app, &a.table)?;
    let tab = find_tab(app, i, Some(&a.tab))?;
    not_typing(app, i)?;
    if app.docs[i].book.tabs().len() == 1 {
        return Err("A table keeps at least one tab.".into());
    }
    let id = app.docs[i].id.clone();
    app.change_book(i, tx, |b| b.remove(tab));
    let first = app.docs[find(app, &id)?].book.tabs()[0].id;
    report(app, &id, first, None)
}

fn open(app: &mut App, a: Open, tx: &mut Tx) -> Reply {
    let i = find(app, &a.table)?;
    let tab = (a.tab.as_deref())
        .map(|name| find_tab(app, i, Some(name)))
        .transpose()?;
    not_typing(app, app.open)?;
    let id = app.docs[i].id.clone();
    app.select_doc(&id, tx);
    if let Some(tab) = tab {
        app.show_tab(tab, tx);
    }
    Ok(json!({"id": id}))
}
