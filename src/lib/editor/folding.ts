import {
  codeFolding,
  foldEffect,
  foldKeymap,
  foldService,
  foldedRanges,
  unfoldEffect,
} from "@codemirror/language";
import { RangeSetBuilder, StateField, type EditorState, type Extension } from "@codemirror/state";
import { Decoration, EditorView, WidgetType, keymap, type DecorationSet } from "@codemirror/view";

interface FoldSpan {
  from: number;
  to: number;
}

const HEADING_RE = /^(#{1,6})\s+/;
const LIST_RE = /^([ \t]*)(?:[-*+]\s+(?:\[.\]\s+)?|\d+[.)]\s+)/;

function expandedIndent(leading: string): number {
  return leading.replace(/\t/g, "    ").length;
}

export function computeMarkdownFoldRange(
  state: EditorState,
  lineStart: number
): FoldSpan | null {
  const doc = state.doc;
  const line = doc.lineAt(lineStart);
  const hMatch = line.text.match(HEADING_RE);

  if (hMatch) {
    const level = hMatch[1].length;
    let inFence = false;
    let lastNonEmpty = line.number;

    for (let k = line.number + 1; k <= doc.lines; k++) {
      const next = doc.line(k);
      const trimmed = next.text.trim();
      if (trimmed.startsWith("```")) {
        inFence = !inFence;
      }
      if (!inFence) {
        const nextHeading = next.text.match(HEADING_RE);
        if (nextHeading && nextHeading[1].length <= level) {
          break;
        }
      }
      if (trimmed.length > 0) {
        lastNonEmpty = k;
      }
    }

    if (lastNonEmpty > line.number) {
      return { from: line.to, to: doc.line(lastNonEmpty).to };
    }
    return null;
  }

  const lMatch = line.text.match(LIST_RE);
  if (lMatch) {
    const baseIndent = expandedIndent(lMatch[1]);
    let lastChild = line.number;

    for (let k = line.number + 1; k <= doc.lines; k++) {
      const next = doc.line(k);
      if (next.text.trim().length === 0) {
        continue;
      }
      if (HEADING_RE.test(next.text)) {
        break;
      }
      const nextLeading = next.text.match(/^([ \t]*)/)?.[1] ?? "";
      const nextIndent = expandedIndent(nextLeading);
      if (nextIndent > baseIndent) {
        lastChild = k;
      } else {
        break;
      }
    }

    if (lastChild > line.number) {
      return { from: line.to, to: doc.line(lastChild).to };
    }
  }

  return null;
}

class FoldToggleWidget extends WidgetType {
  constructor(
    readonly folded: boolean,
    readonly span: FoldSpan
  ) {
    super();
  }

  eq(other: FoldToggleWidget) {
    return (
      other.folded === this.folded &&
      other.span.from === this.span.from &&
      other.span.to === this.span.to
    );
  }

  toDOM(view: EditorView) {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "cm-rn-fold-btn";
    btn.setAttribute("data-rn-folded", this.folded ? "true" : "false");
    btn.setAttribute("aria-label", this.folded ? "Expand section" : "Collapse section");
    btn.tabIndex = -1;
    btn.innerHTML = this.folded
      ? '<svg viewBox="0 0 256 256" width="14" height="14" aria-hidden="true"><path fill="currentColor" d="M181.66,133.66l-80,80a8,8,0,0,1-11.32-11.32L164.69,128,90.34,53.66a8,8,0,0,1,11.32-11.32l80,80A8,8,0,0,1,181.66,133.66Z"/></svg>'
      : '<svg viewBox="0 0 256 256" width="14" height="14" aria-hidden="true"><path fill="currentColor" d="M213.66,101.66l-80,80a8,8,0,0,1-11.32,0l-80-80A8,8,0,0,1,53.66,90.34L128,164.69l74.34-74.35a8,8,0,0,1,11.32,11.32Z"/></svg>';

    btn.addEventListener("mousedown", (e) => {
      e.preventDefault();
      e.stopPropagation();
      const existing = findFoldAt(view.state, this.span.from);
      if (existing) {
        view.dispatch({ effects: unfoldEffect.of(existing) });
      } else {
        view.dispatch({ effects: foldEffect.of(this.span) });
      }
    });

    return btn;
  }

  ignoreEvent() {
    return true;
  }
}

function findFoldAt(state: EditorState, fromPos: number): FoldSpan | null {
  let found: FoldSpan | null = null;
  foldedRanges(state).between(fromPos, fromPos + 1, (from, to) => {
    if (from === fromPos && !found) {
      found = { from, to };
    }
  });
  return found;
}

function buildFoldToggleDecorations(state: EditorState): DecorationSet {
  const builder = new RangeSetBuilder<Decoration>();
  const doc = state.doc;
  let inFence = false;

  for (let lineNo = 1; lineNo <= doc.lines; lineNo++) {
    const line = doc.line(lineNo);
    const trimmed = line.text.trim();
    if (trimmed.startsWith("```")) {
      inFence = !inFence;
      continue;
    }
    if (inFence) continue;

    if (HEADING_RE.test(line.text) || LIST_RE.test(line.text)) {
      const span = computeMarkdownFoldRange(state, line.from);
      if (span) {
        const folded = findFoldAt(state, span.from) !== null;
        builder.add(
          line.from,
          line.from,
          Decoration.widget({
            widget: new FoldToggleWidget(folded, span),
            side: -1,
          })
        );
      }
    }
  }

  return builder.finish();
}

export function createMarkdownFoldingExtension(): Extension {
  const markdownFold = foldService.of((state, lineStart) =>
    computeMarkdownFoldRange(state, lineStart)
  );

  const foldingPlugin = codeFolding({
    placeholderDOM(view, onclick) {
      const span = document.createElement("span");
      span.className = "cm-rn-fold-placeholder";
      span.textContent = "…";
      span.title = "Expand folded lines";
      span.addEventListener("mousedown", (e) => {
        e.preventDefault();
        e.stopPropagation();
        onclick(e);
        if (!view.state.readOnly) view.focus();
      });
      return span;
    },
  });

  const toggleField = StateField.define<DecorationSet>({
    create(state) {
      return buildFoldToggleDecorations(state);
    },
    update(value, tr) {
      if (
        tr.docChanged ||
        tr.effects.some((e) => e.is(foldEffect) || e.is(unfoldEffect))
      ) {
        return buildFoldToggleDecorations(tr.state);
      }
      return value;
    },
    provide(f) {
      return EditorView.decorations.from(f);
    },
  });

  return [markdownFold, foldingPlugin, toggleField, keymap.of(foldKeymap)];
}
