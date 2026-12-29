# RiddleNote API (`window.riddlenote`)

`window.riddlenote` (also aliased as `window.riddle`) is the runtime JavaScript API available inside notes and HTML files in RiddleNote. It provides read/write access to your vault index, `.rdb` databases, live reactive event subscriptions, the built-in Typst compiler, view rendering, and per-notebook function sharing.

## Where it is available

| Surface | Context | Notes |
| --- | --- | --- |
| ```` ```js: ```` block | Sandboxed iframe (`allow-scripts`) | Supports top-level `await`, `return`, and `riddlenote.view.*` |
| `` `js: <expr>` `` inline | Sandboxed iframe (`allow-scripts`) | Evaluates an expression and renders the return value |
| Inline `<script>` tag | Shared notebook iframe | Can call functions defined in ```` ```js: ```` blocks in the same note |
| `![[file.html]]` embed | Isolated sandboxed iframe | Fresh context with full `window.riddlenote` API |
| Standalone `.html` file | Isolated sandboxed iframe | Fresh context with full `window.riddlenote` API |

> **Security requirement:** Enable **Settings → Security → Enable JavaScript in notes** (`allowInlineJs`). Scripts, JS/SQL blocks, and HTML embeds do **not** execute while in editing mode — switch to preview/reading mode to run them.

Each open note gets its own `notebookId`, so variables and functions in two open tabs never collide.

## Quick start

````markdown
```js:
const tasks = await riddlenote.tasks({ checked: false });
return tasks.map(t => ({ Task: t.text, Note: t.path }));
```
````

In a `<script>` tag inside the same note:

```html
<div id="out"></div>
<script>
  (async () => {
    const res = await window.riddlenote.typst.render("= Hello *Typst*!");
    document.getElementById("out").innerHTML = res.pages[0] ?? "";
  })();
</script>
```

## Chainable array helpers

Arrays returned by `pages()`, `tasks()`, `headings()`, `tags()`, `folders()`, and `db(name).rows(table)` include:

- `.where(predicate)` — filters and returns a wrapped array
- `.map(fn)` — maps and returns a wrapped array
- `.sortBy(keyOrFn)` — returns a sorted copy (accepts a property name string or selector function)

```js
const urgent = (await riddlenote.pages("#project"))
  .where(p => !p.path.startsWith("Archive/"))
  .sortBy("name");
```

## Vault API

All vault helpers are available both directly on `riddlenote.*` and under `riddlenote.vault.*`.

| Method | Description |
| --- | --- |
| `pages(filter?)` | Query notes. `filter` can be a `#tag` string or filter object (`{ tag, folder, query }`). |
| `page(path)` | Look up a single note by vault-relative path or title. |
| `tasks(filter?)` | Query Markdown tasks (`{ folder, checked, tag, path }`). |
| `headings(filter?)` | Query note headings (`{ folder, tag, level, path }`). |
| `tags()` | Summary of tags and their counts across the vault. |
| `folders()` | Summary of folders in the vault. |
| `vault.query(sql, params?)` | Run virtual SQL against the live vault index (pages, tasks, headings, tags, etc.). |
| `current()` | Full page object for the active note (from the live index). |
| `currentNote()` | Synchronous `{ path }` metadata for the current note. |

```js
const rows = await riddlenote.vault.query(
  "SELECT path, title FROM pages WHERE path LIKE ? ORDER BY title",
  ["Daily/%"]
);
return rows;
```

## Database API (`.rdb`)

Access any `.rdb` SQLite CRDT database in your vault via `riddlenote.db(name)`. `name` can be a full vault-relative path (`Daily/timelog.rdb`), a filename (`timelog.rdb`), or the basename (`timelog`).

### Creating a database

```js
const { path, id } = await riddlenote.db.create("Work/tracker.rdb");
// If no folder is given, it is created under .riddlenote/databases/<name>.rdb
```

### Schema & row operations

