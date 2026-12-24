import {
  acceptCompletion,
  autocompletion,
  completionKeymap,
  nextSnippetField,
  prevSnippetField,
  snippet,
  snippetCompletion,
  type Completion,
  type CompletionContext,
  type CompletionResult,
} from "@codemirror/autocomplete";
import { Prec, type EditorState, type Extension } from "@codemirror/state";
import { EditorView, keymap } from "@codemirror/view";
import { readVaultFile } from "$lib/api/vault";
import { extractBlocks } from "$lib/markdown/links";
import type { VaultEntry } from "$lib/types";
import { getPluginSlashCommands } from "$lib/plugins/contributions";
import { pluginManager } from "$lib/plugins/manager.svelte";
import { embeddedIdeCompletionSource, tryExpandEmmet } from "$lib/editor/embeddedIde";

interface MathSymbolSpec {
  label: string;
  detail: string;
  template?: string;
}

const MATH_ITEMS: MathSymbolSpec[] = [
  { label: "\\frac", detail: "Fraction", template: "\\frac{#{a}}{#{b}}" },
  { label: "\\dfrac", detail: "Display fraction", template: "\\dfrac{#{a}}{#{b}}" },
  { label: "\\sqrt", detail: "Square root", template: "\\sqrt{#{x}}" },
  { label: "\\sum", detail: "Summation", template: "\\sum_{#{i=1}}^{#{n}}" },
  { label: "\\prod", detail: "Product", template: "\\prod_{#{i=1}}^{#{n}}" },
  { label: "\\int", detail: "Integral", template: "\\int_{#{a}}^{#{b}}" },
  { label: "\\iint", detail: "Double integral", template: "\\iint_{#{D}}" },
  { label: "\\oint", detail: "Contour integral", template: "\\oint_{#{C}}" },
  { label: "\\lim", detail: "Limit", template: "\\lim_{#{x \\to \\infty}}" },
  { label: "\\partial", detail: "Partial derivative ∂" },
  { label: "\\nabla", detail: "Nabla ∇" },
  { label: "\\infty", detail: "Infinity ∞" },
  { label: "\\approx", detail: "Approximately ≈" },
  { label: "\\equiv", detail: "Equivalent ≡" },
  { label: "\\neq", detail: "Not equal ≠" },
  { label: "\\leq", detail: "Less or equal ≤" },
  { label: "\\geq", detail: "Greater or equal ≥" },
  { label: "\\pm", detail: "Plus/minus ±" },
  { label: "\\times", detail: "Multiply ×" },
  { label: "\\cdot", detail: "Dot product ·" },
  { label: "\\in", detail: "Element of ∈" },
  { label: "\\notin", detail: "Not element of ∉" },
  { label: "\\subset", detail: "Subset ⊂" },
  { label: "\\subseteq", detail: "Subset or equal ⊆" },
  { label: "\\cup", detail: "Union ∪" },
  { label: "\\cap", detail: "Intersection ∩" },
  { label: "\\forall", detail: "For all ∀" },
  { label: "\\exists", detail: "Exists ∃" },
  { label: "\\implies", detail: "Implies ⟹" },
  { label: "\\iff", detail: "If and only if ⟺" },
  { label: "\\to", detail: "Right arrow →" },
  { label: "\\mapsto", detail: "Maps to ↦" },
  { label: "\\vec", detail: "Vector arrow", template: "\\vec{#{v}}" },
  { label: "\\hat", detail: "Hat accent", template: "\\hat{#{x}}" },
  { label: "\\bar", detail: "Bar accent", template: "\\bar{#{x}}" },
  { label: "\\overline", detail: "Overline", template: "\\overline{#{x}}" },
  { label: "\\tilde", detail: "Tilde accent", template: "\\tilde{#{x}}" },
  { label: "\\dot", detail: "Time derivative dot", template: "\\dot{#{x}}" },
  { label: "\\text", detail: "Text in math", template: "\\text{#{label}}" },
  { label: "\\mathbf", detail: "Bold math", template: "\\mathbf{#{X}}" },
  { label: "\\mathrm", detail: "Roman math", template: "\\mathrm{#{d}}" },
  { label: "\\mathcal", detail: "Calligraphic", template: "\\mathcal{#{L}}" },
  { label: "\\mathbb", detail: "Blackboard bold", template: "\\mathbb{#{R}}" },
  { label: "\\left", detail: "Auto-sized brackets", template: "\\left( #{expr} \\right)" },
  {
    label: "\\begin{bmatrix}",
    detail: "Bracket matrix",
    template: "\\begin{bmatrix}\n#{a} & #{b} \\\\\n#{c} & #{d}\n\\end{bmatrix}",
  },
  {
    label: "\\begin{pmatrix}",
    detail: "Paren matrix",
    template: "\\begin{pmatrix}\n#{a} & #{b} \\\\\n#{c} & #{d}\n\\end{pmatrix}",
  },
  {
    label: "\\begin{cases}",
    detail: "Piecewise cases",
    template: "\\begin{cases}\n#{expr1} & #{cond1} \\\\\n#{expr2} & #{cond2}\n\\end{cases}",
  },
  {
    label: "\\begin{aligned}",
    detail: "Aligned equations",
    template: "\\begin{aligned}\n#{lhs} &= #{rhs}\n\\end{aligned}",
  },
  { label: "\\alpha", detail: "Greek α" },
  { label: "\\beta", detail: "Greek β" },
  { label: "\\gamma", detail: "Greek γ" },
  { label: "\\delta", detail: "Greek δ" },
  { label: "\\epsilon", detail: "Greek ϵ" },
  { label: "\\varepsilon", detail: "Greek ε" },
  { label: "\\zeta", detail: "Greek ζ" },
  { label: "\\eta", detail: "Greek η" },
  { label: "\\theta", detail: "Greek θ" },
  { label: "\\lambda", detail: "Greek λ" },
  { label: "\\mu", detail: "Greek μ" },
  { label: "\\nu", detail: "Greek ν" },
  { label: "\\xi", detail: "Greek ξ" },
  { label: "\\pi", detail: "Greek π" },
  { label: "\\rho", detail: "Greek ρ" },
  { label: "\\sigma", detail: "Greek σ" },
  { label: "\\tau", detail: "Greek τ" },
  { label: "\\phi", detail: "Greek ϕ" },
  { label: "\\varphi", detail: "Greek φ" },
  { label: "\\chi", detail: "Greek χ" },
  { label: "\\psi", detail: "Greek ψ" },
  { label: "\\omega", detail: "Greek ω" },
  { label: "\\Gamma", detail: "Greek Γ" },
  { label: "\\Delta", detail: "Greek Δ" },
  { label: "\\Theta", detail: "Greek Θ" },
  { label: "\\Lambda", detail: "Greek Λ" },
  { label: "\\Sigma", detail: "Greek Σ" },
  { label: "\\Phi", detail: "Greek Φ" },
  { label: "\\Psi", detail: "Greek Ψ" },
  { label: "\\Omega", detail: "Greek Ω" },
];

