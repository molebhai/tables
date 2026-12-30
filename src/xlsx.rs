//! Reads an .xlsx file, as Google Sheets and Excel save them, into a table.
//!
//! The file holds what each formula last came to. Where this app can't run a formula, or gets
//! another answer, the cell keeps that value and the import says so.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Cursor, Read};

use roxmltree::{Document, Node};
use rune::Color;
use zip::ZipArchive;

use crate::edit::tidy;
use crate::engine::eval::{Computed, Values};
use crate::engine::parse::{self, Expr, Op};
use crate::engine::refs::{MAX_COLS, MAX_ROWS};
use crate::engine::sheet::{SHADES, gaps, has_gap, recheck};
use crate::engine::value::{ErrorKind, general, parse_literal, typed};
use crate::engine::{
    Book, Calc, Cell, Format, HAlign, Kept, Pos, Sheet, Style, Tint, Value, Why, date,
};
use crate::theme::{text_width, theme};

/// The most a file may unpack to, so a small one can't fill memory.
const MAX_BYTES: u64 = 256 * 1024 * 1024;

pub struct Import {
    pub book: Book,
    pub report: Report,
}

/// How an import went.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub tabs: usize,
    pub cells: usize,
    /// The formulas that keep their last value, by what holds them back.
    pub flags: Vec<Flag>,
    /// How many cells hold part of such a formula's result.
    pub spilled: usize,
    /// What the file has that tables don't, such as `2 charts`.
    pub lost: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Flag {
    pub name: String,
    pub kind: Kind,
    /// Where it's used, by tab id.
    pub cells: Vec<(u32, Pos)>,
}

impl Flag {
    /// What it goes by in lists.
    pub fn label(&self) -> String {
        match self.kind {
            Kind::Unbuilt => self.name.clone(),
            Kind::Fails => format!("{}, used in a way that isn’t built", self.name),
            Kind::Differs => format!("{}, which gives another answer", self.name),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The formula uses something that isn't built.
    Unbuilt,
    /// What it uses is built, but not used this way.
    Fails,
    /// It runs, and comes to something else.
    Differs,
}

/// Reads a whole file.
pub fn read(bytes: &[u8]) -> Result<Import, String> {
    let mut parts = Parts::open(bytes)?;
    let workbook = parts.text("xl/workbook.xml")?.ok_or(NOT_XLSX)?;
    let workbook = xml(&workbook)?;
    let rels = parts.rels("xl/workbook.xml")?;
    let shared = parts.text("xl/sharedStrings.xml")?.unwrap_or_default();
    let shared = shared_strings(&shared)?;
    let palette = parts.text("xl/theme/theme1.xml")?.unwrap_or_default();
    let palette = theme_colors(&palette);
    let looks = parts.text("xl/styles.xml")?.unwrap_or_default();
    let looks = looks_of(&looks, &palette)?;
    let names = defined_names(workbook.root_element());
    let from_1904 =
        find(workbook.root_element(), "workbookPr").is_some_and(|n| is_on(n.attribute("date1904")));

    let mut lost = Lost::default();
    let mut tabs = Vec::new();
    let sheets = find(workbook.root_element(), "sheets").ok_or(NOT_XLSX)?;
    for (i, node) in elements(sheets, "sheet").enumerate() {
        let rel = attribute(node, "id").and_then(|id| rels.get(id));
        let Some(rel) = rel.filter(|r| r.kind == "worksheet") else {
            lost.add("chart", "charts", 1);
            continue;
        };
        if node.attribute("state").is_some_and(|s| s != "visible") {
            lost.hidden.0 += 1;
        }
        let text = parts.text(&rel.target)?.unwrap_or_default();
        let raw = RawTab::read(&xml(&text)?, &shared, &names, &mut lost)?;
        for rel in parts.rels(&rel.target)?.values() {
            let inside = match rel.kind.as_str() {
                "drawing" | "comments" => parts.text(&rel.target)?.unwrap_or_default(),
                _ => continue,
            };
            let inside = xml(&inside)?;
            let count = |name: &str| {
                let all = inside.descendants();
                all.filter(|n| n.tag_name().name() == name).count()
            };
            lost.add("chart", "charts", count("graphicFrame"));
            lost.add("picture", "pictures", count("pic"));
            lost.add("comment", "comments", count("comment"));
        }
        let name = node.attribute("name").unwrap_or_default().to_string();
        tabs.push((i as u32 + 1, name, raw));
    }
    if tabs.is_empty() {
        return Err("That file has no sheets to import.".into());
    }
    Ok(build(tabs, &looks, from_1904, lost))
}

const NOT_XLSX: &str = "That isn’t an Excel or Google Sheets file this app can read.";

/// The files inside the file.
struct Parts<'a> {
    zip: ZipArchive<Cursor<&'a [u8]>>,
    left: u64,
}

struct Rel {
    /// The last part of its type, such as `worksheet`.
    kind: String,
    target: String,
}

impl<'a> Parts<'a> {
    fn open(bytes: &'a [u8]) -> Result<Self, String> {
        let zip = ZipArchive::new(Cursor::new(bytes)).map_err(|_| NOT_XLSX)?;
        let left = MAX_BYTES;
        Ok(Self { zip, left })
    }

