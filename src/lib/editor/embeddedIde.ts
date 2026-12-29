import {
  autocompletion,
  completionKeymap,
  acceptCompletion,
  snippetCompletion,
  type Completion,
  type CompletionContext,
  type CompletionResult,
} from "@codemirror/autocomplete";
import { LanguageDescription } from "@codemirror/language";
import { languages } from "@codemirror/language-data";
import { Compartment, Prec, type Extension } from "@codemirror/state";
import { keymap, type EditorView } from "@codemirror/view";
import { dbAbsolutePath, dbOpenSchema } from "$lib/api/database";
import { autocompleteTheme } from "$lib/editor/autocomplete";
import type { VaultEntry } from "$lib/types";

export interface CachedDbTable {
  name: string;
  columns: Array<{ name: string; kind: string }>;
}

export interface CachedDbSchema {
  relPath: string;
  baseName: string;
  shortName: string;
  tables: CachedDbTable[];
}

const VIRTUAL_VAULT_TABLES: CachedDbTable[] = [
  {
    name: "notes",
    columns: ["path", "title", "folder", "ext", "tags"].map((name) => ({ name, kind: "text" })),
  },
  {
    name: "properties",
    columns: ["path", "key", "value"].map((name) => ({ name, kind: "text" })),
  },
  {
    name: "links",
    columns: ["from_path", "to_path", "kind"].map((name) => ({ name, kind: "text" })),
  },
  {
    name: "headings",
    columns: ["path", "title", "level", "heading", "text", "line"].map((name) => ({
      name,
      kind: name === "level" || name === "line" ? "number" : "text",
    })),
  },
  {
    name: "tasks",
    columns: ["path", "title", "text", "marker", "status", "checked", "done", "line", "heading"].map(
      (name) => ({
        name,
        kind: name === "checked" || name === "done" ? "bool" : name === "line" ? "number" : "text",
      })
    ),
  },
];

const SCHEMA_TTL_MS = 15_000;
const schemaCache = new Map<string, { at: number; schemas: CachedDbSchema[] }>();
const inflightRefresh = new Set<string>();

function loadVaultDbSchemas(vaultPath: string, entries: VaultEntry[]): CachedDbSchema[] {
  const now = Date.now();
  const cached = schemaCache.get(vaultPath);
  const rdbEntries = entries.filter((e) => !e.isDir && e.relPath.toLowerCase().endsWith(".rdb"));

  if (!cached || now - cached.at > SCHEMA_TTL_MS) {
    if (!inflightRefresh.has(vaultPath) && rdbEntries.length > 0) {
      inflightRefresh.add(vaultPath);
      void Promise.all(
        rdbEntries.map(async (e): Promise<CachedDbSchema> => {
          const baseName = e.relPath.split("/").pop() ?? e.relPath;
          const shortName = baseName.replace(/\.rdb$/i, "");
          try {
            const schema = await dbOpenSchema(dbAbsolutePath(vaultPath, e.relPath));
            const tables: CachedDbTable[] = (schema.tables ?? []).map((t) => ({
              name: t.name,
              columns: (t.columns ?? []).map((c) => ({ name: c.name, kind: c.kind })),
            }));
            return { relPath: e.relPath, baseName, shortName, tables };
          } catch {
            return { relPath: e.relPath, baseName, shortName, tables: [] };
          }
        })
      )
        .then((schemas) => {
          schemaCache.set(vaultPath, { at: Date.now(), schemas });
        })
        .finally(() => {
          inflightRefresh.delete(vaultPath);
        });
    }
  }

  return cached?.schemas ?? rdbEntries.map((e) => {
    const baseName = e.relPath.split("/").pop() ?? e.relPath;
    return {
      relPath: e.relPath,
      baseName,
      shortName: baseName.replace(/\.rdb$/i, ""),
      tables: [],
    };
  });
}

export function resolveMarkdownCodeLanguage(info: string): LanguageDescription | null {
  const clean = info.trim().replace(/:$/, "").toLowerCase();
  if (!clean) return null;
  if (clean === "js" || clean === "javascript") {
    return LanguageDescription.matchLanguageName(languages, "javascript", true);
  }
  if (clean === "sql" || clean === "sqlite") {
    return LanguageDescription.matchLanguageName(languages, "sql", true);
  }
  if (clean === "html" || clean === "htm") {
    return LanguageDescription.matchLanguageName(languages, "html", true);
  }
  return LanguageDescription.matchLanguageName(languages, clean, true);
}

export function matchStandaloneLanguage(ext: string): LanguageDescription | null {
  const clean = ext.toLowerCase();
  if (clean === "html" || clean === "htm") {
    return LanguageDescription.matchLanguageName(languages, "html", true);
  }
  if (clean === "js" || clean === "mjs" || clean === "cjs" || clean === "javascript") {
    return LanguageDescription.matchLanguageName(languages, "javascript", true);
  }
  if (clean === "sql") {
    return LanguageDescription.matchLanguageName(languages, "sql", true);
  }
  return null;
}

