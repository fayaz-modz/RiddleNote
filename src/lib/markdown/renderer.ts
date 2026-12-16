import { Marked, type TokenizerAndRendererExtension } from "marked";
import katex from "katex";
import {
  CALLOUT_FOLD_SVG,
  calloutIconSvg,
  defaultCalloutTitle,
  resolveCalloutSpec,
} from "./calloutTypes";
import { getTaskStatus } from "./taskStatus";
import {
  HTML_VOID_TAGS,
  buildSandboxedHtmlSrcdoc,
  sanitizeHtmlForNoJs,
  scanHtmlBlock,
} from "./htmlUtils";

export interface ParsedFrontmatter {
  entries: Array<{ key: string; value: string }>;
  body: string;
}

export type CustomComponentHandler = (
  name: string,
  props: Record<string, string>,
  rawBody: string
) => string;

const componentRegistry = new Map<string, CustomComponentHandler>();

export function registerCustomComponent(name: string, handler: CustomComponentHandler) {
  componentRegistry.set(name, handler);
}

registerCustomComponent("callout-card", (_name, props, rawBody) => {
  const title = escapeHtml(props.title ?? "Component");
  const badge = escapeHtml(props.badge ?? "Plugin");
  const body = escapeHtml(props.body ?? rawBody.trim());
  return `<div class="rn-custom-element" data-rn-component="callout-card">
    <div class="rn-custom-element-header">
      <strong>${title}</strong>
      <span class="rn-custom-element-badge">${badge}</span>
    </div>
    <div>${body}</div>
  </div>`;
});

export function renderCustomComponentBlock(name: string, rawBody: string): string {
  const handler = componentRegistry.get(name);
  if (handler) {
    const props = parseKeyValueProps(rawBody);
    return handler(name, props, rawBody);
  }
  return `<div class="rn-custom-element" data-rn-component="${escapeHtml(name)}">
    <div class="rn-custom-element-header">
      <strong>${escapeHtml(name)}</strong>
      <span class="rn-custom-element-badge">Unregistered Component</span>
    </div>
    <pre><code>${escapeHtml(rawBody.trim())}</code></pre>
  </div>`;
}