    fn text(&mut self, path: &str) -> Result<Option<String>, String> {
        let Ok(part) = self.zip.by_name(path) else {
            return Ok(None);
        };
        let mut bytes = Vec::new();
        let n = (part.take(self.left + 1).read_to_end(&mut bytes))
            .map_err(|_| "That file is damaged.")?;
        self.left = (self.left.checked_sub(n as u64)).ok_or("That file is too large to import.")?;
        Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
    }

    /// What a part points to, by id.
    fn rels(&mut self, path: &str) -> Result<HashMap<String, Rel>, String> {
        let (dir, file) = path.rsplit_once('/').unwrap_or(("", path));
        let Some(text) = self.text(&format!("{dir}/_rels/{file}.rels"))? else {
            return Ok(HashMap::new());
        };
        let doc = xml(&text)?;
        let rel = |n: Node<'_, '_>| {
            let kind = n.attribute("Type")?.rsplit('/').next()?.to_string();
            let target = resolve(dir, n.attribute("Target")?);
            Some((n.attribute("Id")?.to_string(), Rel { kind, target }))
        };
        let all = elements(doc.root_element(), "Relationship");
        Ok(all.filter_map(rel).collect())
    }
}

/// A path as written in a part in `dir`.
fn resolve(dir: &str, target: &str) -> String {
    if let Some(path) = target.strip_prefix('/') {
        return path.into();
    }
    let mut path: Vec<&str> = dir.split('/').collect();
    for step in target.split('/') {
        match step {
            ".." => drop(path.pop()),
            "." => {}
            step => path.push(step),
        }
    }
    path.join("/")
}

fn xml(text: &str) -> Result<Document<'_>, String> {
    Document::parse(text.trim_start_matches('\u{feff}')).map_err(|_| "That file is damaged.".into())
}

fn elements<'a, 'i>(n: Node<'a, 'i>, name: &'static str) -> impl Iterator<Item = Node<'a, 'i>> {
    n.children().filter(move |c| c.tag_name().name() == name)
}

fn find<'a, 'i>(n: Node<'a, 'i>, name: &'static str) -> Option<Node<'a, 'i>> {
    elements(n, name).next()
}

/// An attribute whatever its namespace, as `r:id` has.
fn attribute<'a>(n: Node<'a, '_>, name: &str) -> Option<&'a str> {
    n.attributes().find(|a| a.name() == name).map(|a| a.value())
}

fn is_on(v: Option<&str>) -> bool {
    matches!(v, Some("1" | "true"))
}

fn number<T: std::str::FromStr>(n: Node<'_, '_>, name: &str) -> Option<T> {
    n.attribute(name)?.parse().ok()
}

/// The text of a string item, without the readings some Japanese text carries beside it.
fn plain_text(n: Node<'_, '_>) -> String {
    let mut out = String::new();
    for c in n.children() {
        match c.tag_name().name() {
            "t" => out.push_str(c.text().unwrap_or_default()),
            "r" => out.push_str(&plain_text(c)),
            _ => {}
        }
    }
    out.replace("_x000D_", "").replace("\r\n", "\n")
}

fn shared_strings(text: &str) -> Result<Vec<String>, String> {
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let doc = xml(text)?;
    Ok(elements(doc.root_element(), "si").map(plain_text).collect())
}

/// Named ranges, in capitals, with the cells they stand for.
fn defined_names(workbook: Node<'_, '_>) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for n in find(workbook, "definedNames")
        .into_iter()
        .flat_map(|n| elements(n, "definedName"))
    {
        let (Some(name), Some(to)) = (n.attribute("name"), n.text()) else {
            continue;
        };
        let input = format!("={}", to.trim());
        let found = parse::references(&input);
        if let [(_, span)] = &found[..]
            && *span == (1..input.len())
        {
            out.entry(name.to_uppercase()).or_insert(input[1..].into());
        }
    }
    out
}

// How cells look

