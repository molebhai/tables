//! The tabs of the open table, in a strip under the grid.

use rune::{
    Align, Drag, El, Key, KeyEvent, Phase, PointerPress, PopupItem, PopupMenu, TextEdit, Tx, el,
    row, text, text_input,
};

use crate::app::App;
use crate::edit::Place;
use crate::engine::{Sheet, Tab};
use crate::theme::{Theme, font, icons, text_width};
use crate::ui::{command, icon_button};

const STRIP_H: f32 = 34.0;
const TAB_H: f32 = 24.0;
const GAP: f32 = 2.0;
/// How far a press moves before it drags the tab.
const SLOP: f32 = 4.0;

/// A tab being dragged to another place in the strip.
#[derive(Clone, Copy)]
pub struct TabDrag {
    id: u32,
    /// How far the pointer has come.
    dx: f32,
    /// The place it would land.
    to: usize,
}

impl App {
    /// Shows a tab because the person asked for it. While a formula waits for a cell, it stays
    /// open so the cell can come from there.
    pub fn select_tab(&mut self, id: u32, tx: &mut Tx) {
        if !self.can_point() {
            self.settle(tx);
            self.show_tab(id, tx);
            return;
        }
        self.show_tab(id, tx);
        if let Some(e) = &mut self.editing {
            // The cell goes off screen, so the typing moves up to the formula bar.
            e.place = Place::Bar;
            e.fresh = false;
            tx.focus(Place::Bar.key(), false);
        }
    }

    pub fn step_tab(&mut self, back: bool, tx: &mut Tx) {
        let (n, at) = (self.doc().book.tabs().len(), self.doc().place());
        let to = (at + if back { n - 1 } else { 1 }) % n;
        self.select_tab(self.doc().book.tabs()[to].id, tx);
    }

    /// Adds an empty tab after the one on screen, and shows it.
    pub fn new_tab(&mut self, tx: &mut Tx) {
        self.settle(tx);
        let after = self.doc().place() + 1;
        let mut made = None;
        self.change_book(self.open, tx, |book| {
            made = book.add(after, None, Sheet::default()).ok();
        });
        self.show_made(made, tx);
    }

    pub fn duplicate_tab(&mut self, id: u32, tx: &mut Tx) {
        self.settle(tx);
        let mut made = None;
        self.change_book(self.open, tx, |book| made = book.duplicate(id));
        self.show_made(made, tx);
    }

    fn show_made(&mut self, made: Option<u32>, tx: &mut Tx) {
        if let Some(id) = made {
            self.show_tab(id, tx);
            tx.blur();
        }
    }

    pub fn delete_tab(&mut self, id: u32, tx: &mut Tx) {
        self.settle(tx);
        self.change_book(self.open, tx, |book| book.remove(id));
    }

    fn move_tab(&mut self, id: u32, to: usize, tx: &mut Tx) {
        self.change_book(self.open, tx, |book| book.move_to(id, to));
    }

    /// Puts a tab's name in a field to type over.
    pub fn begin_naming(&mut self, id: u32, tx: &mut Tx) {
        self.settle(tx);
        self.show_tab(id, tx);
        let Some(tab) = self.doc().book.get(id) else {
            return;
        };
        self.tab_name = TextEdit::new(tab.name.to_string());
        self.naming = Some(id);
        tx.focus("tab-name", false);
        tx.instant();
    }

    /// Takes the name typed for a tab, or leaves the old one when it can't be used.
    pub fn finish_naming(&mut self, tx: &mut Tx) {
        let Some(id) = self.naming.take() else {
            return;
        };
        let name = self.tab_name.text.clone();
        let mut renamed = Ok(());
        if !name.trim().is_empty() {
            self.change_book(self.open, tx, |book| renamed = book.rename(id, &name));
        }
        if let Err(why) = renamed {
            tx.announce(why, rune::LiveRegion::Assertive);
        }
        tx.blur();
        tx.instant();
    }

    fn naming_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        if ev.key != Key::Escape {
            return false;
        }
        self.naming = None;
        tx.blur();
        tx.instant();
        true
    }
}

fn width(tab: &Tab) -> f32 {
    // The estimate is for the cells' larger type, which leaves a little to spare.
    (text_width(&tab.name, true) + 20.0).clamp(52.0, 200.0)
}

/// Where a tab dragged by `dx` lands: past each neighbour whose middle its own leading edge has
/// crossed.
fn landing(widths: &[f32], from: usize, dx: f32) -> usize {
    let mut to = from;
    let mut edge = 0.0;
    if dx > 0.0 {
        for w in &widths[from + 1..] {
            if dx < edge + w / 2.0 {
                break;
            }
            edge += w + GAP;
            to += 1;
        }
    } else {
        for w in widths[..from].iter().rev() {
            if -dx < edge + w / 2.0 {
                break;
            }
            edge += w + GAP;
            to -= 1;
        }
    }
    to
}

fn drag(app: &mut App, d: &mut Drag, tx: &mut Tx, id: u32) {
    match d.phase {
        Phase::Down if d.clicks == 2 => app.begin_naming(id, tx),
        Phase::Down => app.select_tab(id, tx),
        Phase::Move => {
            if app.editing.is_some() || (app.tab_drag.is_none() && d.dx.abs() < SLOP) {
                return;
            }
            let book = &app.doc().book;
            let Some(from) = book.index(id) else { return };
            let widths: Vec<f32> = book.tabs().iter().map(width).collect();
            let (dx, to) = (d.dx, landing(&widths, from, d.dx));
            app.tab_drag = Some(TabDrag { id, dx, to });
            tx.instant();
        }
        Phase::Up => {
            if let Some(drag) = app.tab_drag.take().filter(|_| !d.cancelled) {
                app.move_tab(id, drag.to, tx);
                tx.instant();
            }
        }
    }
}

