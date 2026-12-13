import { Marked } from "marked";
import katex from "katex";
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

function escapeHtml(value: string): string {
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
  const ext = target.split(".").pop()?.toLowerCase() ?? "";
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

  let processed = body;

  // Obsidian callouts > [!type] Title (processed before math/wikilinks/tables so nested > blocks work cleanly)
  if (calloutDepth < 8) {
    processed = processed
      .split(/(```[\s\S]*?```)/g)
      .map((part) => {
        if (part.startsWith("```")) return part;
        return part.replace(
          /^>\s*\[!([a-zA-Z0-9_-]+)\]([^\n]*)(?:\n((?:>[^\n]*\n?)*))?/gm,
          (_m, kind: string, title: string, rest = "") => {
            const cleanBody = rest.replace(/^>\s?/gm, "").trim();
            const heading = escapeHtml(title.trim() || kind.toUpperCase());
            const renderedBody = cleanBody
              ? renderMarkdownToHtml(cleanBody, {
                  allowInlineJs,
                  _calloutDepth: calloutDepth + 1,
                }).html
              : "";
            return `\n\n${stash(
              `<div class="rn-callout" data-rn-callout="${escapeHtml(kind.toLowerCase())}">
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
  processed = processed.replace(/\$\$([\s\S]+?)\$\$/g, (_m, tex: string) => {
    const rendered = katex.renderToString(tex.trim(), {
      displayMode: true,
      throwOnError: false,
    });
    return `\n\n${stash(`<div class="rn-math-block" data-rn-math="block">${rendered}</div>`)}\n\n`;
  });

  // Inline math $ ... $ (no outer whitespace allowed next to delimiters)
  const inlineMatches = findInlineMathMatches(processed);
  for (let i = inlineMatches.length - 1; i >= 0; i--) {
    const m = inlineMatches[i];
    const rendered = katex.renderToString(m.tex, {
      displayMode: false,
      throwOnError: false,
    });
    const token = stash(`<span class="rn-math-inline" data-rn-math="inline">${rendered}</span>`);
    processed =
      processed.slice(0, m.index) + token + processed.slice(m.index + m.length);
  }

  // Obsidian-style embeds ![[path|alias]]
  processed = processed.replace(/!\[\[([^\]|]+)(?:\|([^\]]+))?\]\]/g, (_m, rawPath: string, alias?: string) => {
    const src = rawPath.trim();
    const kind = classifyEmbed(src);
    const label = escapeHtml(alias?.trim() || src);
    return stash(
      `<div class="rn-embed rn-embed-${kind}" data-rn-embed="${kind}" data-rn-src="${escapeHtml(src)}">
        <div class="rn-embed-body">Loading ${label}…</div>
      </div>`
    );
  });

  // Obsidian-style wikilinks [[note|alias]]
  processed = processed.replace(/\[\[([^\]|]+)(?:\|([^\]]+))?\]\]/g, (_m, rawTarget: string, alias?: string) => {
    const target = rawTarget.trim();
    const shortTarget =
      target.includes("/") && !target.startsWith("#")
        ? (target.split("/").pop() ?? target)
        : target;
    const label = escapeHtml(alias?.trim() || shortTarget);
    return stash(
      `<button type="button" class="rn-wikilink" data-rn-wikilink="${escapeHtml(target)}">${label}</button>`
    );
  });

  // Custom plugin component fenced blocks: ```rn-component:<name>
  processed = processed.replace(
    /```rn-component:([a-zA-Z0-9_-]+)\r?\n([\s\S]*?)```/g,
    (_m, name: string, rawBody: string) => stash(renderCustomComponentBlock(name, rawBody))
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

  const marked = new Marked({
    gfm: true,
    breaks: false,
  });

  let html = marked.parse(processed) as string;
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
      `<button type="button" class="rn-wikilink" data-rn-wikilink="${target}">${alias || target}</button>`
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