const MATH_COMPLETIONS: Completion[] = MATH_ITEMS.map((item) =>
  item.template
    ? snippetCompletion(item.template, {
        label: item.label,
        detail: item.detail,
        type: "function",
      })
    : {
        label: item.label,
        detail: item.detail,
        type: "constant",
        apply: item.label,
      }
);

/** Same commands without the leading backslash, so `begin` matches
 * `\begin{bmatrix}` etc. The backslash is still inserted on accept. */
const MATH_BARE_COMPLETIONS: Completion[] = MATH_ITEMS.map((item) => {
  const bareLabel = item.label.replace(/^\\/, "");
  return item.template
    ? snippetCompletion(item.template, {
        label: bareLabel,
        displayLabel: item.label,
        detail: item.detail,
        type: "function",
      })
    : {
        label: bareLabel,
        displayLabel: item.label,
        detail: item.detail,
        type: "constant",
        apply: item.label,
      };
});

const CALLOUT_TYPES = [
  { label: "note", detail: "General note callout" },
  { label: "abstract", detail: "Abstract or summary" },
  { label: "summary", detail: "Summary callout" },
  { label: "tldr", detail: "TL;DR callout" },
  { label: "info", detail: "Informational notice" },
  { label: "todo", detail: "Action item callout" },
  { label: "tip", detail: "Helpful tip" },
  { label: "hint", detail: "Helpful hint" },
  { label: "important", detail: "Key highlight" },
  { label: "success", detail: "Completed or passing state" },
  { label: "check", detail: "Checked / done callout" },
  { label: "done", detail: "Done callout" },
  { label: "question", detail: "Open question" },
  { label: "help", detail: "Help callout" },
  { label: "faq", detail: "FAQ callout" },
  { label: "warning", detail: "Caution or warning" },
  { label: "caution", detail: "Caution callout" },
  { label: "attention", detail: "Attention callout" },
  { label: "failure", detail: "Failure callout" },
  { label: "fail", detail: "Fail callout" },
  { label: "missing", detail: "Missing item callout" },
  { label: "danger", detail: "Critical risk or alert" },
  { label: "error", detail: "Error callout" },
  { label: "bug", detail: "Bug callout" },
  { label: "example", detail: "Worked example" },
  { label: "quote", detail: "Highlighted quotation" },
  { label: "cite", detail: "Citation callout" },
];

