//! A table's tabs, and the edits that reach across them.

use std::rc::Rc;

use super::parse;
use super::refs::Splice;
use super::sheet::Sheet;

/// The longest name a tab may have.
const MAX_NAME: usize = 100;

#[derive(Clone, Debug, PartialEq)]
pub struct Tab {
    /// Stays the same when the tab is renamed or moved.
    pub id: u32,
    pub name: Rc<str>,
    pub sheet: Sheet,
}

/// One table's tabs in order. There is always at least one, and no two share a name.
#[derive(Clone, Debug, PartialEq)]
pub struct Book {
    tabs: Vec<Tab>,
}

/// Whether two names are the same tab's. Formulas may write one in any case.
pub fn same_name(a: &str, b: &str) -> bool {
    a == b || a.to_lowercase() == b.to_lowercase()
}

impl Default for Book {
    fn default() -> Self {
        Sheet::default().into()
    }
}

impl From<Sheet> for Book {
    fn from(sheet: Sheet) -> Self {
        Self::new([(1, String::new(), sheet)])
    }
}

impl Book {
    /// Puts right ids and names that repeat or can't be used, as a file edited by hand may have.
    pub fn new(tabs: impl IntoIterator<Item = (u32, String, Sheet)>) -> Self {
        let mut book = Self { tabs: Vec::new() };
        for (id, name, sheet) in tabs {
            let name = match clean(&name) {
                Ok(name) => book.free_name(&name),
                Err(_) => book.next_name(),
            };
            let id = if id == 0 || book.get(id).is_some() {
                book.next_id()
            } else {
                id
            };
            let name = name.into();
            book.tabs.push(Tab { id, name, sheet });
        }
        if book.tabs.is_empty() {
            return Self::default();
        }
        book
    }

    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }

    pub fn get(&self, id: u32) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.id == id)
    }

    pub fn index(&self, id: u32) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    pub fn named(&self, name: &str) -> Option<&Tab> {
        self.tabs.iter().find(|t| same_name(&t.name, name))
    }

    pub fn sheet_mut(&mut self, id: u32) -> Option<&mut Sheet> {
        (self.tabs.iter_mut().find(|t| t.id == id)).map(|t| &mut t.sheet)
    }

    fn next_id(&self) -> u32 {
        self.tabs.iter().map(|t| t.id).max().unwrap_or(0) + 1
    }

    /// `Sheet1`, `Sheet2`, and so on.
    fn next_name(&self) -> String {
        (self.tabs.len() + 1..)
            .map(|n| format!("Sheet{n}"))
            .find(|name| self.named(name).is_none())
            .expect("a table has far fewer tabs than there are numbers")
    }

    /// The name itself, or with a number after it when another tab has it.
    fn free_name(&self, name: &str) -> String {
        std::iter::once(name.to_string())
            .chain((2..).map(|n| format!("{name} {n}")))
            .find(|name| self.named(name).is_none())
            .expect("a table has far fewer tabs than there are numbers")
    }

    /// Adds a tab before the one at `at`, or last, and returns its id. Without a name it gets the
    /// next number.
    pub fn add(&mut self, at: usize, name: Option<&str>, sheet: Sheet) -> Result<u32, String> {
        let name = match name {
            Some(name) => self.check(name, None)?,
            None => self.next_name(),
        };
        let id = self.next_id();
        let name = name.into();
        let at = at.min(self.tabs.len());
        self.tabs.insert(at, Tab { id, name, sheet });
        Ok(id)
    }

    /// Copies a tab in beside itself, and returns the copy's id.
    pub fn duplicate(&mut self, id: u32) -> Option<u32> {
        let i = self.index(id)?;
        let sheet = self.tabs[i].sheet.clone();
        let name = self.free_name(&format!("{} copy", self.tabs[i].name));
        let id = self.next_id();
        let name = name.into();
        self.tabs.insert(i + 1, Tab { id, name, sheet });
        Some(id)
    }

    /// The name as it would be kept, unless a tab other than `id` has it or it can't be one.
    fn check(&self, name: &str, id: Option<u32>) -> Result<String, String> {
        let name = clean(name)?;
        match self.named(&name) {
            Some(tab) if Some(tab.id) != id => {
                Err(format!("There is already a tab named “{}”.", tab.name))
            }
            _ => Ok(name),
        }
    }

    /// Renames a tab, and every formula that names it follows.
    pub fn rename(&mut self, id: u32, name: &str) -> Result<(), String> {
        let new: Rc<str> = self.check(name, Some(id))?.into();
        let Some(i) = self.index(id) else {
            return Err("That tab is gone.".into());
        };
        let old = std::mem::replace(&mut self.tabs[i].name, new.clone());
        if old == new {
            return Ok(());
        }
        for tab in &mut self.tabs {
            tab.sheet.rewrite(|r| {
                let mut r = r.clone();
                if r.tab.as_ref().is_some_and(|t| same_name(t, &old)) {
                    r.tab = Some(new.clone());
                }
                Some(r)
            });
        }
        Ok(())
    }

    /// Deletes a tab unless it's the only one. Formulas that read it lose what they named.
    pub fn remove(&mut self, id: u32) {
        let Some(i) = self.index(id).filter(|_| self.tabs.len() > 1) else {
            return;
        };
        let gone = self.tabs.remove(i).name;
        for tab in &mut self.tabs {
            tab.sheet.rewrite(|r| {
                let named = r.tab.as_ref().is_some_and(|t| same_name(t, &gone));
                (!named).then(|| r.clone())
            });
        }
    }

    /// Moves a tab to index `to`.
    pub fn move_to(&mut self, id: u32, to: usize) {
        if let Some(i) = self.index(id) {
            let tab = self.tabs.remove(i);
            self.tabs.insert(to.min(self.tabs.len()), tab);
        }
    }

    /// Inserts or deletes whole rows or columns in one tab. Formulas in every tab follow the cells
    /// they named there.
    pub fn splice(&mut self, id: u32, edit: Splice) {
        let Some(name) = self.get(id).map(|t| t.name.clone()) else {
            return;
        };
        for tab in &mut self.tabs {
            let here = tab.id == id;
            tab.sheet.rewrite(|r| {
                let moves = r.tab.as_ref().map_or(here, |t| same_name(t, &name));
                if moves {
                    r.spliced(edit)
                } else {
                    Some(r.clone())
                }
            });
            if here {
                tab.sheet.splice(edit);
            }
        }
    }

    /// A formula with the tabs it names spelled as they are, such as `Jan!A1` for `jan!A1`.
    pub fn spell(&self, input: &str) -> String {
        parse::rewrite(input, |r| {
            let mut r = r.clone();
            if let Some(tab) = r.tab.as_ref().and_then(|t| self.named(t)) {
                r.tab = Some(tab.name.clone());
            }
            Some(r)
        })
    }
}

fn clean(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("A tab needs a name.".into());
    }
    if name.chars().count() > MAX_NAME {
        return Err(format!(
            "A tab’s name can be up to {MAX_NAME} characters long."
        ));
    }
    if name.chars().any(char::is_control) {
        return Err("A tab’s name can’t have line breaks or other control characters.".into());
    }
    Ok(name.into())
}
