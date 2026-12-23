import type { EditorView } from "@codemirror/view";
import type { ChangeSpec } from "@codemirror/state";

function toggleInlineWrap(view: EditorView, open: string, close = open): boolean {
  const { state } = view;
  const changes: ChangeSpec[] = [];
  const nextSelections: Array<{ anchor: number; head: number }> = [];
  let delta = 0;

  for (const range of state.selection.ranges) {
    const { from, to } = range;
    const before = state.sliceDoc(Math.max(0, from - open.length), from);
    const after = state.sliceDoc(to, Math.min(state.doc.length, to + close.length));
    if (before === open && after === close) {
      changes.push({ from: from - open.length, to: from, insert: "" });
      changes.push({ from: to, to: to + close.length, insert: "" });
      nextSelections.push({
        anchor: from - open.length + delta,
        head: to - open.length + delta,
      });
      delta -= open.length + close.length;
    } else if (
      to - from >= open.length + close.length &&
      state.sliceDoc(from, from + open.length) === open &&
      state.sliceDoc(to - close.length, to) === close
    ) {
      changes.push({ from, to: from + open.length, insert: "" });
      changes.push({ from: to - close.length, to, insert: "" });
      nextSelections.push({
        anchor: from + delta,
        head: to - open.length - close.length + delta,
      });
      delta -= open.length + close.length;
    } else {
      const selected = state.sliceDoc(from, to);
      const inserted = `${open}${selected}${close}`;
      changes.push({ from, to, insert: inserted });
      nextSelections.push({
        anchor: from + open.length + delta,
        head: from + open.length + selected.length + delta,
      });
      delta += open.length + close.length;
    }
  }

  view.dispatch({
    changes,
    selection: {
      anchor: nextSelections[0].anchor,
      head: nextSelections[0].head,
    },
    scrollIntoView: true,
    userEvent: "input.format",
  });
  return true;
}

function toggleLinePrefix(view: EditorView, prefix: string, pattern: RegExp): boolean {
  const { state } = view;
  const lineNums = new Set<number>();
  for (const range of state.selection.ranges) {
    const startLine = state.doc.lineAt(range.from).number;
    const endLine = state.doc.lineAt(range.to).number;
    for (let n = startLine; n <= endLine; n += 1) lineNums.add(n);
  }
  const lines = [...lineNums].sort((a, b) => a - b).map((n) => state.doc.line(n));
  const allMatch = lines.every((l) => pattern.test(l.text));

  const changes: ChangeSpec[] = [];
  for (const line of lines) {
    if (allMatch) {
      const m = line.text.match(pattern);
      if (m) changes.push({ from: line.from, to: line.from + m[0].length, insert: "" });
    } else {
      const existing = line.text.match(/^(\s*)(?:[-*+]\s+\[[ xX]\]\s+|[-*+]\s+|\d+\.\s+|>\s+)/);
      if (existing) {
        changes.push({
          from: line.from + existing[1].length,
          to: line.from + existing[0].length,
          insert: prefix,
        });
      } else {
        const indent = line.text.match(/^\s*/)?.[0] ?? "";
        changes.push({
          from: line.from + indent.length,
          to: line.from + indent.length,
          insert: prefix,
        });
      }
    }
  }
  if (changes.length === 0) return false;
  view.dispatch({ changes, scrollIntoView: true, userEvent: "input.format" });
  return true;
}

export const toggleBold = (view: EditorView) => toggleInlineWrap(view, "**");
export const toggleItalic = (view: EditorView) => toggleInlineWrap(view, "*");
export const toggleStrikethrough = (view: EditorView) => toggleInlineWrap(view, "~~");
export const toggleHighlight = (view: EditorView) => toggleInlineWrap(view, "==");
export const toggleInlineCode = (view: EditorView) => toggleInlineWrap(view, "`");
export const toggleComment = (view: EditorView) => toggleInlineWrap(view, "<!-- ", " -->");

export function insertLink(view: EditorView): boolean {
  const { state } = view;
  const { from, to } = state.selection.main;
  const sel = state.sliceDoc(from, to);
  const looksLikeUrl = /^https?:\/\/\S+$/i.test(sel.trim());
  if (looksLikeUrl) {
    const insert = `[](${sel.trim()})`;
    view.dispatch({
      changes: { from, to, insert },
      selection: { anchor: from + 1, head: from + 1 },
      scrollIntoView: true,
      userEvent: "input.format",
    });
  } else {
    const label = sel || "";
    const insert = `[${label}](url)`;
    const urlStart = from + label.length + 3;
    view.dispatch({
      changes: { from, to, insert },
      selection: label
        ? { anchor: urlStart, head: urlStart + 3 }
        : { anchor: from + 1, head: from + 1 },
      scrollIntoView: true,
      userEvent: "input.format",
    });
  }
  return true;
}