const FENCE_COMPLETIONS: Completion[] = [
  snippetCompletion("rn-component:callout-card\ntitle: #{Title}\nbadge: #{Plugin}\nbody: #{Body}\n```", {
    label: "rn-component:callout-card",
    detail: "RiddleNote custom plugin element",
    type: "type",
    boost: 10,
  }),
  ...["ts", "js", "rust", "sql", "python", "html", "css", "json", "bash", "markdown", "yaml"].map(
    (lang) => ({
      label: lang,
      detail: `${lang} code block`,
      type: "keyword",
    })
  ),
];

function slash(
  template: string,
  label: string,
  detail: string,
  type: string
): Completion {
  return {
    label,
    detail,
    type,
    apply(view, completion, from, to) {
      const line = view.state.doc.lineAt(from);
      const quoteMatch = line.text.match(/^(\s*(?:>\s*)+)/);
      const quotePrefix = quoteMatch ? quoteMatch[1] : "";
      const normalizedQuote =
        quotePrefix && !/\s$/.test(quotePrefix) ? `${quotePrefix} ` : quotePrefix;
      const beforeSlash = line.text.slice(quotePrefix.length, from - line.from);
      let insertFrom = from;
      let finalTemplate =
        normalizedQuote && template.includes("\n")
          ? template.replace(/\n/g, `\n${normalizedQuote}`)
          : template;
      if (template.includes("\n") && beforeSlash.trim() !== "") {
        const trailingWs = beforeSlash.match(/[ \t]+$/)?.[0].length ?? 0;
        insertFrom = from - trailingWs;
        finalTemplate = `\n${normalizedQuote}${finalTemplate}`;
      } else if (quotePrefix && !/\s$/.test(quotePrefix) && beforeSlash === "") {
        finalTemplate = ` ${finalTemplate}`;
      }
      snippet(finalTemplate)(view, completion, insertFrom, to);
    },
  };
}

const SLASH_DEFS: Array<{
  template: string;
  label: string;
  detail: string;
  type: string;
}> = [
  { template: "> [!#{note}] #{Title}\n> #{Body}", label: "/callout", detail: "Insert callout block", type: "slash-callout" },
  { template: "$$\n#{expression}\n$$", label: "/math", detail: "Insert block equation", type: "slash-math" },
  { template: "$#{expression}$", label: "/inline-math", detail: "Insert inline equation", type: "slash-math" },
  { template: "```#{ts}\n#{code}\n```", label: "/code", detail: "Insert fenced code block", type: "slash-code" },
  {
    template: "```rn-component:callout-card\ntitle: #{Title}\nbadge: #{Plugin}\nbody: #{Body}\n```",
    label: "/component",
    detail: "Insert custom element",
    type: "slash-component",
  },
  { template: "| #{Column} | #{Column} |\n| --- | --- |\n| #{Cell} | #{Cell} |", label: "/table", detail: "Insert table", type: "slash-table" },
  { template: "- [ ] #{Task}", label: "/todo", detail: "Insert checklist item", type: "slash-task" },
  { template: "- [*] #{Highlighted task}", label: "/star", detail: "Insert star task", type: "slash-star" },
  { template: "- [/] #{In progress}", label: "/progress", detail: "Insert in-progress task", type: "slash-task" },
  { template: "- [-] #{Cancelled}", label: "/cancelled", detail: "Insert cancelled task", type: "slash-task" },
  { template: "- [?] #{Question}", label: "/question", detail: "Insert question task", type: "slash-task" },
  { template: "- [!] #{Important}", label: "/important", detail: "Insert important task", type: "slash-task" },
  { template: "[[#{Note}]]", label: "/link", detail: "Insert wikilink", type: "slash-link" },
  { template: "![[#{attachments/file}]]", label: "/embed", detail: "Insert attachment embed", type: "slash-embed" },
];

