import { languages } from "@codemirror/language-data";
import { HighlightStyle, ensureSyntaxTree, syntaxTree, type LanguageSupport } from "@codemirror/language";
import { EditorState } from "@codemirror/state";
import { highlightTree } from "@lezer/highlight";
import { tags } from "@lezer/highlight";

/**
 * Syntax highlighting for *rendered* HTML code blocks (`<pre><code>`), which
 * the markdown renderer emits as plain text. The editor gets highlighting
 * natively from CodeMirror; embedded notes (rendered to HTML inside widgets)
 * and the reading preview need this to look the same.
 *
 * Reuses the editor's Lezer parsers (via @codemirror/language-data, lazily
 * loaded per language) and mirrors the token→color mapping in
 * editor/highlight.ts, but emits classes (`tok-*`, styled in riddlenote.css
 * from the --rn-hl-* tokens) instead of inline styles.
 */
export const embedHighlightStyle = HighlightStyle.define([
  {
    tag: [tags.keyword, tags.controlKeyword, tags.operatorKeyword, tags.definitionKeyword, tags.moduleKeyword],
    class: "tok-keyword",
  },
  {
    tag: [tags.string, tags.special(tags.string), tags.attributeValue],
    class: "tok-string",
  },
  {
    tag: [tags.number, tags.integer, tags.float, tags.bool, tags.null, tags.atom],
    class: "tok-number",
  },
  {
    tag: [tags.comment, tags.lineComment, tags.blockComment, tags.docComment],
    class: "tok-comment",
  },
  {
    tag: [tags.function(tags.variableName), tags.function(tags.propertyName)],
    class: "tok-function",
  },
  {
    tag: [tags.typeName, tags.className, tags.tagName, tags.namespace],
    class: "tok-type",
  },
  { tag: [tags.propertyName], class: "tok-property" },
  {
    tag: [tags.operator, tags.punctuation, tags.bracket],
    class: "tok-operator",
  },
  { tag: [tags.regexp, tags.escape], class: "tok-regexp" },
  {
    tag: [tags.meta, tags.processingInstruction, tags.labelName, tags.link, tags.url],
    class: "tok-meta",
  },
]);

function escapeHtml(text: string): string {
  return text.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
}

const supportCache = new Map<string, Promise<LanguageSupport | null>>();

function normalizeLang(lang: string): string {
  return lang.trim().toLowerCase();
}

async function loadSupport(lang: string): Promise<LanguageSupport | null> {
  const key = normalizeLang(lang);
  const cached = supportCache.get(key);
  if (cached) return cached;
  const promise = (async () => {
    const desc =
      languages.find((l) => l.alias.includes(key) || l.name.toLowerCase() === key) ??
      languages.find((l) => l.extensions.includes(key));
    if (!desc) return null;
    try {
      return await desc.load();
    } catch {
      return null;
    }
  })();
  supportCache.set(key, promise);
  return promise;
}

/** Highlight `code` in `lang` to HTML with tok-* spans; plain escaped text if unsupported. */
export async function highlightCodeToHtml(code: string, lang: string): Promise<string> {
  if (!lang.trim()) return escapeHtml(code);
  const support = await loadSupport(lang);
  if (!support) return escapeHtml(code);

  const state = EditorState.create({ doc: code, extensions: [support] });
  const tree = ensureSyntaxTree(state, code.length, 1000) ?? syntaxTree(state);

  const segments: Array<{ from: number; to: number; className: string }> = [];
  highlightTree(
    tree,
    embedHighlightStyle,
    (from, to, classes) => {
      if (classes && to > from) segments.push({ from, to, className: classes });
    },
    0,
    code.length
  );

  let html = "";
  let pos = 0;
  for (const seg of segments) {
    if (seg.from > pos) html += escapeHtml(code.slice(pos, seg.from));
    html += `<span class="${seg.className}">${escapeHtml(code.slice(seg.from, seg.to))}</span>`;
    pos = seg.to;
  }
  if (pos < code.length) html += escapeHtml(code.slice(pos));
  return html;
}

function languageOf(codeEl: HTMLElement): string {
  for (const cls of codeEl.classList) {
    if (cls.startsWith("language-")) return cls.slice("language-".length);
  }
  return "";
}

/**
 * Highlight every unhighlighted `<pre><code class="language-*">` under `root`
 * (embedded notes, reading preview). Mermaid sources are excluded.
 */
export async function highlightCodeBlocks(
  root: HTMLElement,
  onMeasure?: () => void
): Promise<void> {
  const blocks = Array.from(
    root.querySelectorAll<HTMLElement>("pre > code[class*='language-']:not([data-rn-highlighted])")
  ).filter((codeEl) => !codeEl.closest("[data-rn-mermaid]"));
  if (blocks.length === 0) return;

  await Promise.all(
    blocks.map(async (codeEl) => {
      const lang = languageOf(codeEl);
      if (!lang || lang === "text" || lang === "txt") return;
      codeEl.dataset.rnHighlighted = "true";
      const code = codeEl.textContent ?? "";
      if (!code.trim()) return;
      const html = await highlightCodeToHtml(code, lang);
      if (codeEl.isConnected) {
        codeEl.innerHTML = html;
        onMeasure?.();
      }
    })
  );
}
