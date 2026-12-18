import {
  autocompletion,
  type CompletionContext,
  type CompletionResult,
} from "@codemirror/autocomplete";
import {
  HighlightStyle,
  StreamLanguage,
  syntaxHighlighting,
  type StringStream,
} from "@codemirror/language";
import {
  RangeSetBuilder,
  StateEffect,
  StateField,
  type Extension,
} from "@codemirror/state";
import {
  Decoration,
  EditorView,
  hoverTooltip,
  keymap,
  type DecorationSet,
} from "@codemirror/view";
import { tags } from "@lezer/highlight";
import { autocompleteTheme } from "$lib/editor/autocomplete";
import {
  typstComplete,
  typstDefinition,
  typstFormat,
  typstHover,
  type TypstDiagnostic,
} from "$lib/api/typst";

interface TypstState {
  commentDepth: number;
  inRawBlock: boolean;
  inString: boolean;
  inMath: boolean;
}

const TYPST_ATOMS = new Set(["none", "auto", "true", "false"]);

const TYPST_BUILTINS = new Set([
  "black",
  "white",
  "gray",
  "silver",
  "red",
  "maroon",
  "yellow",
  "olive",
  "lime",
  "green",
  "aqua",
  "teal",
  "blue",
  "navy",
  "fuchsia",
  "purple",
  "orange",
  "left",
  "right",
  "center",
  "top",
  "bottom",
  "horizon",
  "start",
  "end",
  "a4",
  "a5",
  "letter",
  "legal",
  "bold",
  "italic",
  "regular",
  "medium",
  "semibold",
]);
const TYPST_KEYWORDS = new Set([
  "let",
  "set",
  "show",
  "import",
  "include",
  "if",
  "else",
  "for",
  "while",
  "break",
  "continue",
  "return",
  "context",
  "in",
  "and",
  "or",
  "not",
  "as",
]);

function readString(stream: StringStream, state: TypstState): string {
  let escaped = false;
  while (!stream.eol()) {
    const ch = stream.next();
    if (escaped) {
      escaped = false;
    } else if (ch === "\\") {
      escaped = true;
    } else if (ch === '"') {
      state.inString = false;
      return "string";
    }
  }
  return "string";
}

