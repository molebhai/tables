## Tables Plus

Tables Plus is a minimal, native spreadsheet app for macOS. It's like Apple Notes for Excel.

- Over 100 of the functions you already know, from `SUM` and `IF` to `XLOOKUP`.
- Tabs in each table, with formulas that read across them, like `=SUM(Jan!B2:B9)`.
- Currency, percent and date formats, text styles, and cell colors.
- Sorting, filling, and undo.
- CSV import and export.
- Tables kept on your Mac, or in Dropbox, iCloud Drive or any other folder you choose.
- A built-in MCP server, so you can modify tables from Claude or ChatGPT.

Tables Plus is written in Rust with [Rune](https://github.com/anomalyco/rune).

<p align="center">
<picture>
<source media="(prefers-color-scheme: dark)" srcset="assets/screenshot-dark.png">
<img src="assets/screenshot-light.png" width="750" alt="Tables showing a monthly budget">
</picture>
</p>

## Installing Tables Plus

Tables Plus is a personal fork of [Tables](https://github.com/taylorotwell/tables). There are no releases to download, and it never updates itself. Build it on a Mac with Rust and Xcode, then move it to your Applications folder:

```bash
scripts/mac-app.sh
open dist
```

It keeps its tables apart from the original app's, so both can be installed.

## Connecting Your Agents

Tables Plus speaks [MCP](https://modelcontextprotocol.io), so an agent can read, create and edit your tables while you watch. Command-Z takes back an agent's edits one step at a time, and agents can't delete a table.

To add Tables Plus to Claude Code:

```bash
claude mcp add --scope user tables-plus -- "/Applications/Tables Plus.app/Contents/MacOS/Tables Plus" mcp
```

To add Tables Plus to Codex:

```bash
codex mcp add tables-plus -- "/Applications/Tables Plus.app/Contents/MacOS/Tables Plus" mcp
```

Then ask for something like "Make a table comparing these three quotes". Tables Plus opens by itself if it is closed.
