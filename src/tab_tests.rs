//! Tabs as a person uses them: real keys and pointer events against a window with no screen.

use rune::prefs::Prefs;
use rune::{Key, Mods};

use super::{Window, pos};
use crate::store::{self, Doc};

const SHIFT_CMD: Mods = Mods {
    shift: true,
    ..Mods::CMD
};

fn names(w: &Window) -> Vec<String> {
    let tabs = w.rt.state.doc().book.tabs();
    tabs.iter().map(|t| t.name.to_string()).collect()
}

fn on_screen(w: &Window) -> String {
    let doc = w.rt.state.doc();
    doc.book.get(doc.tab).unwrap().name.to_string()
}

fn key_of(w: &Window, name: &str) -> String {
    let id = w.rt.state.doc().book.named(name).unwrap().id;
    format!("tab-{id}")
}

fn click_tab(w: &mut Window, name: &str) {
    let key = key_of(w, name);
    w.click(&key);
    w.frames(40);
}

/// Chooses a command from the menu bar.
fn run(w: &mut Window, command: &str) {
    w.rt.update(|app, tx| {
        app.command(command, tx);
    });
    w.frames(2);
}

/// Types over a tab's name, as a double click lets you.
fn rename(w: &mut Window, from: &str, to: &str) {
    let (x, y) = w.rt.find(&key_of(w, from)).unwrap();
    for _ in 0..2 {
        w.rt.pointer_move(x, y);
        w.rt.pointer_down(x, y);
        w.rt.pointer_up(x, y);
        w.frames(2);
    }
    assert!(w.rt.state.naming.is_some());
    w.keys(to);
    w.keys("\n");
    w.frames(40);
}

/// A table whose first tab is Jan and second, on screen, is Feb.
fn two() -> Window {
    let mut w = Window::blank();
    rename(&mut w, "Sheet1", "Jan");
    w.click("new-tab");
    rename(&mut w, "Sheet2", "Feb");
    w
}

#[test]
fn tabs_keep_their_own_cells_and_place() {
    let mut w = Window::blank();
    w.keys("one\n");
    w.cmd('t');
    assert_eq!((names(&w).len(), on_screen(&w)), (2, "Sheet2".into()));
    assert_eq!((w.input("A1"), w.selected().as_str()), ("", "A1"));
    w.click_cell("C3");
    w.keys("two");
    // Choosing another tab finishes the entry, as choosing another cell does.
    click_tab(&mut w, "Sheet1");
    assert_eq!((w.input("A1"), w.selected().as_str()), ("one", "A2"));
    w.press(Key::Command(']'), SHIFT_CMD);
    assert_eq!((w.input("C3"), on_screen(&w)), ("two", "Sheet2".into()));
    w.press(Key::Command('}'), SHIFT_CMD);
    assert_eq!(on_screen(&w), "Sheet1");
    w.press(Key::Command('['), SHIFT_CMD);
    assert_eq!(on_screen(&w), "Sheet2");
}

#[test]
fn a_formula_can_take_a_cell_from_another_tab() {
    let mut w = two();
    click_tab(&mut w, "Jan");
    w.keys("5\n7\n");
    click_tab(&mut w, "Feb");
    w.keys("=sum(");
    click_tab(&mut w, "Jan");
    // The formula is still being written, though its cell is out of sight.
    assert_eq!(w.rt.state.input.text, "=sum(");
    w.drag(w.at("A1"), w.at("A2"));
    assert_eq!(w.rt.state.input.text, "=sum(Jan!A1:A2");
    w.keys(")\n");
    // Finishing goes back to where it began.
    assert_eq!(on_screen(&w), "Feb");
    assert_eq!(
        (w.input("A1"), w.shown("A1").as_str()),
        ("=SUM(Jan!A1:A2)", "12")
    );
    // A change over there shows here.
    click_tab(&mut w, "Jan");
    w.click_cell("A1");
    w.keys("10\n");
    click_tab(&mut w, "Feb");
    assert_eq!(w.shown("A1"), "17");
}

#[test]
fn escape_drops_a_formula_reaching_into_another_tab() {
    let mut w = two();
    w.keys("=");
    click_tab(&mut w, "Jan");
    w.click_cell("B2");
    assert_eq!(w.rt.state.input.text, "=Jan!B2");
    w.press(Key::Escape, Mods::NONE);
    assert_eq!((on_screen(&w), w.input("A1")), ("Feb".into(), ""));
    assert!(w.rt.state.editing.is_none());
}