export const typstLanguage = StreamLanguage.define<TypstState>({
  name: "typst",
  tokenTable: {
    comment: tags.comment,
    heading: tags.heading,
    monospace: tags.monospace,
    keyword: tags.keyword,
    string: tags.string,
    function: tags.function(tags.variableName),
    typeName: tags.typeName,
    propertyName: tags.propertyName,
    atom: tags.atom,
    link: tags.link,
    labelName: tags.labelName,
    number: tags.number,
    strong: tags.strong,
    emphasis: tags.emphasis,
    variableName: tags.variableName,
    operator: tags.operator,
    punctuation: tags.punctuation,
  },
  startState: () => ({
    commentDepth: 0,
    inRawBlock: false,
    inString: false,
    inMath: false,
  }),
  token(stream, state) {
    if (state.commentDepth > 0) {
      while (!stream.eol()) {
        if (stream.match("/*")) {
          state.commentDepth += 1;
        } else if (stream.match("*/")) {
          state.commentDepth -= 1;
          if (state.commentDepth === 0) break;
        } else {
          stream.next();
        }
      }
      return "comment";
    }

    if (state.inString) {
      return readString(stream, state);
    }

    if (state.inRawBlock) {
      if (stream.match("```")) {
        state.inRawBlock = false;
        return "monospace";
      }
      stream.next();
      return "monospace";
    }

    if (stream.eatSpace()) return null;

    if (stream.match("//")) {
      stream.skipToEnd();
      return "comment";
    }
    if (stream.match("/*")) {
      state.commentDepth = 1;
      return "comment";
    }

    if (stream.sol() && stream.match(/^=+\s/)) {
      stream.skipToEnd();
      return "heading";
    }

    if (stream.match("```")) {
      state.inRawBlock = true;
      return "monospace";
    }
    if (stream.match(/`[^`]*`/)) {
      return "monospace";
    }

    if (stream.match("$")) {
      state.inMath = !state.inMath;
      return "keyword";
    }

    if (stream.peek() === '"') {
      stream.next();
      state.inString = true;
      return readString(stream, state);
    }

    if (stream.match(/^#[a-zA-Z_][\w-]*/)) {
      const ident = stream.current().slice(1);
      if (TYPST_KEYWORDS.has(ident)) return "keyword";
      return "function";
    }

    if (stream.match(/^@[a-zA-Z_][\w.:-]*/)) {
      return "link";
    }
    if (stream.match(/^<[a-zA-Z_][\w.:-]*>/)) {
      return "labelName";
    }

    if (stream.match(/^-?\d+(?:\.\d+)?(?:pt|mm|cm|in|em|fr|deg|rad|%)?/)) {
      return "number";
    }

    if (stream.match(/^\*[^*\n]+\*/)) {
      return "strong";
    }
    if (stream.match(/^_[^_\n]+_/)) {
      return "emphasis";
    }

    if (stream.match(/^[a-zA-Z_][\w-]*/)) {
      const word = stream.current();
      if (TYPST_KEYWORDS.has(word)) return "keyword";
      if (TYPST_ATOMS.has(word)) return "atom";
      if (TYPST_BUILTINS.has(word)) return "typeName";
      if (stream.peek() === ":") return "propertyName";
      if (stream.peek() === "(") return "function";
      return state.inMath ? "variableName" : null;
    }

    if (stream.match(/^[+\-*/=<>!&|]+/)) {
      return "operator";
    }
    if (stream.match(/^[()[\]{},.:;]/)) {
      return "punctuation";
    }

    stream.next();
    return null;
  },
  languageData: {
    commentTokens: { line: "//", block: { open: "/*", close: "*/" } },
    closeBrackets: { brackets: ["(", "[", "{", '"', "$"] },
  },
});

export const typstHighlightStyle = HighlightStyle.define([
  { tag: tags.heading, color: "var(--rn-hl-type)", fontWeight: "700" },
  { tag: tags.strong, fontWeight: "700" },
  { tag: tags.emphasis, fontStyle: "italic" },
  { tag: tags.monospace, color: "var(--rn-hl-string)" },
]);

export const typstSyntaxHighlighting = syntaxHighlighting(typstHighlightStyle);

export const setTypstDiagnosticsEffect =
  StateEffect.define<TypstDiagnostic[]>();

export const typstDiagnosticsField = StateField.define<DecorationSet>({
  create: () => Decoration.none,
  update(decos, tr) {
    for (const e of tr.effects) {
      if (e.is(setTypstDiagnosticsEffect)) {
        const builder = new RangeSetBuilder<Decoration>();
        const doc = tr.state.doc;
        const sorted = [...e.value]
          .filter((d) => d.line >= 1 && d.line <= doc.lines)
          .sort((a, b) => a.line - b.line || a.column - b.column);
        for (const d of sorted) {
          const startLine = doc.line(Math.min(doc.lines, Math.max(1, d.line)));
          const endLine = doc.line(
            Math.min(doc.lines, Math.max(startLine.number, d.endLine || d.line))
          );
          const from = Math.min(
            startLine.to,
            startLine.from + Math.max(0, d.column - 1)
          );
          let to = Math.min(
            endLine.to,
            endLine.from + Math.max(0, (d.endColumn || d.column + 1) - 1)
          );
          if (to <= from) {
            to = Math.min(doc.length, from + 1);
          }
          if (to > from) {
            builder.add(
              from,
              to,
              Decoration.mark({
                class:
                  d.severity === "warning"
                    ? "cm-typst-warning"
                    : "cm-typst-error",
                attributes: { title: d.message },
              })
            );
          }
        }
        return builder.finish();
      }
    }
    if (tr.docChanged) {
      return decos.map(tr.changes);
    }
    return decos;
  },
  provide: (f) => EditorView.decorations.from(f),
});

export interface TypstIdeOptions {
  getVaultPath: () => string;
  getRelPath: () => string;
  onOpenFile?: (relPath: string) => void;
}

function cleanTypstSnippet(raw: string): { text: string; caretOffset: number | null } {
  const firstPlaceholder = raw.indexOf("${");
  const text = raw.replace(/\$\{([^}]*)\}/g, "$1");
  return {
    text,
    caretOffset: firstPlaceholder >= 0 ? firstPlaceholder : null,
  };
}

export function createTypstIdeExtension(opts: TypstIdeOptions): Extension {
  const completionSource = async (
    ctx: CompletionContext
  ): Promise<CompletionResult | null> => {
    const vp = opts.getVaultPath();
    const rp = opts.getRelPath();
    if (!vp || !rp) return null;
    if (!ctx.explicit && !ctx.matchBefore(/[#@<"'./\w-]+/)) return null;
    try {
      const res = await typstComplete(
        vp,
        rp,
        ctx.state.doc.toString(),
        ctx.pos,
        ctx.explicit
      );
      if (!res || res.items.length === 0) return null;
      return {
        from: res.from,
        options: res.items.map((item) => ({
          label: item.label,
          type: item.kind,
          detail: item.detail ?? undefined,
          apply: item.apply
            ? (view: EditorView, _completion: unknown, from: number, to: number) => {
                const { text, caretOffset } = cleanTypstSnippet(item.apply!);
                const anchor =
                  caretOffset !== null ? from + caretOffset : from + text.length;
                view.dispatch({
                  changes: { from, to, insert: text },
                  selection: { anchor },
                });
              }
            : undefined,
        })),
      };
    } catch {
      return null;
    }
  };

  const hover = hoverTooltip(async (view, pos) => {
    const vp = opts.getVaultPath();
    const rp = opts.getRelPath();
    if (!vp || !rp) return null;
    try {
      const res = await typstHover(vp, rp, view.state.doc.toString(), pos);
      if (!res || !res.content.trim()) return null;
      return {
        pos,
        above: true,
        create() {
          const dom = document.createElement("div");
          dom.className = `rn-typst-tooltip is-${res.kind}`;
          if (res.kind === "code") {
            const pre = document.createElement("pre");
            pre.textContent = res.content;
            dom.appendChild(pre);
          } else {
            dom.textContent = res.content;
          }
          return { dom };
        },
      };
    } catch {
      return null;
    }
  });

  const goToDef = async (view: EditorView, pos: number): Promise<boolean> => {
    const vp = opts.getVaultPath();
    const rp = opts.getRelPath();
    if (!vp || !rp) return false;
    try {
      const def = await typstDefinition(vp, rp, view.state.doc.toString(), pos);
      if (!def) return false;
      if (def.relPath === rp) {
        const lineNum = Math.min(view.state.doc.lines, Math.max(1, def.line));
        const ln = view.state.doc.line(lineNum);
        const anchor = Math.min(ln.to, ln.from + Math.max(0, def.column - 1));
        view.dispatch({ selection: { anchor }, scrollIntoView: true });
        return true;
      }
      opts.onOpenFile?.(def.relPath);
      return true;
    } catch {
      return false;
    }
  };

  const formatDoc = (view: EditorView): boolean => {
    if (view.state.readOnly) return false;
    const prev = view.state.doc.toString();
    void typstFormat(prev)
      .then((next) => {
        if (next === prev || !view.dom.isConnected) return;
        const head = Math.min(view.state.selection.main.head, next.length);
        view.dispatch({
          changes: { from: 0, to: view.state.doc.length, insert: next },
          selection: { anchor: head },
        });
      })
      .catch(() => {});
    return true;
  };

  return [
    autocompleteTheme,
    autocompletion({ override: [completionSource] }),
    hover,
    EditorView.domEventHandlers({
      mousedown(e, view) {
        if (!(e.ctrlKey || e.metaKey) || e.button !== 0) return false;
        const pos = view.posAtCoords({ x: e.clientX, y: e.clientY });
        if (pos === null) return false;
        e.preventDefault();
        void goToDef(view, pos);
        return true;
      },
    }),
    keymap.of([
      {
        key: "F12",
        run: (view) => {
          void goToDef(view, view.state.selection.main.head);
          return true;
        },
      },
      {
        key: "Shift-Alt-f",
        run: formatDoc,
      },
    ]),
  ];
}