fn menu(app: &App, id: u32) -> PopupMenu {
    let (n, at) = (
        app.doc().book.tabs().len(),
        app.doc().book.index(id).unwrap_or(0),
    );
    let mut menu = PopupMenu::new()
        .item(PopupItem::new("rename", "Rename"))
        .item(PopupItem::new("duplicate", "Duplicate"));
    if n > 1 {
        menu = menu.separator();
        if at > 0 {
            menu = menu.item(PopupItem::new("left", "Move Left"));
        }
        if at + 1 < n {
            menu = menu.item(PopupItem::new("right", "Move Right"));
        }
        menu = menu
            .separator()
            .item(PopupItem::new("delete", "Delete").destructive(true));
    }
    menu
}

fn picked(app: &mut App, id: u32, item: Option<&str>, tx: &mut Tx) {
    let at = app.doc().book.index(id).unwrap_or(0);
    match item {
        Some("rename") => app.begin_naming(id, tx),
        Some("duplicate") => app.duplicate_tab(id, tx),
        Some("left") => app.move_tab(id, at.saturating_sub(1), tx),
        Some("right") => app.move_tab(id, at + 1, tx),
        Some("delete") => app.delete_tab(id, tx),
        _ => {}
    }
}

fn tab(app: &App, t: &Theme, tab: &Tab) -> El {
    let id = tab.id;
    let on = id == app.doc().tab;
    if app.naming == Some(id) {
        let w = (text_width(&app.tab_name.text, true) + 28.0).clamp(80.0, 240.0);
        return el().key(format!("tab-{id}")).child(
            text_input(&app.tab_name, font(12.0, 500.0))
                .key("tab-name")
                .label("Tab name")
                .single_line()
                .color(t.text)
                .caret(t.accent, t.accent.alpha(0.25))
                .align_y(Align::Center)
                .no_focus_ring()
                .size(w, TAB_H)
                .px(9.0)
                .radius(6.0)
                .fill(t.bg)
                .border(1.5, t.accent)
                .select_all_on_focus(true)
                .on_edit(|s: &mut App| &mut s.tab_name)
                .on_input_key(App::naming_key)
                .on_submit(|s: &mut App, tx| s.finish_naming(tx))
                .on_focus_change(|s: &mut App, on, tx| {
                    if !on {
                        s.finish_naming(tx);
                    }
                }),
        );
    }
    let face = el()
        .key(format!("tab-{id}"))
        .role("tab")
        .label(tab.name.to_string())
        .checked(on)
        .size(width(tab), TAB_H)
        .center()
        .px(8.0)
        .radius(6.0)
        .on_drag(move |s: &mut App, d: &mut Drag, tx: &mut Tx| drag(s, d, tx, id))
        .on_secondary_press(move |s: &mut App, at: PointerPress, tx: &mut Tx| {
            tx.popup_menu(menu(s, id), at, move |s: &mut App, item, tx| {
                picked(s, id, item, tx);
            });
        })
        .child(
            text(tab.name.to_string())
                .font(font(12.0, if on { 600.0 } else { 500.0 }))
                .color(if on { t.accent } else { t.muted })
                .truncate(),
        );
    if on {
        face.fill(t.accent.alpha(if t.dark { 0.18 } else { 0.10 }))
    } else {
        face.hover(t.hover)
    }
}

pub fn view(app: &App, t: &Theme, hair: f32) -> El {
    let mut tabs: Vec<&Tab> = app.doc().book.tabs().iter().collect();
    // The dragged tab takes its new place at once, and is drawn under the pointer.
    let mut lifted = None;
    if let Some(d) = app.tab_drag
        && let Some(from) = tabs.iter().position(|b| b.id == d.id)
    {
        let left =
            |tabs: &[&Tab], i: usize| -> f32 { tabs[..i].iter().map(|b| width(b) + GAP).sum() };
        let was = left(&tabs, from);
        let moved = tabs.remove(from);
        tabs.insert(d.to, moved);
        lifted = Some((d.id, was + d.dx - left(&tabs, d.to)));
    }
    let faces = tabs.into_iter().map(|b| {
        let face = tab(app, t, b);
        match lifted {
            Some((id, dx)) if id == b.id => face.offset(dx, 0.0),
            _ => face,
        }
    });
    let strip = row()
        .key("tabs")
        .role("tablist")
        .label("Tabs")
        .h_full()
        .min_w(0.0)
        .shrink()
        .items_center()
        .gap(GAP)
        .scroll_x()
        .children(faces);
    let add = icon_button(t, "new-tab", "New Tab", &icons::PLUS, false)
        .size(TAB_H, TAB_H)
        .on_press(command("tab-new"));
    rune::col()
        .w_full()
        .child(el().w_full().h(hair).fill(t.edge))
        .child(
            row()
                .w_full()
                .h(STRIP_H)
                .px(8.0)
                .gap(4.0)
                .items_center()
                .fill(t.header)
                .child(strip)
                .child(add),
        )
        .instant_changes()
}

#[cfg(test)]
mod tests {
    use super::landing;

    #[test]
    fn a_dragged_tab_lands_past_the_middles_it_crosses() {
        let widths = [60.0, 100.0, 60.0];
        assert_eq!(landing(&widths, 0, 49.0), 0);
        assert_eq!(landing(&widths, 0, 51.0), 1);
        assert_eq!(landing(&widths, 0, 500.0), 2);
        assert_eq!(landing(&widths, 2, -51.0), 1);
        assert_eq!(landing(&widths, 2, -500.0), 0);
        assert_eq!(landing(&widths, 1, 0.0), 1);
    }
}