/// A cell's style, and what it asks for that can't be shown.
#[derive(Clone, Copy, Default)]
struct Look {
    style: Style,
    odd: Option<Odd>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Odd {
    Currency,
    Time,
}

fn theme_colors(text: &str) -> Vec<[u8; 3]> {
    let Ok(doc) = xml(text) else {
        return Vec::new();
    };
    let scheme = (doc.descendants()).find(|n| n.tag_name().name() == "clrScheme");
    let mut all: Vec<[u8; 3]> = (scheme.into_iter())
        .flat_map(|n| n.children().filter(Node::is_element))
        .map(|n| {
            let c = n.first_element_child();
            let c = c.and_then(|c| c.attribute("lastClr").or(c.attribute("val")));
            c.and_then(hex).unwrap_or_default()
        })
        .collect();
    // Styles count light before dark, the other way around from the theme.
    if all.len() >= 4 {
        all.swap(0, 1);
        all.swap(2, 3);
    }
    all
}

/// `RRGGBB`, or `AARRGGBB`.
fn hex(s: &str) -> Option<[u8; 3]> {
    let s = s.get(s.len().checked_sub(6)?..)?;
    let n = u32::from_str_radix(s, 16).ok()?;
    Some([(n >> 16) as u8, (n >> 8) as u8, n as u8])
}

fn color(n: Node<'_, '_>, palette: &[[u8; 3]]) -> Option<Color> {
    let [r, g, b] = match n.attribute("rgb") {
        Some(rgb) => hex(rgb)?,
        None => *palette.get(number::<usize>(n, "theme")?)?,
    };
    let tint: f32 = number(n, "tint").unwrap_or(0.0);
    let part = |c: u8| {
        let c = f32::from(c);
        let c = if tint < 0.0 {
            c * (1.0 + tint)
        } else {
            c + (255.0 - c) * tint
        };
        c.round() as u32
    };
    Some(Color::srgb(part(r) << 16 | part(g) << 8 | part(b)))
}

/// The palette's nearest to a fill, or none for white.
fn nearest_fill(c: Color) -> Option<Tint> {
    let [l, a, b, _] = c.to_oklab();
    if l > 0.985 && a.hypot(b) < 0.01 {
        return None;
    }
    let t = theme(false);
    let far = |tint: Tint| {
        let [l2, a2, b2, _] = t.fill(tint).to_oklab();
        // A dark fill has no match in lightness, so its hue counts for more.
        ((l - l2) * 0.5).powi(2) + (a - a2).powi(2) + (b - b2).powi(2)
    };
    let all = (0..Tint::ALL.len() as u8)
        .flat_map(|color| (0..SHADES.len() as u8).map(move |shade| Tint::shaded(color, shade)));
    all.min_by(|x, y| far(*x).total_cmp(&far(*y)))
}

/// The palette's nearest to a text colour. Black, near black and white are the default, which
/// suits whatever fill is behind it.
fn nearest_ink(c: Color) -> Option<Tint> {
    let [l, a, b, _] = c.to_oklab();
    if a.hypot(b) < 0.04 {
        return (0.45..0.9).contains(&l).then_some(Tint::Gray);
    }
    let t = theme(false);
    let far = |tint: Tint| {
        let [_, a2, b2, _] = t.ink(tint).to_oklab();
        let apart = (b.atan2(a) - b2.atan2(a2)).abs();
        apart.min(std::f32::consts::TAU - apart)
    };
    (Tint::ALL.into_iter().filter(|t| *t != Tint::Gray)).min_by(|x, y| far(*x).total_cmp(&far(*y)))
}

/// Every style a cell can name by number.
fn looks_of(text: &str, palette: &[[u8; 3]]) -> Result<Vec<Look>, String> {
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let doc = xml(text)?;
    let root = doc.root_element();
    let list = |outer: &'static str, inner: &'static str| {
        find(root, outer)
            .into_iter()
            .flat_map(move |n| elements(n, inner))
    };
    let formats: HashMap<&str, &str> = list("numFmts", "numFmt")
        .filter_map(|n| Some((n.attribute("numFmtId")?, n.attribute("formatCode")?)))
        .collect();
    let has =
        |n: Node<'_, '_>, name| find(n, name).is_some_and(|n| n.attribute("val") != Some("0"));
    let fonts: Vec<(bool, bool, Option<Tint>)> = list("fonts", "font")
        .map(|n| {
            let ink = find(n, "color").and_then(|c| color(c, palette));
            (has(n, "b"), has(n, "i"), ink.and_then(nearest_ink))
        })
        .collect();
    let fills: Vec<Option<Tint>> = list("fills", "fill")
        .map(|n| {
            let n = find(n, "patternFill")?;
            let solid = n.attribute("patternType") == Some("solid");
            nearest_fill(color(find(n, "fgColor").filter(|_| solid)?, palette)?)
        })
        .collect();
    Ok(list("cellXfs", "xf")
        .map(|n| {
            let font = number::<usize>(n, "fontId").and_then(|i| fonts.get(i));
            let (bold, italic, color) = font.copied().unwrap_or_default();
            let fill = number::<usize>(n, "fillId").and_then(|i| fills.get(i));
            let id = n.attribute("numFmtId").unwrap_or("0");
            let code = formats.get(id).copied().unwrap_or_else(|| built_in(id));
            let (format, decimals, odd) = format_of(code);
            let align = find(n, "alignment").and_then(|n| n.attribute("horizontal"));
            let style = Style {
                bold,
                italic,
                align: match align {
                    Some("left") => Some(HAlign::Left),
                    Some("center") => Some(HAlign::Center),
                    Some("right") => Some(HAlign::Right),
                    _ => None,
                },
                color,
                fill: fill.copied().flatten(),
                format,
                decimals,
            };
            Look { style, odd }
        })
        .collect())
}

/// The number formats a file names only by number.
fn built_in(id: &str) -> &'static str {
    match id {
        "1" => "0",
        "2" => "0.00",
        "3" | "37" | "38" | "41" => "#,##0",
        "4" | "39" | "40" | "43" => "#,##0.00",
        "5" | "6" | "42" => "$#,##0",
        "7" | "8" | "44" => "$#,##0.00",
        "9" => "0%",
        "10" => "0.00%",
        "14" | "15" | "16" | "17" | "22" => "m/d/yyyy",
        "18" | "19" | "20" | "21" | "45" | "46" | "47" => "h:mm",
        "49" => "@",
        _ => "General",
    }
}