const SLASH_COMPLETIONS: Completion[] = SLASH_DEFS.map((d) =>
  slash(d.template, d.label, d.detail, d.type)
);

/** Slash commands that are safe inside a table cell (inline-only). Block
 *  inserts (callout, table, math block, code fence, component, task lists)
 *  are hidden there — same restriction as the context menu. */
const SLASH_INLINE_LABELS = new Set(["/inline-math", "/link", "/embed"]);

function isTableSeparatorText(text: string): boolean {
  return text.includes("-") && text.includes("|") && /^\s*\|[\s:|-]+\|?\s*$/.test(text);
}

function isTableRowText(text: string): boolean {
  const trimmed = text.trim();
  return trimmed.includes("|") && !trimmed.startsWith("```");
}

function isInTableRow(state: EditorState, pos: number): boolean {
  const line = state.doc.lineAt(pos);
  if (!isTableRowText(line.text)) return false;
  const prev = line.number > 1 ? state.doc.line(line.number - 1).text : "";
  const next =
    line.number < state.doc.lines ? state.doc.line(line.number + 1).text : "";
  return (
    isTableSeparatorText(prev) ||
    isTableSeparatorText(next) ||
    isTableRowText(prev) ||
    isTableRowText(next)
  );
}

function getBlockContext(context: CompletionContext): {
  inCodeFence: boolean;
  inDisplayMathBlock: boolean;
  inLineMath: boolean;
} {
  const doc = context.state.doc;
  const curLine = doc.lineAt(context.pos);
  let inCodeFence = false;
  let inDisplayMathBlock = false;

  for (let i = 1; i < curLine.number; i++) {
    const trimmed = doc.line(i).text.trim();
    if (trimmed.startsWith("```")) {
      inCodeFence = !inCodeFence;
    } else if (!inCodeFence && trimmed === "$$") {
      inDisplayMathBlock = !inDisplayMathBlock;
    }
  }

  if (inCodeFence) {
    return { inCodeFence: true, inDisplayMathBlock: false, inLineMath: false };
  }

  const before = curLine.text.slice(0, context.pos - curLine.from);
  const dblMatches = [...before.matchAll(/(?<!\\)\$\$/g)];
  const insideInlineDisplayMath = dblMatches.length % 2 === 1;

  let insideSingleMath = false;
  if (!inDisplayMathBlock && !insideInlineDisplayMath) {
    const singleDelims = [...before.matchAll(/(?<!\\|\$)\$(?!\$)/g)];
    if (singleDelims.length % 2 === 1) {
      const lastIdx = singleDelims[singleDelims.length - 1].index ?? 0;
      const afterLast = before.slice(lastIdx + 1);
      if (!/^\s/.test(afterLast)) {
        insideSingleMath = true;
      }
    }
  }

  return {
    inCodeFence: false,
    inDisplayMathBlock,
    inLineMath: insideInlineDisplayMath || insideSingleMath,
  };
}