#[test]
fn renaming_a_tab_follows_through_formulas_and_undoes() {
    let mut w = two();
    w.keys("=Jan!A1+1\n");
    rename(&mut w, "Jan", "Jan 2027");
    click_tab(&mut w, "Feb");
    assert_eq!(w.input("A1"), "='Jan 2027'!A1+1");
    // A name already taken, or nothing at all, leaves the old one.
    rename(&mut w, "Feb", "JAN 2027");
    assert_eq!(names(&w), ["Jan 2027", "Feb"]);
    w.cmd('z');
    assert_eq!(names(&w), ["Jan", "Feb"]);
    click_tab(&mut w, "Feb");
    assert_eq!(w.input("A1"), "=Jan!A1+1");
}

#[test]
fn deleting_a_tab_can_be_undone_and_the_last_one_stays() {
    let mut w = two();
    w.keys("=Jan!A1\n");
    click_tab(&mut w, "Jan");
    w.keys("9\n");
    run(&mut w, "tab-delete");
    assert_eq!(
        (names(&w), on_screen(&w)),
        (vec!["Feb".into()], "Feb".into())
    );
    assert_eq!(w.shown("A1"), "#REF!");
    run(&mut w, "tab-delete");
    assert_eq!(names(&w), ["Feb"]);
    w.cmd('z');
    assert_eq!(
        (names(&w), on_screen(&w)),
        (vec!["Jan".into(), "Feb".into()], "Jan".into())
    );
    click_tab(&mut w, "Feb");
    assert_eq!((w.input("A1"), w.shown("A1").as_str()), ("=Jan!A1", "9"));
    w.press(Key::Command('z'), SHIFT_CMD);
    assert_eq!(names(&w), ["Feb"]);
}

#[test]
fn undo_shows_the_tab_it_changes() {
    let mut w = two();
    click_tab(&mut w, "Jan");
    w.keys("x\n");
    click_tab(&mut w, "Feb");
    w.cmd('z');
    assert_eq!((on_screen(&w), w.input("A1")), ("Jan".into(), ""));
}

#[test]
fn dragging_a_tab_moves_it() {
    let mut w = two();
    w.click("new-tab");
    let from = w.rt.find(&key_of(&w, "Jan")).unwrap();
    let to = w.rt.find(&key_of(&w, "Sheet3")).unwrap();
    w.drag(from, (to.0 + 20.0, to.1));
    assert_eq!(names(&w), ["Feb", "Sheet3", "Jan"]);
    assert!(w.rt.state.tab_drag.is_none());
    w.cmd('z');
    assert_eq!(names(&w), ["Jan", "Feb", "Sheet3"]);
}

#[test]
fn a_cut_carried_to_another_tab_still_reads_its_old_one() {
    let mut w = two();
    click_tab(&mut w, "Jan");
    w.keys("3\t=A1*2\n");
    w.click_cell("B1");
    w.cmd('x');
    click_tab(&mut w, "Feb");
    w.click_cell("C2");
    w.cmd('v');
    w.frames(2);
    assert_eq!((w.input("C2"), w.shown("C2").as_str()), ("=Jan!A1*2", "6"));
    click_tab(&mut w, "Jan");
    assert_eq!(w.input("B1"), "");
    // One step takes back both ends.
    w.cmd('z');
    let book = &w.rt.state.doc().book;
    assert_eq!(book.named("Jan").unwrap().sheet.input(pos("B1")), "=A1*2");
    assert_eq!(book.named("Feb").unwrap().sheet.input(pos("C2")), "");
}

#[test]
fn a_duplicate_reads_as_its_own_tab() {
    let mut w = Window::blank();
    w.keys("2\t=A1*3\n");
    run(&mut w, "tab-duplicate");
    w.frames(2);
    assert_eq!(names(&w).len(), 2);
    w.click_cell("A1");
    w.keys("5\n");
    assert_eq!(w.shown("B1"), "15");
    click_tab(&mut w, "Sheet1");
    assert_eq!(w.shown("B1"), "6");
}

#[test]
fn tabs_are_saved_with_the_table() {
    let mut w = two();
    w.keys("=Jan!B2\n");
    let mut prefs = Prefs::memory();
    let doc = w.rt.state.doc();
    store::save(&mut prefs, doc);
    store::save_ids(&mut prefs, std::slice::from_ref(doc));
    let back: Vec<Doc> = store::load(&prefs).unwrap();
    assert!(back[0].book == doc.book);
    assert_eq!(back[0].book.tabs()[1].sheet.input(pos("A1")), "=Jan!B2");
}

#[test]
fn the_menu_bar_shortcuts_are_ones_the_mac_can_show() {
    for keys in ["cmd+t", "cmd+shift+]", "cmd+shift+["] {
        assert!(keys.parse::<rune::Shortcut>().is_ok(), "{keys}");
    }
}