/// What a number format's code means here, with its decimals when they aren't the usual ones.
fn format_of(code: &str) -> (Format, Option<u8>, Option<Odd>) {
    if code == "@" {
        return (Format::Text, None, None);
    }
    if code.eq_ignore_ascii_case("general") {
        return (Format::Auto, None, None);
    }
    // The pattern for positive numbers, apart from the text it draws around them.
    let (mut pattern, mut literal) = (String::new(), String::new());
    let mut chars = code.chars();
    while let Some(c) = chars.next() {
        match c {
            ';' => break,
            '"' => literal.extend(chars.by_ref().take_while(|c| *c != '"')),
            '\\' => literal.extend(chars.next()),
            '_' | '*' => drop(chars.next()),
            '[' => {
                let inside: String = chars.by_ref().take_while(|c| *c != ']').collect();
                if let Some(symbol) = inside.strip_prefix('$') {
                    literal.push_str(symbol.split('-').next().unwrap_or_default());
                } else if matches!(
                    inside.to_ascii_lowercase().trim_matches(['h', 'm', 's']),
                    ""
                ) {
                    pattern.push_str(&inside.to_ascii_lowercase());
                }
            }
            c => pattern.push(c.to_ascii_lowercase()),
        }
    }
    if pattern.contains(['y', 'd']) {
        return (Format::Date, None, None);
    }
    if pattern.contains(['h', 's']) {
        return (Format::Auto, None, Some(Odd::Time));
    }
    let decimals = pattern.split_once('.').map_or(0, |(_, f)| {
        let digits = f.chars().take_while(|c| matches!(c, '0' | '#' | '?'));
        digits.count().min(10) as u8
    });
    let foreign =
        |s: &str| s.contains(['€', '£', '¥', '₹', '₩', '₽', '₺', '₫', '₪', '฿', '₴', '₱']);
    if pattern.contains('%') {
        (Format::Percent, Some(decimals), None)
    } else if pattern.contains('$') || literal.contains('$') {
        (Format::Currency, Some(decimals).filter(|d| *d != 2), None)
    } else if !pattern.contains(['0', '#', '?']) || pattern.contains(['e', '/']) {
        (Format::Auto, None, None)
    } else if foreign(&pattern) || foreign(&literal) {
        (Format::Number, Some(decimals), Some(Odd::Currency))
    } else if pattern.contains(',') {
        (Format::Number, Some(decimals), None)
    } else {
        (Format::Auto, Some(decimals), None)
    }
}

// Cells

/// What didn't come across, counted by name.
#[derive(Default)]
struct Lost {
    counts: BTreeMap<(&'static str, &'static str), usize>,
    /// Hidden tabs, and hidden rows and columns, which now show.
    hidden: (usize, usize),
}

