# Handoff

Where GuacTables stands and what comes next. Last updated 2026-12-30.

GuacTables is a personal fork of [Tables](https://github.com/taylorotwell/tables), for use by its owner, family and a few friends. It goes its own way: no need to stay close to the original.

## Where things stand

| Step | What | State |
|---|---|---|
| 1 | Own app: name, app ID `app.guactables`, original updater removed | Done |
| 2 | Tabs, formulas across tabs, agent (MCP) tools for tabs | Done |
| 3 | Import Google Sheets and Excel `.xlsx` files, freezing what isn't built | Done |
| 4 | Google sign-in: import straight from Drive, export as a new Sheet | Not started |

Also open:

- **Formulas that fill several cells.** `FILTER`, `SORT`, `UNIQUE`, `ARRAYFORMULA`, `{…}` lists and most `QUERY` uses need this first. In the public sheets tried, these were what was missing most.
- **`website/`** is still the original app's, links included. Kept on purpose, to update later.
- **`release.yml`** still runs when a `v*` tag is pushed. Nobody has looked at whether it suits this fork, so don't push such a tag before checking it.

## Step 4: decisions and findings

Decided:

- Whole-file import and export. Live sync isn't needed.
- Export always makes a new Sheet with every tab, and never overwrites one.

Suggested design, not built or tried:

- **Import:** Drive's `files.export` gives an `.xlsx` (10 MB limit), which `xlsx::read` already takes.
- **Export:** write an `.xlsx` and upload it for Google to convert. Frozen formulas can go out in the same `DUMMYFUNCTION` wrapper Google uses. Check that Google turns that back into the formula before relying on it.
- **Sign-in:** the browser, with a loopback redirect and PKCE. The `drive.file` scope covers only files the user picks and isn't classed as sensitive. Google's Picker for desktop apps opens in the browser (`prompt=consent`, `trigger_onepick=true`) and returns `picked_file_ids` with the `code`.
- **Consent screen:** publish it to production. In "Testing", sign-ins expire after 7 days.
- Keep the token in the Keychain. The app has no HTTP client yet.

Check these against Google's current docs first. The owner has to create the Google Cloud project and OAuth client.

## How import works

- `src/xlsx.rs` reads the file into a `Book` and a `Report` of what is frozen and what was left out.
- Google writes a formula Excel lacks as `IFERROR(__xludf.DUMMYFUNCTION("original"), last)`. The import unwraps it.
- `Cell.kept` in `src/engine/sheet.rs` holds the last value, and why:
  - `Missing`: uses something not built. **Starts working by itself once it is built.**
  - `Differs`: runs here but gets another answer.
  - `Spilled`: filled in by a formula in another cell.
- After reading, `recheck` runs each formula against the file's own values, so a wrong answer here is flagged and not shown.
- File → Missing Functions… (and the `missing_functions` agent tool) counts what imports have needed.
- Not carried over, only counted: charts, pictures, comments, merged cells, links, dropdowns, conditional formats, hidden tabs and rows, currency symbols other than `$`, times of day.

To add a function: list it (in alphabetical order) and implement it in `src/engine/functions.rs`, and add cases to `src/engine/tests.rs`.

## Working on it

```bash
cargo test
cargo clippy --all-targets
scripts/mac-app.sh   # builds dist/GuacTables.app
```

- Each feature gets a worktree in `.worktrees/`. Setting `CARGO_TARGET_DIR` to the main checkout's `target` saves a full rebuild.
- Try the import on a folder of real files, with a line for everything flagged:

  ```bash
  FILES=/path/to/folder cargo test --release --lib real_files -- --ignored --nocapture
  ```

- Draw the app without opening a window. `cargo test` doesn't rebuild this binary, so run `cargo build` first:

  ```bash
  HOME=$(mktemp -d) target/debug/tables --snap out.png --script events.json --at 2 --size 1180x760 --theme dark --chrome
  ```

  `events.json` is a list such as `[{"t": 0.3, "open_files": ["/path/a.xlsx"]}, {"t": 1, "type": "tap", "key": "more"}, {"t": 1.4, "type": "menu-pick", "id": "missing"}]`. The throwaway `HOME` keeps it away from your own tables.

## Known limits

- An older build that edits a table with frozen cells drops their saved values.
- Import runs on the main thread. 900,000 cells took about 1.3 seconds.
- At most 100,000 rows and 702 columns a tab. Cells past that are counted as left out.
