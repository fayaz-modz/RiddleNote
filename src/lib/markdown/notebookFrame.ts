import { buildRiddlenoteShimScript } from "./riddle";

export interface NotebookFrontmatterEntry {
  key: string;
  value: string;
}

/**
 * Decide whether a rendered Markdown note should run inside a single isolated
 * notebook iframe (one document, one JS realm, separate from the main app).
 *
 * Defaults to true when JS is allowed and the note contains an executable
 * `js:` block/inline expression or an inline `<script>` tag. Can be forced on
 * or off via frontmatter `notebook: true` / `notebook: false`.
 */
export function shouldUseNotebookFrame(
  rawContent: string,
  allowInlineJs: boolean,
  frontmatter?: NotebookFrontmatterEntry[]
): boolean {
  if (!allowInlineJs) return false;
  const fm = frontmatter?.find((p) => p.key.trim().toLowerCase() === "notebook");
  if (fm) {
    const v = fm.value.trim().toLowerCase();
    if (v === "false" || v === "no" || v === "0" || v === "off") return false;
    if (v === "true" || v === "yes" || v === "1" || v === "on") return true;
  }
  if (/```js:[ \t]*\r?\n/.test(rawContent)) return true;
  if (/`js:[ \t]+[^`\n]+`/.test(rawContent)) return true;
  if (/<script[\s>]/i.test(rawContent)) return true;
  return false;
}

/**
 * Snapshot the active app's CSS cascade (base, component, plugin, theme,
 * settings, and user layers) plus root attributes/tokens so the sandboxed
 * notebook iframe renders with the exact same theme and plugin styles.
 */
export function collectNotebookStyles(): { css: string; colorScheme: string; rootAttrs: Record<string, string> } {
  if (typeof document === "undefined") {
    return { css: "", colorScheme: "light", rootAttrs: {} };
  }
  const root = document.documentElement;
  const colorScheme = root.getAttribute("data-color-scheme") ?? "light";
  const rootAttrs: Record<string, string> = {};
  for (const attr of Array.from(root.attributes)) {
    if (attr.name.startsWith("data-") || attr.name === "class") {
      rootAttrs[attr.name] = attr.value;
    }
  }

  const chunks: string[] = [];
  for (const sheet of Array.from(document.styleSheets)) {
    try {
      const rules = sheet.cssRules;
      if (!rules) continue;
      const parts: string[] = [];
      for (let i = 0; i < rules.length; i++) {
        parts.push(rules[i].cssText);
      }
      if (parts.length) chunks.push(parts.join("\n"));
    } catch {
      // Cross-origin stylesheet cannot be read; skip cleanly.
    }
  }

  const rootInline = root.getAttribute("style")?.trim();
  if (rootInline) {
    chunks.push(`:root { ${rootInline} }`);
  }

  return {
    css: chunks.join("\n"),
    colorScheme,
    rootAttrs,
  };
}

function hasTopLevelReturnOrAwait(code: string): boolean {
  let depth = 0;
  let quote: string | null = null;
  for (let i = 0; i < code.length; i++) {
    const ch = code[i];
    const next = code[i + 1];
    if (quote) {
      if (ch === "\\") { i++; continue; }
      if (ch === quote) quote = null;
      continue;
    }
    if (ch === "/" && next === "/") {
      while (i < code.length && code[i] !== "\n") i++;
      continue;
    }
    if (ch === "/" && next === "*") {
      i += 2;
      while (i < code.length && !(code[i] === "*" && code[i + 1] === "/")) i++;
      i++;
      continue;
    }
    if (ch === "'" || ch === '"' || ch === "`") {
      quote = ch;
      continue;
    }
    if (ch === "{") { depth++; continue; }
    if (ch === "}") { depth = Math.max(0, depth - 1); continue; }
    if (depth === 0 && (i === 0 || !/[A-Za-z0-9_$]/.test(code[i - 1]))) {
      const rest = code.slice(i);
      if (/^(?:return|await)(?![A-Za-z0-9_$])/.test(rest)) return true;
    }
  }
  return false;
}

/**
 * Transform rendered note HTML so:
 *  - All Markdown HTML (including `<span id="...">`) stays in one DOM.
 *  - Fenced `js:` blocks and inline `js:` expressions execute in-place inside
 *    that exact same document/JS realm, targeting their own result slots.
 *  - Embedded HTML iframes (`![[...]]`) are left untouched as separate nested
 *    `<iframe sandbox="allow-scripts">` contexts.
 */
function instrumentNotebookHtml(renderedHtml: string): string {
  if (typeof DOMParser === "undefined") return renderedHtml;
  const doc = new DOMParser().parseFromString(
    `<!doctype html><html><body>${renderedHtml}</body></html>`,
    "text/html"
  );

  // Convert fenced ```js: blocks into result slot + inline script in the same realm.
  let slotIdx = 0;
  for (const block of Array.from(doc.querySelectorAll<HTMLElement>('.rn-js-block[data-rn-js="true"]'))) {
    const srcEl = block.querySelector("pre.rn-js-src");
    const code = (srcEl?.textContent ?? "").trim();
    const id = `rn-js-slot-${++slotIdx}`;

    const slot = doc.createElement("div");
    slot.className = "rn-js-result";
    slot.id = id;
    slot.setAttribute("data-rn-js-slot", String(slotIdx));
    block.replaceChildren(slot);

    if (code) {
      const script = doc.createElement("script");
      script.textContent = wrapNotebookJsBlock(code, id, false);
      block.appendChild(script);
    }
  }

  // Convert inline `js: <expr>` spans into inline result slot + script.
  for (const span of Array.from(doc.querySelectorAll<HTMLElement>('.rn-js-inline[data-rn-js-inline="true"]'))) {
    const srcEl = span.querySelector("code.rn-js-src-inline");
    const code = (srcEl?.textContent ?? "").trim();
    const id = `rn-js-slot-${++slotIdx}`;

    const slot = doc.createElement("span");
    slot.className = "rn-js-result";
    slot.id = id;
    slot.setAttribute("data-rn-js-slot", String(slotIdx));
    span.replaceChildren(slot);

    if (code) {
      const script = doc.createElement("script");
      script.textContent = wrapNotebookJsBlock(code, id, true);
      span.appendChild(script);
    }
  }

  return doc.body.innerHTML;
}

function wrapNotebookJsBlock(code: string, slotId: string, expr: boolean): string {
  const safeCode = (expr ? `return (${code})` : code).replaceAll("</script", "<\\/script");
  const isAsync = expr || hasTopLevelReturnOrAwait(safeCode);
  const slotRef = `document.getElementById(${JSON.stringify(slotId)})`;

  if (isAsync) {
    return `(async () => {
  const __slot = ${slotRef};
  const riddlenote = window.__rnScopeView ? window.__rnScopeView(__slot) : window.riddlenote;
  const riddle = riddlenote;
  try {
    const __r = await (async () => {
${safeCode}
    })();
    if (__slot && __slot.dataset.rnViewed !== "1" && __r !== undefined) {
      window.__rnRenderAuto && window.__rnRenderAuto(__slot, __r);
    }
  } catch (e) {
    window.__rnRenderError && window.__rnRenderError(__slot, e);
  }
})();`;
  }

  return `(() => {
  const __slot = ${slotRef};
  const riddlenote = window.__rnScopeView ? window.__rnScopeView(__slot) : window.riddlenote;
  const riddle = riddlenote;
  try {
${safeCode}
  } catch (e) {
    window.__rnRenderError && window.__rnRenderError(__slot, e);
  }
})();`;
}

export interface BuildNotebookSrcdocOptions {
  frameId: string;
  notebookId: string;
  relPath: string;
  renderedHtml: string;
  noteCssClasses?: string[];
}

export function buildNotebookSrcdoc(opts: BuildNotebookSrcdocOptions): string {
  const { frameId, notebookId, relPath, renderedHtml, noteCssClasses = [] } = opts;
  const { css, colorScheme, rootAttrs } = collectNotebookStyles();

  const htmlAttrStr = Object.entries(rootAttrs)
    .map(([k, v]) => ` ${k}="${v.replace(/"/g, "&quot;")}"`)
    .join("");

  const safeCss = css.replaceAll("</style", "<\\/style");
  const bodyHtml = instrumentNotebookHtml(renderedHtml);
  const proseClasses = ["rn-prose", ...noteCssClasses].join(" ");

  const riddleShim = buildRiddlenoteShimScript(relPath, { frameId, notebookId }).replaceAll(
    "</script",
    "<\\/script"
  );

  // Runtime helpers inside the notebook realm:
  //  - slot-aware `riddlenote.view.*`
  //  - readable WebKit-safe error formatting (`e.name: e.message` + stack)
  //  - vault asset resolver (`img[src]` etc.)
  //  - `sql:` block hydration via `riddlenote.vault.query`
  //  - wikilink & task checkbox forwarding to host
  //  - auto-resize reporting via `rn-iframe-height`
  //  - live theme CSS updates via `rn-nb-theme`
  const runtimeScript = `(() => {
  const __frameId = ${JSON.stringify(frameId)};
  let __activeSlot = null;
  window.__rnSetViewTarget = (el) => {
    const prev = __activeSlot;
    __activeSlot = el || null;
    return prev;
  };
  function __esc(s) {
    return String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
  }
  function __fmtVal(v) {
    if (v === null || v === undefined) return "";
    if (typeof v === "boolean") return v ? "true" : "false";
    if (typeof v === "number" || typeof v === "string") return String(v);
    if (typeof v === "object") {
      if ("$ref_uuid" in v || "$ref" in v) return __fmtVal(v.key ?? v.$ref);
      if ("$bytes" in v) return "(blob)";
      if ("uuid" in v && "key" in v) return __fmtVal(v.key);
      return JSON.stringify(v);
    }
    return String(v);
  }
  function __formatErr(e) {
    if (!e || typeof e !== "object") return String(e);
    const name = e.name ? String(e.name) + ": " : "";
    const message = e.message ? String(e.message) : String(e);
    const head = name + message;
    const stack = e.stack ? String(e.stack) : "";
    if (stack && (!e.message || stack.indexOf(String(e.message)) === -1)) {
      return head + "\\n" + stack;
    }
    return stack || head;
  }
  function __targetSlot(explicit) {
    return explicit || __activeSlot || document.body;
  }
  function __renderError(slot, e) {
    const el = __targetSlot(slot);
    if (!el) return;
    if (el.dataset) el.dataset.rnViewed = "1";
    const div = document.createElement("div");
    div.className = "rn-sql-error";
    div.textContent = __formatErr(e);
    el.replaceChildren(div);
  }
  function __buildTable(headers, rows) {
    const scroll = document.createElement("div");
    scroll.className = "rn-sql-table-scroll";
    const table = document.createElement("table");
    table.className = "rn-sql-table";
    const thead = document.createElement("thead");
    const trHead = document.createElement("tr");
    for (const h of headers || []) {
      const th = document.createElement("th");
      th.textContent = __fmtVal(h);
      trHead.appendChild(th);
    }
    thead.appendChild(trHead);
    const tbody = document.createElement("tbody");
    for (const r of rows || []) {
      const tr = document.createElement("tr");
      const vals = Array.isArray(r) ? r : (headers || []).map((h) => r ? r[h] : "");
      for (const v of vals) {
        const td = document.createElement("td");
        td.textContent = __fmtVal(v);
        tr.appendChild(td);
      }
      tbody.appendChild(tr);
    }
    table.append(thead, tbody);
    scroll.appendChild(table);
    return scroll;
  }
  function __renderMarkdownTable(md) {
    const html = String(md ?? "")
      .replace(/\\|([^\\n]+)\\|\\n\\|([\\s|:-]+)\\|\\n((?:\\|[^\\n]+\\|\\n?)*)/g, (_m, h, _s, b) => {
        const hs = h.split("|").map((x) => "<th>" + __esc(x.trim()) + "</th>").join("");
        const rs = b.trim().split("\\n").filter(Boolean).map((line) => {
          const cs = line.replace(/^\\||\\|$/g, "").split("|").map((x) => "<td>" + __esc(x.trim()) + "</td>").join("");
          return "<tr>" + cs + "</tr>";
        }).join("");
        return '<div class="rn-sql-table-scroll"><table class="rn-sql-table"><thead><tr>' + hs + "</tr></thead><tbody>" + rs + "</tbody></table></div>";
      })
      .replace(/^#### (.+)$/gm, "<h4>$1</h4>")
      .replace(/^### (.+)$/gm, "<h3>$1</h3>")
      .replace(/^## (.+)$/gm, "<h2>$1</h2>")
      .replace(/^# (.+)$/gm, "<h1>$1</h1>");
    return html;
  }
  function __renderAuto(slot, val) {
    if (val && typeof val === "object" && Array.isArray(val.rows)) {
      window.riddlenote.view.table(val.columns || [], val.rows, slot);
    } else if (Array.isArray(val) && val.length && val[0] && typeof val[0] === "object" && !Array.isArray(val[0])) {
      const headers = Object.keys(val[0]);
      window.riddlenote.view.table(headers, val.map((o) => headers.map((h) => o[h])), slot);
    } else if (Array.isArray(val)) {
      window.riddlenote.view.list(val, slot);
    } else {
      window.riddlenote.view.text(String(val), slot);
    }
  }
  window.__rnRenderError = __renderError;
  window.__rnRenderAuto = __renderAuto;

  function __makeViewForSlot(slot) {
    return {
      table: (headers, rows, s) => {
        const el = __targetSlot(s || slot);
        if (el.dataset) el.dataset.rnViewed = "1";
        el.replaceChildren(__buildTable(headers, rows));
      },
      list: (items, s) => {
        const el = __targetSlot(s || slot);
        if (el.dataset) el.dataset.rnViewed = "1";
        const ul = document.createElement("ul");
        for (const item of Array.isArray(items) ? items : []) {
          const li = document.createElement("li");
          li.textContent = __fmtVal(item);
          ul.appendChild(li);
        }
        el.replaceChildren(ul);
      },
      header: (level, text, s) => {
        const el = __targetSlot(s || slot);
        if (el.dataset) el.dataset.rnViewed = "1";
        const lv = Math.min(6, Math.max(1, Number(level) || 2));
        const h = document.createElement("h" + lv);
        h.textContent = String(text ?? "");
        el.replaceChildren(h);
      },
      text: (s, slotOverride) => {
        const el = __targetSlot(slotOverride || slot);
        if (el.dataset) el.dataset.rnViewed = "1";
        const div = document.createElement("div");
        div.textContent = String(s ?? "");
        el.replaceChildren(div);
      },
      markdown: (s, slotOverride) => {
        const el = __targetSlot(slotOverride || slot);
        if (el.dataset) el.dataset.rnViewed = "1";
        const div = document.createElement("div");
        div.innerHTML = __renderMarkdownTable(s);
        el.replaceChildren(div);
      },
      html: (s, slotOverride) => {
        const el = __targetSlot(slotOverride || slot);
        if (el.dataset) el.dataset.rnViewed = "1";
        const div = document.createElement("div");
        div.innerHTML = String(s ?? "");
        el.replaceChildren(div);
      },
    };
  }
  window.__rnScopeView = (slot) => {
    if (!window.riddlenote) return null;
    return Object.create(window.riddlenote, {
      view: { value: __makeViewForSlot(slot), enumerable: true },
    });
  };
  if (window.riddlenote) {
    window.riddlenote.view = __makeViewForSlot(null);
  }

  // Host theme CSS hot-update without reloading the notebook realm.
  window.addEventListener("message", (e) => {
    const d = e.data;
    if (!d || typeof d !== "object") return;
    if (d.type === "rn-nb-theme") {
      const styleEl = document.getElementById("rn-nb-theme-css");
      if (styleEl && typeof d.css === "string") styleEl.textContent = d.css;
      if (d.colorScheme) document.documentElement.setAttribute("data-color-scheme", d.colorScheme);
      if (d.rootAttrs && typeof d.rootAttrs === "object") {
        for (const [k, v] of Object.entries(d.rootAttrs)) {
          document.documentElement.setAttribute(k, String(v));
        }
      }
    }
  });

  // Vault relative media resolution.
  const pending = {};
  let seq = 0;
  function isVaultUrl(u) {
    return typeof u === "string" && u.trim() && !/^(?:https?:|data:|blob:|mailto:|tel:|asset:|tauri:|javascript:|#)/i.test(u.trim());
  }
  window.addEventListener("message", (e) => {
    const d = e.data;
    if (!d || (d.type !== "rn-iframe-fetch-res" && d.type !== "rn-nb-embed-html-res")) return;
    const cb = pending[d.reqId];
    if (!cb) return;
    delete pending[d.reqId];
    cb(d);
  });
  function reqVault(url) {
    return new Promise((resolve, reject) => {
      const reqId = "r" + (++seq);
      pending[reqId] = (res) => (res.ok ? resolve(res.dataUrl) : reject(new Error(res.error || "Not found")));
      parent.postMessage({ type: "rn-iframe-fetch", id: __frameId, reqId, url: String(url) }, "*");
    });
  }
  function scanAssets(root) {
    if (!root || !root.querySelectorAll) return;
    for (const el of root.querySelectorAll("img[src],video[src],audio[src],source[src],video[poster]")) {
      const attr = el.tagName === "VIDEO" && el.hasAttribute("poster") && !el.hasAttribute("src") ? "poster" : "src";
      const raw = el.getAttribute(attr);
      if (!isVaultUrl(raw) || el.dataset.rnResolved === raw) continue;
      el.dataset.rnResolved = raw;
      reqVault(raw).then((dataUrl) => el.setAttribute(attr, dataUrl)).catch(() => {});
    }
  }

  // Forward wikilinks & task checkboxes to host.
  document.addEventListener("click", (e) => {
    const target = e.target;
    if (!target || !target.closest) return;
    if (target.tagName === "INPUT" && target.type === "checkbox" && target.dataset && target.dataset.rnCbIndex !== undefined) {
      const li = target.closest("li.rn-task-item");
      const taskIdx = li && li.dataset.rnTaskIndex !== undefined ? Number(li.dataset.rnTaskIndex) : Number(target.dataset.rnCbIndex);
      parent.postMessage({ type: "rn-nb-task", id: __frameId, index: taskIdx, checked: Boolean(target.checked) }, "*");
      return;
    }
    const link = target.closest("[data-rn-wikilink]");
    if (link && link.dataset && link.dataset.rnWikilink) {
      e.preventDefault();
      parent.postMessage({ type: "rn-nb-wikilink", id: __frameId, target: link.dataset.rnWikilink }, "*");
      return;
    }
  });

  // Hydrate sql: blocks and scan assets once DOM is ready.
  async function hydrateSqlBlocks() {
    if (!window.riddlenote || !window.riddlenote.vault) return;
    const nodes = document.querySelectorAll('.rn-sql-block[data-rn-sql="true"], .rn-sql-inline[data-rn-sql-inline="true"]');
    for (const block of nodes) {
      const isInline = block.hasAttribute("data-rn-sql-inline");
      const src = block.querySelector(isInline ? "code.rn-sql-src-inline" : "pre.rn-sql-src");
      const sql = (src ? src.textContent : "").trim();
      if (!sql) continue;
      const box = document.createElement(isInline ? "span" : "div");
      box.className = isInline ? "rn-sql-result-inline" : "rn-sql-result";
      block.appendChild(box);
      try {
        const dbMatch = sql.match(/^db\\(\\s*(?:"([^"]+)"|'([^']+)'|([^)]+))\\s*\\)\\s*([\\s\\S]*)$/i);
        const res = dbMatch
          ? await window.riddlenote
              .db(String(dbMatch[1] || dbMatch[2] || dbMatch[3] || "").trim())
              .query(String(dbMatch[4] || "").trim())
          : await window.riddlenote.vault.query(sql);
        if (isInline) {
          const rows = res.rows || [];
          if (rows.length === 1 && rows[0].length === 1) {
            box.textContent = String(rows[0][0] ?? "");
          } else {
            box.replaceChildren(__buildTable(res.columns || [], rows));
          }
          if (src) src.style.display = "none";
        } else {
          box.replaceChildren(__buildTable(res.columns || [], res.rows || []));
        }
      } catch (err) {
        __renderError(box, err);
      }
    }
  }

  async function hydrateHtmlEmbeds() {
    const embeds = document.querySelectorAll('[data-rn-embed="html"]:not([data-rn-embed-state])');
    for (const el of embeds) {
      const target = el.dataset && el.dataset.rnSrc;
      const bodyEl = el.querySelector(".rn-embed-body");
      if (!target || !bodyEl) continue;
      el.dataset.rnEmbedState = "loading";
      const reqId = "emb-" + (++seq);
      pending[reqId] = (res) => {
        if (!res.ok || !res.srcdoc) {
          el.dataset.rnEmbedState = "error";
          bodyEl.textContent = res.error || "Embed failed to load";
          return;
        }
        el.dataset.rnEmbedState = "done";
        const frame = document.createElement("iframe");
        frame.setAttribute("sandbox", res.allowJs ? "allow-scripts" : "");
        frame.setAttribute("data-rn-iframe-id", res.frameId || "");
        frame.setAttribute("title", target);
        frame.style.width = "100%";
        frame.style.border = "0";
        frame.srcdoc = res.srcdoc;
        bodyEl.replaceChildren(frame);
        sendHeight();
      };
      parent.postMessage({ type: "rn-nb-embed-html-req", id: __frameId, reqId, src: target }, "*");
    }
  }

  function sendHeight() {
    const h = Math.max(
      document.documentElement ? document.documentElement.scrollHeight : 0,
      document.body ? document.body.scrollHeight : 0
    );
    parent.postMessage({ type: "rn-iframe-height", id: __frameId, height: h }, "*");
  }
  window.addEventListener("DOMContentLoaded", () => {
    scanAssets(document);
    void hydrateSqlBlocks();
    void hydrateHtmlEmbeds();
    sendHeight();
  });
  window.addEventListener("load", sendHeight);
  if (window.ResizeObserver) {
    new ResizeObserver(sendHeight).observe(document.documentElement);
  }
  setTimeout(sendHeight, 40);
})();`.replaceAll("</script", "<\\/script");

  const overrideCss = `
html, body {
  margin: 0;
  padding: 0;
  background: transparent;
  overflow-x: auto;
  overflow-y: hidden;
  height: auto;
}
.rn-notebook-root {
  padding: 4px 2px 24px;
}
`;

  return `<!doctype html><html${htmlAttrStr} data-color-scheme="${colorScheme}"><head><meta charset="utf-8"><style id="rn-nb-theme-css">${safeCss}</style><style id="rn-nb-override-css">${overrideCss}</style><script>${riddleShim}<\/script><script>${runtimeScript}<\/script></head><body><div class="rn-notebook-root"><div class="${proseClasses}">${bodyHtml}</div></div></body></html>`;
}