const SQL_KEYWORDS = [
  "SELECT", "FROM", "WHERE", "JOIN", "LEFT JOIN", "RIGHT JOIN", "INNER JOIN",
  "ON", "AS", "AND", "OR", "NOT", "IN", "LIKE", "IS NULL", "IS NOT NULL",
  "GROUP BY", "ORDER BY", "HAVING", "LIMIT", "OFFSET", "DISTINCT", "ASC", "DESC",
  "INSERT INTO", "VALUES", "UPDATE", "SET", "DELETE FROM", "UNION", "UNION ALL",
  "CASE", "WHEN", "THEN", "ELSE", "END", "COUNT", "SUM", "AVG", "MIN", "MAX",
  "COALESCE", "LOWER", "UPPER", "LENGTH", "TRUE", "FALSE", "NULL",
];

const VOID_HTML_TAGS = new Set([
  "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta",
  "param", "source", "track", "wbr",
]);

const HTML_TAGS = [
  "div", "span", "p", "h1", "h2", "h3", "h4", "h5", "h6", "button", "input",
  "textarea", "select", "option", "form", "label", "table", "thead", "tbody",
  "tr", "th", "td", "ul", "ol", "li", "a", "img", "video", "audio", "source",
  "canvas", "svg", "script", "style", "section", "article", "header", "footer",
  "nav", "main", "aside", "pre", "code", "blockquote", "hr", "br", "details",
  "summary", "dialog", "iframe", "strong", "em", "small",
];

const HTML_ATTRS = [
  "class", "id", "style", "src", "href", "alt", "type", "value", "placeholder",
  "name", "title", "role", "tabindex", "aria-label", "disabled", "checked",
  "readonly", "required", "hidden", "width", "height", "target", "rel",
  "onclick", "oninput", "onchange", "onsubmit", "onkeydown", "onload",
];

const RIDDLENOTE_ROOT_ITEMS: Completion[] = [
  { label: "vault", type: "namespace", detail: "Vault query & index API" },
  { label: "db", type: "function", detail: "db(name) or db.create(path)" },
  { label: "typst", type: "namespace", detail: "Compile, export & format Typst" },
  { label: "pages", type: "function", detail: "pages(filter?) → Promise<Page[]>" },
  { label: "page", type: "function", detail: "page(path) → Promise<Page>" },
  { label: "tasks", type: "function", detail: "tasks(filter?) → Promise<Task[]>" },
  { label: "headings", type: "function", detail: "headings(filter?) → Promise<Heading[]>" },
  { label: "tags", type: "function", detail: "tags() → Promise<Tag[]>" },
  { label: "folders", type: "function", detail: "folders() → Promise<Folder[]>" },
  { label: "current", type: "function", detail: "current() → Promise<Page>" },
  { label: "currentNote", type: "function", detail: "currentNote() → { path }" },
  { label: "on", type: "function", detail: "on(kind, filterOrCb, cb?) → unsubscribe" },
  { label: "onNote", type: "function", detail: "onNote(filterOrCb, cb?) → unsubscribe" },
  { label: "onProperty", type: "function", detail: "onProperty(filterOrCb, cb?) → unsubscribe" },
  { label: "onTag", type: "function", detail: "onTag(tagOrFilter, cb?) → unsubscribe" },
  { label: "onDb", type: "function", detail: "onDb(dbName, cb) → unsubscribe" },
  { label: "onTable", type: "function", detail: "onTable(dbName, table, cb) → unsubscribe" },
  { label: "onColumn", type: "function", detail: "onColumn(dbName, table, column, cb) → unsubscribe" },
  { label: "view", type: "namespace", detail: "Render output in js: blocks" },
  { label: "notebook", type: "namespace", detail: "Share functions within notebook" },
];

const RIDDLENOTE_EVENT_KINDS: Completion[] = [
  { label: "note", type: "constant", detail: "Note create / update / delete" },
  { label: "property", type: "constant", detail: "Frontmatter property added / updated / removed" },
  { label: "tag", type: "constant", detail: "Tag added / removed / linked note updated" },
  { label: "db", type: "constant", detail: "Any change or sync on a .rdb database" },
  { label: "table", type: "constant", detail: "Changes on a specific .rdb table" },
  { label: "column", type: "constant", detail: "Changes on a specific .rdb column" },
];

const RIDDLENOTE_VAULT_ITEMS: Completion[] = [
  { label: "query", type: "method", detail: "query(sql, params?)" },
  { label: "pages", type: "method", detail: "pages(filter?)" },
  { label: "page", type: "method", detail: "page(path)" },
  { label: "tasks", type: "method", detail: "tasks(filter?)" },
  { label: "headings", type: "method", detail: "headings(filter?)" },
  { label: "tags", type: "method", detail: "tags()" },
  { label: "folders", type: "method", detail: "folders()" },
];

const RIDDLENOTE_DB_INSTANCE_ITEMS: Completion[] = [
  { label: "query", type: "method", detail: "query(sql, params?)" },
  { label: "exec", type: "method", detail: "exec(sql, params?)" },
  { label: "tables", type: "method", detail: "tables() → schema" },
  { label: "rows", type: "method", detail: "rows(table, limit?)" },
  { label: "table", type: "method", detail: "table(name) → { rows, onChange, onColumn }" },
  { label: "onChange", type: "method", detail: "onChange(cb) → unsubscribe" },
  { label: "createTable", type: "method", detail: "createTable(name, [{ name, kind }])" },
  { label: "addTable", type: "method", detail: "Alias for createTable" },
  { label: "addColumn", type: "method", detail: "addColumn(table, name, kind, targetTable?, targetColumn?)" },
  { label: "renameTable", type: "method", detail: "renameTable(table, newName)" },
  { label: "dropTable", type: "method", detail: "dropTable(table)" },
  { label: "insertRow", type: "method", detail: "insertRow(table, values)" },
  { label: "updateRow", type: "method", detail: "updateRow(table, rowId, values)" },
  { label: "deleteRow", type: "method", detail: "deleteRow(table, rowId)" },
];