#[cfg(unix)]
#[test]
fn an_agent_works_with_tabs_by_name() {
    use serde_json::json;
    let mut w = Window::blank();
    let made = w
        .agent(
            "create_table",
            json!({"title": "Year", "tab": "Jan", "rows": [[4], [6]]}),
        )
        .unwrap();
    let id = made["id"].clone();
    let sum = w
        .agent(
            "add_tab",
            json!({"table": id, "name": "Total", "rows": [["=SUM(Jan!A1:A2)"]]}),
        )
        .unwrap();
    assert_eq!(
        (&sum["tab"], &sum["results"]["A1"]),
        (&json!("Total"), &json!("10"))
    );
    w.agent(
        "update_tab",
        json!({"table": id, "tab": "Total", "name": "Sum", "position": 1}),
    )
    .unwrap();
    let list = w.agent("list_tables", json!({})).unwrap();
    assert!(list.to_string().contains(r#""Sum""#), "{list}");
    // An error it causes in another tab is reported too.
    let broken = w
        .agent(
            "write_cells",
            json!({"table": id, "tab": "jan", "start": "A1", "rows": [["=1/0"]]}),
        )
        .unwrap();
    assert!(broken["errors"].get("A1").is_some() && broken["errors"].get("Sum!A1").is_some());
    let none = w
        .agent("read_table", json!({"table": id, "tab": "Mar"}))
        .unwrap_err();
    assert!(none.contains("Jan"), "{none}");
    let gone = w
        .agent("delete_tab", json!({"table": id, "tab": "Jan"}))
        .unwrap();
    assert!(gone.to_string().contains("#REF!"), "{gone}");
    assert!(
        w.agent("delete_tab", json!({"table": id, "tab": "Sum"}))
            .is_err()
    );
}

#[cfg(unix)]
#[test]
fn every_tool_an_agent_has_can_reach_a_later_tab() {
    use serde_json::json;
    let mut w = Window::blank();
    let id = w.rt.state.doc().id.clone();
    let mut call = |tool: &str, mut args: serde_json::Value| {
        args["table"] = json!(id);
        w.agent(tool, args)
            .unwrap_or_else(|e| panic!("{tool}: {e}"))
    };
    call("write_cells", json!({"start": "A1", "rows": [["first"]]}));
    call(
        "add_tab",
        json!({"name": "Q1 plan", "header": true, "rows": [["Item", "Cost"], ["Tea", 3], ["Jam", 1]]}),
    );
    let tab = "q1 PLAN";
    call(
        "format_cells",
        json!({"tab": tab, "range": "B2:B3", "format": "Currency"}),
    );
    call("update_table", json!({"tab": tab, "widths": {"A": 200}}));
    call("sort_rows", json!({"tab": tab, "column": "B"}));
    call("insert_rows_or_columns", json!({"tab": tab, "at": "2"}));
    call("delete_rows_or_columns", json!({"tab": tab, "at": "2"}));
    call(
        "write_cells",
        json!({"tab": tab, "start": "B4", "rows": [["=SUM(B2:B3)"]]}),
    );
    let read = call("read_table", json!({"tab": tab, "styles": true}));
    assert_eq!(read["tab"], "Q1 plan");
    assert_eq!(
        read["rows"],
        json!([
            ["Item", "Cost"],
            ["Jam", "$1.00"],
            ["Tea", "$3.00"],
            ["", "$4.00"]
        ])
    );
    // A copy keeps the looks and reads its own cells.
    let copy = call("duplicate_tab", json!({"tab": tab, "name": "Q2 plan"}));
    assert_eq!(copy["tab"], "Q2 plan");
    call(
        "write_cells",
        json!({"tab": "Q2 plan", "start": "B2", "rows": [[10]]}),
    );
    let read = call("read_table", json!({"tab": "Q2 plan", "range": "B2:B4"}));
    assert_eq!(read["rows"], json!([["$10.00"], ["$3.00"], ["$13.00"]]));
    // The first tab, which every call but one named another, is as it was.
    assert_eq!(call("read_table", json!({}))["rows"], json!([["first"]]));
    call("open_table", json!({"tab": "Q2 plan"}));

    assert_eq!(on_screen(&w), "Q2 plan");
    assert_eq!(w.rt.state.sheet().width(0), 200.0);
    // A name in use makes nothing, and leaves nothing to undo.
    let steps = w.rt.state.doc().undo.len();
    for (tool, name) in [("duplicate_tab", "Q2 plan"), ("update_tab", "Q2 plan")] {
        let args = json!({"table": id, "tab": "Sheet1", "name": name});
        assert!(w.agent(tool, args).is_err());
    }
    assert!(
        w.agent("add_tab", json!({"table": id, "name": "Q2 PLAN"}))
            .is_err()
    );
    assert_eq!(names(&w), ["Sheet1", "Q1 plan", "Q2 plan"]);
    assert_eq!(w.rt.state.doc().undo.len(), steps);
}