export function escapeHtml(value: string): string {
  return value
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

/**
 * Replace complete raw HTML elements with opaque tokens so marked never parses
 * markdown inside them (`<span>**not bold**</span>` stays literal HTML).
 */
function stashHtmlElements(
  input: string,
  stash: (html: string) => string
): string {
  let out = "";
  let lastEnd = 0;
  const stack: Array<{ tag: string; start: number }> = [];
  const tagRe = /<(\/?)([a-zA-Z][a-zA-Z0-9-]*)(\s[^<>]*?)?(\/?)>/g;
  let match: RegExpExecArray | null;
  while ((match = tagRe.exec(input)) !== null) {
    const [full, closing, rawTag, , selfClosing] = match;
    const tag = rawTag.toLowerCase();
    if (!closing && !selfClosing && !HTML_VOID_TAGS.has(tag)) {
      stack.push({ tag, start: match.index });
      continue;
    }
    if (closing) {
      let depth = -1;
      for (let index = stack.length - 1; index >= 0; index -= 1) {
        if (stack[index].tag === tag) {
          depth = index;
          break;
        }
      }
      if (depth < 0) continue;
      const entry = stack[depth];
      stack.length = depth;
      if (stack.length === 0) {
        out +=
          input.slice(lastEnd, entry.start) +
          stash(input.slice(entry.start, tagRe.lastIndex));
        lastEnd = tagRe.lastIndex;
      }
    } else if (stack.length === 0) {
      out += input.slice(lastEnd, match.index) + stash(full);
      lastEnd = tagRe.lastIndex;
    }
  }
  return out + input.slice(lastEnd);
}

export function extractFrontmatter(markdown: string): ParsedFrontmatter {
  const match = markdown.match(/^---\r?\n([\s\S]*?)\r?\n---\r?\n*/);
  if (!match) {
    return { entries: [], body: markdown };
  }
  const entries: Array<{ key: string; value: string }> = [];
  for (const line of match[1].split(/\r?\n/)) {
    const idx = line.indexOf(":");
    if (idx > 0) {
      const key = line.slice(0, idx).trim();
      const value = line.slice(idx + 1).trim();
      if (key) entries.push({ key, value });
    }
  }
  return {
    entries,
    body: markdown.slice(match[0].length),
  };
}

function classifyEmbed(target: string): string {
  const base = target.split("#")[0];
  const ext = base.split(".").pop()?.toLowerCase() ?? "";
  if (ext === "rdb") return "database";
  if (ext === "html" || ext === "htm") return "html";
  if (ext === "svg") return "svg";
  if (["png", "jpg", "jpeg", "gif", "webp", "avif"].includes(ext)) return "image";
  if (["mp4", "webm", "mov"].includes(ext)) return "video";
  if (["mp3", "wav", "ogg", "m4a"].includes(ext)) return "audio";
  if (ext === "pdf") return "pdf";
  return "note";
}

function parseKeyValueProps(raw: string): Record<string, string> {
  const props: Record<string, string> = {};
  for (const line of raw.split(/\r?\n/)) {
    const idx = line.indexOf(":");
    if (idx > 0) {
      props[line.slice(0, idx).trim()] = line.slice(idx + 1).trim();
    }
  }
  return props;
}

export interface MathMatch {
  index: number;
  length: number;
  tex: string;
}

export function findInlineMathMatches(text: string): MathMatch[] {
  const re = /(?<!\\|\$)\$(?!\$)((?:\\.|[^$\n\\])+?)\$(?!\$)/g;
  const matches: MathMatch[] = [];
  let m: RegExpExecArray | null;
  while ((m = re.exec(text)) !== null) {
    const inner = m[1];
    if (!inner || /^\s|\s$/.test(inner)) {
      re.lastIndex = m.index + 1;
      continue;
    }
    matches.push({ index: m.index, length: m[0].length, tex: inner });
  }
  return matches;
}

export function parseImageSizeAlias(raw?: string): {
  label: string;
  width?: number;
  height?: number;
} {
  const trimmed = (raw ?? "").trim();
  if (!trimmed) return { label: "" };
  const exactSize = trimmed.match(/^(\d+)(?:x(\d+))?$/i);
  if (exactSize) {
    return {
      label: "",
      width: Number(exactSize[1]),
      height: exactSize[2] ? Number(exactSize[2]) : undefined,
    };
  }
  const suffixSize = trimmed.match(/^(.*?)\|(\d+)(?:x(\d+))?$/i);
  if (suffixSize) {
    return {
      label: suffixSize[1].trim(),
      width: Number(suffixSize[2]),
      height: suffixSize[3] ? Number(suffixSize[3]) : undefined,
    };
  }
  return { label: trimmed };
}

export function parseObsidianOpenUri(href: string): string | null {
  if (!/^obsidian:\/\/open\b/i.test(href)) return null;
  try {
    const url = new URL(href);
    const file = url.searchParams.get("file");
    if (file) return file;
    const path = url.searchParams.get("path");
    if (path) return path;
  } catch {
    return null;
  }
  return null;
}

function mapOutsideCode(input: string, fn: (chunk: string) => string): string {
  return input
    .split(/(```[\s\S]*?```|`[^`\n]*`)/g)
    .map((part, idx) => (idx % 2 === 1 ? part : fn(part)))
    .join("");
}

function stripCommentsOutsideCode(markdown: string): string {
  return mapOutsideCode(markdown, (part) => part.replace(/%%[\s\S]*?%%/g, ""));
}

function extractFootnotes(
  markdown: string
): { body: string; defs: Map<string, string>; order: string[] } {
  const defs = new Map<string, string>();
  const lines = markdown.split(/\r?\n/);
  const kept: string[] = [];
  let inFence = false;

  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (/^\s*(?:```|~~~)/.test(line)) {
      inFence = !inFence;
      kept.push(line);
      continue;
    }
    if (!inFence) {
      const defMatch = line.match(/^ {0,3}\[\^([a-zA-Z0-9_-]+)\]:[ \t]*(.*)$/);
      if (defMatch) {
        const id = defMatch[1];
        const buf = [defMatch[2]];
        while (i + 1 < lines.length) {
          const next = lines[i + 1];
          if (/^(?: {4}|\t)/.test(next)) {
            buf.push(next.replace(/^(?: {4}|\t)/, ""));
            i++;
          } else if (next.trim() === "") {
            let k = i + 2;
            while (k < lines.length && lines[k].trim() === "") k++;
            if (k < lines.length && /^(?: {4}|\t)/.test(lines[k])) {
              buf.push("");
              i++;
            } else {
              break;
            }
          } else {
            break;
          }
        }
        defs.set(id, buf.join("\n").trim());
        continue;
      }
    }
    kept.push(line);
  }

  let autoIdx = 1;
  const order: string[] = [];
  const seenRefIds = new Set<string>();
  const register = (id: string) => {
    if (!order.includes(id)) order.push(id);
    return order.indexOf(id) + 1;
  };

  const withRefs = kept
    .join("\n")
    .replace(
      /(```[\s\S]*?```|`[^`\n]*`)|\[\^([a-zA-Z0-9_-]+)\]|\^\[((?:[^\[\]`]|`[^`\n]*`|\[[^\]]*\])+)\]/g,
      (full, codeSpan?: string, refId?: string, inlineText?: string) => {
        if (codeSpan !== undefined) return full;
        if (inlineText !== undefined) {
          const id = `inline-${autoIdx++}`;
          defs.set(id, inlineText.trim());
          const num = register(id);
          return `<sup class="rn-footnote-ref" data-rn-fn-id="${id}"><a href="#rn-fn-${id}" id="rn-fnref-${id}">[${num}]</a></sup>`;
        }
        if (refId && defs.has(refId)) {
          const num = register(refId);
          const idAttr = seenRefIds.has(refId) ? "" : ` id="rn-fnref-${refId}"`;
          seenRefIds.add(refId);
          return `<sup class="rn-footnote-ref" data-rn-fn-id="${refId}"><a href="#rn-fn-${refId}"${idAttr}>[${num}]</a></sup>`;
        }
        return full;
      }
    );

  return { body: withRefs, defs, order };
}

/** Render a single footnote definition body with an inline backref appended to its last paragraph. */
export function renderFootnoteItemHtml(
  rawDef: string,
  backrefHtml: string,
  options?: { allowInlineJs?: boolean; _calloutDepth?: number }
): string {
  const renderedDef = renderMarkdownToHtml(rawDef, {
    allowInlineJs: options?.allowInlineJs ?? false,
    _calloutDepth: (options?._calloutDepth ?? 0) + 1,
  }).html.trim();
  if (!renderedDef) return backrefHtml.trim();
  return renderedDef.endsWith("</p>")
    ? `${renderedDef.slice(0, -4)}${backrefHtml}</p>`
    : `${renderedDef}${backrefHtml}`;
}

const highlightExtension: TokenizerAndRendererExtension = {
  name: "highlight",
  level: "inline",
  start(src: string) {
    return src.indexOf("==");
  },
  tokenizer(src: string) {
    const match = src.match(/^==([^\n=](?:[^\n]*?[^\n=])?)==/);
    if (!match) return undefined;
    return {
      type: "highlight",
      raw: match[0],
      text: match[1],
      tokens: this.lexer.inlineTokens(match[1]),
    };
  },
  renderer(token) {
    return `<mark>${this.parser.parseInline(token.tokens ?? [])}</mark>`;
  },
};

function createMarkedInstance(): Marked {
  const m = new Marked({
    gfm: true,
    // Single newlines render as line breaks, matching the editor's lines
    // (embeds/previews previously collapsed them unless blank-line separated).
    breaks: true,
    extensions: [highlightExtension],
  });
  m.use({
    renderer: {
      image({ href, title, text }) {
        const parsed = parseImageSizeAlias(text);
        const safeAlt = escapeHtml(parsed.label);
        const safeHref = escapeHtml(href);
        const titleAttr = title ? ` title="${escapeHtml(title)}"` : "";
        const styleParts: string[] = [];
        let dimAttrs = "";
        if (parsed.width) {
          dimAttrs += ` width="${parsed.width}"`;
          styleParts.push(`width:${parsed.width}px`);
        }
        if (parsed.height) {
          dimAttrs += ` height="${parsed.height}"`;
          styleParts.push(`height:${parsed.height}px`);
        } else if (parsed.width) {
          styleParts.push("height:auto");
        }
        const styleAttr = styleParts.length
          ? ` style="${styleParts.join(";")}"`
          : "";
        return `<img src="${safeHref}" alt="${safeAlt}"${titleAttr}${dimAttrs}${styleAttr}>`;
      },
      link({ href, title, tokens }) {
        const label = this.parser.parseInline(tokens);
        const titleAttr = title ? ` title="${escapeHtml(title)}"` : "";
        const obsidianTarget = parseObsidianOpenUri(href);
        if (obsidianTarget) {
          return `<a href="${escapeHtml(href)}" data-rn-link="vault" data-rn-vault-href="${escapeHtml(obsidianTarget)}"${titleAttr}>${label}</a>`;
        }
        if (href && !href.startsWith("#") && !/^[a-z][a-z0-9+.-]*:/i.test(href)) {
          let decoded = href.replace(/^<|>$/g, "");
          try {
            decoded = decodeURIComponent(decoded);
          } catch {
            // Keep raw href if percent-decoding fails.
          }
          return `<a href="${escapeHtml(href)}" data-rn-link="vault" data-rn-vault-href="${escapeHtml(decoded)}"${titleAttr}>${label}</a>`;
        }
        const extAttr = href && !href.startsWith("#") ? ' data-rn-link="external"' : "";
        return `<a href="${escapeHtml(href)}"${extAttr}${titleAttr}>${label}</a>`;
      },
    },
  });
  return m;
}

export function renderInlineMarkdownToHtml(text: string): string {
  let processed = stripCommentsOutsideCode(text);
  const tokens: Array<{ placeholder: string; html: string }> = [];
  let tokenIndex = 0;
  const stash = (html: string) => {
    const placeholder = `RN_INLINE_${tokenIndex++}_END`;
    tokens.push({ placeholder, html });
    return placeholder;
  };
  const inlineMatches = findInlineMathMatches(processed);
  for (let i = inlineMatches.length - 1; i >= 0; i--) {
    const m = inlineMatches[i];
    const rendered = katex.renderToString(m.tex, {
      displayMode: false,
      throwOnError: false,
    });
    processed =
      processed.slice(0, m.index) +
      stash(`<span class="rn-math-inline" data-rn-math="inline">${rendered}</span>`) +
      processed.slice(m.index + m.length);
  }
  processed = processed.replace(/\[\[([^\]|]+)(?:\|([^\]]+))?\]\]/g, (_m, rawTarget: string, alias?: string) => {
    const target = rawTarget.trim();
    const shortTarget =
      target.includes("/") && !target.startsWith("#")
        ? (target.split("/").pop() ?? target)
        : target;
    const label = escapeHtml(alias?.trim() || shortTarget);
    return stash(
      `<button type="button" class="rn-wikilink" data-rn-link="wikilink" data-rn-wikilink="${escapeHtml(target)}">${label}</button>`
    );
  });
  let html = createMarkedInstance().parseInline(processed) as string;
  for (const t of tokens) {
    html = html.replaceAll(t.placeholder, t.html);
  }
  return html;
}

export function renderMarkdownToHtml(
  markdown: string,
  options?: { allowInlineJs?: boolean; _calloutDepth?: number }
): {
  frontmatter: Array<{ key: string; value: string }>;
  html: string;
} {
  const allowInlineJs = options?.allowInlineJs ?? false;
  const calloutDepth = options?._calloutDepth ?? 0;
  const { entries, body } = extractFrontmatter(markdown);

  const tokens: Array<{ placeholder: string; html: string }> = [];
  let tokenIndex = 0;
  const stash = (html: string) => {
    const placeholder = `RN_TOKEN_${tokenIndex++}_END`;
    tokens.push({ placeholder, html });
    return placeholder;
  };

  let processed = stripCommentsOutsideCode(body);
  const fnResult = calloutDepth === 0 ? extractFootnotes(processed) : null;
  if (fnResult) processed = fnResult.body;

  // Obsidian callouts > [!type][+-]? Title (processed before math/wikilinks/tables so nested > blocks work cleanly)
  if (calloutDepth < 8) {
    processed = processed
      .split(/(```[\s\S]*?```)/g)
      .map((part) => {
        if (part.startsWith("```")) return part;
        return part.replace(
          /^>\s*\[!([a-zA-Z0-9_-]+)\]([+-])?([^\n]*)(?:\n((?:(?![ \t]*$)(?!>\s*\[!)[^\n]+\n?)*))?/gm,
          (_m, kind: string, fold: string | undefined, title: string, rest = "") => {
            const spec = resolveCalloutSpec(kind);
            const cleanBody = rest.replace(/^>\s?/gm, "").trim();
            const titleText = title.trim() || defaultCalloutTitle(kind);
            const heading = `${calloutIconSvg(kind)}<span class="rn-callout-title-text">${renderInlineMarkdownToHtml(titleText)}</span>`;
            const renderedBody = cleanBody
              ? renderMarkdownToHtml(cleanBody, {
                  allowInlineJs,
                  _calloutDepth: calloutDepth + 1,
                }).html
              : "";
            const attrs = `class="rn-callout" data-rn-callout="${escapeHtml(spec.canonical)}" data-rn-callout-raw="${escapeHtml(kind.toLowerCase())}"`;
            if (fold === "+" || fold === "-") {
              const openAttr = fold === "+" ? " open" : "";
              return `\n\n${stash(
                `<details ${attrs}${openAttr}>
                  <summary class="rn-callout-title">${heading}${CALLOUT_FOLD_SVG}</summary>
                  <div class="rn-callout-body">${renderedBody}</div>
                </details>`
              )}\n\n`;
            }
            return `\n\n${stash(
              `<div ${attrs}>
                <div class="rn-callout-title">${heading}</div>
                <div class="rn-callout-body">${renderedBody}</div>
              </div>`
            )}\n\n`;
          }
        );
      })
      .join("");
  }

  // Block math $$ ... $$
  processed = mapOutsideCode(processed, (part) =>
    part.replace(/\$\$([\s\S]+?)\$\$/g, (_m, tex: string) => {
      const rendered = katex.renderToString(tex.trim(), {
        displayMode: true,
        throwOnError: false,
      });
      return `\n\n${stash(`<div class="rn-math-block" data-rn-math="block">${rendered}</div>`)}\n\n`;
    })
  );

  // Inline math $ ... $ (no outer whitespace allowed next to delimiters)
  processed = mapOutsideCode(processed, (part) => {
    const inlineMatches = findInlineMathMatches(part);
    let out = part;
    for (let i = inlineMatches.length - 1; i >= 0; i--) {
      const m = inlineMatches[i];
      const rendered = katex.renderToString(m.tex, {
        displayMode: false,
        throwOnError: false,
      });
      const token = stash(`<span class="rn-math-inline" data-rn-math="inline">${rendered}</span>`);
      out = out.slice(0, m.index) + token + out.slice(m.index + m.length);
    }
    return out;
  });

  // Obsidian-style embeds ![[path|alias]] (supports |200 and |200x100 sizing)
  processed = mapOutsideCode(processed, (part) =>
    part.replace(/!\[\[([^\]|]+)(?:\|([^\]]+))?\]\]/g, (_m, rawPath: string, alias?: string) => {
      const src = rawPath.trim();
      const kind = classifyEmbed(src);
      const sizeInfo = parseImageSizeAlias(alias);
      const label = escapeHtml(sizeInfo.label || src);
      const widthAttr = sizeInfo.width ? ` data-rn-width="${sizeInfo.width}"` : "";
      const heightAttr = sizeInfo.height ? ` data-rn-height="${sizeInfo.height}"` : "";
      return stash(
        `<div class="rn-embed rn-embed-${kind}" data-rn-embed="${kind}" data-rn-src="${escapeHtml(src)}"${widthAttr}${heightAttr}>
          <div class="rn-embed-body">Loading ${label}…</div>
        </div>`
      );
    })
  );

  // Inline executable code spans: `sql: SELECT …` / `js: <expr>`
  // (backtick-wrapped so the end is unambiguous; hydrated by MarkdownPreview).
  processed = processed
    .split(/(```[\s\S]*?```)/g)
    .map((part) => {
      if (part.startsWith("```")) return part;
      return part.replace(/`(sql|js):[ \t]+([^`\n]+)`/g, (_m, kind: string, raw: string) => {
        const body = escapeHtml(raw.trim());
        const cls = kind === "sql" ? "rn-sql-inline" : "rn-js-inline";
        const attr = kind === "sql" ? "data-rn-sql-inline" : "data-rn-js-inline";
        const srcCls = kind === "sql" ? "rn-sql-src-inline" : "rn-js-src-inline";
        return stash(`<span class="${cls}" ${attr}="true"><code class="${srcCls}">${body}</code></span>`);
      });
    })
    .join("");

  // Obsidian-style wikilinks [[note|alias]]
  processed = mapOutsideCode(processed, (part) =>
    part.replace(/\[\[([^\]|]+)(?:\|([^\]]+))?\]\]/g, (_m, rawTarget: string, alias?: string) => {
      const target = rawTarget.trim();
      const shortTarget =
        target.includes("/") && !target.startsWith("#")
          ? (target.split("/").pop() ?? target)
          : target;
      const label = escapeHtml(alias?.trim() || shortTarget);
      return stash(
        `<button type="button" class="rn-wikilink" data-rn-link="wikilink" data-rn-wikilink="${escapeHtml(target)}">${label}</button>`
      );
    })
  );

  // Executable sql: fenced blocks (hydrated by MarkdownPreview via vault_query)
  processed = processed.replace(
    /```sql:\r?\n([\s\S]*?)```/g,
    (_m, rawBody: string) =>
      stash(
        `<div class="rn-sql-block" data-rn-sql="true"><pre class="rn-sql-src">${escapeHtml(rawBody.trim())}</pre></div>`
      )
  );

  // Executable js: fenced blocks (sandboxed iframe + riddle bridge in preview)
  processed = processed.replace(
    /```js:\r?\n([\s\S]*?)```/g,
    (_m, rawBody: string) =>
      stash(
        `<div class="rn-js-block" data-rn-js="true"><pre class="rn-js-src">${escapeHtml(rawBody.trim())}</pre></div>`
      )
  );

  // Mermaid diagram fenced blocks: ```mermaid
  processed = processed.replace(
    /```mermaid\r?\n([\s\S]*?)```/g,
    (_m, rawBody: string) =>
      stash(
        `<div class="rn-mermaid" data-rn-mermaid="true"><pre class="rn-mermaid-src">${escapeHtml(rawBody.trim())}</pre></div>`
      )
  );

  // Custom plugin component fenced blocks: ```rn-component:<name>
  processed = processed.replace(
    /```rn-component:([a-zA-Z0-9_-]+)\r?\n([\s\S]*?)```/g,
    (_m, name: string, rawBody: string) => stash(renderCustomComponentBlock(name, rawBody))
  );

  // Trailing block IDs (^block-id) outside code
  processed = mapOutsideCode(processed, (part) =>
    part.replace(/(^|\s)\^([a-zA-Z0-9_-]+)(?=\s*$)/gm, (_m, lead: string, id: string) =>
      `${lead}${stash(`<span class="rn-block-id" id="rn-block-${escapeHtml(id)}" data-rn-block="${escapeHtml(id)}"></span>`)}`
    )
  );

  // Isolate <style>, <html>, or <script> blocks in a sandboxed iframe (outside fenced code)
  processed = processed
    .split(/(```[\s\S]*?```)/g)
    .map((part) => {
      if (part.startsWith("```")) return part;
      const lines = part.split("\n");
      const outLines: string[] = [];
      for (let i = 0; i < lines.length; i += 1) {
        const htmlBlock = scanHtmlBlock(lines, i);
        if (htmlBlock && htmlBlock.needsIframe) {
          const frameId = `rn-preview-frame-${tokenIndex}`;
          const { srcdoc, hadBlockedJs } = buildSandboxedHtmlSrcdoc(
            htmlBlock.rawHtml,
            allowInlineJs,
            frameId
          );
          const { html: strippedOnly } = sanitizeHtmlForNoJs(htmlBlock.rawHtml);
          if (!allowInlineJs && !strippedOnly.trim() && hadBlockedJs) {
            outLines.push(
              "",
              stash(
                `<div class="rn-js-blocked">JavaScript is disabled (enable in Settings → Security)</div>`
              ),
              ""
            );
          } else {
            const escapedDoc = escapeHtml(srcdoc);
            const sandboxAttr = allowInlineJs ? 'sandbox="allow-scripts"' : 'sandbox=""';
            const notice = hadBlockedJs
              ? `<div class="rn-js-blocked">JavaScript is disabled (enable in Settings → Security)</div>`
              : "";
            outLines.push(
              "",
              stash(
                `<div class="rn-embed rn-embed-html" data-rn-inline-html="true">
                  ${notice}
                  <iframe ${sandboxAttr} data-rn-iframe-id="${escapeHtml(frameId)}" srcdoc="${escapedDoc}" title="Inline HTML"></iframe>
                </div>`
              ),
              ""
            );
          }
          i = htmlBlock.endLineIdx;
          continue;
        }
        outLines.push(lines[i]);
      }
      return outLines.join("\n");
    })
    .join("");

  // Preserve raw HTML elements exactly (svg, img, span, ...). Markdown is
  // not parsed inside them; fenced code is left alone so it stays escaped.
  const safeStashHtml = (rawHtml: string) => {
    if (allowInlineJs) return stash(rawHtml);
    const { html: cleanHtml, hadBlockedJs } = sanitizeHtmlForNoJs(rawHtml);
    if (!cleanHtml.trim() && hadBlockedJs) {
      return stash(
        `<span class="rn-js-blocked">JavaScript disabled (Settings → Security)</span>`
      );
    }
    return stash(cleanHtml);
  };
  processed = processed
    .split(/(```[\s\S]*?```)/g)
    .map((part) =>
      part.startsWith("```") ? part : stashHtmlElements(part, safeStashHtml)
    )
    .join("");

  const marked = createMarkedInstance();

  let html = marked.parse(processed) as string;
  if (fnResult && fnResult.order.length > 0) {
    const itemsHtml = fnResult.order
      .map((id) => {
        const rawDef = fnResult.defs.get(id) ?? "";
        const backref = ` <a class="rn-footnote-backref" href="#rn-fnref-${escapeHtml(id)}" aria-label="Back to reference">↩</a>`;
        const withBackref = renderFootnoteItemHtml(rawDef, backref, {
          allowInlineJs,
          _calloutDepth: calloutDepth,
        });
        return `<li id="rn-fn-${escapeHtml(id)}">${withBackref}</li>`;
      })
      .join("");
    html += `<section class="rn-footnotes"><hr><ol>${itemsHtml}</ol></section>`;
  }
  html = html.replace(
    /<table\b[\s\S]*?<\/table>/g,
    (tableHtml) => `<div class="rn-table-scroll" tabindex="0">${tableHtml}</div>`
  );
  let cbIndex = 0;
  html = html.replace(
    /<li>\s*<input\b([^>]*?)type="checkbox"([^>]*?)>\s*([\s\S]*?)(?=<(?:ul|ol)\b|<\/li>)/gi,
    (_m, before: string, after: string, label: string) => {
      const cleaned = `${before}type="checkbox"${after}`.replace(/\sdisabled(?:="")?/gi, "");
      return `<li class="rn-task-item"><input ${cleaned} data-rn-cb-index="${cbIndex++}"><span class="rn-task-text">${label.trim()}</span>`;
    }
  );
  html = html.replace(/<li>\s*\[([^\]\n]{1,6})\]\s*/g, (match, raw: string) => {
    // Marked escapes `>`, `<`, `"` inside list items, so decode before lookup.
    const char = raw
      .replace(/&gt;/g, ">")
      .replace(/&lt;/g, "<")
      .replace(/&quot;/g, '"')
      .replace(/&#39;/g, "'")
      .replace(/&amp;/g, "&");
    if (char.length !== 1) return match;
    const status = getTaskStatus(char);
    if (!status || status.marker === " " || status.marker === "x") return match;
    if (status.marker === "*") {
      return '<li class="rn-task-star"><span class="cm-rn-star">★</span> ';
    }
    const marker = escapeHtml(status.marker);
    const icon = status.icon
      ? `<svg class="cm-rn-status-icon" viewBox="0 0 256 256" aria-hidden="true"><path fill="currentColor" d="${status.icon}"/></svg>`
      : "";
    return `<li class="rn-task-item" data-rn-task="${marker}"><span class="cm-rn-marker-status" data-rn-status="${marker}" title="${escapeHtml(status.label)}">${icon}</span>`;
  });
  let rnTaskIndex = 0;
  html = html.replace(
    /<li class="rn-task-(?:item|star)"/g,
    (m) => `${m} data-rn-task-index="${rnTaskIndex++}"`
  );
  for (const t of tokens) {
    html = html.replaceAll(t.placeholder, t.html);
  }

  return { frontmatter: entries, html };
}