function extractMarkdownHeadings(markdown: string): Array<{ level: number; text: string }> {
  const out: Array<{ level: number; text: string }> = [];
  let inFence = false;
  for (const line of markdown.split(/\r?\n/)) {
    if (line.trim().startsWith("```")) {
      inFence = !inFence;
      continue;
    }
    if (inFence) continue;
    const m = line.match(/^(#{1,6})\s+(.+?)\s*#*$/);
    if (m) {
      out.push({ level: m[1].length, text: m[2].trim() });
    }
  }
  return out;
}

function resolveNoteEntry(notes: VaultEntry[], noteRef: string): VaultEntry | undefined {
  const norm = noteRef.replace(/\.md$/i, "").toLowerCase();
  return (
    notes.find((e) => e.relPath.replace(/\.md$/i, "").toLowerCase() === norm) ??
    notes.find((e) => e.name.replace(/\.md$/i, "").toLowerCase() === norm)
  );
}

export async function riddlenoteCompletionSource(
  context: CompletionContext,
  getVaultEntries: () => VaultEntry[],
  getVaultPath: () => string = () => ""
): Promise<CompletionResult | null> {
  const { inCodeFence, inDisplayMathBlock, inLineMath } = getBlockContext(context);
  const inMath = inDisplayMathBlock || inLineMath;

  if (!inCodeFence && !inMath) {
    const embedMatch = context.matchBefore(/!\[\[([^\]|\n]*)$/);
    if (embedMatch) {
      const after = context.state.doc.sliceString(context.pos, context.pos + 2);
      const closing = after === "]]" ? "" : "]]";
      const files = getVaultEntries().filter((e) => !e.isDir);
      return {
        from: embedMatch.from + 3,
        validFor: /^[^\]|\n]*$/,
        options: files.map((entry) => {
          const folder = entry.relPath.includes("/")
            ? entry.relPath.slice(0, entry.relPath.lastIndexOf("/"))
            : "";
          const extTag = entry.ext ? entry.ext.toUpperCase() : "FILE";
          return {
            label: entry.name,
            detail: folder ? `${folder} · ${extTag}` : extTag,
            type: "file",
            boost: entry.ext === "md" ? 0 : 10,
            apply: `${entry.relPath}${closing}`,
          };
        }),
      };
    }

    const wikiMatch = context.matchBefore(/\[\[([^\]|\n]*)$/);
    if (wikiMatch) {
      const prevChar =
        wikiMatch.from > 0
          ? context.state.doc.sliceString(wikiMatch.from - 1, wikiMatch.from)
          : "";
      if (prevChar !== "!") {
        const after = context.state.doc.sliceString(context.pos, context.pos + 2);
        const closing = after === "]]" ? "" : "]]";
        const notes = getVaultEntries().filter((e) => !e.isDir && e.ext === "md");
        const inner = wikiMatch.text.slice(2);
        const hashIdx = inner.indexOf("#");

        if (hashIdx >= 0) {
          const notePart = inner.slice(0, hashIdx).trim();
          let sourceText = "";
          if (!notePart) {
            sourceText = context.state.doc.toString();
          } else {
            const targetEntry = resolveNoteEntry(notes, notePart);
            const vp = getVaultPath();
            if (targetEntry && vp) {
              try {
                sourceText = await readVaultFile(vp, targetEntry.relPath);
              } catch {
                sourceText = "";
              }
            }
          }
          const fragmentPart = inner.slice(hashIdx + 1);
          if (fragmentPart.startsWith("^")) {
            const blocks = extractBlocks(sourceText);
            if (blocks.length === 0) return null;
            return {
              from: wikiMatch.from + 2 + hashIdx + 1,
              validFor: /^\^[a-zA-Z0-9_-]*$/,
              options: blocks.map((b) => ({
                label: `^${b.id}`,
                detail: b.text.slice(0, 48) || `Line ${b.line}`,
                type: "property",
                apply: `^${b.id}${closing}`,
              })),
            };
          }
          const headings = extractMarkdownHeadings(sourceText);
          if (headings.length === 0) return null;
          return {
            from: wikiMatch.from + 2 + hashIdx + 1,
            validFor: /^[^\]|\n]*$/,
            options: headings.map((h) => ({
              label: h.text,
              detail: `H${h.level}`,
              type: "property",
              apply: `${h.text}${closing}`,
            })),
          };
        }

        const nameCounts = new Map<string, number>();
        for (const entry of notes) {
          const short = entry.name.replace(/\.md$/i, "").toLowerCase();
          nameCounts.set(short, (nameCounts.get(short) ?? 0) + 1);
        }

        return {
          from: wikiMatch.from + 2,
          validFor: /^[^\]|#\n]*$/,
          options: notes.map((entry) => {
            const shortName = entry.name.replace(/\.md$/i, "");
            const fullPath = entry.relPath.replace(/\.md$/i, "");
            const isUnique = (nameCounts.get(shortName.toLowerCase()) ?? 0) <= 1;
            const target = isUnique ? shortName : fullPath;
            const folder = entry.relPath.includes("/")
              ? entry.relPath.slice(0, entry.relPath.lastIndexOf("/"))
              : "";
            return {
              label: shortName,
              detail: folder || "Note",
              type: "class",
              apply: `${target}${closing}`,
            };
          }),
        };
      }
    }
  }

  const mathCmd = context.matchBefore(
    inMath ? /\\[a-zA-Z{]*$/ : /\\[a-zA-Z{]+$/
  );
  if (mathCmd && !inCodeFence) {
    return {
      from: mathCmd.from,
      validFor: /^\\[a-zA-Z{]*$/,
      options: MATH_COMPLETIONS,
    };
  }

  if (inMath && !inCodeFence) {
    const bareCmd = context.matchBefore(/[a-zA-Z]{2,}$/);
    const precededByBackslash =
      bareCmd &&
      bareCmd.from > 0 &&
      context.state.sliceDoc(bareCmd.from - 1, bareCmd.from) === "\\";
    if (bareCmd && !precededByBackslash) {
      // Don't offer commands while writing prose inside \text{...}.
      const before = context.state.sliceDoc(
        Math.max(0, bareCmd.from - 400),
        bareCmd.from
      );
      const textOpen = before.lastIndexOf("\\text{");
      const insideText =
        textOpen >= 0 && !before.slice(textOpen + 6).includes("}");
      const typed = bareCmd.text.toLowerCase();
      const options = insideText
        ? []
        : MATH_BARE_COMPLETIONS.filter((option) =>
            option.label.toLowerCase().startsWith(typed)
          );
      if (options.length > 0) {
        return {
          from: bareCmd.from,
          validFor: /^[a-zA-Z]*$/,
          options,
        };
      }
    }
  }

  if (inMath && context.explicit) {
    return {
      from: context.pos,
      options: MATH_COMPLETIONS,
    };
  }

  if (!inCodeFence && !inMath) {
    const calloutMatch = context.matchBefore(/^>\s*\[![a-zA-Z0-9_-]*$/);
    if (calloutMatch) {
      const markerOffset = calloutMatch.text.indexOf("[!") + 2;
      const after = context.state.doc.sliceString(context.pos, context.pos + 1);
      const closing = after === "]" ? "" : "] ";
      return {
        from: calloutMatch.from + markerOffset,
        validFor: /^[a-zA-Z0-9_-]*$/,
        options: CALLOUT_TYPES.map((c) => ({
          label: c.label,
          detail: c.detail,
          type: "keyword",
          apply: `${c.label}${closing}`,
        })),
      };
    }

    const fenceMatch = context.matchBefore(/^```[a-zA-Z0-9:_-]*$/);
    if (fenceMatch) {
      return {
        from: fenceMatch.from + 3,
        validFor: /^[a-zA-Z0-9:_-]*$/,
        options: FENCE_COMPLETIONS,
      };
    }

    const slashMatch = context.matchBefore(/(?:^|\s|>)(\/[a-zA-Z0-9_-]*)$/);
    if (slashMatch) {
      const slashIdx = slashMatch.text.lastIndexOf("/");
      const inTable = isInTableRow(context.state, slashMatch.from);
      const pluginSlash: Completion[] = getPluginSlashCommands()
        .filter((s) => !inTable || s.inline)
        .map((s) => ({
          label: s.label.startsWith("/") ? s.label : `/${s.label}`,
          detail: s.detail ?? s.pluginId,
          type: "slash-component",
          apply: (view, _completion, from, to) => {
            if (s.template) {
              view.dispatch({ changes: { from, to, insert: s.template } });
              return;
            }
            view.dispatch({ changes: { from, to, insert: "" } });
            void pluginManager.acquire(s.pluginId).then((lease) => {
              if (!lease) return;
              Promise.resolve(lease.module.onSlash?.(s.label, view, from, from, lease.ctx)).finally(
                () => lease.release()
              );
            });
          },
        }));
      const base = inTable
        ? SLASH_COMPLETIONS.filter((c) => SLASH_INLINE_LABELS.has(c.label as string))
        : SLASH_COMPLETIONS;
      return {
        from: slashMatch.from + slashIdx,
        validFor: /^\/[a-zA-Z0-9_-]*$/,
        options: [...base, ...pluginSlash],
      };
    }
  }

  return null;
}

export const autocompleteTheme = EditorView.theme({
  ".cm-tooltip.cm-tooltip-autocomplete": {
    backgroundColor: "var(--rn-surface-elevated)",
    color: "var(--ui-foreground)",
    border: "var(--rn-hairline)",
    borderRadius: "8px",
    fontFamily: "var(--rn-font-mono)",
    fontSize: "0.86rem",
    lineHeight: "1.45",
    overflow: "hidden",
    minWidth: "260px",
    maxWidth: "min(460px, calc(100vw - 16px))",
    boxShadow: "var(--rn-shadow-elevated)",
  },
  ".cm-tooltip.cm-tooltip-autocomplete > ul": {
    fontFamily: "inherit",
    maxHeight: "18rem",
    overscrollBehavior: "contain",
  },
  ".cm-tooltip.cm-tooltip-autocomplete > ul > li": {
    padding: "0.36rem 0.7rem",
    display: "flex",
    alignItems: "center",
    justifyContent: "flex-start",
    gap: "0.5rem",
    color: "var(--ui-foreground)",
  },
  ".cm-tooltip.cm-tooltip-autocomplete > ul > li[aria-selected]": {
    backgroundColor: "var(--rn-active-bg, var(--ui-muted))",
    color: "var(--ui-foreground)",
  },
  ".cm-tooltip-autocomplete .cm-completionIcon": {
    flexShrink: "0",
    width: "1.1em",
    padding: "0",
    textAlign: "left",
    opacity: "0.65",
  },
  ".cm-tooltip-autocomplete .cm-completionLabel": {
    flexShrink: "0",
    fontWeight: "500",
    color: "inherit",
    textAlign: "left",
  },
  ".cm-tooltip-autocomplete .cm-completionMatchedText": {
    color: "var(--rn-blue, var(--rn-accent))",
    fontWeight: "600",
    textDecoration: "none",
  },
  ".cm-tooltip-autocomplete .cm-completionDetail": {
    color: "var(--ui-muted-foreground)",
    fontSize: "0.76rem",
    fontStyle: "normal",
    marginLeft: "auto",
    paddingLeft: "0.75rem",
    overflow: "hidden",
    textOverflow: "ellipsis",
    whiteSpace: "nowrap",
    minWidth: "0",
  },
});

export function createRiddlenoteAutocomplete(options: {
  getVaultEntries: () => VaultEntry[];
  getVaultPath?: () => string;
}): Extension {
  return [
    autocompleteTheme,
    autocompletion({
      activateOnTyping: true,
      selectOnOpen: true,
      closeOnBlur: true,
      maxRenderedOptions: 40,
      override: [
        (ctx) =>
          embeddedIdeCompletionSource(ctx, {
            getVaultEntries: options.getVaultEntries,
            getVaultPath: options.getVaultPath,
          }) ??
          riddlenoteCompletionSource(
            ctx,
            options.getVaultEntries,
            options.getVaultPath
          ),
      ],
    }),
    Prec.highest(
      keymap.of([
        {
          key: "Tab",
          run: (view) => acceptCompletion(view) || nextSnippetField(view) || tryExpandEmmet(view),
        },
        {
          key: "Shift-Tab",
          run: prevSnippetField,
        },
        {
          key: "Enter",
          run: acceptCompletion,
        },
        ...completionKeymap,
      ])
    ),
  ];
}
