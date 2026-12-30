//! The tables a person keeps, saved as they work: a preferences file natively, `localStorage` in
//! a browser.

use std::collections::BTreeMap;
#[cfg(not(target_arch = "wasm32"))]
use std::path::{Path, PathBuf};

use rune::prefs::Prefs;
use serde::{Deserialize, Serialize};

use crate::engine::{Book, Cell, Kept, Pos, Sheet, Style};
#[cfg(not(target_arch = "wasm32"))]
use crate::sync::Synced;

pub struct Doc {
    pub id: String,
    pub title: String,
    /// Milliseconds since 1970, UTC.
    pub modified: i64,
    pub book: Book,
    /// The id of the tab on screen.
    pub tab: u32,
    /// What is selected in that tab.
    pub sel: Selection,
    /// How the other tabs were left, by id.
    views: BTreeMap<u32, View>,
    pub undo: Vec<Step>,
    pub redo: Vec<Step>,
}

/// A table to go back to, and what was on screen then.
pub struct Step {
    pub book: Book,
    pub tab: u32,
    pub sel: Selection,
}

/// Where a tab was left.
#[derive(Clone, Copy)]
struct View {
    sel: Selection,
    scroll: [f32; 2],
}

/// The active cell, and the opposite corner of the rectangle selected from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub active: Pos,
    pub far: Pos,
}

impl Selection {
    pub const fn cell(p: Pos) -> Self {
        Self { active: p, far: p }
    }

    pub fn rect(&self) -> crate::engine::Rect {
        crate::engine::Rect::new(self.active, self.far)
    }
}

impl Doc {
    pub fn new(id: String, title: String, modified: i64, book: impl Into<Book>) -> Self {
        let book = book.into();
        Self {
            id,
            title,
            modified,
            tab: book.tabs()[0].id,
            book,
            sel: Selection::cell(Pos::new(0, 0)),
            views: BTreeMap::new(),
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }

    /// The place among the tabs of the one on screen.
    pub fn place(&self) -> usize {
        self.book.index(self.tab).unwrap_or(0)
    }

    /// The tab on screen.
    pub fn sheet(&self) -> &Sheet {
        &self.book.tabs()[self.place()].sheet
    }

    pub fn step(&self) -> Step {
        Step {
            book: self.book.clone(),
            tab: self.tab,
            sel: self.sel,
        }
    }

    /// Puts another tab on screen as it was left. Takes where the one before is scrolled to, and
    /// returns where the new one goes.
    pub fn turn_to(&mut self, tab: u32, scroll: [f32; 2]) -> [f32; 2] {
        let sel = self.sel;
        self.views.insert(self.tab, View { sel, scroll });
        let view = self.views.remove(&tab).unwrap_or(View {
            sel: Selection::cell(Pos::new(0, 0)),
            scroll: [0.0, 0.0],
        });
        self.tab = tab;
        self.select(view.sel);
        view.scroll
    }

    /// After the tabs change, shows the nearest one to `place` if the one on screen is gone.
    /// Returns where that one is scrolled to.
    pub fn stay(&mut self, place: usize) -> Option<[f32; 2]> {
        if self.book.get(self.tab).is_some() {
            self.select(self.sel);
            return None;
        }
        let tabs = self.book.tabs();
        let next = tabs[place.min(tabs.len() - 1)].id;
        Some(self.turn_to(next, [0.0, 0.0]))
    }

    /// Selects as much of `sel` as is on the sheet.
    pub fn select(&mut self, sel: Selection) {
        let (cols, rows) = (self.sheet().cols(), self.sheet().rows());
        let clamp = |p: Pos| Pos::new(p.col.min(cols - 1), p.row.min(rows - 1));
        self.sel = Selection {
            active: clamp(sel.active),
            far: clamp(sel.far),
        };
    }
}

/// A table as written to disk.
#[derive(Clone, Serialize, Deserialize)]
pub struct Saved {
    pub title: String,
    pub modified: i64,
    tabs: Vec<SavedTab>,
}

#[derive(Clone, Serialize, Deserialize)]
struct SavedTab {
    id: u32,
    name: String,
    header: bool,
    widths: Vec<(u32, f32)>,
    cells: Vec<(u32, u32, String, Style)>,
    /// The values imported cells show in place of their own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    kept: Vec<(u32, u32, Kept)>,
}

impl Saved {
    pub fn of(doc: &Doc) -> Self {
        Self {
            title: doc.title.clone(),
            modified: doc.modified,
            tabs: (doc.book.tabs().iter())
                .map(|tab| SavedTab {
                    id: tab.id,
                    name: tab.name.to_string(),
                    header: tab.sheet.header,
                    widths: tab.sheet.widths().iter().map(|(c, w)| (*c, *w)).collect(),
                    cells: (tab.sheet.cells().iter())
                        .map(|(p, c)| (p.col, p.row, c.input.to_string(), c.style))
                        .collect(),
                    kept: (tab.sheet.cells().iter())
                        .filter_map(|(p, c)| Some((p.col, p.row, c.kept.clone()?)))
                        .collect(),
                })
                .collect(),
        }
    }