export interface MarkdownBlock {
  index: number;
  raw: string;
}

export function splitMarkdownBlocks(body: string): MarkdownBlock[] {
  const lines = body.split(/\r?\n/);
  const blocks: MarkdownBlock[] = [];
  let current: string[] = [];
  let inFence = false;
  let inMath = false;

  const flush = () => {
    if (current.length > 0) {
      blocks.push({ index: blocks.length, raw: current.join("\n") });
      current = [];
    }
  };

  for (const line of lines) {
    const trimmed = line.trim();

    if (trimmed.startsWith("```")) {
      current.push(line);
      if (inFence) {
        inFence = false;
        flush();
      } else {
        inFence = true;
      }
      continue;
    }

    if (inFence) {
      current.push(line);
      continue;
    }

    if (trimmed === "$$") {
      current.push(line);
      if (inMath) {
        inMath = false;
        flush();
      } else {
        inMath = true;
      }
      continue;
    }

    if (inMath) {
      current.push(line);
      continue;
    }

    if (trimmed === "") {
      flush();
      continue;
    }

    if (/^#{1,6}\s/.test(trimmed)) {
      flush();
      blocks.push({ index: blocks.length, raw: line });
      continue;
    }

    current.push(line);
  }

  flush();
  return blocks;
}

export function renderInlineMarkdown(text: string): string {
  let out = escapeHtml(text);
  out = out.replace(/`([^`]+)`/g, "<code>$1</code>");
  out = out.replace(/\*\*([^*]+)\*\*/g, "<strong>$1</strong>");
  out = out.replace(/\*([^*]+)\*/g, "<em>$1</em>");
  out = out.replace(
    /\[\[([^\]|]+)(?:\|([^\]]+))?\]\]/g,
    (_m, target: string, alias?: string) =>
      `<button type="button" class="rn-wikilink" data-rn-link="wikilink" data-rn-wikilink="${target}">${alias || target}</button>`
  );
  return out;
}

export function renderLiveLineHtml(line: string): {
  html: string;
  lineClass: string;
} {
  if (line.trim() === "") {
    return { html: "<br>", lineClass: "rn-ce-line" };
  }

  const hMatch = line.match(/^(#{1,6})\s+(.*)$/);
  if (hMatch) {
    const level = hMatch[1].length;
    return {
      html: renderInlineMarkdown(hMatch[2]) || "<br>",
      lineClass: `rn-ce-line rn-ce-h${level}`,
    };
  }

  if (/^---+$/.test(line.trim())) {
    return {
      html: `<span class="rn-ce-hr"></span>`,
      lineClass: "rn-ce-line",
    };
  }

  const bqMatch = line.match(/^>\s?(.*)$/);
  if (bqMatch) {
    return {
      html: renderInlineMarkdown(bqMatch[1]) || "<br>",
      lineClass: "rn-ce-line rn-ce-quote",
    };
  }

  const ulMatch = line.match(/^(\s*)[-*]\s+(.*)$/);
  if (ulMatch) {
    return {
      html: `<span class="rn-ce-bullet">•</span> ${renderInlineMarkdown(ulMatch[2])}`,
      lineClass: "rn-ce-line rn-ce-list",
    };
  }

  return {
    html: renderInlineMarkdown(line),
    lineClass: "rn-ce-line",
  };
}
