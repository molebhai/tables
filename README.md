## GuacTables

GuacTables is a minimal, native spreadsheet app for macOS. It's like Apple Notes for Excel.

- Over 100 of the functions you already know, from `SUM` and `IF` to `XLOOKUP`.
- Tabs in each table, with formulas that read across them, like `=SUM(Jan!B2:B9)`.
- Currency, percent and date formats, text styles, and cell colors.
- Sorting, filling, and undo.
- Import from Google Sheets, Excel and CSV, and CSV export.
- Tables kept on your Mac, or in Dropbox, iCloud Drive or any other folder you choose.
- A built-in MCP server, so you can modify tables from Claude or ChatGPT.

GuacTables is written in Rust with [Rune](https://github.com/anomalyco/rune).

It is a personal fork of [Tables](https://github.com/taylorotwell/tables), created by [Taylor Otwell](https://github.com/taylorotwell). The original app, its design and most of the code here are his work.

<p align="center">
<picture>
<source media="(prefers-color-scheme: dark)" srcset="assets/screenshot-dark.png">
<img src="assets/screenshot-light.png" width="750" alt="Tables showing a monthly budget">
</picture>
</p>

## Installing GuacTables

There are no releases to download, and GuacTables never updates itself. Build it on a Mac with Rust and Xcode, then move it to your Applications folder:

```bash
scripts/mac-app.sh
open dist
```

It keeps its tables apart from the original Tables app's, so both can be installed.

## Importing From Google Sheets

In Google Sheets, choose File → Download → Microsoft Excel (.xlsx). Then choose File → Import… in GuacTables, or open the file with GuacTables from Finder. Every tab comes across, with its formulas, number formats, colors and column widths.

A formula that uses something GuacTables doesn't have yet is frozen: it shows the last value from the file with an orange corner, keeps the original formula, and starts working once the function is built. After each import you see what is frozen and what didn't come across, such as charts and merged cells. File → Missing Functions… counts what your imports have needed, so you know what to build next.

## Connecting Your Agents

GuacTables speaks [MCP](https://modelcontextprotocol.io), so an agent can read, create and edit your tables while you watch. Command-Z takes back an agent's edits one step at a time, and agents can't delete a table.

To add GuacTables to Claude Code:

```bash
claude mcp add --scope user guactables -- "/Applications/GuacTables.app/Contents/MacOS/GuacTables" mcp
```

To add GuacTables to Codex:

```bash
codex mcp add guactables -- "/Applications/GuacTables.app/Contents/MacOS/GuacTables" mcp
```

Then ask for something like "Make a table comparing these three quotes". GuacTables opens by itself if it is closed.