const RIDDLENOTE_DB_TABLE_ITEMS: Completion[] = [
  { label: "rows", type: "method", detail: "rows(limit?) → Promise<Row[]>" },
  { label: "onChange", type: "method", detail: "onChange(cb) → unsubscribe" },
  { label: "onColumn", type: "method", detail: "onColumn(column, cb) → unsubscribe" },
];

const RIDDLENOTE_TYPST_ITEMS: Completion[] = [
  { label: "render", type: "method", detail: "render(sourceOrOpts, opts?) → Promise<{ pages, diagnostics }>" },
  { label: "exportPdf", type: "method", detail: "exportPdf(sourceOrOpts, outPath, opts?) → Promise<{ files, pageCount }>" },
  { label: "exportSvg", type: "method", detail: "exportSvg(sourceOrOpts, outPath, opts?) → Promise<{ files, pageCount }>" },
  { label: "format", type: "method", detail: "format(source) → Promise<string>" },
  { label: "complete", type: "method", detail: "complete(sourceOrOpts, cursor, explicit?)" },
  { label: "hover", type: "method", detail: "hover(sourceOrOpts, cursor)" },
  { label: "definition", type: "method", detail: "definition(sourceOrOpts, cursor)" },
  { label: "initTemplate", type: "method", detail: "initTemplate(spec, targetDir?)" },
];

const RIDDLENOTE_VIEW_ITEMS: Completion[] = [
  { label: "table", type: "method", detail: "table(headers, rows)" },
  { label: "list", type: "method", detail: "list(items)" },
  { label: "header", type: "method", detail: "header(level, text)" },
  { label: "text", type: "method", detail: "text(string)" },
  { label: "markdown", type: "method", detail: "markdown(string)" },
  { label: "html", type: "method", detail: "html(string)" },
];

const RIDDLENOTE_NOTEBOOK_ITEMS: Completion[] = [
  { label: "define", type: "method", detail: "define(name, fn)" },
  { label: "export", type: "method", detail: "export(name, fn)" },
  { label: "call", type: "method", detail: "call(name, ...args)" },
];

const JS_GLOBALS: Completion[] = [
  "riddlenote", "riddle", "window", "document", "console", "fetch", "Promise",
  "Array", "Object", "JSON", "Math", "Date", "Map", "Set", "Number", "String",
  "Boolean", "async", "await", "function", "const", "let", "var", "return",
  "if", "else", "for", "of", "in", "while", "try", "catch", "finally", "throw",
  "new", "true", "false", "null", "undefined",
].map((label) => ({ label, type: /^[A-Z]/.test(label) ? "class" : "keyword" }));

type ActiveLang = "sql" | "js" | "html" | null;

function detectMarkdownBlockLang(ctx: CompletionContext): ActiveLang {
  const doc = ctx.state.doc;
  const pos = ctx.pos;
  const line = doc.lineAt(pos);
  const beforeOnLine = line.text.slice(0, pos - line.from);

  // Inline `sql: ...` or `js: ...`
  const inlineMatch = beforeOnLine.match(/`(sql|js):[ \t]+[^`]*$/);
  if (inlineMatch) return inlineMatch[1] as "sql" | "js";

  // Check fenced code block above cursor
  let openLang: string | null = null;
  for (let n = 1; n <= line.number; n++) {
    const t = doc.line(n).text.trim();
    if (t.startsWith("```")) {
      if (openLang === null) {
        openLang = t.slice(3).trim().replace(/:$/, "").toLowerCase();
      } else {
        openLang = null;
      }
    }
  }
  if (openLang === "sql" || openLang === "sqlite") return "sql";
  if (openLang === "js" || openLang === "javascript") return "js";
  if (openLang === "html" || openLang === "htm") return "html";
  if (openLang !== null) return null;

  // Check if inside <script>...</script>
  const textBefore = doc.sliceString(0, pos);
  const lastScriptOpen = textBefore.toLowerCase().lastIndexOf("<script");
  const lastScriptClose = textBefore.toLowerCase().lastIndexOf("</script>");
  if (lastScriptOpen > lastScriptClose && lastScriptOpen >= 0) {
    const tagEnd = textBefore.indexOf(">", lastScriptOpen);
    if (tagEnd > lastScriptOpen && tagEnd < pos) return "js";
  }

  // Check HTML tag context on current line
  if (/<\/?[a-zA-Z0-9-]*$/.test(beforeOnLine) || /<[a-zA-Z][a-zA-Z0-9-]*\s+[^>]*$/.test(beforeOnLine)) {
    return "html";
  }
  return null;
}

