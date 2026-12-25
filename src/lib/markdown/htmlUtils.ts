import { readVaultBinaryDataUrl } from "$lib/api/vault";
import { writeClipboardText } from "$lib/utils/clipboard";

export const HTML_VOID_TAGS = new Set([
  "area",
  "base",
  "br",
  "col",
  "embed",
  "hr",
  "img",
  "input",
  "link",
  "meta",
  "param",
  "source",
  "track",
  "wbr",
]);

const BLOCK_HTML_TAGS = new Set([
  "address",
  "article",
  "aside",
  "audio",
  "blockquote",
  "canvas",
  "details",
  "dialog",
  "div",
  "dl",
  "fieldset",
  "figcaption",
  "figure",
  "footer",
  "form",
  "h1",
  "h2",
  "h3",
  "h4",
  "h5",
  "h6",
  "header",
  "hr",
  "html",
  "iframe",
  "main",
  "nav",
  "ol",
  "p",
  "pre",
  "script",
  "section",
  "style",
  "svg",
  "table",
  "ul",
  "video",
]);

const OPEN_TAG_START_RE = /^\s*<([a-zA-Z][a-zA-Z0-9-]*)(?=[\s/>])/;
const SPECIAL_URL_RE = /^(?:https?:|data:|blob:|mailto:|tel:|asset:|tauri:|javascript:|#)/i;

import type { VaultEntry } from "$lib/types";

export interface IframeContext {
  vaultPath: string;
  baseRelPath: string;
  vaultEntries?: VaultEntry[];
  notebookId?: string;
}

export interface RiddleBridgeHandler {
  buildShim: (currentPath: string, opts?: { frameId?: string; notebookId?: string }) => string;
  handleCall: (
    ctx: IframeContext,
    method: string,
    args: Record<string, unknown>
  ) => Promise<unknown>;
  registerNotebookFrame?: (notebookId: string, win: Window) => void;
  handleNotebookMessage?: (notebookId: string, data: Record<string, unknown>, source: Window | null) => boolean;
  handleSubscriptionMessage?: (ctx: IframeContext | undefined, data: Record<string, unknown>, source: Window | null) => boolean;
}

let heightListenerInstalled = false;
let iframeSeq = 0;
let riddleBridge: RiddleBridgeHandler | null = null;
const iframeContexts = new Map<string, IframeContext>();

export function setRiddleBridgeHandler(handler: RiddleBridgeHandler): void {
  riddleBridge = handler;
}

export function nextIframeId(prefix = "rn-frame"): string {
  iframeSeq += 1;
  return `${prefix}-${iframeSeq}`;
}

export function registerIframeContext(
  frameId: string,
  vaultPath: string,
  baseRelPath: string,
  opts?: { vaultEntries?: VaultEntry[]; notebookId?: string }
): void {
  if (!vaultPath) return;
  iframeContexts.set(frameId, {
    vaultPath,
    baseRelPath,
    vaultEntries: opts?.vaultEntries,
    notebookId: opts?.notebookId,
  });
}

export function getIframeContext(frameId: string): IframeContext | undefined {
  return iframeContexts.get(frameId);
}

/**
 * Resolve a URL relative to the vault root (leading `/`) or `baseRelPath`'s folder.
 * Returns null for external/special URLs (`http:`, `data:`, `blob:`, `#`, etc.).
 */
export function resolveVaultRelPath(
  baseRelPath: string,
  rawUrl: string
): string | null {
  const trimmed = rawUrl.trim();
  if (!trimmed || SPECIAL_URL_RE.test(trimmed)) return null;

  const withoutHash = trimmed.split("#")[0] ?? "";
  const withoutQuery = withoutHash.split("?")[0] ?? "";
  if (!withoutQuery) return null;

  let decoded = withoutQuery;
  try {
    decoded = decodeURIComponent(withoutQuery);
  } catch {
    // Keep original if percent-encoding is malformed.
  }

  const isVaultRoot = decoded.startsWith("/");
  const baseParts = isVaultRoot
    ? []
    : baseRelPath.split("/").filter(Boolean).slice(0, -1);
  const relParts = decoded.replace(/^\/+/, "").split("/");
  const out: string[] = [...baseParts];

  for (const seg of relParts) {
    if (!seg || seg === ".") continue;
    if (seg === "..") {
      if (out.length > 0) out.pop();
    } else {
      out.push(seg);
    }
  }

  return out.length > 0 ? out.join("/") : null;
}

export function resolveDomVaultAssets(
  container: HTMLElement,
  vaultPath: string,
  baseRelPath: string,
  onAssetLoaded?: () => void
): void {
  if (!vaultPath) return;

  const mediaEls = container.querySelectorAll<HTMLElement>(
    "img[src], video[src], audio[src], source[src], video[poster], embed[src], object[data]"
  );
  for (const el of mediaEls) {
    const attr =
      el.tagName === "OBJECT"
        ? "data"
        : el.tagName === "VIDEO" && el.hasAttribute("poster") && !el.hasAttribute("src")
          ? "poster"
          : "src";
    const raw = el.getAttribute(attr);
    if (!raw || el.dataset.rnResolvedSrc === raw) continue;
    const resolved = resolveVaultRelPath(baseRelPath, raw);
    if (!resolved) continue;
    el.dataset.rnResolvedSrc = raw;
    void readVaultBinaryDataUrl(vaultPath, resolved)
      .then((dataUrl) => {
        if (!el.isConnected) return;
        el.setAttribute(attr, dataUrl);
        if (el.tagName === "IMG") {
          el.addEventListener("load", () => onAssetLoaded?.(), { once: true });
        }
        onAssetLoaded?.();
      })
      .catch(() => {
        // Leave original attribute if file is missing.
      });
  }

  const linkEls = container.querySelectorAll<HTMLAnchorElement>("a[href]");
  for (const link of linkEls) {
    const raw = link.getAttribute("href");
    if (!raw) continue;
    const resolved = resolveVaultRelPath(baseRelPath, raw);
    if (resolved) {
      link.dataset.rnVaultHref = resolved;
    }
  }
}

export async function resolveHtmlStringAssets(
  rawHtml: string,
  vaultPath: string,
  baseRelPath: string
): Promise<string> {
  if (!vaultPath || typeof DOMParser === "undefined") return rawHtml;
  const doc = new DOMParser().parseFromString(rawHtml, "text/html");
  const els = Array.from(
    doc.querySelectorAll<HTMLElement>(
      "img[src], video[src], audio[src], source[src], video[poster]"
    )
  );
  await Promise.all(
    els.map(async (el) => {
      const attr =
        el.tagName === "VIDEO" && el.hasAttribute("poster") && !el.hasAttribute("src")
          ? "poster"
          : "src";
      const raw = el.getAttribute(attr);
      if (!raw) return;
      const resolved = resolveVaultRelPath(baseRelPath, raw);
      if (!resolved) return;
      try {
        const dataUrl = await readVaultBinaryDataUrl(vaultPath, resolved);
        el.setAttribute(attr, dataUrl);
      } catch {
        // Ignore missing asset.
      }
    })
  );
  return /<html[\s>]/i.test(rawHtml)
    ? `<!doctype html>${doc.documentElement.outerHTML}`
    : doc.body.innerHTML;
}

export function installIframeHeightListener(): void {
  if (heightListenerInstalled || typeof window === "undefined") return;
  heightListenerInstalled = true;
  window.addEventListener("message", (event) => {
    const data = event.data;
    if (!data || typeof data !== "object") return;

    if (
      data.type === "rn-iframe-height" &&
      typeof data.id === "string" &&
      typeof data.height === "number"
    ) {
      const clamped = Math.max(40, Math.min(2400, Math.ceil(data.height)));
      const frames = document.querySelectorAll<HTMLIFrameElement>(
        `iframe[data-rn-iframe-id="${CSS.escape(data.id)}"]`
      );
      for (const frame of frames) {
        frame.style.height = `${clamped}px`;
      }
      return;
    }

    if (
      data.type === "rn-iframe-fetch" &&
      typeof data.id === "string" &&
      typeof data.reqId === "string" &&
      typeof data.url === "string"
    ) {
      const targetWin = event.source as Window | null;
      const ctx = iframeContexts.get(data.id);
      const reply = (payload: Record<string, unknown>) => {
        targetWin?.postMessage({ type: "rn-iframe-fetch-res", reqId: data.reqId, ...payload }, "*");
      };
      if (!ctx) {
        reply({ ok: false, error: "Missing vault context" });
        return;
      }
      const resolved = resolveVaultRelPath(ctx.baseRelPath, data.url);
      if (!resolved) {
        reply({ ok: false, error: "Invalid vault path" });
        return;
      }
      void readVaultBinaryDataUrl(ctx.vaultPath, resolved)
        .then((dataUrl) => reply({ ok: true, dataUrl }))
        .catch((err) => reply({ ok: false, error: String(err) }));
      return;
    }

    if (data.type === "rn-riddle-call" && typeof data.frameId === "string" && riddleBridge) {
      const targetWin = event.source as Window | null;
      const ctx = iframeContexts.get(data.frameId);
      const reply = (payload: Record<string, unknown>) => {
        targetWin?.postMessage({ type: "rn-riddle-response", id: data.id, ...payload }, "*");
      };
      if (!ctx) {
        reply({ error: "Missing vault context for iframe" });
        return;
      }
      const { type: _t, id: _id, method, frameId: _fid, ...args } = data;
      void riddleBridge
        .handleCall(ctx, String(method ?? ""), args)
        .then((result) => reply({ result }))
        .catch((err) => reply({ error: String(err) }));
      return;
    }

    if (
      (data.type === "rn-riddle-sub" ||
        data.type === "rn-riddle-unsub" ||
        data.type === "rn-riddle-unsub-all") &&
      riddleBridge?.handleSubscriptionMessage
    ) {
      const ctx = typeof data.frameId === "string" ? iframeContexts.get(data.frameId) : undefined;
      if (riddleBridge.handleSubscriptionMessage(ctx, data as Record<string, unknown>, event.source as Window | null)) {
        return;
      }
    }

    if (
      (data.type === "rn-notebook-register" ||
        data.type === "rn-notebook-export" ||
        data.type === "rn-notebook-call") &&
      typeof data.notebookId === "string" &&
      riddleBridge?.handleNotebookMessage
    ) {
      riddleBridge.handleNotebookMessage(
        data.notebookId,
        data as Record<string, unknown>,
        event.source as Window | null
      );
    }
  });
}

export function hasScriptTagOrHandler(html: string): boolean {
  return (
    /<script\b/i.test(html) ||
    /\bon[a-z]+\s*=/i.test(html) ||
    /(?:href|src|action|formaction)\s*=\s*(?:"\s*javascript:|'\s*javascript:|javascript:)/i.test(
      html
    )
  );
}

export function containsHtmlIsolationTags(html: string): boolean {
  return /<(?:html|style|script)\b/i.test(html);
}

export function sanitizeHtmlForNoJs(html: string): {
  html: string;
  hadBlockedJs: boolean;
} {
  let hadBlockedJs = false;
  let out = html.replace(/<script\b[^>]*>[\s\S]*?<\/script\s*>/gi, () => {
    hadBlockedJs = true;
    return "";
  });
  out = out.replace(/<script\b[^>]*\/?>/gi, () => {
    hadBlockedJs = true;
    return "";
  });
  out = out.replace(
    /<([a-zA-Z][a-zA-Z0-9-]*)(\s[^>]*?)(\/?)>/g,
    (full, tag: string, attrs: string, closeSlash: string) => {
      let nextAttrs = attrs.replace(
        /\s+on[a-z]+\s*=\s*(?:"[^"]*"|'[^']*'|[^\s>]+)/gi,
        () => {
          hadBlockedJs = true;
          return "";
        }
      );
      nextAttrs = nextAttrs.replace(
        /(\s+(?:href|src|action|formaction)\s*=\s*)(?:"\s*javascript:[^"]*"|'\s*javascript:[^']*'|javascript:[^\s>]+)/gi,
        (_m, prefix: string) => {
          hadBlockedJs = true;
          return `${prefix}"#"`;
        }
      );
      if (nextAttrs === attrs) return full;
      return `<${tag}${nextAttrs}${closeSlash}>`;
    }
  );
  return { html: out, hadBlockedJs };
}

function getThemeBaseCss(): string {
  if (typeof document === "undefined") {
    return "body{margin:0;padding:8px;font-family:system-ui,sans-serif;background:transparent;}";
  }
  const rootStyle = getComputedStyle(document.documentElement);
  const scheme =
    document.documentElement.getAttribute("data-color-scheme") ?? "light";
  const fg = rootStyle.getPropertyValue("--ui-foreground").trim() || "#1f1d1a";
  const font =
    rootStyle.getPropertyValue("--rn-font-mono").trim() ||
    "system-ui, sans-serif";
  return `:root{color-scheme:${scheme};}html,body{margin:0;padding:0;background:transparent;color:${fg};font-family:${font};font-size:14px;line-height:1.5;}body{padding:8px;box-sizing:border-box;}`;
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

export function buildSandboxedHtmlSrcdoc(
  rawHtml: string,
  allowJs: boolean,
  frameId?: string,
  opts?: { relPath?: string; notebookId?: string; jsPreamble?: string }
): { srcdoc: string; hadBlockedJs: boolean } {
  const { html: cleanHtml, hadBlockedJs } = allowJs
    ? { html: rawHtml, hadBlockedJs: false }
    : sanitizeHtmlForNoJs(rawHtml);

  const bridgeScript =
    allowJs && frameId
      ? `<script>(function(){var id=${JSON.stringify(frameId)};var pending={};var seq=0;var origFetch=window.fetch?window.fetch.bind(window):null;function isVaultUrl(u){return typeof u==="string"&&u.trim()&&!/^(?:https?:|data:|blob:|mailto:|tel:|asset:|tauri:|javascript:|#)/i.test(u.trim());}window.addEventListener("message",function(e){var d=e.data;if(!d||d.type!=="rn-iframe-fetch-res")return;var cb=pending[d.reqId];if(!cb)return;delete pending[d.reqId];cb(d);});function reqVault(url){return new Promise(function(resolve,reject){var reqId="r"+(++seq);pending[reqId]=function(res){if(!res.ok)return reject(new Error(res.error||"Not found"));resolve(res.dataUrl);};parent.postMessage({type:"rn-iframe-fetch",id:id,reqId:reqId,url:String(url)},"*");});}if(origFetch){window.fetch=function(input,init){var url=typeof input==="string"?input:(input&&input.url)||"";if(isVaultUrl(url)){return reqVault(url).then(function(dataUrl){return origFetch(dataUrl);});}return origFetch(input,init);};}function resolveEl(el){if(!el||el.nodeType!==1||!el.getAttribute)return;var attr=el.tagName==="VIDEO"&&el.hasAttribute("poster")&&!el.hasAttribute("src")?"poster":"src";var raw=el.getAttribute(attr);if(!isVaultUrl(raw)||(el.dataset&&el.dataset.rnResolved===raw))return;if(el.dataset)el.dataset.rnResolved=raw;reqVault(raw).then(function(dataUrl){el.setAttribute(attr,dataUrl);}).catch(function(){});}function scan(root){if(!root||!root.querySelectorAll)return;var list=root.querySelectorAll("img[src],video[src],audio[src],source[src],video[poster]");for(var i=0;i<list.length;i++)resolveEl(list[i]);}if(window.MutationObserver){new MutationObserver(function(muts){for(var i=0;i<muts.length;i++){var added=muts[i].addedNodes;for(var j=0;j<added.length;j++){if(added[j].nodeType===1){resolveEl(added[j]);scan(added[j]);}}}}).observe(document.documentElement,{childList:true,subtree:true});}window.addEventListener("DOMContentLoaded",function(){scan(document);});})();<\/script>`
      : "";

  const riddleScript =
    allowJs && frameId && riddleBridge
      ? `<script>${riddleBridge.buildShim(opts?.relPath ?? "", { frameId, notebookId: opts?.notebookId }).replaceAll("</script", "<\\/script")}<\/script>`
      : "";

  const jsPreambleScript =
    allowJs && opts?.jsPreamble?.trim()
      ? `<script>(function(){var __noop=function(){};if(window.riddlenote){window.__rnSavedView=window.riddlenote.view;window.riddlenote.view={table:__noop,list:__noop,header:__noop,text:__noop,markdown:__noop,html:__noop};}})();<\/script>${opts.jsPreamble
          .split("\n/*__RN_JS_BLOCK__*/\n")
          .map((block) => block.trim())
          .filter(Boolean)
          .map((block) => {
            const safe = block.replaceAll("</script", "<\\/script");
            const wrapped = hasTopLevelReturnOrAwait(safe)
              ? `(async()=>{try{${safe}\n}catch(_){}})();`
              : safe;
            return `<script>${wrapped}<\/script>`;
          })
          .join("")}<script>(function(){if(window.riddlenote&&window.__rnSavedView){window.riddlenote.view=window.__rnSavedView;delete window.__rnSavedView;}})();<\/script>`
      : "";

  const resizeScript =
    allowJs && frameId
      ? `<script>(function(){var id=${JSON.stringify(frameId)};function send(){var h=Math.max(document.documentElement?document.documentElement.scrollHeight:0,document.body?document.body.scrollHeight:0);parent.postMessage({type:"rn-iframe-height",id:id,height:h},"*");}if(window.ResizeObserver){new ResizeObserver(send).observe(document.documentElement);}window.addEventListener("load",send);setTimeout(send,30);send();})();<\/script>`
      : "";

  const baseHead = `<style>${getThemeBaseCss()}</style>${bridgeScript}${riddleScript}${jsPreambleScript}`;
  if (/<html[\s>]/i.test(cleanHtml)) {
    let doc = cleanHtml;
    if (/<head[\s>]/i.test(doc)) {
      doc = doc.replace(/<head([^>]*)>/i, `<head$1>${baseHead}`);
    } else {
      doc = doc.replace(/<html([^>]*)>/i, `<html$1><head>${baseHead}</head>`);
    }
    if (resizeScript) {
      if (/<\/body>/i.test(doc)) {
        doc = doc.replace(/<\/body>/i, `${resizeScript}</body>`);
      } else {
        doc += resizeScript;
      }
    }
    return { srcdoc: doc, hadBlockedJs };
  }

  return {
    srcdoc: `<!doctype html><html><head><meta charset="utf-8">${baseHead}</head><body>${cleanHtml}${resizeScript}</body></html>`,
    hadBlockedJs,
  };
}

export interface HtmlBlockMatch {
  endLineIdx: number;
  rawHtml: string;
  needsIframe: boolean;
  hasScript: boolean;
}

/**
 * Scan a block-level or multi-line HTML element starting at `startLineIdx`.
 * Keeps consecutive sibling HTML elements together (e.g. `<style> + <div> + <script>`).
 */
export function scanHtmlBlock(
  lines: string[],
  startLineIdx: number
): HtmlBlockMatch | null {
  const firstLine = lines[startLineIdx];
  const startMatch = firstLine.match(OPEN_TAG_START_RE);
  if (!startMatch) return null;

  const firstTag = startMatch[1].toLowerCase();
  const stack: string[] = [];
  let inRawTag: "script" | "style" | null = null;
  let lineIdx = startLineIdx;
  let lastMatchedEndCol = 0;

  while (lineIdx < lines.length) {
    const line = lines[lineIdx];
    const tagRe = /<(\/?)([a-zA-Z][a-zA-Z0-9-]*)(\s[^<>]*?)?(\/?)>/g;
    let m: RegExpExecArray | null;

    while ((m = tagRe.exec(line)) !== null) {
      const [full, closing, rawTag, , selfClosing] = m;
      const tag = rawTag.toLowerCase();

      if (inRawTag) {
        if (closing && tag === inRawTag) {
          inRawTag = null;
          if (stack.length > 0 && stack[stack.length - 1] === tag) {
            stack.pop();
          }
          lastMatchedEndCol = tagRe.lastIndex;
        }
        continue;
      }

      if (!closing && !selfClosing && !HTML_VOID_TAGS.has(tag)) {
        stack.push(tag);
        if (tag === "script" || tag === "style") {
          inRawTag = tag;
        }
      } else if (closing) {
        const idx = stack.lastIndexOf(tag);
        if (idx >= 0) {
          stack.length = idx;
          lastMatchedEndCol = tagRe.lastIndex;
        }
      } else if (stack.length === 0) {
        lastMatchedEndCol = tagRe.lastIndex;
      }
      void full;
    }

    if (stack.length === 0 && !inRawTag) {
      const trailing = line.slice(lastMatchedEndCol).trim();
      if (trailing.length > 0) {
        return null;
      }

      const nextLine = lines[lineIdx + 1];
      if (nextLine !== undefined && OPEN_TAG_START_RE.test(nextLine)) {
        lineIdx += 1;
        lastMatchedEndCol = 0;
        continue;
      }

      const isSingleLine = lineIdx === startLineIdx;
      if (isSingleLine && !BLOCK_HTML_TAGS.has(firstTag)) {
        return null;
      }

      const rawHtml = lines.slice(startLineIdx, lineIdx + 1).join("\n");
      return {
        endLineIdx: lineIdx,
        rawHtml,
        needsIframe: containsHtmlIsolationTags(rawHtml),
        hasScript: hasScriptTagOrHandler(rawHtml),
      };
    }

    lineIdx += 1;
    lastMatchedEndCol = 0;
  }

  return null;
}

export interface InlineHtmlSpan {
  from: number;
  to: number;
  html: string;
}

function isInBlockedRange(
  start: number,
  end: number,
  blockedRanges: Array<[number, number]>
): boolean {
  for (const [bFrom, bTo] of blockedRanges) {
    if (start < bTo && end > bFrom) return true;
  }
  return false;
}

/**
 * Find complete inline HTML elements within a single line, skipping blocked ranges
 * (inline code, math, wikilinks, etc.).
 */
export function findInlineHtmlSpans(
  lineText: string,
  blockedRanges: Array<[number, number]>
): InlineHtmlSpan[] {
  const spans: InlineHtmlSpan[] = [];
  const tagRe = /<(\/?)([a-zA-Z][a-zA-Z0-9-]*)(\s[^<>]*?)?(\/?)>/g;
  const stack: Array<{ tag: string; start: number }> = [];
  let inRawTag: "script" | "style" | null = null;
  let m: RegExpExecArray | null;

  while ((m = tagRe.exec(lineText)) !== null) {
    const [full, closing, rawTag, attrs = "", selfClosing] = m;
    const tagStart = m.index;
    const tagEnd = tagRe.lastIndex;

    if (isInBlockedRange(tagStart, tagEnd, blockedRanges)) {
      continue;
    }

    // Ignore autolinks like <https://example.com> or <user@domain.com>
    if (!closing && /:\/\/|@/.test(full) && !attrs.trim()) {
      continue;
    }

    const tag = rawTag.toLowerCase();

    if (inRawTag) {
      if (closing && tag === inRawTag) {
        inRawTag = null;
        const idx = stack.map((s) => s.tag).lastIndexOf(tag);
        if (idx >= 0) {
          const entry = stack[idx];
          stack.length = idx;
          if (stack.length === 0) {
            spans.push({
              from: entry.start,
              to: tagEnd,
              html: lineText.slice(entry.start, tagEnd),
            });
          }
        }
      }
      continue;
    }

    if (!closing && !selfClosing && !HTML_VOID_TAGS.has(tag)) {
      stack.push({ tag, start: tagStart });
      if (tag === "script" || tag === "style") {
        inRawTag = tag;
      }
      continue;
    }

    if (closing) {
      let idx = -1;
      for (let i = stack.length - 1; i >= 0; i -= 1) {
        if (stack[i].tag === tag) {
          idx = i;
          break;
        }
      }
      if (idx < 0) continue;
      const entry = stack[idx];
      stack.length = idx;
      if (stack.length === 0) {
        spans.push({
          from: entry.start,
          to: tagEnd,
          html: lineText.slice(entry.start, tagEnd),
        });
      }
    } else if (stack.length === 0) {
      spans.push({
        from: tagStart,
        to: tagEnd,
        html: full,
      });
    }
  }

  return spans;
}

const COPY_ICON_SVG =
  '<svg viewBox="0 0 256 256" width="14" height="14" aria-hidden="true"><path fill="currentColor" d="M216,32H88a8,8,0,0,0-8,8V80H40a8,8,0,0,0-8,8V216a8,8,0,0,0,8,8H168a8,8,0,0,0,8-8V176h40a8,8,0,0,0,8-8V40A8,8,0,0,0,216,32ZM160,208H48V96H160Zm48-48H176V88a8,8,0,0,0-8-8H96V48H208Z"/></svg>';

const CHECK_ICON_SVG =
  '<svg viewBox="0 0 256 256" width="14" height="14" aria-hidden="true"><path fill="currentColor" d="M229.66,77.66l-128,128a8,8,0,0,1-11.32,0l-56-56a8,8,0,0,1,11.32-11.32L96,188.69,218.34,66.34a8,8,0,0,1,11.32,11.32Z"/></svg>';

export function createCodeCopyButton(getText: () => string): HTMLButtonElement {
  const btn = document.createElement("button");
  btn.type = "button";
  btn.className = "rn-code-copy-btn";
  btn.setAttribute("aria-label", "Copy code");
  btn.title = "Copy code";
  btn.innerHTML = COPY_ICON_SVG;
  let timer: ReturnType<typeof setTimeout> | null = null;
  btn.addEventListener("mousedown", (e) => {
    e.preventDefault();
    e.stopPropagation();
  });
  btn.addEventListener("click", (e) => {
    e.preventDefault();
    e.stopPropagation();
    void writeClipboardText(getText());
    btn.dataset.copied = "true";
    btn.title = "Copied";
    btn.innerHTML = CHECK_ICON_SVG;
    if (timer) clearTimeout(timer);
    timer = setTimeout(() => {
      delete btn.dataset.copied;
      btn.title = "Copy code";
      btn.innerHTML = COPY_ICON_SVG;
      timer = null;
    }, 1500);
  });
  return btn;
}

export function attachCodeCopyButtons(root: HTMLElement) {
  const pres = root.matches("pre")
    ? [root]
    : [...root.querySelectorAll<HTMLElement>("pre")];
  for (const pre of pres) {
    if (pre.querySelector(".rn-code-copy-btn")) continue;
    const btn = createCodeCopyButton(
      () => pre.querySelector("code")?.textContent ?? pre.textContent ?? ""
    );
    pre.appendChild(btn);
  }
}