    pub fn parse(json: &str) -> Option<Self> {
        serde_json::from_str(json).ok()
    }

    pub fn json(&self) -> String {
        serde_json::to_string(self).expect("a table has no maps with odd keys")
    }

    pub fn book(self) -> Book {
        Book::new(
            self.tabs
                .into_iter()
                .map(|t| (t.id, t.name.clone(), t.sheet())),
        )
    }
}

impl SavedTab {
    fn sheet(self) -> Sheet {
        let mut sheet = Sheet::default();
        sheet.header = self.header;
        for (col, w) in self.widths {
            sheet.set_width(col, w);
        }
        for (col, row, input, style) in self.cells {
            sheet.put(
                Pos::new(col, row),
                Cell {
                    input: input.into(),
                    style,
                    kept: None,
                },
            );
        }
        for (col, row, kept) in self.kept {
            sheet.keep(Pos::new(col, row), kept);
        }
        sheet
    }
}

const IDS: &str = "tables";

fn key(id: &str) -> String {
    format!("table.{id}")
}

pub fn load(prefs: &Prefs) -> Option<Vec<Doc>> {
    let ids: String = prefs.get(IDS)?;
    let docs = ids.split_whitespace().filter_map(|id| {
        let saved = Saved::parse(&prefs.get::<String>(&key(id))?)?;
        let (title, modified) = (saved.title.clone(), saved.modified);
        Some(Doc::new(id.into(), title, modified, saved.book()))
    });
    Some(docs.collect())
}

pub fn save(prefs: &mut Prefs, doc: &Doc) -> bool {
    prefs.set(&key(&doc.id), &Saved::of(doc).json()).is_ok()
}

/// Every table as written, by id.
#[cfg(not(target_arch = "wasm32"))]
pub fn raw(prefs: &Prefs) -> BTreeMap<String, String> {
    let ids: String = prefs.get(IDS).unwrap_or_default();
    ids.split_whitespace()
        .filter_map(|id| Some((id.to_string(), prefs.get(&key(id))?)))
        .collect()
}

#[cfg(not(target_arch = "wasm32"))]
const FOLDER: &str = "folder";
#[cfg(not(target_arch = "wasm32"))]
const SYNCED: &str = "synced";

/// The folder tables are kept in step with, and what was last agreed with it.
#[cfg(not(target_arch = "wasm32"))]
pub fn load_link(prefs: &Prefs) -> (Option<PathBuf>, Synced) {
    let synced = prefs.get::<String>(SYNCED);
    (
        prefs.get::<String>(FOLDER).map(PathBuf::from),
        (synced.and_then(|s| serde_json::from_str(&s).ok())).unwrap_or_default(),
    )
}

#[cfg(not(target_arch = "wasm32"))]
pub fn save_link(prefs: &mut Prefs, dir: Option<&Path>, synced: &Synced) {
    let Some(dir) = dir else {
        prefs.remove(FOLDER).ok();
        prefs.remove(SYNCED).ok();
        return;
    };
    let synced = serde_json::to_string(synced).unwrap_or_default();
    prefs.set(SYNCED, &synced).ok();
    prefs.set(FOLDER, &dir.to_string_lossy().into_owned()).ok();
}

#[cfg(not(target_arch = "wasm32"))]
const IMPORTS: &str = "imports";

/// The table last made from each file, by path, with a hash of what the file held. Paths differ
/// between Macs, so this stays out of the tables themselves.
#[cfg(not(target_arch = "wasm32"))]
pub type Imports = BTreeMap<String, (String, u64)>;

#[cfg(not(target_arch = "wasm32"))]
pub fn load_imports(prefs: &Prefs) -> Imports {
    let imports = prefs.get::<String>(IMPORTS);
    (imports.and_then(|s| serde_json::from_str(&s).ok())).unwrap_or_default()
}

#[cfg(not(target_arch = "wasm32"))]
pub fn save_imports(prefs: &mut Prefs, imports: &Imports) {
    let imports = serde_json::to_string(imports).unwrap_or_default();
    prefs.set(IMPORTS, &imports).ok();
}

#[cfg(not(target_arch = "wasm32"))]
const MISSING: &str = "missing";

/// What imported formulas have needed that isn't built, with how many imports and cells did.
#[cfg(not(target_arch = "wasm32"))]
pub type Missing = BTreeMap<String, (usize, usize)>;

#[cfg(not(target_arch = "wasm32"))]
pub fn load_missing(prefs: &Prefs) -> Missing {
    let missing = prefs.get::<String>(MISSING);
    (missing.and_then(|s| serde_json::from_str(&s).ok())).unwrap_or_default()
}

#[cfg(not(target_arch = "wasm32"))]
pub fn save_missing(prefs: &mut Prefs, missing: &Missing) {
    let missing = serde_json::to_string(missing).unwrap_or_default();
    prefs.set(MISSING, &missing).ok();
}

pub fn save_ids(prefs: &mut Prefs, docs: &[Doc]) -> bool {
    let ids: Vec<&str> = docs.iter().map(|d| d.id.as_str()).collect();
    prefs.set(IDS, &ids.join(" ")).is_ok()
}

pub fn remove(prefs: &mut Prefs, id: &str) -> bool {
    prefs.remove(&key(id)).is_ok()
}

/// A deleted table, kept for a while in case it's wanted back.
pub struct Deleted {
    pub doc: Doc,
    /// When it was deleted, in milliseconds since 1970.
    pub at: i64,
}

/// The deleted tables, which keep their saved copies under the same keys as the others.
const DELETED: &str = "deleted";
/// How long a deleted table is kept.
pub const KEEP_MS: i64 = 30 * 86_400_000;

/// The deleted tables, newest first. Ones kept their full time are deleted for good.
pub fn load_deleted(prefs: &mut Prefs, now: i64) -> Vec<Deleted> {
    let list: String = prefs.get(DELETED).unwrap_or_default();
    let live: String = prefs.get(IDS).unwrap_or_default();
    let mut kept = Vec::new();
    for item in list.split_whitespace() {
        let Some((id, at)) = item.split_once(':') else {
            continue;
        };
        // One that came back from elsewhere is in the list again.
        if live.split_whitespace().any(|l| l == id) {
            continue;
        }
        let at = at.parse().unwrap_or(now);
        let saved = prefs.get::<String>(&key(id)).and_then(|s| Saved::parse(&s));
        match saved {
            Some(saved) if now - at < KEEP_MS => {
                let (title, modified) = (saved.title.clone(), saved.modified);
                let doc = Doc::new(id.into(), title, modified, saved.book());
                kept.push(Deleted { doc, at });
            }
            _ => drop(remove(prefs, id)),
        }
    }
    save_deleted(prefs, &kept);
    kept
}

pub fn save_deleted(prefs: &mut Prefs, deleted: &[Deleted]) -> bool {
    let list: Vec<String> = (deleted.iter())
        .map(|d| format!("{}:{}", d.doc.id, d.at))
        .collect();
    prefs.set(DELETED, &list.join(" ")).is_ok()
}