impl Lost {
    fn add(&mut self, one: &'static str, many: &'static str, n: usize) {
        if n > 0 {
            *self.counts.entry((one, many)).or_default() += n;
        }
    }

    fn list(self) -> Vec<String> {
        let mut out: Vec<String> = (self.counts.into_iter())
            .map(|((one, many), n)| counted(n, one, many))
            .collect();
        let (tabs, lines) = self.hidden;
        if tabs > 0 {
            out.push(counted(
                tabs,
                "hidden tab, now showing",
                "hidden tabs, now showing",
            ));
        }
        if lines > 0 {
            let (one, many) = (
                "hidden row or column, now showing",
                "hidden rows and columns, now showing",
            );
            out.push(counted(lines, one, many));
        }
        out
    }
}

/// `1 chart` or `2 charts`.
pub fn counted(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// One tab as the file has it.
#[derive(Default)]
struct RawTab {
    cells: Vec<RawCell>,
    header: bool,
    widths: Vec<(u32, u32, f32)>,
    usual_width: Option<f32>,
}

struct RawCell {
    pos: Pos,
    look: usize,
    /// With its `=`.
    formula: Option<String>,
    value: Option<Value>,
    spilled: bool,
}

impl RawTab {
    fn read(
        doc: &Document<'_>,
        shared: &[String],
        names: &HashMap<String, String>,
        lost: &mut Lost,
    ) -> Result<Self, String> {
        let root = doc.root_element();
        let mut out = Self::default();
        let view = find(root, "sheetViews").and_then(|n| find(n, "sheetView"));
        if let Some(pane) = view.and_then(|n| find(n, "pane")) {
            out.header = pane.attribute("state") != Some("split")
                && number::<f32>(pane, "ySplit").is_some_and(|y| y >= 1.0);
        }
        out.usual_width =
            find(root, "sheetFormatPr").and_then(|n| number::<f32>(n, "defaultColWidth"));
        for n in find(root, "cols")
            .into_iter()
            .flat_map(|n| elements(n, "col"))
        {
            if is_on(n.attribute("hidden")) {
                lost.hidden.1 += 1;
            } else if let (Some(a), Some(b), Some(w)) =
                (number(n, "min"), number(n, "max"), number(n, "width"))
            {
                out.widths.push((a, b, w));
            }
        }
        let inside = |outer, inner: &'static str| {
            find(root, outer).map_or(0, |n| elements(n, inner).count())
        };
        lost.add(
            "merged cell",
            "merged cells",
            inside("mergeCells", "mergeCell"),
        );
        lost.add("link", "links", inside("hyperlinks", "hyperlink"));
        let rules = inside("dataValidations", "dataValidation");
        lost.add("dropdown or entry rule", "dropdowns and entry rules", rules);
        let colors = elements(root, "conditionalFormatting").count();
        lost.add("conditional format", "conditional formats", colors);

        let data = find(root, "sheetData");
        // Formulas written once and followed by others, by number.
        let mut masters: HashMap<&str, (Pos, String)> = HashMap::new();
        // Where the results of formulas that fill several cells go.
        let mut spills: Vec<(Pos, Pos, Pos)> = Vec::new();
        let mut row = 0;
        for r in data.into_iter().flat_map(|n| elements(n, "row")) {
            row = number(r, "r").unwrap_or(row + 1);
            if is_on(r.attribute("hidden")) {
                lost.hidden.1 += 1;
            }
            let mut col = 0;
            for c in elements(r, "c") {
                col = (c.attribute("r").and_then(at)).map_or(col + 1, |p| p.col + 1);
                if row == 0 || row > MAX_ROWS || col > MAX_COLS {
                    let (one, many) = (
                        "cell past the last row or column",
                        "cells past the last row or column",
                    );
                    lost.add(one, many, usize::from(find(c, "v").is_some()));
                    continue;
                }
                let pos = Pos::new(col - 1, row - 1);
                let mut formula = None;
                if let Some(f) = find(c, "f") {
                    let text = f.text().unwrap_or_default();
                    let id = f.attribute("si").unwrap_or_default();
                    match f.attribute("t") {
                        Some("shared") if text.is_empty() => {
                            if let Some((from, input)) = masters.get(id) {
                                let (dc, dr) = (
                                    i64::from(pos.col) - i64::from(from.col),
                                    i64::from(pos.row) - i64::from(from.row),
                                );
                                formula = Some(parse::shift_input(input, dc, dr));
                            }
                        }
                        kind if !text.is_empty() => {
                            let input = format!("={text}");
                            if kind == Some("shared") {
                                masters.insert(id, (pos, input.clone()));
                            } else if kind == Some("array")
                                && let Some((a, b)) =
                                    f.attribute("ref").and_then(|r| r.split_once(':'))
                                && let (Some(a), Some(b)) = (at(a), at(b))
                            {
                                spills.push((pos, a, b));
                            }
                            formula = Some(input);
                        }
                        _ => {}
                    }
                }
                let mut spilled = false;
                formula = formula.and_then(|input| match google(&input) {
                    Some(Google::Formula(input)) => Some(input),
                    Some(Google::Part) => {
                        spilled = true;
                        None
                    }
                    None => Some(input),
                });
                out.cells.push(RawCell {
                    pos,
                    look: number(c, "s").unwrap_or(0),
                    formula: formula.map(|f| clean(&f, names)),
                    value: value_of(c, shared),
                    spilled,
                });
            }
        }
        for cell in out.cells.iter_mut().filter(|c| c.formula.is_none()) {
            let p = cell.pos;
            cell.spilled |= spills.iter().any(|(from, a, b)| {
                p != *from && (a.col..=b.col).contains(&p.col) && (a.row..=b.row).contains(&p.row)
            });
        }
        Ok(out)
    }
}