export function toggleHeading(view: EditorView, level: 1 | 2 | 3 | 4 | 5 | 6): boolean {
  const { state } = view;
  const prefix = `${"#".repeat(level)} `;
  const lineNums = new Set<number>();
  for (const range of state.selection.ranges) {
    const startLine = state.doc.lineAt(range.from).number;
    const endLine = state.doc.lineAt(range.to).number;
    for (let n = startLine; n <= endLine; n += 1) lineNums.add(n);
  }
  const lines = [...lineNums].sort((a, b) => a - b).map((n) => state.doc.line(n));
  const changes: ChangeSpec[] = [];
  for (const line of lines) {
    const match = line.text.match(/^(#{1,6})\s+/);
    if (match && match[1].length === level) {
      changes.push({ from: line.from, to: line.from + match[0].length, insert: "" });
    } else if (match) {
      changes.push({ from: line.from, to: line.from + match[0].length, insert: prefix });
    } else {
      changes.push({ from: line.from, to: line.from, insert: prefix });
    }
  }
  if (changes.length === 0) return false;
  view.dispatch({ changes, scrollIntoView: true, userEvent: "input.format" });
  return true;
}

export const toggleBulletList = (view: EditorView) =>
  toggleLinePrefix(view, "- ", /^\s*[-*+]\s+(?!\[[ xX]\])/);

export const toggleNumberedList = (view: EditorView) => {
  const { state } = view;
  const startLine = state.doc.lineAt(state.selection.main.from).number;
  const endLine = state.doc.lineAt(state.selection.main.to).number;
  const lines = [];
  for (let n = startLine; n <= endLine; n += 1) lines.push(state.doc.line(n));
  const pattern = /^\s*\d+\.\s+/;
  const allMatch = lines.every((l) => pattern.test(l.text));
  const changes: ChangeSpec[] = [];
  lines.forEach((line, idx) => {
    if (allMatch) {
      const m = line.text.match(pattern);
      if (m) changes.push({ from: line.from, to: line.from + m[0].length, insert: "" });
    } else {
      const existing = line.text.match(/^(\s*)(?:[-*+]\s+\[[ xX]\]\s+|[-*+]\s+|\d+\.\s+|>\s+)/);
      if (existing) {
        changes.push({
          from: line.from + existing[1].length,
          to: line.from + existing[0].length,
          insert: `${idx + 1}. `,
        });
      } else {
        const indent = line.text.match(/^\s*/)?.[0] ?? "";
        changes.push({
          from: line.from + indent.length,
          to: line.from + indent.length,
          insert: `${idx + 1}. `,
        });
      }
    }
  });
  if (changes.length === 0) return false;
  view.dispatch({ changes, scrollIntoView: true, userEvent: "input.format" });
  return true;
};

export const toggleTaskList = (view: EditorView) =>
  toggleLinePrefix(view, "- [ ] ", /^\s*[-*+]\s+\[[ xX]\]\s+/);

export const toggleBlockquote = (view: EditorView) =>
  toggleLinePrefix(view, "> ", /^\s*>\s+/);

export function insertCodeBlock(view: EditorView): boolean {
  const { state } = view;
  const { from, to } = state.selection.main;
  const sel = state.sliceDoc(from, to);
  const insert = sel ? `\`\`\`\n${sel}\n\`\`\`` : "```\n\n```";
  const cursor = from + 3;
  view.dispatch({
    changes: { from, to, insert },
    selection: { anchor: cursor, head: cursor },
    scrollIntoView: true,
    userEvent: "input.format",
  });
  return true;
}

export function insertHorizontalRule(view: EditorView): boolean {
  const { state } = view;
  const line = state.doc.lineAt(state.selection.main.head);
  const prefix = line.text.trim().length > 0 ? "\n\n---\n" : "---\n";
  const insertAt = line.to;
  view.dispatch({
    changes: { from: insertAt, to: insertAt, insert: prefix },
    selection: { anchor: insertAt + prefix.length, head: insertAt + prefix.length },
    scrollIntoView: true,
    userEvent: "input.format",
  });
  return true;
}
