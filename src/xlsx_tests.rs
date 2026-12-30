//! Importing spreadsheets, from files made here as Google Sheets writes them.

use std::io::{Cursor, Write};

use zip::write::SimpleFileOptions;

use super::*;

const NS: &str = r#"xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#;

/// Cell styles by number: plain, dollars, a date, a percentage, bold on yellow, text, euros.
const STYLES: &str = r##"<numFmts><numFmt numFmtId="164" formatCode="&quot;$&quot;#,##0.00"/>
<numFmt numFmtId="165" formatCode="[$€]#,##0"/></numFmts>
<fonts><font/><font><b/><color rgb="FFFF0000"/></font></fonts>
<fills><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="lightGray"/></fill>
<fill><patternFill patternType="solid"><fgColor rgb="FFFFFF00"/></patternFill></fill></fills>
<cellXfs><xf numFmtId="0" fontId="0" fillId="0"/><xf numFmtId="164" fontId="0" fillId="0"/>
<xf numFmtId="14" fontId="0" fillId="0"/><xf numFmtId="10" fontId="0" fillId="0"/>
<xf numFmtId="0" fontId="1" fillId="2"><alignment horizontal="center"/></xf>
<xf numFmtId="49" fontId="0" fillId="0"/><xf numFmtId="165" fontId="0" fillId="0"/></cellXfs>"##;

/// A file with a tab for each name and its cells, and anything after them.
pub fn file(tabs: &[(&str, &str, &str)], names: &str) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let mut put = |path: &str, text: String| {
        zip.start_file(path, SimpleFileOptions::default()).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    };
    let (mut sheets, mut rels) = (String::new(), String::new());
    for (i, (name, rows, after)) in tabs.iter().enumerate() {
        sheets += &format!(r#"<sheet name="{name}" sheetId="{i}" r:id="r{i}"/>"#);
        rels += &format!(
            r#"<Relationship Id="r{i}" Type="x/worksheet" Target="worksheets/sheet{i}.xml"/>"#
        );
        let view =
            r#"<sheetViews><sheetView><pane ySplit="1" state="frozen"/></sheetView></sheetViews>"#;
        put(
            &format!("xl/worksheets/sheet{i}.xml"),
            format!("<worksheet {NS}>{view}<sheetData>{rows}</sheetData>{after}</worksheet>"),
        );
    }
    let names = format!("<definedNames>{names}</definedNames>");
    put(
        "xl/workbook.xml",
        format!("<workbook {NS}><sheets>{sheets}</sheets>{names}</workbook>"),
    );
    put(
        "xl/_rels/workbook.xml.rels",
        format!("<Relationships>{rels}</Relationships>"),
    );
    put(
        "xl/styles.xml",
        format!("<styleSheet {NS}>{STYLES}</styleSheet>"),
    );
    put(
        "xl/sharedStrings.xml",
        format!(
            "<sst {NS}><si><t>Item</t></si><si><r><t>Ri</t></r><r><t>ch</t></r></si><si><t>007</t></si></sst>"
        ),
    );
    zip.finish().unwrap().into_inner()
}