/// A cell by its name, such as `B2`.
fn at(name: &str) -> Option<Pos> {
    let input = format!("={}", name.replace('$', ""));
    match &parse::references(&input)[..] {
        [(r, _)] => Some(r.rect().min),
        _ => None,
    }
}

fn value_of(c: Node<'_, '_>, shared: &[String]) -> Option<Value> {
    if c.attribute("t") == Some("inlineStr") {
        return Some(Value::text(plain_text(find(c, "is")?)));
    }
    let v = find(c, "v")?.text().unwrap_or_default();
    let error = ErrorKind::ALL.into_iter().find(|e| e.text() == v.trim());
    Some(match c.attribute("t") {
        Some("s") => Value::text(shared.get(v.trim().parse::<usize>().ok()?)?.as_str()),
        // Google writes a formula's error as if it were text.
        Some("str") if find(c, "f").is_some() => error.map_or_else(|| Value::text(v), Value::Err),
        Some("str") => Value::text(v),
        Some("b") => Value::Bool(v.trim() == "1"),
        Some("e") => Value::Err(error.unwrap_or(ErrorKind::Value)),
        Some("d") => date::parse(v.get(..10)?).map_or(Value::text(v), Value::Num),
        _ if v.is_empty() => Value::Empty,
        _ => Value::num(v.trim().parse().ok()?),
    })
}

enum Google {
    /// The formula as written in Google Sheets.
    Formula(String),
    /// One of the other cells such a formula fills.
    Part,
}

/// Google wraps a formula Excel doesn't have, in its own quotes beside its last value:
/// `=IFERROR(__xludf.DUMMYFUNCTION("QUERY(A1:B9)"),42)`.
fn google(input: &str) -> Option<Google> {
    if !input.contains("DUMMYFUNCTION") {
        return None;
    }
    let mut e = parse::parse(&input[1..]).ok()?;
    if let Expr::Call(name, args) = &mut e
        && name == "IFERROR"
        && !args.is_empty()
    {
        e = args.swap_remove(0);
    }
    let Expr::Call(name, args) = &e else {
        return None;
    };
    if name != "__XLUDF.DUMMYFUNCTION" {
        return None;
    }
    fn quoted(e: &Expr) -> Option<String> {
        match e {
            Expr::Str(s) => Some(s.clone()),
            Expr::Binary(Op::Concat, a, b) => Some(quoted(a)? + &quoted(b)?),
            _ => None,
        }
    }
    let inner = quoted(args.first()?)?;
    if inner.trim_matches('"') == "COMPUTED_VALUE" {
        return Some(Google::Part);
    }
    Some(Google::Formula(format!(
        "={}",
        inner.trim_start_matches('=')
    )))
}

