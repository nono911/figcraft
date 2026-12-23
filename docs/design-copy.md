# Moving a design into Studio

Use **File → Import design copy…** for a local Figma design archive (`.fig`) or a supported REST file or file-nodes response (`.json`). A template link, arbitrary JSON or a variables response alone cannot supply the design. The document opens in a separate tab. The import has no save path until you choose one.

## Try the example

Keep both [Field Notes files](../examples/migration/) together. Open `Field Notes.json` through the import command. The report should list two pages, twelve layers, one variable binding and one interaction. Close the summary to edit the headline. Start the prototype at **Reading list**, then click **Read journal** to reach **Article**. Save the design under a new name and reopen it to verify your changes.

![Field Notes frames on the canvas](images/shot-studio-field-notes.png)

## Local resources

For a file named `Board.fig` or `Board.json`, place its local variables response in `Board.variables.json` before importing. The response needs `meta.variableCollections` and `meta.variables`. The design's definitions take precedence. Missing references require matching IDs. For REST JSON, the reader can also discover a sibling `variables.json`. A malformed named companion should be corrected or moved away before retrying.

Place available local image files under `images/` next to the design, named by image reference, optionally with a supported extension such as `.png`. Embedded images take precedence. For a missing archive image the file contents must match its reference. The importer does not fetch library files from an account.

## What to check

Counts describe the imported result. The layer total includes any internal library layers. The page list previews up to 100 pages. The report shows up to 32 missing font names and 500 warning entries, with repeated messages grouped by the reader. The number of notes and the number of affected properties can differ.

Review fonts and text wrapping, nested instances, overrides, variable modes, images and prototype navigation. External references can be absent, and unsupported features may change or disappear without a specific warning. A clean report cannot establish visual equivalence. Keep your source file.

## Automation

Run the engine command `file.open` with parameters such as

```json
{"path":"/designs/Board.fig","designCopy":true}
```

Inspect `summary`, `migration` and `warnings` on success. A byte upload uses `name` and base64 `data`. A filename supplied with bytes never enables discovery of neighboring files. Supply a local variables response explicitly via `variables` if needed. To persist the imported document, call `file.saveAs` with a fresh `.figcraft` path. Automation uses the regular file access roots.