/// How Google writes a formula Excel lacks, with its last value.
fn wrapped(formula: &str, last: &str) -> String {
    let formula = formula.replace('"', "\"\"");
    let f = format!(r#"IFERROR(__xludf.DUMMYFUNCTION("{formula}"),{last})"#);
    f.replace('&', "&amp;").replace('<', "&lt;")
}

fn pos(name: &str) -> Pos {
    at(name).unwrap()
}

fn shown(book: &Book, tab: usize, name: &str) -> String {
    let mut calc = Calc::default();
    calc.run(book, crate::app::now_serial());
    calc.tab(tab).display(&book.tabs()[tab].sheet, pos(name))
}

fn names(r: &Report) -> Vec<(&str, Kind, usize)> {
    r.flags
        .iter()
        .map(|f| (f.name.as_str(), f.kind, f.cells.len()))
        .collect()
}

#[test]
fn cells_come_across_with_their_looks() {
    let rows = r#"<row r="1"><c r="A1" s="4" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c></row>
        <row r="2"><c r="A2" t="s"><v>2</v></c><c r="B2" s="1"><v>1234.5</v></c>
        <c r="C2" s="2"><v>46022</v></c><c r="D2" s="3"><v>0.125</v></c>
        <c r="E2" t="b"><v>1</v></c><c r="F2" t="e"><v>#N/A</v></c><c r="G2" s="5" t="str"><v>=x</v></c>
        <c r="Z2" s="1"/></row>"#;
    let got = read(&file(&[("Plan &amp; more", rows, "")], "")).unwrap();
    let tab = &got.book.tabs()[0];
    let sheet = &tab.sheet;
    assert_eq!(&*tab.name, "Plan & more");
    assert!(sheet.header);
    let look = sheet.style(pos("A1"));
    assert_eq!(
        (
            look.bold,
            look.align,
            look.color,
            look.fill.unwrap().place()
        ),
        (true, Some(HAlign::Center), Some(Tint::Red), Some((3, 2)))
    );
    assert_eq!(sheet.input(pos("B1")), "Rich");
    // Text that looks like a number stays text.
    assert_eq!(
        (sheet.input(pos("A2")), shown(&got.book, 0, "A2").as_str()),
        ("'007", "007")
    );
    assert_eq!(shown(&got.book, 0, "B2"), "$1,234.50");
    assert_eq!(
        (sheet.input(pos("C2")), sheet.input(pos("D2"))),
        ("Dec 31, 2025", "12.5%")
    );
    assert_eq!(
        (shown(&got.book, 0, "E2"), shown(&got.book, 0, "F2")),
        ("TRUE".into(), "#N/A".into())
    );
    assert_eq!(shown(&got.book, 0, "G2"), "=x");
    // Empty cells with a number format aren't kept.
    assert_eq!(sheet.used().0, 7);
    assert_eq!(
        (
            got.report.cells,
            got.report.flags.len(),
            got.report.lost.len()
        ),
        (9, 0, 0)
    );
}

#[test]
fn formulas_run_and_ones_that_cannot_keep_their_last_value() {
    let query = wrapped("QUERY(Jan!A2:B, \"select A where B > 4\")", "\"Rent\"");
    let jan = r#"<row r="2"><c r="B2" s="1"><v>5</v></c></row><row r="3"><c r="B3" s="1"><v>7</v></c></row>
        <row r="4"><c r="B4"><f>_xlfn.XLOOKUP(7,B2:B3,B2:B3)</f><v>7</v></c></row>"#;
    let sum = format!(
        r#"<row r="1"><c r="A1"><f>SUM(Jan!B2:B3)</f><v>12</v></c><c r="B1" t="str"><f>{query}</f><v>Rent</v></c>
        <c r="C1" t="str"><f>B1&amp;"!"</f><v>Rent!</v></c></row>
        <row r="2"><c r="B2" t="str"><f>{part}</f><v>Food</v></c>
        <c r="C2"><f>TODAY()</f><v>1</v></c><c r="D2"><f>SUM(Spend)*2</f><v>24</v></c></row>"#,
        part = wrapped("\"COMPUTED_VALUE\"", "\"Food\""),
    );
    let name = r#"<definedName name="Spend">Jan!$B$2:$B$3</definedName>"#;
    let mut got = read(&file(&[("Jan", jan, ""), ("Sum", &sum, "")], name)).unwrap();
    assert_eq!(names(&got.report), [("QUERY", Kind::Unbuilt, 1)]);
    assert_eq!((got.report.tabs, got.report.spilled), (2, 1));
    let sheet = &got.book.tabs()[1].sheet;
    assert_eq!(
        sheet.input(pos("B1")),
        "=QUERY(Jan!A2:B, \"select A where B > 4\")"
    );
    assert_eq!(
        got.book.tabs()[0].sheet.input(pos("B4")),
        "=XLOOKUP(7,B2:B3,B2:B3)"
    );
    assert_eq!(sheet.input(pos("D2")), "=SUM(Jan!$B$2:$B$3)*2");
    assert_eq!(
        (shown(&got.book, 1, "A1"), shown(&got.book, 1, "B1")),
        ("$12.00".into(), "Rent".into())
    );
    // What reads a frozen cell still works.
    assert_eq!(
        (shown(&got.book, 1, "C1"), shown(&got.book, 1, "B2")),
        ("Rent!".into(), "Food".into())
    );

    // Typing over one thaws it, and so does copying it elsewhere by filling.
    let sheet = got.book.sheet_mut(2).unwrap();
    sheet.enter(pos("B1"), "=1+1");
    assert!(sheet.cell(pos("B1")).unwrap().kept.is_none());
    assert_eq!(shown(&got.book, 1, "C1"), "2!");
}

#[test]
fn an_answer_that_differs_is_flagged_where_it_starts() {
    // B1 is what Google says, not what ROUND comes to here. C1 only reads it.
    let rows = r#"<row r="1"><c r="A1"><v>2</v></c><c r="B1"><f>ROUND(A1,0)</f><v>9</v></c><c r="C1"><f>B1*2</f><v>18</v></c>
        <c r="D1"><f>SUMPRODUCT((A1:A2&gt;1)*A1:A2)</f><v>5</v></c><c r="E1"><f>A9</f></c><c r="F1"><f>A1:A3</f><v>2</v></c></row>
        <row r="2"><c r="A2"><v>3</v></c><c r="B2"><f t="shared" ref="B2:B3" si="0">A2*2</f><v>6</v></c></row>
        <row r="3"><c r="A3"><v>4</v></c><c r="B3"><f t="shared" si="0"/><v>8</v></c></row>"#;
    let got = read(&file(&[("S", rows, "")], "")).unwrap();
    assert_eq!(
        names(&got.report),
        [
            ("ROUND", Kind::Differs, 1),
            ("SUMPRODUCT", Kind::Fails, 1),
            ("Ranges that fill several cells", Kind::Unbuilt, 1)
        ]
    );
    for (cell, value) in [("B1", "9"), ("C1", "18"), ("D1", "5"), ("B3", "8")] {
        assert_eq!(shown(&got.book, 0, cell), value, "{cell}");
    }
    assert_eq!(got.book.tabs()[0].sheet.input(pos("B3")), "=A3*2");
}

#[test]
fn errors_that_came_with_the_file_are_not_flagged() {
    // Google writes an error as text. What wrote C1 had no DAYS, and there is one here.
    let rows = r#"<row r="1"><c r="A1" t="str"><v>x</v></c><c r="B1" t="str"><f>A1-1</f><v>#VALUE!</v></c>
        <c r="C1" t="e"><f>DAYS(9,2)</f><v>#NAME?</v></c><c r="D1" t="str"><v>#REF!</v></c><c r="E1" t="e"><v>#N/A</v></c><c r="F1"><f>E1</f></c></row>
        <row r="2"><c r="A2"><f t="array" ref="A2:B2">SEQUENCE(1,2)</f><v>1</v></c><c r="B2" t="e"><v>#N/A</v></c></row>"#;
    let got = read(&file(&[("S", rows, "")], "")).unwrap();
    assert_eq!(names(&got.report), [("SEQUENCE", Kind::Unbuilt, 1)]);
    for (cell, value) in [
        ("B1", "#VALUE!"),
        ("C1", "7"),
        ("D1", "#REF!"),
        ("E1", "#N/A"),
        ("F1", "#N/A"),
        ("B2", "#N/A"),
    ] {
        assert_eq!(shown(&got.book, 0, cell), value, "{cell}");
    }
}

#[test]
fn a_tables_columns_are_not_named_ranges() {
    let names = HashMap::from([("QTY".into(), "Data!$D$2:$D$9".into())]);
    assert_eq!(
        clean("=SUM(Sales[Qty],Qty)", &names),
        "=SUM(Sales[Qty],Data!$D$2:$D$9)"
    );
    assert_eq!(
        clean("=Sales[[#This Row],[Qty]]*Qty", &names),
        "=Sales[[#This Row],[Qty]]*Data!$D$2:$D$9"
    );
}

#[test]
fn what_is_left_out_is_counted() {
    let rows = r#"<row r="1" hidden="1"><c r="A1" s="6"><v>5</v></c></row>"#;
    let after = r#"<mergeCells><mergeCell ref="A1:B1"/><mergeCell ref="A2:B2"/></mergeCells><conditionalFormatting/>"#;
    let got = read(&file(&[("S", rows, after)], "")).unwrap();
    assert_eq!(
        got.report.lost,
        [
            "1 amount’s currency symbol",
            "1 conditional format",
            "2 merged cells",
            "1 hidden row or column, now showing"
        ]
    );
}

#[test]
fn a_file_that_is_not_a_spreadsheet_says_so() {
    assert!(read(b"nope").is_err());
    assert!(read(b"PK\x03\x04junk").is_err());
    let mut cut = file(&[("S", "", "")], "");
    cut.truncate(cut.len() / 2);
    assert!(read(&cut).is_err());
}

#[test]
fn number_formats_are_recognized() {
    for (code, want) in [
        ("General", (Format::Auto, None, None)),
        ("0.00", (Format::Auto, Some(2), None)),
        ("#,##0", (Format::Number, Some(0), None)),
        (
            r#"_("$"* #,##0.00_);_("$"* \(#,##0.00\)"#,
            (Format::Currency, None, None),
        ),
        ("[$$-409]#,##0", (Format::Currency, Some(0), None)),
        (
            "[$£-809]#,##0.00",
            (Format::Number, Some(2), Some(Odd::Currency)),
        ),
        ("0.0%", (Format::Percent, Some(1), None)),
        ("yyyy\\-mm\\-dd h:mm", (Format::Date, None, None)),
        ("[h]:mm:ss", (Format::Auto, None, Some(Odd::Time))),
        ("[Red]0;[Blue]-0", (Format::Auto, Some(0), None)),
        ("@", (Format::Text, None, None)),
    ] {
        assert_eq!(format_of(code), want, "{code}");
    }
}

#[test]
fn colors_find_their_nearest() {
    let fill = |c| nearest_fill(Color::srgb(c)).map(|t| t.name());
    assert_eq!(fill(0xFFFFFF), None);
    assert_eq!(fill(0xF3F3F3).as_deref(), Some("Pale Gray"));
    assert_eq!(fill(0xD9EAD3).as_deref(), Some("Green"));
    assert_eq!(fill(0x0B5394).as_deref(), Some("Deep Blue"));
    let ink = |c| nearest_ink(Color::srgb(c));
    assert_eq!((ink(0x000000), ink(0xFFFFFF)), (None, None));
    assert_eq!(
        (ink(0x1155CC), ink(0x38761D)),
        (Some(Tint::Blue), Some(Tint::Green))
    );
}

/// The spreadsheet the docs and the UI tests import. Set `SAMPLE` to a path to write it there.
pub fn sample() -> Vec<u8> {
    let head = r#"<row r="1"><c r="A1" s="4" t="inlineStr"><is><t>Item</t></is></c><c r="B1" s="4" t="inlineStr"><is><t>Cost</t></is></c></row>"#;
    let month = |a: u32, b: u32| {
        format!(
            r#"{head}<row r="2"><c r="A2" t="str"><v>Rent</v></c><c r="B2" s="1"><v>{a}</v></c></row>
            <row r="3"><c r="A3" t="str"><v>Food</v></c><c r="B3" s="1"><v>{b}</v></c></row>
            <row r="4"><c r="A4" t="str"><v>Total</v></c><c r="B4" s="1"><f>SUM(B2:B3)</f><v>{}</v></c></row>"#,
            a + b
        )
    };
    let all = format!(
        r#"{head}<row r="2"><c r="A2" t="str"><v>January</v></c><c r="B2" s="1"><f>Jan!B4</f><v>1300</v></c></row>
        <row r="3"><c r="A3" t="str"><v>February</v></c><c r="B3" s="1"><f>Feb!B4</f><v>1450</v></c></row>
        <row r="4"><c r="A4" t="str"><v>Both</v></c><c r="B4" s="1"><f>SUM(B2:B3)</f><v>2750</v></c></row>
        <row r="6"><c r="A6" t="str"><v>Biggest</v></c><c r="B6" t="str"><f>{}</f><v>Rent</v></c><c r="C6" s="1"><f>{part}</f><v>1000</v></c></row>
        <row r="7"><c r="A7" t="str"><v>In euros</v></c><c r="B7" s="6"><f>{}</f><v>2530</v></c></row>
        <row r="8"><c r="A8" t="str"><v>Doubled</v></c><c r="B8" s="6"><f>B7*2</f><v>5060</v></c></row>"#,
        wrapped(
            "QUERY(Jan!A2:B, \"select A, B order by B desc limit 1\")",
            "\"Rent\""
        ),
        wrapped("B4*GOOGLEFINANCE(\"CURRENCY:USDEUR\")", "2530"),
        part = wrapped("\"COMPUTED_VALUE\"", "1000"),
    );
    let after = r#"<conditionalFormatting/>"#;
    file(
        &[
            ("Summary", &all, after),
            ("Jan", &month(1000, 300), ""),
            ("Feb", &month(1000, 450), ""),
        ],
        "",
    )
}

#[test]
fn the_sample_imports() {
    let bytes = sample();
    if let Ok(path) = std::env::var("SAMPLE") {
        std::fs::write(path, &bytes).unwrap();
    }
    let got = read(&bytes).unwrap();
    assert_eq!(
        names(&got.report),
        [
            ("QUERY", Kind::Unbuilt, 1),
            ("GOOGLEFINANCE", Kind::Unbuilt, 1)
        ]
    );
    assert_eq!(
        (shown(&got.book, 0, "B4"), shown(&got.book, 0, "B8")),
        ("$2,750.00".into(), "5,060".into())
    );
}

/// Prints how every file in the folder `FILES` names imports.
#[test]
#[ignore = "for trying real files"]
fn real_files() {
    let mut files: Vec<_> = std::fs::read_dir(std::env::var("FILES").unwrap())
        .unwrap()
        .map(|f| f.unwrap().path())
        .collect();
    files.sort();
    for path in files
        .iter()
        .filter(|p| p.extension().is_some_and(|e| e == "xlsx"))
    {
        let bytes = std::fs::read(path).unwrap();
        let start = std::time::Instant::now();
        let got = read(&bytes);
        let name = path.file_name().unwrap().to_string_lossy();
        match got {
            Err(why) => println!("{name}: {why}"),
            Ok(Import { book, report: r }) => {
                println!(
                    "{name}: {} tabs, {} cells, {} spilled, {:?}",
                    r.tabs,
                    r.cells,
                    r.spilled,
                    start.elapsed()
                );
                println!("    lost: {}", r.lost.join(", "));
                for f in &r.flags {
                    let (tab, p) = f.cells[0];
                    let cell = book.get(tab).unwrap().sheet.cell(p).unwrap();
                    let kept = cell.kept.as_ref().map(|k| k.last.as_str());
                    let input: String = cell.input.chars().take(110).collect();
                    println!(
                        "    {} x{}  {p} {input}  -> {kept:?}",
                        f.label(),
                        f.cells.len()
                    );
                }
            }
        }
    }
}