/// A formula as it would be typed here: without the marks files put on newer functions, and with
/// the cells named ranges stand for. Brackets hold the names of a table's columns, which can be
/// the same as a range's.
fn clean(input: &str, names: &HashMap<String, String>) -> String {
    let mut out = String::with_capacity(input.len());
    let mut brackets = 0_usize;
    for (quoted, part) in parse::parts(input) {
        if quoted {
            out.push_str(part);
            continue;
        }
        let word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.' | '$');
        let mut rest = part;
        while !rest.is_empty() {
            let len = rest.find(|c| !word(c)).unwrap_or(rest.len());
            if len == 0 {
                let next = rest.chars().next().map_or(0, char::len_utf8);
                match &rest[..next] {
                    "[" => brackets += 1,
                    "]" => brackets = brackets.saturating_sub(1),
                    _ => {}
                }
                out.push_str(&rest[..next]);
                rest = &rest[next..];
                continue;
            }
            let (mut name, after) = rest.split_at(len);
            for mark in ["_xlfn.", "_xlws.", "_xludf.", "_xlpm."] {
                name = name.strip_prefix(mark).unwrap_or(name);
            }
            rest = after;
            let to = names.get(&name.to_uppercase());
            if matches!(name, "TRUE" | "FALSE") && after.starts_with("()") {
                rest = &after[2..];
            } else if let Some(to) = to
                .filter(|_| brackets == 0 && !after.starts_with(['(', '!']) && !out.ends_with('!'))
            {
                name = to;
            }
            out.push_str(name);
        }
    }
    tidy(&out)
}

/// What to type for a cell to hold a value and look as it did.
fn literal(v: &Value, style: Style) -> String {
    let same = |s: &String| parse_literal(s).0 == *v;
    match (v, style.format) {
        (Value::Text(s), Format::Text) => s.to_string(),
        (Value::Num(n), Format::Percent) => {
            { Some(format!("{}%", general(n * 100.0, 12))).filter(same) }
                .unwrap_or_else(|| typed(v))
        }
        (Value::Num(n), Format::Date) => {
            (date::display(*n).filter(same)).unwrap_or_else(|| typed(v))
        }
        _ => typed(v),
    }
}

/// Whether two spreadsheets agree. A reference to an empty cell is blank in one and 0 in another.
fn agree(theirs: &Value, ours: &Value) -> bool {
    let blank = |v: &Value| *v == Value::Empty || *v == Value::text("");
    match (theirs, ours) {
        (Value::Num(a), Value::Num(b)) => (a - b).abs() <= a.abs().max(b.abs()).max(1.0) * 1e-9,
        (Value::Err(_), Value::Err(_)) => true,
        (a, b) if blank(a) => blank(b) || *b == Value::Num(0.0),
        (a, b) => a == b,
    }
}