| Method | Description |
| --- | --- |
| `db.tables()` | Return database schema (tables and columns). |
| `db.createTable(name, columns)` | Create a table. Alias: `db.addTable(name, columns)`. Columns are `{ name, kind }[]` (e.g. `text`, `number`, `checkbox`, `date`, `select`, `relation`). |
| `db.addColumn(table, name, kind?, targetTable?, targetColumn?)` | Add a column to an existing table. |
| `db.renameTable(table, newName)` | Rename a table. |
| `db.dropTable(table)` | Delete a table. |
| `db.rows(table, limit?)` | Fetch rows as plain objects (includes `rowId`). Alias: `db.table(table).rows(limit?)`. |
| `db.insertRow(table, values)` | Insert a row (`values` maps column name to value). |
| `db.updateRow(table, rowId, values)` | Update cells on a row. |
| `db.deleteRow(table, rowId)` | Delete a row. |
| `db.query(sql, params?)` | Async read query returning `{ columns, rows, truncated }` where `rows` is `unknown[][]` (e.g. `const res = await db.query(...); return res.rows[0]?.[0];`). |
| `db.exec(sql, params?)` | Run a write/DDL SQL statement. |
| `db.onChange(cb)` | Subscribe to any change on this `.rdb` file (see [Events API](#events-api-riddlenoteon)). |
| `db.table(table).onChange(cb)` | Subscribe to changes on a specific table in this `.rdb` file. |
| `db.table(table).onColumn(column, cb)` | Subscribe to changes on a specific column in a table. |

### Example

```js
await riddlenote.db.create("Daily/habits.rdb");
const db = riddlenote.db("Daily/habits.rdb");

await db.createTable("logs", [
  { name: "habit", kind: "text" },
  { name: "done", kind: "checkbox" },
  { name: "date", kind: "date" },
]);

await db.insertRow("logs", { habit: "Read 20 pages", done: true, date: "2026-12-24" });
const rows = await db.rows("logs");
return rows;
```

### Direct `sql:` blocks targeting a `.rdb` database

Inline and fenced `sql:` blocks query the virtual vault index by default (`pages`, `tasks`, `headings`, etc.). Prefix the query with `db(filename)` to query a `.rdb` database directly:

```markdown
`sql: db(timelog.rdb) SELECT COUNT(*) FROM entries`
```

````markdown
```sql: db(timelog.rdb)
SELECT * FROM entries ORDER BY created_at DESC LIMIT 20
```
````

You can also put `db(...)` on the first line inside the fenced block. Relative paths, stems, quotes, and spaces are supported (for example `db(timelog)`, `db("Trackers/my timelog.rdb")`, or `db(my timelog.rdb)`). Works in reading preview, Live Preview, and notebook iframes.

## Events API (`riddlenote.on*`)

Subscribe to live changes in notes, frontmatter properties, tags, and `.rdb` databases. Every listener returns an `unsubscribe()` function and is automatically cleaned up when its note, preview, or iframe closes.

### Subscription methods

| Method | Filter / arguments | Description |
| --- | --- | --- |
| `onNote(filterOrCb, cb?)` | Omitted, `"path/to/note.md"`, `"folder"`, or `{ path?, folder? }` | Fires on note create, update, or delete. Strings ending in `.md`, `.markdown`, or `.txt` match a file path; other strings match a folder prefix. |
| `onProperty(filterOrCb, cb?)` | Omitted, `"propertyKey"`, or `{ path?, folder?, property? \| key? }` | Fires when a frontmatter property is added, updated, or removed. Property keys are matched case-insensitively and can be combined with `path` or `folder`. |
| `onTag(tagOrFilter, cb?)` | Omitted, `"#work"` / `"work"`, or `{ tag?, includeNoteUpdates? }` | Fires when a tag is added or removed on a note, and by default (`includeNoteUpdates: true`) when any note carrying that tag is updated. Matches hierarchical subtags (e.g. `#work` matches `#work/urgent`). |
| `onDb(dbName, cb)` | `dbName` (path, filename, or basename) | Fires on any mutation or sync on the `.rdb` database. Alias: `db(name).onChange(cb)`. |
| `onTable(dbName, table, cb)` | `dbName`, `table` (case-insensitive) | Fires on changes to a specific table. Alias: `db(name).table(table).onChange(cb)`. |
| `onColumn(dbName, table, column, cb)` | `dbName`, `table`, `column` (case-insensitive) | Fires on changes to a specific column. Alias: `db(name).table(table).onColumn(column, cb)`. |
| `on(kind, filterOrCb, cb?)` | `kind`: `"note" \| "property" \| "tag" \| "db" \| "table" \| "column"` | Generic dispatcher. For `"db"`, pass a callback directly to listen to all databases; for `"table"` / `"column"`, pass `{ db, table }` / `{ db, table, column }`. |

### Event payloads

- **`note`**: `{ kind: "note", action: "created" | "updated" | "deleted", path, folder }`
- **`property`**: `{ kind: "property", action: "added" | "updated" | "removed", path, folder, key, value, prevValue }` (`value` and `prevValue` are `string | null`)
- **`tag`**: `{ kind: "tag", action: "added" | "removed" | "note-updated", tag, path, folder }`
- **`db` / `table` / `column`**: `{ kind: "db" | "table" | "column", action: "insert" | "update" | "delete" | "restore" | "schema" | "exec" | "sync" | "change", path, table?, columns? }`

### Examples

Watch notes, properties, and tag-linked notes:

```js
// Any edit inside the Projects folder
const stopNotes = riddlenote.onNote("Projects", (ev) => {
  console.log(ev.action, ev.path);
});

// Watch the "status" property across the Projects folder
riddlenote.onProperty({ folder: "Projects", property: "status" }, (ev) => {
  console.log(`${ev.path}: ${ev.prevValue} -> ${ev.value}`);
});

// Watch #urgent additions/removals and edits to #urgent notes
riddlenote.onTag("#urgent", (ev) => {
  console.log(ev.action, ev.tag, ev.path);
});

// Stop a listener manually at any time
stopNotes();
```

Live-refresh an HTML widget when a `.rdb` column changes:

```html
<div id="hours">Loading...</div>
<script>
  const db = window.riddlenote.db("timelog");

  async function render() {
    const rows = await db.table("entries").rows();
    const total = rows.reduce((sum, r) => sum + (Number(r.hours) || 0), 0);
    document.getElementById("hours").textContent = `Total: ${total}h`;
  }

  render();
  db.table("entries").onColumn("hours", () => render());
</script>
```

### Lifecycle & P2P sync behavior

- **Automatic disposal**: You can call the returned `unsubscribe()` function manually, or let RiddleNote clean up automatically. All listeners owned by a note, HTML embed, or custom plugin iframe are disposed on tab close, preview unmount, and iframe `pagehide` / `beforeunload` (with dead-window cleanup on dispatch).
- **Synced notes**: Incoming P2P note edits re-index the changed file and diff its metadata in memory, so `onNote`, `onProperty`, and `onTag` fire exact diffs for remote changes as well as local edits.
- **Synced `.rdb` databases**: Local `.rdb` mutations emit exact `{ table, columns }` metadata (table-wide mutations such as row deletes or schema changes wake all column listeners on that table). Remote P2P `.rdb` syncs (`action: "sync"`) and raw `db.exec()` calls without table metadata fan out to all `onDb`, `onTable`, and `onColumn` listeners on that `.rdb` file so widgets always refresh.

## Typst API (`riddlenote.typst`)

Compile, export, format, and inspect Typst documents using RiddleNote's built-in Rust Typst engine.

All methods accept either a raw Typst source string or an options object `{ path?, source?, autoFetchPackages? }`:
- `path` — optional vault-relative path used as the entrypoint / import resolution base (defaults to the current note).
- `source` — optional Typst source override (if omitted when `path` is set, compiles the file from the vault).
- `autoFetchPackages` — defaults to `true` for `render`, `exportPdf`, and `exportSvg`.

| Method | Timeout | Returns |
| --- | --- | --- |
| `typst.render(sourceOrOpts, opts?)` | 30s | `{ pages, pageSizes, pageText, pageLinks, diagnostics, compileMs }` |
| `typst.exportPdf(sourceOrOpts, outPath, opts?)` | 60s | `{ files, pageCount }` |
| `typst.exportSvg(sourceOrOpts, outPath, opts?)` | 60s | `{ files, pageCount }` |
| `typst.format(source)` | 30s | Formatted Typst source string |
| `typst.complete(sourceOrOpts, cursor, explicit?)` | 30s | `{ from, items }` or `null` |
| `typst.hover(sourceOrOpts, cursor)` | 30s | `{ kind, content }` or `null` |
| `typst.definition(sourceOrOpts, cursor)` | 30s | `{ relPath, line, column }` or `null` |
| `typst.initTemplate(spec, targetDir?)` | 60s | `{ dir, entrypoint }` |

### Path restrictions

For safety, `path`, `outPath`, and `targetDir` must be **vault-relative** (no leading `/`, drive letters, `content://`, or `..` traversal).

### Examples

Render inline Typst SVG in a note:

```html
<div id="typst-out"></div>
<script>
  (async () => {
    const res = await window.riddlenote.typst.render(`
      #set page(width: auto, height: auto, margin: 12pt)
      $ E = m c^2 $
    `);
    if (res.diagnostics.length) {
      document.getElementById("typst-out").textContent = res.diagnostics
        .map(d => `${d.severity}: ${d.message}`)
        .join("\n");
      return;
    }
    document.getElementById("typst-out").innerHTML = res.pages.join("");
  })();
</script>
```

Export a vault `.typ` file to PDF:

```js
const out = await riddlenote.typst.exportPdf(
  { path: "Reports/quarterly.typ" },
  "Reports/quarterly.pdf"
);
return `Exported ${out.pageCount} page(s): ${out.files.join(", ")}`;
```

Generate a PDF from live database rows:

```js
const rows = await riddlenote.db("timelog").rows("entries");
const body = rows.map(r => `- ${r.task}: ${r.hours}h`).join("\n");
const result = await riddlenote.typst.exportPdf(
  `= Time Log\n\n${body}`,
  "Exports/timelog.pdf"
);
return result;
```

## View API (`riddlenote.view`)

Available inside ```` ```js: ```` blocks for explicit output:

- `view.table(headers, rows)`
- `view.list(items)`
- `view.header(level, text)`
- `view.text(str)`
- `view.markdown(str)`
- `view.html(str)` (rendered as text in sandboxed `js:` output)

If a ```` ```js: ```` block returns a value without calling `view.*`:
- `{ columns, rows }` → rendered as a table
- array of objects → rendered as a table using the first object's keys as headers
- array of primitives → rendered as a list
- anything else (except `undefined`) → rendered as text

## Notebook Sharing API (`riddlenote.notebook`)

Top-level named functions declared in ```` ```js: ```` blocks within a note are automatically exposed to `<script>` tags in the **same** note. You can also register or invoke functions explicitly:

- `riddlenote.notebook.define(name, fn)` (alias: `export(name, fn)`)
- `await riddlenote.notebook.call(name, ...args)`

## Timeouts & Limits

- Standard bridge calls (`vault.*`, `db.*`, `note.*`, `notebook.*`): **8 seconds**
- `typst.render`, `typst.format`, `typst.complete`, `typst.hover`, `typst.definition`: **30 seconds**
- `typst.exportPdf`, `typst.exportSvg`, `typst.initTemplate`: **60 seconds**
- Messages across the iframe boundary are JSON-serialized (`Date` → ISO string, `bigint` → string, circular references → `null`, functions omitted).