function sqlCompletions(
  ctx: CompletionContext,
  schemas: CachedDbSchema[]
): CompletionResult | null {
  const beforeCursor = ctx.state.sliceDoc(Math.max(0, ctx.pos - 160), ctx.pos);
  const dbDirective = beforeCursor.match(/db\([ \t]*["']?([^"')]*)$/i);
  if (dbDirective) {
    const partial = dbDirective[1];
    return {
      from: ctx.pos - partial.length,
      options: schemas.map((s) => ({
        label: s.baseName,
        type: "constant",
        detail: s.relPath,
      })),
      validFor: /^[^"')]*$/,
    };
  }
  const allTables: Array<CachedDbTable & { source: string }> = [
    ...VIRTUAL_VAULT_TABLES.map((t) => ({ ...t, source: "vault" })),
    ...schemas.flatMap((s) =>
      s.tables.map((t) => ({ ...t, source: s.shortName }))
    ),
  ];

  // After table. -> columns of that table
  const dotMatch = ctx.matchBefore(/([A-Za-z_][A-Za-z0-9_]*)\.[A-Za-z0-9_]*$/);
  if (dotMatch) {
    const tableRef = dotMatch.text.split(".")[0].toLowerCase();
    const matched = allTables.find((t) => t.name.toLowerCase() === tableRef);
    const cols = matched
      ? matched.columns
      : allTables.flatMap((t) => t.columns);
    const seen = new Set<string>();
    const options: Completion[] = [];
    for (const c of cols) {
      if (seen.has(c.name)) continue;
      seen.add(c.name);
      options.push({
        label: c.name,
        type: "property",
        detail: matched ? `${matched.name} (${c.kind})` : c.kind,
        boost: 5,
      });
    }
    return {
      from: dotMatch.from + dotMatch.text.lastIndexOf(".") + 1,
      options,
      validFor: /^[A-Za-z0-9_]*$/,
    };
  }

  const word = ctx.matchBefore(/[A-Za-z_][A-Za-z0-9_]*/);
  if (!word && !ctx.explicit) return null;

  const docText = ctx.state.doc.toString().toLowerCase();
  const options: Completion[] = [];
  const seen = new Set<string>();

  for (const t of allTables) {
    const key = `t:${t.name}`;
    if (!seen.has(key)) {
      seen.add(key);
      options.push({
        label: t.name,
        type: "class",
        detail: `table (${t.source})`,
        boost: 4,
      });
    }
    if (docText.includes(t.name.toLowerCase())) {
      for (const c of t.columns) {
        const cKey = `c:${c.name}`;
        if (!seen.has(cKey)) {
          seen.add(cKey);
          options.push({
            label: c.name,
            type: "property",
            detail: `${t.name}.${c.name} (${c.kind})`,
            boost: 3,
          });
        }
      }
    }
  }

  for (const kw of SQL_KEYWORDS) {
    options.push({ label: kw, type: "keyword", detail: "SQL", boost: 1 });
  }

  return {
    from: word ? word.from : ctx.pos,
    options,
    validFor: /^[A-Za-z0-9_]*$/,
  };
}

function jsCompletions(
  ctx: CompletionContext,
  schemas: CachedDbSchema[]
): CompletionResult | null {
  const before = ctx.state.doc.sliceString(Math.max(0, ctx.pos - 160), ctx.pos);

  const findSchema = (name: string) => {
    const wanted = name.toLowerCase();
    return schemas.find(
      (s) =>
        s.shortName.toLowerCase() === wanted ||
        s.baseName.toLowerCase() === wanted ||
        s.relPath.toLowerCase() === wanted
    );
  };

  // Inside riddlenote.on("...") -> event kind completions
  const eventKindMatch = before.match(/(?:riddlenote|riddle)\.on\(\s*["']([^"']*)$/);
  if (eventKindMatch) {
    return {
      from: ctx.pos - eventKindMatch[1].length,
      options: RIDDLENOTE_EVENT_KINDS,
      validFor: /^[^"']*$/,
    };
  }

  // Inside riddlenote.db("..."), onDb("..."), onTable("..."), onColumn("...")
  const dbNameMatch = before.match(
    /(?:riddlenote|riddle)\.(?:db|onDb|onTable|onColumn)\(\s*["']([^"']*)$/
  );
  if (dbNameMatch) {
    return {
      from: ctx.pos - dbNameMatch[1].length,
      options: schemas.map((s) => ({
        label: s.shortName,
        type: "file",
        detail: s.relPath,
        boost: 5,
      })),
      validFor: /^[^"']*$/,
    };
  }

  // Inside riddlenote.db("name").table("tbl").onColumn("...") or riddlenote.onColumn("name", "tbl", "...")
  const colNameMatch =
    before.match(
      /(?:riddlenote|riddle)\.db\(\s*["']([^"']+)["']\s*\)\.table\(\s*["']([^"']+)["']\s*\)\.onColumn\(\s*["']([^"']*)$/
    ) ??
    before.match(
      /(?:riddlenote|riddle)\.onColumn\(\s*["']([^"']+)["']\s*,\s*["']([^"']+)["']\s*,\s*["']([^"']*)$/
    );
  if (colNameMatch) {
    const schema = findSchema(colNameMatch[1]);
    const table = schema?.tables.find((t) => t.name.toLowerCase() === colNameMatch[2].toLowerCase());
    return {
      from: ctx.pos - colNameMatch[3].length,
      options: (table?.columns ?? []).map((c) => ({
        label: c.name,
        type: "property",
        detail: `${table?.name ?? "table"} (${c.kind})`,
        boost: 5,
      })),
      validFor: /^[^"']*$/,
    };
  }

  // Inside riddlenote.db("name").rows("...") / .table("...") or onTable("name", "...") / onColumn("name", "...")
  const tableNameMatch =
    before.match(
      /(?:riddlenote|riddle)\.db\(\s*["']([^"']+)["']\s*\)\.(?:rows|table)\(\s*["']([^"']*)$/
    ) ??
    before.match(
      /(?:riddlenote|riddle)\.(?:onTable|onColumn)\(\s*["']([^"']+)["']\s*,\s*["']([^"']*)$/
    );
  if (tableNameMatch) {
    const schema = findSchema(tableNameMatch[1]);
    const tables = schema?.tables ?? [];
    return {
      from: ctx.pos - tableNameMatch[2].length,
      options: tables.map((t) => ({
        label: t.name,
        type: "class",
        detail: `${schema?.shortName ?? "db"} (${t.columns.length} cols)`,
        boost: 5,
      })),
      validFor: /^[^"']*$/,
    };
  }

  // Member completions on riddlenote.db("...").table("...").*
  const dbTableMember = before.match(
    /(?:riddlenote|riddle)\.db\([^)]*\)\.table\([^)]*\)\.([A-Za-z_$]*)$/
  );
  if (dbTableMember) {
    return {
      from: ctx.pos - dbTableMember[1].length,
      options: RIDDLENOTE_DB_TABLE_ITEMS,
      validFor: /^[A-Za-z0-9_$]*$/,
    };
  }

  // Member completions on riddlenote.* / riddle.*
  const dbInstMember = before.match(/(?:riddlenote|riddle)\.db\([^)]*\)\.([A-Za-z_$]*)$/);
  if (dbInstMember) {
    return {
      from: ctx.pos - dbInstMember[1].length,
      options: RIDDLENOTE_DB_INSTANCE_ITEMS,
      validFor: /^[A-Za-z0-9_$]*$/,
    };
  }

  const dbStaticMember = before.match(/(?:riddlenote|riddle)\.db\.([A-Za-z_$]*)$/);
  if (dbStaticMember) {
    return {
      from: ctx.pos - dbStaticMember[1].length,
      options: [{ label: "create", type: "method", detail: "create(path) → create .rdb file" }],
      validFor: /^[A-Za-z0-9_$]*$/,
    };
  }

  const nsMember = before.match(/(?:riddlenote|riddle)\.(vault|view|notebook|typst)\.([A-Za-z_$]*)$/);
  if (nsMember) {
    const options =
      nsMember[1] === "vault"
        ? RIDDLENOTE_VAULT_ITEMS
        : nsMember[1] === "view"
          ? RIDDLENOTE_VIEW_ITEMS
          : nsMember[1] === "typst"
            ? RIDDLENOTE_TYPST_ITEMS
            : RIDDLENOTE_NOTEBOOK_ITEMS;
    return {
      from: ctx.pos - nsMember[2].length,
      options,
      validFor: /^[A-Za-z0-9_$]*$/,
    };
  }

  const rootMember = before.match(/(?:window\.)?(?:riddlenote|riddle)\.([A-Za-z_$]*)$/);
  if (rootMember) {
    return {
      from: ctx.pos - rootMember[1].length,
      options: RIDDLENOTE_ROOT_ITEMS,
      validFor: /^[A-Za-z0-9_$]*$/,
    };
  }

  // Inside db("name").query("...") or db.exec("...") -> SQL completions!
  const inlineSqlMatch = before.match(/\.(?:query|exec)\(\s*["'`]([^"'`]*)$/);
  if (inlineSqlMatch) {
    return sqlCompletions(ctx, schemas);
  }

  const word = ctx.matchBefore(/[A-Za-z_$][A-Za-z0-9_$]*/);
  if (!word && !ctx.explicit) return null;
  return {
    from: word ? word.from : ctx.pos,
    options: JS_GLOBALS,
    validFor: /^[A-Za-z0-9_$]*$/,
  };
}

function findLastUnclosedTag(textBefore: string): string | null {
  const stack: string[] = [];
  const re = /<\/?([a-zA-Z][a-zA-Z0-9-]*)(?:\s[^>]*)?(\/?)>/g;
  let m: RegExpExecArray | null;
  while ((m = re.exec(textBefore)) !== null) {
    const full = m[0];
    const tag = m[1].toLowerCase();
    const selfClosing = m[2] === "/";
    if (full.startsWith("</")) {
      const idx = stack.lastIndexOf(tag);
      if (idx >= 0) stack.splice(idx, 1);
    } else if (!selfClosing && !VOID_HTML_TAGS.has(tag)) {
      stack.push(tag);
    }
  }
  return stack.length ? stack[stack.length - 1] : null;
}

function htmlCompletions(ctx: CompletionContext): CompletionResult | null {
  const line = ctx.state.doc.lineAt(ctx.pos);
  const beforeOnLine = line.text.slice(0, ctx.pos - line.from);

  // Closing tag </...
  const closeMatch = beforeOnLine.match(/<\/([a-zA-Z0-9-]*)$/);
  if (closeMatch) {
    const textBefore = ctx.state.doc.sliceString(0, ctx.pos - closeMatch[0].length);
    const unclosed = findLastUnclosedTag(textBefore);
    const options: Completion[] = [];
    if (unclosed) {
      options.push({ label: `${unclosed}>`, displayLabel: unclosed, type: "keyword", detail: "close tag", boost: 10 });
    }
    for (const tag of HTML_TAGS) {
      if (tag !== unclosed && !VOID_HTML_TAGS.has(tag)) {
        options.push({ label: `${tag}>`, displayLabel: tag, type: "keyword" });
      }
    }
    return {
      from: ctx.pos - closeMatch[1].length,
      options,
      validFor: /^[a-zA-Z0-9-]*$/,
    };
  }

  // Opening tag <...
  const openMatch = beforeOnLine.match(/<([a-zA-Z0-9-]*)$/);
  if (openMatch) {
    return {
      from: ctx.pos - openMatch[1].length,
      options: HTML_TAGS.map((tag) =>
        VOID_HTML_TAGS.has(tag)
          ? snippetCompletion(`${tag} #{$1}>`, { label: tag, type: "keyword", detail: "void tag" })
          : snippetCompletion(`${tag}>#{}</${tag}>`, { label: tag, type: "keyword", detail: `<${tag}>` })
      ),
      validFor: /^[a-zA-Z0-9-]*$/,
    };
  }

  // Attribute inside opening tag
  const attrMatch = beforeOnLine.match(/<[a-zA-Z][a-zA-Z0-9-]*\s+[^>]*\b([a-zA-Z-]*)$/);
  if (attrMatch) {
    return {
      from: ctx.pos - attrMatch[1].length,
      options: HTML_ATTRS.map((attr) => ({
        label: attr,
        type: "property",
        apply: `${attr}=""`,
      })),
      validFor: /^[a-zA-Z-]*$/,
    };
  }

  return null;
}

function emmetCompletion(
  ctx: CompletionContext,
  standaloneLang?: "sql" | "js" | "html" | null
): CompletionResult | null {
  if (standaloneLang === "js" || standaloneLang === "sql") return null;
  const line = ctx.state.doc.lineAt(ctx.pos);
  const before = line.text.slice(0, ctx.pos - line.from);
  const rawAbbr = extractEmmetAbbr(before);
  if (!rawAbbr) return null;
  if (
    standaloneLang !== "html" &&
    rawAbbr !== "!" &&
    !/[.#\[{>*+]/.test(rawAbbr)
  ) {
    return null;
  }
  if (standaloneLang !== "html" && /^#[a-zA-Z0-9_-]*$/.test(rawAbbr)) return null;
  if (standaloneLang !== "html" && rawAbbr === "#") return null;
  const indent = line.text.match(/^\s*/)?.[0] ?? "";
  const expanded = expandEmmetSegment(rawAbbr, indent);
  const from = ctx.pos - rawAbbr.length;
  const options: Completion[] = [];

  if (expanded) {
    const preview = expanded.text.replace(/\s+/g, " ").trim().slice(0, 44);
    options.push({
      label: rawAbbr,
      detail: `Emmet: ${preview}`,
      type: "snippet",
      boost: 10,
      apply: (view, _completion, applyFrom, applyTo) => {
        const currentAbbr = view.state.doc.sliceString(applyFrom, applyTo);
        const curExpanded = expandEmmetSegment(currentAbbr, indent) ?? expanded;
        view.dispatch({
          changes: { from: applyFrom, to: applyTo, insert: curExpanded.text },
          selection: { anchor: applyFrom + curExpanded.cursorOffset },
        });
      },
    });
  }

  // In standalone .html files, also suggest matching HTML tag names for bare words (e.g. "di" -> div, dialog)
  if (standaloneLang === "html" && /^[a-zA-Z][a-zA-Z0-9-]*$/.test(rawAbbr)) {
    const lower = rawAbbr.toLowerCase();
    for (const tag of HTML_TAGS) {
      if (tag === lower || !tag.startsWith(lower)) continue;
      const insert = VOID_HTML_TAGS.has(tag) ? `<${tag}>` : `<${tag}></${tag}>`;
      const cursorOff = VOID_HTML_TAGS.has(tag) ? insert.length : tag.length + 2;
      options.push({
        label: tag,
        detail: `HTML: ${insert}`,
        type: "keyword",
        boost: 8,
        apply: (view, _completion, applyFrom, applyTo) => {
          view.dispatch({
            changes: { from: applyFrom, to: applyTo, insert },
            selection: { anchor: applyFrom + cursorOff },
          });
        },
      });
    }
  }

  if (options.length === 0) return null;
  return { from, options, validFor: /^[a-zA-Z0-9_.#\-*\[\]{}=/"'>$+:]*$/ };
}

export function embeddedIdeCompletionSource(
  ctx: CompletionContext,
  options: {
    standaloneLang?: "sql" | "js" | "html" | null;
    getVaultEntries: () => VaultEntry[];
    getVaultPath?: () => string;
  }
): CompletionResult | null {
  const vaultPath = options.getVaultPath?.() ?? "";
  const schemas = vaultPath ? loadVaultDbSchemas(vaultPath, options.getVaultEntries()) : [];

  let lang: ActiveLang = options.standaloneLang ?? null;
  if (!lang) {
    lang = detectMarkdownBlockLang(ctx);
  } else if (lang === "html") {
    // Switch to JS completions inside <script> tags of standalone .html files
    const textBefore = ctx.state.doc.sliceString(0, ctx.pos).toLowerCase();
    const lastOpen = textBefore.lastIndexOf("<script");
    const lastClose = textBefore.lastIndexOf("</script>");
    if (lastOpen > lastClose && lastOpen >= 0) {
      const tagEnd = textBefore.indexOf(">", lastOpen);
      if (tagEnd > lastOpen && tagEnd < ctx.pos) lang = "js";
    }
  }

  if (lang === "sql") return sqlCompletions(ctx, schemas);
  if (lang === "js") return jsCompletions(ctx, schemas);
  if (lang === "html") {
    return htmlCompletions(ctx) ?? emmetCompletion(ctx, options.standaloneLang);
  }

  // Also show Emmet preview suggestions in Markdown outside <script>/<style> and code fences
  const textBefore = ctx.state.doc.sliceString(0, ctx.pos).toLowerCase();
  const lastStyleOpen = textBefore.lastIndexOf("<style");
  const lastStyleClose = textBefore.lastIndexOf("</style>");
  if (lastStyleOpen > lastStyleClose && lastStyleOpen >= 0) return null;
  return emmetCompletion(ctx, options.standaloneLang);
}

const HTML_BOILERPLATE = [
  "<!doctype html>",
  '<html lang="en">',
  "<head>",
  '  <meta charset="utf-8">',
  '  <meta name="viewport" content="width=device-width, initial-scale=1">',
  "  <title>Document</title>",
  "</head>",
  "<body>",
  "  ",
  "</body>",
  "</html>",
].join("\n");

function renderEmmetNode(raw: string, index = 0): { open: string; close: string; text: string; voidTag: boolean } | null {
  let s = raw.trim();
  if (!s) return null;

  let text = "";
  const textMatch = s.match(/\{([^}]*)\}/);
  if (textMatch) {
    text = textMatch[1].replaceAll("$", String(index + 1));
    s = s.replace(textMatch[0], "");
  }

  const attrs: string[] = [];
  s = s.replace(/\[([^\]]+)\]/g, (_m, inner: string) => {
    const parts = inner.trim().match(/[a-zA-Z_:][\w:.-]*(?:=(?:"[^"]*"|'[^']*'|[^\s]+))?/g) ?? [];
    for (const part of parts) {
      const eq = part.indexOf("=");
      if (eq < 0) {
        attrs.push(part);
      } else {
        const k = part.slice(0, eq);
        let v = part.slice(eq + 1);
        if (!((v.startsWith('"') && v.endsWith('"')) || (v.startsWith("'") && v.endsWith("'")))) {
          v = `"${v}"`;
        }
        attrs.push(`${k}=${v.replaceAll("$", String(index + 1))}`);
      }
    }
    return "";
  });

  let tag = "div";
  const tagMatch = s.match(/^([a-zA-Z][a-zA-Z0-9-]*)/);
  if (tagMatch) {
    tag = tagMatch[1].toLowerCase();
    s = s.slice(tagMatch[0].length);
  }

  const idMatch = s.match(/#([a-zA-Z0-9_-]+)/);
  if (idMatch) {
    attrs.unshift(`id="${idMatch[1].replaceAll("$", String(index + 1))}"`);
    s = s.replace(idMatch[0], "");
  }

  const classes: string[] = [];
  s = s.replace(/\.([a-zA-Z0-9_-]+)/g, (_m, cls: string) => {
    classes.push(cls.replaceAll("$", String(index + 1)));
    return "";
  });
  if (classes.length) {
    attrs.unshift(`class="${classes.join(" ")}"`);
  }

  if (s.trim()) return null;

  const attrStr = attrs.length ? ` ${attrs.join(" ")}` : "";
  if (VOID_HTML_TAGS.has(tag)) {
    return { open: `<${tag}${attrStr}>`, close: "", text: "", voidTag: true };
  }
  return { open: `<${tag}${attrStr}>`, close: `</${tag}>`, text, voidTag: false };
}

function expandEmmetSegment(expr: string, indent: string): { text: string; cursorOffset: number } | null {
  if (expr === "!") {
    const marker = "<body>\n  ";
    const idx = HTML_BOILERPLATE.indexOf(marker);
    return {
      text: HTML_BOILERPLATE.replace(/\n/g, `\n${indent}`),
      cursorOffset: idx >= 0 ? idx + marker.length + indent.length * HTML_BOILERPLATE.slice(0, idx + marker.length).split("\n").length - indent.length : HTML_BOILERPLATE.length,
    };
  }

  const siblings = expr.split("+");
  const outParts: string[] = [];
  let cursorOffset = -1;

  for (const sib of siblings) {
    const chain = sib.split(">");
    const renderLevel = (level: number, depth: number, outerIdx: number): string | null => {
      const token = chain[level]?.trim();
      if (!token) return null;
      const multMatch = token.match(/\*(\d+)(?=(?:\{[^}]*\}|\[[^\]]*\])*$)/);
      const count = multMatch ? Math.min(50, Math.max(1, parseInt(multMatch[1], 10))) : 1;
      const nodeExpr = multMatch
        ? token.slice(0, multMatch.index) + token.slice((multMatch.index ?? 0) + multMatch[0].length)
        : token;
      const lines: string[] = [];
      for (let i = 0; i < count; i++) {
        const idx = count > 1 ? i : outerIdx;
        const node = renderEmmetNode(nodeExpr, idx);
        if (!node) return null;
        const pad = indent + "  ".repeat(depth);
        if (level === chain.length - 1) {
          lines.push(node.voidTag ? `${pad}${node.open}` : `${pad}${node.open}${node.text}${node.close}`);
        } else if (node.voidTag) {
          return null;
        } else {
          const child = renderLevel(level + 1, depth + 1, idx);
          if (child === null) return null;
          lines.push(`${pad}${node.open}\n${child}\n${pad}${node.close}`);
        }
      }
      return lines.join("\n");
    };
    const rendered = renderLevel(0, 0, 0);
    if (rendered === null) return null;
    outParts.push(rendered);
  }

  const full = outParts.join("\n").slice(indent.length);
  const firstEmpty = full.indexOf("><");
  cursorOffset = firstEmpty >= 0 ? firstEmpty + 1 : full.length;
  return { text: full, cursorOffset };
}

function extractEmmetAbbr(before: string): string | null {
  let i = before.length - 1;
  let bracketDepth = 0;
  let braceDepth = 0;
  while (i >= 0) {
    const ch = before[i];
    if (ch === "]") bracketDepth++;
    else if (ch === "[" && bracketDepth > 0) bracketDepth--;
    else if (ch === "}") braceDepth++;
    else if (ch === "{" && braceDepth > 0) braceDepth--;
    else if (/\s/.test(ch) && bracketDepth === 0 && braceDepth === 0) break;
    i--;
  }
  const candidate = before.slice(i + 1);
  if (!candidate) return null;
  if (candidate === "!" || /^[a-zA-Z.#]/.test(candidate)) return candidate;
  return null;
}

function isInHtmlEmmetContext(view: EditorView, standaloneLang?: "sql" | "js" | "html" | null): boolean {
  const pos = view.state.selection.main.head;
  if (standaloneLang === "js" || standaloneLang === "sql") return false;
  const textBefore = view.state.doc.sliceString(0, pos).toLowerCase();
  const lastScriptOpen = textBefore.lastIndexOf("<script");
  const lastScriptClose = textBefore.lastIndexOf("</script>");
  if (lastScriptOpen > lastScriptClose && lastScriptOpen >= 0) return false;
  const lastStyleOpen = textBefore.lastIndexOf("<style");
  const lastStyleClose = textBefore.lastIndexOf("</style>");
  if (lastStyleOpen > lastStyleClose && lastStyleOpen >= 0) return false;
  return true;
}

export function tryExpandEmmet(
  view: EditorView,
  standaloneLang?: "sql" | "js" | "html" | null
): boolean {
  const sel = view.state.selection.main;
  if (!sel.empty || !isInHtmlEmmetContext(view, standaloneLang)) return false;
  const line = view.state.doc.lineAt(sel.head);
  const before = line.text.slice(0, sel.head - line.from);
  const rawAbbr = extractEmmetAbbr(before);
  if (!rawAbbr) return false;
  // Don't hijack plain prose words in Markdown unless in a standalone .html file.
  if (
    standaloneLang !== "html" &&
    rawAbbr !== "!" &&
    !/[.#\[{>*+]/.test(rawAbbr)
  ) {
    return false;
  }
  // Avoid expanding Markdown headings like `# Title` (no Emmet operator after `#`).
  if (standaloneLang !== "html" && rawAbbr === "#") return false;
  const from = sel.head - rawAbbr.length;
  const indent = line.text.match(/^\s*/)?.[0] ?? "";
  const expanded = expandEmmetSegment(rawAbbr, indent);
  if (!expanded) return false;
  view.dispatch({
    changes: { from, to: sel.head, insert: expanded.text },
    selection: { anchor: from + expanded.cursorOffset },
  });
  return true;
}

export function createStandaloneCodeIdeExtension(options: {
  ext: string;
  getVaultEntries: () => VaultEntry[];
  getVaultPath: () => string;
}): { extensions: Extension[]; loadLanguage: (view: EditorView) => void } {
  const langCompartment = new Compartment();
  const cleanExt = options.ext.toLowerCase();
  const standaloneLang: "sql" | "js" | "html" | null =
    cleanExt === "sql"
      ? "sql"
      : cleanExt === "html" || cleanExt === "htm"
        ? "html"
        : cleanExt === "js" || cleanExt === "mjs" || cleanExt === "cjs"
          ? "js"
          : null;

  const extensions: Extension[] = [
    langCompartment.of([]),
    autocompleteTheme,
    autocompletion({
      activateOnTyping: true,
      selectOnOpen: true,
      closeOnBlur: true,
      maxRenderedOptions: 40,
      override: [
        (ctx) =>
          embeddedIdeCompletionSource(ctx, {
            standaloneLang,
            getVaultEntries: options.getVaultEntries,
            getVaultPath: options.getVaultPath,
          }),
      ],
    }),
    Prec.highest(
      keymap.of([
        { key: "Tab", run: (view) => acceptCompletion(view) || tryExpandEmmet(view, standaloneLang) },
        { key: "Enter", run: acceptCompletion },
        ...completionKeymap,
      ])
    ),
  ];

  const loadLanguage = (view: EditorView) => {
    const desc = matchStandaloneLanguage(cleanExt);
    if (!desc) return;
    void desc.load().then((support) => {
      if (view.dom.isConnected) {
        view.dispatch({ effects: langCompartment.reconfigure(support) });
      }
    });
  };

  return { extensions, loadLanguage };
}