fn build(
    tabs: Vec<(u32, String, RawTab)>,
    looks: &[Look],
    from_1904: bool,
    mut lost: Lost,
) -> Import {
    // A file saved without results has nothing to keep or compare with.
    let mut formulas = tabs
        .iter()
        .flat_map(|(_, _, t)| &t.cells)
        .filter(|c| c.formula.is_some());
    let has_results = formulas.any(|c| c.value.is_some());
    let mut last: Vec<Values> = Vec::new();
    let mut unsaved: HashSet<(usize, Pos)> = HashSet::new();
    let mut spilled = 0;
    let mut cells = 0;
    let mut made = Vec::new();
    for (id, name, raw) in tabs {
        let mut sheet = Sheet::default();
        let mut shown = Values::new();
        sheet.header = raw.header;
        for cell in raw.cells {
            let look = looks.get(cell.look).copied().unwrap_or_default();
            let mut style = look.style;
            let mut value = cell.value;
            if from_1904
                && style.format == Format::Date
                && let Some(Value::Num(n)) = &mut value
            {
                *n += 1462.0;
            }
            let is_formula = cell.formula.is_some();
            if value.is_none() {
                unsaved.insert((last.len(), cell.pos));
            }
            let theirs = value.clone().unwrap_or(Value::Empty);
            let input = match cell.formula {
                Some(f) => f,
                None => literal(&theirs, style),
            };
            if input.is_empty() {
                // Files style far more empty cells than anyone colours.
                style = Style {
                    fill: style.fill,
                    ..Style::default()
                };
            } else {
                cells += 1;
                match look.odd.filter(|_| matches!(theirs, Value::Num(_))) {
                    Some(Odd::Currency) => {
                        let (one, many) = ("amount’s currency symbol", "amounts’ currency symbols");
                        lost.add(one, many, 1);
                    }
                    Some(Odd::Time) => {
                        lost.add("time, now a number", "times, now numbers", 1);
                    }
                    None => {}
                }
            }
            if is_formula && style.format == Format::Text {
                // It ran there, so it runs here.
                style.format = Format::Auto;
            }
            let part = cell.spilled && !input.is_empty();
            let kept = part.then(|| Kept {
                why: Why::Spilled,
                // The one value a cell can only hold as a formula.
                last: match &theirs {
                    Value::Err(e) => e.text().into(),
                    _ => String::new(),
                },
            });
            spilled += usize::from(part);
            sheet.put(
                cell.pos,
                Cell {
                    input: input.into(),
                    style,
                    kept,
                },
            );
            shown.insert(
                cell.pos,
                Computed {
                    value: theirs,
                    format: style.format,
                },
            );
        }
        let (used, _) = sheet.used();
        // Widths are in digits of a small type, and cells here are set a little larger.
        const DIGIT: f32 = 8.25;
        if let Some(w) = raw.usual_width.filter(|w| *w > 13.0) {
            (0..used).for_each(|c| sheet.set_width(c, w * DIGIT));
        }
        for (a, b, w) in raw.widths {
            (a.max(1) - 1..b.min(used)).for_each(|c| sheet.set_width(c, w * DIGIT));
        }
        last.push(shown);
        made.push((id, name, sheet));
    }
    let mut book = Book::new(made);
    let mut flags: Vec<Flag> = Vec::new();
    let mut keep: Vec<(u32, Pos, Kept)> = Vec::new();
    let mut flag = |name: String, kind: Kind, at: (u32, Pos)| match flags
        .iter_mut()
        .find(|f| f.name == name && f.kind == kind)
    {
        Some(f) => f.cells.push(at),
        None => flags.push(Flag {
            name,
            kind,
            cells: vec![at],
        }),
    };
    let kept = |why: Why, v: &Value| {
        let last = match v {
            Value::Err(e) => e.text().into(),
            v => typed(v),
        };
        Kept { why, last }
    };
    for (i, tab) in book.tabs().iter().enumerate() {
        for (p, cell) in tab.sheet.cells().iter().filter(|(_, c)| c.is_formula()) {
            if !has_gap(&cell.input) {
                continue;
            }
            for name in gaps(&cell.input) {
                flag(name, Kind::Unbuilt, (tab.id, *p));
            }
            if has_results {
                keep.push((tab.id, *p, kept(Why::Missing, &last[i][p].value)));
            }
        }
    }
    if has_results {
        let theirs: Vec<Values> = last.clone();
        for (i, p, ours) in recheck(&book, last, crate::app::now_serial()) {
            let there = &theirs[i][&p].value;
            // What made the file may not have had a function that is built here.
            let unknown = *there == Value::Err(ErrorKind::Name);
            if agree(there, &ours) || unknown || unsaved.contains(&(i, p)) {
                continue;
            }
            let id = book.tabs()[i].id;
            let names = parse::calls(book.tabs()[i].sheet.input(p));
            let (kind, why) = match ours {
                Value::Err(_) if names.is_empty() => (Kind::Unbuilt, Why::Missing),
                Value::Err(_) => (Kind::Fails, Why::Missing),
                _ => (Kind::Differs, Why::Differs),
            };
            // Without a function, all that fails is a range where one value goes, like `=A1:A9`.
            let plain = match kind {
                Kind::Unbuilt => "Ranges that fill several cells",
                _ => "Arithmetic",
            };
            let name = names.into_iter().next().unwrap_or(plain.into());
            flag(name, kind, (id, p));
            keep.push((id, p, kept(why, there)));
        }
    }
    for (id, p, kept) in keep {
        if let Some(sheet) = book.sheet_mut(id) {
            sheet.keep(p, kept);
        }
    }
    flags.sort_by_key(|f| std::cmp::Reverse(f.cells.len()));
    fit_numbers(&mut book);
    let report = Report {
        tabs: book.tabs().len(),
        cells,
        flags,
        spilled,
        lost: lost.list(),
    };
    Import { book, report }
}

/// Widens columns whose numbers would otherwise show as `###`.
fn fit_numbers(book: &mut Book) {
    let mut calc = Calc::default();
    calc.run(book, crate::app::now_serial());
    let mut wider: Vec<(u32, u32, f32)> = Vec::new();
    for (i, tab) in book.tabs().iter().enumerate() {
        let mut need: BTreeMap<u32, f32> = BTreeMap::new();
        for (p, c) in calc.tab(i).values() {
            if let Value::Num(_) = c.value {
                let bold = tab.sheet.style(*p).bold;
                let w = text_width(&calc.tab(i).display(&tab.sheet, *p), bold);
                let most = need.entry(p.col).or_default();
                *most = most.max(w + 2.0 * crate::grid::PAD);
            }
        }
        let short = need.into_iter().filter(|(c, w)| *w > tab.sheet.width(*c));
        wider.extend(short.map(|(c, w)| (tab.id, c, w)));
    }
    for (id, col, w) in wider {
        if let Some(sheet) = book.sheet_mut(id) {
            sheet.set_width(col, w.ceil());
        }
    }
}

#[cfg(test)]
#[path = "xlsx_tests.rs"]
pub mod tests;
