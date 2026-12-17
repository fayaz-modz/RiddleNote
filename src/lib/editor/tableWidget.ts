import { completionStatus } from "@codemirror/autocomplete";
import { redo, undo } from "@codemirror/commands";
import { StateEffect, StateField, Transaction } from "@codemirror/state";
import { EditorView, ViewPlugin, WidgetType, type ViewUpdate } from "@codemirror/view";
import katex from "katex";
import { readVaultBinaryDataUrl } from "$lib/api/vault";
import {
  findInlineHtmlSpans,
  resolveDomVaultAssets,
  sanitizeHtmlForNoJs,
} from "$lib/markdown/htmlUtils";
import { escapeHtmlText as escapeHtml } from "$lib/markdown/escapeHtml";
import { parseClipboardGrid } from "$lib/utils/clipboardGrid";
import { openImageLightbox } from "./imageLightbox.svelte";
import { readClipboardText, writeClipboardText } from "$lib/utils/clipboard";
import { mountRiddleExec } from "$lib/markdown/riddle";
import type { VaultEntry } from "$lib/types";
import {
  setPendingTableContextMenu,
  setTableEdit,
  type TableFormatKind,
} from "./tableEdit.svelte";

interface TableModel {
  align: string[];
  rows: string[][];
}

interface CellSpan {
  text: string;
  mdText: string;
  from: number;
  to: number;
  rawFrom: number;
  rawTo: number;
  needsPadLeft: boolean;
  needsPadRight: boolean;
}

interface CellRangeSelection {
  startRow: number;
  startCol: number;
  endRow: number;
  endCol: number;
}

export interface RemoteDocCaret {
  clientId: number;
  name: string;
  color: string;
  colorLight?: string;
  head: number;
  anchor: number;
}

export const setRemoteDocCaretsEffect = StateEffect.define<RemoteDocCaret[]>();

export const remoteDocCaretsField = StateField.define<RemoteDocCaret[]>({
  create: () => [],
  update(value, tr) {
    for (const e of tr.effects) {
      if (e.is(setRemoteDocCaretsEffect)) return e.value;
    }
    return value;
  },
});

const remoteTableCaretPlugin = ViewPlugin.fromClass(
  class {
    update(vu: ViewUpdate) {
      const caretsChanged = vu.transactions.some((tr) =>
        tr.effects.some((e) => e.is(setRemoteDocCaretsEffect))
      );
      if (!caretsChanged && !vu.docChanged && !vu.geometryChanged) return;
      for (const el of vu.view.dom.querySelectorAll<HTMLElement>(".cm-rn-table-widget")) {
        controllers.get(el)?.renderRemoteCarets();
      }
    }
  }
);

export const remoteTableCaretsExtension = [
  remoteDocCaretsField,
  remoteTableCaretPlugin,
];

interface TableController {
  syncFromWidget: (next: TableWidget, view: EditorView) => void;
  enterFromOutside: (
    direction: "down" | "up" | "left" | "right",
    clientX: number | null
  ) => boolean;
  renderRemoteCarets: () => void;
  destroy: () => void;
}

const controllers = new WeakMap<HTMLElement, TableController>();

function findUnescapedPipes(line: string): number[] {
  const pipes: number[] = [];
  for (let i = 0; i < line.length; i += 1) {
    if (line[i] === "\\") {
      i += 1;
      continue;
    }
    if (line[i] === "|") pipes.push(i);
  }
  return pipes;
}

function splitRowWithSpans(line: string, lineOffset: number): CellSpan[] {
  const quoteMatch = line.match(/^\s*(?:>\s*)+/);
  const quoteLen = quoteMatch ? quoteMatch[0].length : 0;
  const pipes = findUnescapedPipes(line).filter((idx) => idx >= quoteLen);
  if (pipes.length === 0) {
    const body = line.slice(quoteLen);
    const lead = body.match(/^[ \t]*/)?.[0].length ?? 0;
    const trail = body.match(/[ \t]*$/)?.[0].length ?? 0;
    const empty = lead + trail >= body.length;
    const contentFrom = empty ? quoteLen : quoteLen + lead;
    const contentTo = empty ? quoteLen : line.length - trail;
    const mdText = line.slice(contentFrom, contentTo);
    return [
      {
        text: mdText.replace(/\\\|/g, "|"),
        mdText,
        from: lineOffset + contentFrom,
        to: lineOffset + contentTo,
        rawFrom: lineOffset + quoteLen,
        rawTo: lineOffset + line.length,
        needsPadLeft: empty,
        needsPadRight: empty,
      },
    ];
  }

  const afterQuote = line.slice(quoteLen);
  const trimmedStart = quoteLen + (afterQuote.length - afterQuote.trimStart().length);
  const trimmedEnd = line.trimEnd().length;
  const hasLeadingPipe = pipes[0] === trimmedStart;
  const hasTrailingPipe =
    pipes.length > (hasLeadingPipe ? 1 : 0) &&
    pipes[pipes.length - 1] === trimmedEnd - 1;

  const rawBounds: Array<[number, number]> = [];
  if (!hasLeadingPipe) rawBounds.push([quoteLen, pipes[0]]);
  for (let i = 0; i < pipes.length - 1; i += 1) {
    rawBounds.push([pipes[i] + 1, pipes[i + 1]]);
  }
  if (!hasTrailingPipe) {
    rawBounds.push([pipes[pipes.length - 1] + 1, line.length]);
  }

  return rawBounds.map(([rawStart, rawEnd]) => {
    const raw = line.slice(rawStart, rawEnd);
    const lead = raw.match(/^[ \t]*/)?.[0].length ?? 0;
    const trail = raw.match(/[ \t]*$/)?.[0].length ?? 0;
    let contentFrom: number;
    let contentTo: number;
    let needsPadLeft = false;
    let needsPadRight = false;
    if (lead + trail >= raw.length) {
      if (raw.length >= 2 && raw[0] === " " && raw[raw.length - 1] === " ") {
        contentFrom = rawStart + 1;
        contentTo = rawStart + 1;
      } else {
        contentFrom = rawStart;
        contentTo = rawEnd;
        needsPadLeft = true;
        needsPadRight = true;
      }
    } else {
      contentFrom = rawStart + lead;
      contentTo = rawEnd - trail;
    }
    const mdText = line.slice(contentFrom, contentTo);
    return {
      text: mdText.replace(/\\\|/g, "|"),
      mdText,
      from: lineOffset + contentFrom,
      to: lineOffset + contentTo,
      rawFrom: lineOffset + rawStart,
      rawTo: lineOffset + rawEnd,
      needsPadLeft,
      needsPadRight,
    };
  });
}

function splitRow(line: string): string[] {
  return splitRowWithSpans(line, 0).map((cell) => cell.text);
}

function columnCount(model: TableModel): number {
  return Math.max(
    1,
    model.align.length,
    ...model.rows.map((row) => row.length)
  );
}

function padRow(row: string[], count: number): string[] {
  return [...row, ...Array<string>(Math.max(0, count - row.length)).fill("")];
}

function parseTable(source: string): TableModel {
  const lines = source.split("\n").filter((line) => line.trim());
  const firstRow = splitRow(lines[0] ?? "");
  const align = splitRow(lines[1] ?? "").map((cell) =>
    cell.startsWith(":") && cell.endsWith(":")
      ? "center"
      : cell.endsWith(":")
        ? "right"
        : cell.startsWith(":")
          ? "left"
          : ""
  );
  const restRows = lines.slice(2).map(splitRow);
  const rawRows = [firstRow, ...restRows];
  const count = Math.max(
    1,
    align.length,
    ...rawRows.map((row) => row.length)
  );
  return {
    align: padRow(align, count),
    rows: rawRows.map((row) => padRow(row, count)),
  };
}

function parseRowSpans(source: string, baseOffset: number): CellSpan[][] {
  const lines = source.split("\n");
  const lineOffsets: Array<{ text: string; offset: number }> = [];
  let cursor = baseOffset;
  for (const line of lines) {
    if (line.trim()) lineOffsets.push({ text: line, offset: cursor });
    cursor += line.length + 1;
  }
  const result: CellSpan[][] = [];
  if (lineOffsets.length >= 1) {
    result.push(splitRowWithSpans(lineOffsets[0].text, lineOffsets[0].offset));
  }
  for (let i = 2; i < lineOffsets.length; i += 1) {
    result.push(splitRowWithSpans(lineOffsets[i].text, lineOffsets[i].offset));
  }
  return result;
}

function serializeTable(model: TableModel): string {
  const count = columnCount(model);
  const escape = (value: string) =>
    value.replace(/\|/g, "\\|").replace(/\n/g, " ").trim();
  const line = (cells: string[]) =>
    `| ${padRow(cells.map(escape), count).join(" | ")} |`;
  const separator = padRow(model.align, count).map((align) =>
    align === "center"
      ? ":---:"
      : align === "right"
        ? "---:"
        : align === "left"
          ? ":---"
          : "---"
  );
  const first = model.rows[0] ?? Array<string>(count).fill("");
  const rest = model.rows.slice(1);
  return [
    line(first),
    `| ${separator.join(" | ")} |`,
    ...rest.map(line),
  ].join("\n");
}

const NEWLINE_RE = /[\r\n\u000b\u000c\u0085\u2028\u2029]+/g;

function stripCellNewlines(value: string): string {
  return value.replace(NEWLINE_RE, " ");
}

function escapeMdCell(value: string): string {
  return stripCellNewlines(value).replace(/\|/g, "\\|");
}

function domOffsetToMdOffset(domText: string, domOffset: number): number {
  let md = 0;
  const limit = Math.max(0, Math.min(domOffset, domText.length));
  for (let i = 0; i < limit; i += 1) {
    md += domText[i] === "|" ? 2 : 1;
  }
  return md;
}

function mdOffsetToDomOffset(mdText: string, mdOffset: number): number {
  let dom = 0;
  let i = 0;
  const limit = Math.max(0, Math.min(mdOffset, mdText.length));
  while (i < limit) {
    if (mdText[i] === "\\" && mdText[i + 1] === "|") {
      i += 2;
      dom += 1;
    } else {
      i += 1;
      dom += 1;
    }
  }
  return dom;
}

function escapeAttr(text: string): string {
  return escapeHtml(text).replace(/"/g, "&quot;");
}

function renderPlainInlineTokens(text: string): string {
  let out = "";
  let last = 0;
  const tokenRe =
    /(\$\$[\s\S]+?\$\$|\$[^$\n]+?\$|!\[\[([^\]|\n]+)(?:\|([^\]\n]+))?\]\]|\[\[([^\]|\n]+)(?:\|([^\]\n]+))?\]\]|`([^`\n]+)`|%%([^%\n]+)%%|==([^=\n]+)==|\*\*([^*\n]+)\*\*|__([^_\n]+)__|~~([^~\n]+)~~|\*([^*\n]+)\*|(?<!\w)_([^_\n]+)_(?!\w)|\[([^\]\n]+)\]\(([^)\n]+)\))/g;
  let match: RegExpExecArray | null;
  while ((match = tokenRe.exec(text)) !== null) {
    out += escapeHtml(text.slice(last, match.index));
    const raw = match[0];
    if (raw.startsWith("![[")) {
      const src = (match[2] ?? "").trim();
      out += `<span class="cm-rn-table-embed" contenteditable="false" data-rn-embed="${escapeHtml(raw)}" data-rn-embed-src="${escapeHtml(src)}">${escapeHtml(src)}</span>`;
    } else if (raw.startsWith("[[")) {
      const target = (match[4] ?? "").trim();
      const shortTarget =
        target.includes("/") && !target.startsWith("#")
          ? (target.split("/").pop() ?? target)
          : target;
      const label = escapeHtml((match[5] ?? "").trim() || shortTarget);
      out += `<span class="rn-wikilink cm-rn-table-wikilink" contenteditable="false" data-rn-link="wikilink" data-rn-wikilink="${escapeHtml(target)}" data-rn-raw="${escapeHtml(raw)}">${label}</span>`;
    } else if (raw.startsWith("$")) {
      const display = raw.startsWith("$$");
      const tex = display ? raw.slice(2, -2) : raw.slice(1, -1);
      try {
        const rendered = katex.renderToString(tex, {
          displayMode: display,
          throwOnError: false,
        });
        out += `<span class="cm-rn-math-inline" contenteditable="false" data-rn-math="${escapeHtml(raw)}">${rendered}</span>`;
      } catch {
        out += escapeHtml(raw);
      }
    } else if (raw.startsWith("`")) {
      const code = match[6] ?? "";
      const execM = /^(sql|js):[ \t]+(\S.*)$/.exec(code);
      if (execM) {
        const kind = execM[1];
        out += `<span class="cm-rn-table-exec" contenteditable="false" data-rn-raw="${escapeAttr(raw)}" data-rn-exec-kind="${kind}" data-rn-exec-code="${escapeAttr(execM[2].trim())}"><span class="rn-exec-inline rn-exec-inline-${kind}">…</span></span>`;
      } else {
        out += `<code data-rn-raw="${escapeHtml(raw)}">${escapeHtml(code)}</code>`;
      }
    } else if (raw.startsWith("%%")) {
      out += `<span class="cm-rn-comment" data-rn-raw="${escapeHtml(raw)}">${escapeHtml(raw)}</span>`;
    } else if (raw.startsWith("==")) {
      out += `<mark class="cm-rn-highlight" data-rn-raw="${escapeHtml(raw)}">${escapeHtml(match[8] ?? "")}</mark>`;
    } else if (raw.startsWith("**") || raw.startsWith("__")) {
      out += `<strong data-rn-raw="${escapeHtml(raw)}">${escapeHtml(match[9] ?? match[10] ?? "")}</strong>`;
    } else if (raw.startsWith("~~")) {
      out += `<del data-rn-raw="${escapeHtml(raw)}">${escapeHtml(match[11] ?? "")}</del>`;
    } else if (raw.startsWith("*") || raw.startsWith("_")) {
      out += `<em data-rn-raw="${escapeHtml(raw)}">${escapeHtml(match[12] ?? match[13] ?? "")}</em>`;
    } else if (raw.startsWith("[")) {
      const linkText = escapeHtml(match[14] ?? "");
      const rawHref = match[15] ?? "";
      const href = escapeHtml(rawHref);
      const linkKind = /^https?:/i.test(rawHref) ? "external" : "vault";
      out += `<a href="${href}" data-rn-link="${linkKind}" data-rn-raw="${escapeHtml(raw)}">${linkText}</a>`;
    }
    last = match.index + raw.length;
  }
  out += escapeHtml(text.slice(last));
  return out;
}

/** Plain text with inline/block math, embeds, wikilinks, inline formatting, and inline HTML replaced. */
function renderInlineContent(text: string): string {
  const htmlSpans = findInlineHtmlSpans(text, []);
  if (htmlSpans.length === 0) {
    return stripCellNewlines(renderPlainInlineTokens(text));
  }
  let out = "";
  let cursor = 0;
  for (const span of htmlSpans) {
    if (span.from > cursor) {
      out += renderPlainInlineTokens(text.slice(cursor, span.from));
    }
    const rawHtml = text.slice(span.from, span.to);
    const safeHtml = sanitizeHtmlForNoJs(rawHtml).html;
    out += `<span class="cm-rn-table-inline-html" contenteditable="false" data-rn-raw="${escapeHtml(rawHtml)}">${safeHtml}</span>`;
    cursor = span.to;
  }
  if (cursor < text.length) {
    out += renderPlainInlineTokens(text.slice(cursor));
  }
  return stripCellNewlines(out);
}

function atomicRawText(node: Node): string | null {
  if (!(node instanceof HTMLElement)) return null;
  if (node.dataset.rnRaw) return node.dataset.rnRaw;
  if (node.dataset.rnMath) return node.dataset.rnMath;
  if (node.dataset.rnEmbed) return node.dataset.rnEmbed;
  return null;
}

function serializeCell(cell: HTMLElement): string {
  let out = "";
  for (const node of cell.childNodes) {
    const raw = atomicRawText(node);
    if (raw !== null) {
      out += raw;
    } else {
      out += node.textContent ?? "";
    }
  }
  return stripCellNewlines(out);
}

function nodeSerializedLength(node: Node): number {
  const raw = atomicRawText(node);
  if (raw !== null) {
    return raw.length;
  }
  return node.textContent?.length ?? 0;
}

function domPointToCellOffset(
  cell: HTMLElement,
  targetNode: Node,
  targetOffset: number
): number {
  if (targetNode === cell) {
    let acc = 0;
    const limit = Math.min(targetOffset, cell.childNodes.length);
    for (let i = 0; i < limit; i += 1) {
      acc += nodeSerializedLength(cell.childNodes[i]);
    }
    return acc;
  }

  let acc = 0;
  const walk = (parent: Node): number | null => {
    for (const child of parent.childNodes) {
      const raw = atomicRawText(child);
      if (raw !== null) {
        if (child === targetNode || child.contains(targetNode)) {
          return targetOffset === 0 ? acc : acc + raw.length;
        }
        acc += raw.length;
        continue;
      }
      if (child === targetNode) {
        if (child.nodeType === Node.TEXT_NODE) {
          return acc + Math.min(targetOffset, child.textContent?.length ?? 0);
        }
        let inner = 0;
        const limit = Math.min(targetOffset, child.childNodes.length);
        for (let i = 0; i < limit; i += 1) {
          inner += nodeSerializedLength(child.childNodes[i]);
        }
        return acc + inner;
      }
      if (child.nodeType === Node.TEXT_NODE) {
        acc += child.textContent?.length ?? 0;
      } else {
        const found = walk(child);
        if (found !== null) return found;
      }
    }
    return null;
  };
  return walk(cell) ?? serializeCell(cell).length;
}

function getCellSelectionOffsets(
  cell: HTMLElement
): { anchor: number; head: number } | null {
  const sel = window.getSelection();
  if (!sel || sel.rangeCount === 0) return null;
  if (!sel.anchorNode || !sel.focusNode) return null;
  if (!cell.contains(sel.anchorNode) || !cell.contains(sel.focusNode)) {
    return null;
  }
  return {
    anchor: domPointToCellOffset(cell, sel.anchorNode, sel.anchorOffset),
    head: domPointToCellOffset(cell, sel.focusNode, sel.focusOffset),
  };
}

function expandMathAtOffset(cell: HTMLElement, offset: number) {
  let acc = 0;
  for (const child of [...cell.childNodes]) {
    const raw = atomicRawText(child);
    if (raw !== null) {
      if (offset > acc && offset < acc + raw.length) {
        child.replaceWith(document.createTextNode(raw));
      }
      acc += raw.length;
    } else {
      acc += child.textContent?.length ?? 0;
    }
  }
}

function cellOffsetToDomPoint(
  cell: HTMLElement,
  targetOffset: number
): { node: Node; offset: number } {
  const clamped = Math.max(0, targetOffset);
  let acc = 0;
  const children = cell.childNodes;
  for (let i = 0; i < children.length; i += 1) {
    const child = children[i];
    const raw = atomicRawText(child);
    if (raw !== null) {
      const len = raw.length;
      if (clamped <= acc) return { node: cell, offset: i };
      if (clamped <= acc + len) return { node: cell, offset: i + 1 };
      acc += len;
      continue;
    }
    if (child.nodeType === Node.TEXT_NODE) {
      const len = child.textContent?.length ?? 0;
      if (clamped <= acc + len) {
        return { node: child, offset: Math.max(0, clamped - acc) };
      }
      acc += len;
      continue;
    }
    const len = child.textContent?.length ?? 0;
    if (clamped <= acc + len) {
      return { node: child, offset: 0 };
    }
    acc += len;
  }
  if (children.length > 0) {
    const last = children[children.length - 1];
    if (last.nodeType === Node.TEXT_NODE) {
      return { node: last, offset: last.textContent?.length ?? 0 };
    }
  }
  return { node: cell, offset: children.length };
}

function setCellSelectionOffsets(
  cell: HTMLElement,
  anchorOffset: number,
  headOffset: number
) {
  expandMathAtOffset(cell, anchorOffset);
  if (headOffset !== anchorOffset) expandMathAtOffset(cell, headOffset);
  const anchorPt = cellOffsetToDomPoint(cell, anchorOffset);
  const headPt = cellOffsetToDomPoint(cell, headOffset);
  const sel = window.getSelection();
  if (!sel) return;
  try {
    sel.collapse(anchorPt.node, anchorPt.offset);
    if (anchorOffset !== headOffset) {
      sel.extend(headPt.node, headPt.offset);
    }
  } catch {
    const range = document.createRange();
    range.setStart(anchorPt.node, anchorPt.offset);
    range.collapse(true);
    sel.removeAllRanges();
    sel.addRange(range);
  }
}

function isCaretOnEdgeLine(cell: HTMLElement, edge: "first" | "last"): boolean {
  const sel = window.getSelection();
  if (!sel || sel.rangeCount === 0 || !sel.isCollapsed) return false;
  if (!cell.textContent) return true;
  const range = sel.getRangeAt(0);
  const rect = range.getBoundingClientRect();
  if (rect.height === 0 && rect.top === 0) return true;

  const edgeRange = document.createRange();
  edgeRange.selectNodeContents(cell);
  edgeRange.collapse(edge === "first");
  const edgeRect = edgeRange.getBoundingClientRect();
  if (edgeRect.height === 0 && edgeRect.top === 0) {
    const cellRect = cell.getBoundingClientRect();
    return edge === "first"
      ? rect.top - cellRect.top < 10
      : cellRect.bottom - rect.bottom < 10;
  }
  return edge === "first"
    ? Math.abs(rect.top - edgeRect.top) < 5
    : Math.abs(rect.bottom - edgeRect.bottom) < 5;
}

function placeCaretAtX(
  cell: HTMLElement,
  clientX: number | null,
  edge: "start" | "end" | "top" | "bottom"
) {
  cell.focus({ preventScroll: true });
  if (clientX !== null && (edge === "top" || edge === "bottom")) {
    const rect = cell.getBoundingClientRect();
    const x = Math.max(rect.left + 2, Math.min(clientX, rect.right - 2));
    const y = edge === "top" ? rect.top + 6 : rect.bottom - 6;
    const caretDoc = document as Document & {
      caretPositionFromPoint?: (
        cx: number,
        cy: number
      ) => { offsetNode: Node; offset: number } | null;
      caretRangeFromPoint?: (cx: number, cy: number) => Range | null;
    };
    let node: Node | null = null;
    let offset = 0;
    if (typeof caretDoc.caretPositionFromPoint === "function") {
      const pos = caretDoc.caretPositionFromPoint(x, y);
      if (pos && cell.contains(pos.offsetNode)) {
        node = pos.offsetNode;
        offset = pos.offset;
      }
    } else if (typeof caretDoc.caretRangeFromPoint === "function") {
      const range = caretDoc.caretRangeFromPoint(x, y);
      if (range && cell.contains(range.startContainer)) {
        node = range.startContainer;
        offset = range.startOffset;
      }
    }
    if (node) {
      const nonEdit =
        (node instanceof Element ? node : node.parentElement)?.closest(
          '[contenteditable="false"]'
        ) ?? null;
      if (nonEdit && cell.contains(nonEdit)) {
        const children = [...cell.childNodes];
        const idx = children.indexOf(nonEdit);
        if (idx >= 0) {
          const mathRect = nonEdit.getBoundingClientRect();
          const placeAfter = x > mathRect.left + mathRect.width / 2;
          const sel = window.getSelection();
          sel?.collapse(cell, placeAfter ? idx + 1 : idx);
          return;
        }
      } else {
        const sel = window.getSelection();
        sel?.collapse(node, offset);
        return;
      }
    }
  }
  const len = serializeCell(cell).length;
  setCellSelectionOffsets(
    cell,
    edge === "start" || edge === "top" ? 0 : len,
    edge === "start" || edge === "top" ? 0 : len
  );
}

export function focusTableFromOutside(
  view: EditorView,
  tableFrom: number,
  direction: "down" | "up" | "left" | "right",
  clientX: number | null
): boolean {
  const el = view.dom.querySelector<HTMLElement>(
    `.cm-rn-table-widget[data-rn-table-from="${tableFrom}"]`
  );
  if (!el) return false;
  const controller = controllers.get(el);
  if (!controller) return false;
  return controller.enterFromOutside(direction, clientX);
}

export class TableWidget extends WidgetType {
  constructor(
    readonly source: string,
    readonly from: number,
    readonly readOnly = false,
    readonly externalSelect = "",
    readonly vaultPath = "",
    readonly onPasteImage?: (file: File) => Promise<string | null>,
    readonly relPath = "",
    readonly quotePrefix = "",
    readonly inCallout = false,
    readonly calloutKind = "",
    readonly allowInlineJs = false,
    readonly getVaultEntries?: () => VaultEntry[]
  ) {
    super();
  }

  eq(other: TableWidget): boolean {
    return (
      other.source === this.source &&
      other.from === this.from &&
      other.readOnly === this.readOnly &&
      other.externalSelect === this.externalSelect &&
      other.vaultPath === this.vaultPath &&
      other.relPath === this.relPath &&
      other.quotePrefix === this.quotePrefix &&
      other.inCallout === this.inCallout &&
      other.calloutKind === this.calloutKind &&
      other.allowInlineJs === this.allowInlineJs
    );
  }

  updateDOM(dom: HTMLElement, view: EditorView, prev: this): boolean {
    if (this.readOnly !== prev.readOnly || this.quotePrefix !== prev.quotePrefix) {
      return false;
    }
    const controller = controllers.get(dom);
    if (!controller) return false;
    controller.syncFromWidget(this, view);
    return true;
  }

  destroy(dom: HTMLElement): void {
    controllers.get(dom)?.destroy();
  }

  coordsAt(dom: HTMLElement): { left: number; right: number; top: number; bottom: number } | null {
    const activeCell =
      dom.querySelector<HTMLElement>(".cm-rn-table-cell.is-editing") ??
      (document.activeElement instanceof HTMLElement && dom.contains(document.activeElement)
        ? document.activeElement.closest<HTMLElement>(".cm-rn-table-cell")
        : null);
    if (!activeCell) return null;
    const sel = window.getSelection();
    if (sel && sel.rangeCount > 0 && activeCell.contains(sel.focusNode)) {
      const range = sel.getRangeAt(0).cloneRange();
      range.collapse(true);
      const rects = range.getClientRects();
      const rect = rects[0] ?? range.getBoundingClientRect();
      if (rect && rect.height > 0) {
        return {
          left: rect.left,
          right: rect.right || rect.left + 1,
          top: rect.top,
          bottom: rect.bottom,
        };
      }
    }
    const cellRect = activeCell.getBoundingClientRect();
    if (cellRect.height > 0) {
      return {
        left: cellRect.left + 6,
        right: cellRect.left + 7,
        top: cellRect.top + 4,
        bottom: cellRect.bottom - 4,
      };
    }
    return null;
  }

  toDOM(view: EditorView): HTMLElement {
    const readOnly = this.readOnly;
    const onPasteImage = this.onPasteImage;
    let currentSource = this.source;
    let currentFrom = this.from;
    let currentExternalSelect = this.externalSelect;
    let model = parseTable(currentSource);
    const widths: Array<number | null> = [];
    let lastSelfSource: string | null = null;
    let isComposing = false;
    let activeCellSpan: {
      row: number;
      col: number;
      from: number;
      to: number;
    } | null = null;
    let selectedRange: CellRangeSelection | null = null;
    let anchorCell = { row: 0, col: 0 };
    let isSyncingToCM = false;

    const wrap = document.createElement("div");
    wrap.className = "cm-rn-table-widget";
    wrap.classList.toggle("is-in-callout", this.inCallout);
    wrap.classList.toggle("is-quoted", !this.inCallout && Boolean(this.quotePrefix));
    if (this.inCallout && this.calloutKind) {
      wrap.setAttribute("data-rn-callout", this.calloutKind);
    } else {
      wrap.removeAttribute("data-rn-callout");
    }
    wrap.contentEditable = "false";
    wrap.dataset.rnTableFrom = String(currentFrom);

    const scroll = document.createElement("div");
    scroll.className = "cm-rn-table-scroll";
    const tableWrap = document.createElement("div");
    tableWrap.className = "cm-rn-table-wrap";
    tableWrap.tabIndex = -1;
    const table = document.createElement("table");
    table.className = "cm-rn-table";
    table.spellcheck = false;
    const selectionBox = document.createElement("div");
    selectionBox.className = "cm-rn-table-selection-box";
    selectionBox.hidden = true;
    const remoteCaretLayer = document.createElement("div");
    remoteCaretLayer.className = "cm-rn-table-remote-carets";
    remoteCaretLayer.setAttribute("aria-hidden", "true");
    tableWrap.appendChild(table);
    tableWrap.appendChild(selectionBox);
    tableWrap.appendChild(remoteCaretLayer);
    scroll.appendChild(tableWrap);
    wrap.appendChild(scroll);

    const cellMap = new Map<string, HTMLElement>();
    const tdMap = new Map<string, HTMLTableCellElement>();

    const tableRange = (): { from: number; to: number } => {
      const doc = view.state.doc;
      const expectedTo = currentFrom + currentSource.length;
      if (
        currentFrom >= 0 &&
        expectedTo <= doc.length &&
        doc.sliceString(currentFrom, expectedTo) === currentSource
      ) {
        return { from: currentFrom, to: expectedTo };
      }
      try {
        const position = view.posAtDOM(wrap);
        let startLine = doc.lineAt(position).number;
        const isQuotedTableLine = (raw: string) => {
          if (quotePrefix && !/^\s*>/.test(raw)) return false;
          const body = quotePrefix ? raw.replace(/^\s*(?:>\s*)+/, "") : raw;
          return Boolean(body.trim() && body.includes("|"));
        };
        while (startLine > 1 && isQuotedTableLine(doc.line(startLine - 1).text)) {
          startLine -= 1;
        }
        let endLine = startLine;
        while (endLine < doc.lines && isQuotedTableLine(doc.line(endLine + 1).text)) {
          endLine += 1;
        }
        return {
          from: doc.line(startLine).from,
          to: doc.line(endLine).to,
        };
      } catch {
        return {
          from: Math.min(currentFrom, doc.length),
          to: Math.min(currentFrom + currentSource.length, doc.length),
        };
      }
    };

    const normalizedSelection = () => {
      if (!selectedRange) return null;
      return {
        r0: Math.min(selectedRange.startRow, selectedRange.endRow),
        r1: Math.max(selectedRange.startRow, selectedRange.endRow),
        c0: Math.min(selectedRange.startCol, selectedRange.endCol),
        c1: Math.max(selectedRange.startCol, selectedRange.endCol),
      };
    };

    const applyRangeClasses = () => {
      const box = normalizedSelection();
      for (const td of tdMap.values()) {
        td.classList.remove("is-cell-selected");
      }
      if (!box) {
        selectionBox.hidden = true;
        return;
      }
      for (let r = box.r0; r <= box.r1; r += 1) {
        for (let c = box.c0; c <= box.c1; c += 1) {
          tdMap.get(`${r}:${c}`)?.classList.add("is-cell-selected");
        }
      }
      const firstTd = tdMap.get(`${box.r0}:${box.c0}`);
      const lastTd = tdMap.get(`${box.r1}:${box.c1}`);
      if (!firstTd || !lastTd) {
        selectionBox.hidden = true;
        return;
      }
      const wrapRect = tableWrap.getBoundingClientRect();
      const firstRect = firstTd.getBoundingClientRect();
      const lastRect = lastTd.getBoundingClientRect();
      if (wrapRect.width === 0 && !wrap.isConnected) {
        requestAnimationFrame(() => {
          if (wrap.isConnected && selectedRange) applyRangeClasses();
        });
        return;
      }
      selectionBox.hidden = false;
      selectionBox.style.left = `${firstRect.left - wrapRect.left}px`;
      selectionBox.style.top = `${firstRect.top - wrapRect.top}px`;
      selectionBox.style.width = `${lastRect.right - firstRect.left}px`;
      selectionBox.style.height = `${lastRect.bottom - firstRect.top}px`;
    };

    const syncRangeSelectionToCM = () => {
      const box = normalizedSelection();
      if (!box) return;
      const range = tableRange();
      const spans = parseRowSpans(
        view.state.doc.sliceString(range.from, range.to),
        range.from
      );
      const firstSpan = spans[box.r0]?.[box.c0];
      const lastSpan = spans[box.r1]?.[box.c1];
      if (!firstSpan || !lastSpan) return;
      const anchor = firstSpan.from;
      const head = lastSpan.to;
      const cur = view.state.selection.main;
      if (cur.anchor === anchor && cur.head === head) return;
      isSyncingToCM = true;
      try {
        view.dispatch({
          selection: { anchor, head },
          annotations: Transaction.addToHistory.of(false),
        });
      } finally {
        isSyncingToCM = false;
      }
    };

    const clearRangeSelection = () => {
      if (!selectedRange) return;
      selectedRange = null;
      applyRangeClasses();
    };

    const setRangeSelection = (rangeSel: CellRangeSelection) => {
      selectedRange = rangeSel;
      anchorCell = { row: rangeSel.startRow, col: rangeSel.startCol };
      activeCellSpan = null;
      tableWrap.focus({ preventScroll: true });
      window.getSelection()?.removeAllRanges();
      applyRangeClasses();
      syncRangeSelectionToCM();
    };

    const quotePrefix = this.quotePrefix;
    const dispatchWholeTable = (
      nextModel: TableModel,
      options?: {
        focusTarget?: { row: number; col: number; edge?: "start" | "end" };
        selectRange?: CellRangeSelection | null;
        userEvent?: string;
      }
    ) => {
      model = nextModel;
      const rawNext = serializeTable(model);
      const next = quotePrefix ? rawNext.replace(/^/gm, quotePrefix) : rawNext;
      const range = tableRange();
      const spans = parseRowSpans(next, range.from);
      let selection: { anchor: number; head?: number } | undefined;
      if (options?.selectRange) {
        const r0 = Math.min(
          options.selectRange.startRow,
          options.selectRange.endRow
        );
        const r1 = Math.max(
          options.selectRange.startRow,
          options.selectRange.endRow
        );
        const c0 = Math.min(
          options.selectRange.startCol,
          options.selectRange.endCol
        );
        const c1 = Math.max(
          options.selectRange.startCol,
          options.selectRange.endCol
        );
        const aSpan = spans[r0]?.[c0];
        const hSpan = spans[r1]?.[c1];
        if (aSpan && hSpan) {
          selection = { anchor: aSpan.from, head: hSpan.to };
        }
        selectedRange = options.selectRange;
      } else if (options?.focusTarget) {
        const targetSpan = spans[options.focusTarget.row]?.[
          options.focusTarget.col
        ];
        if (targetSpan) {
          const pos =
            options.focusTarget.edge === "start"
              ? targetSpan.from
              : targetSpan.to;
          selection = { anchor: pos };
        }
        selectedRange = null;
      }
      lastSelfSource = null;
      isSyncingToCM = true;
      try {
        view.dispatch({
          changes: { from: range.from, to: range.to, insert: next },
          ...(selection ? { selection } : {}),
          ...(options?.userEvent ? { userEvent: options.userEvent } : {}),
        });
      } finally {
        isSyncingToCM = false;
      }
      if (options?.selectRange) {
        applyRangeClasses();
        tableWrap.focus({ preventScroll: true });
      }
    };

    const syncCellEditToCM = (
      cell: HTMLElement,
      row: number,
      col: number,
      inputType?: string
    ) => {
      const nextText = serializeCell(cell);
      model.rows[row][col] = nextText;
      const range = tableRange();
      const docTableText = view.state.doc.sliceString(range.from, range.to);
      const spans = parseRowSpans(docTableText, range.from);
      const span = spans[row]?.[col];
      if (!span) {
        dispatchWholeTable(model, {
          focusTarget: { row, col, edge: "end" },
          userEvent: inputType?.startsWith("delete")
            ? "delete.backward"
            : "input.type",
        });
        return;
      }

      let replaceFrom: number;
      let replaceTo: number;
      let padLeft = 0;
      let padRight = 0;
      if (
        activeCellSpan &&
        activeCellSpan.row === row &&
        activeCellSpan.col === col &&
        activeCellSpan.from >= range.from &&
        activeCellSpan.to <= range.to
      ) {
        replaceFrom = activeCellSpan.from;
        replaceTo = activeCellSpan.to;
      } else if (span.needsPadLeft || span.needsPadRight) {
        replaceFrom = span.rawFrom;
        replaceTo = span.rawTo;
        padLeft = 1;
        padRight = 1;
      } else {
        replaceFrom = span.from;
        replaceTo = span.to;
      }

      const mdInsert = escapeMdCell(nextText);
      const fullInsert = `${padLeft ? " " : ""}${mdInsert}${padRight ? " " : ""}`;
      const contentFrom = replaceFrom + padLeft;
      const contentTo = contentFrom + mdInsert.length;

      const selOffsets = getCellSelectionOffsets(cell);
      const domAnchor = selOffsets ? selOffsets.anchor : nextText.length;
      const domHead = selOffsets ? selOffsets.head : nextText.length;
      const docAnchor = contentFrom + domOffsetToMdOffset(nextText, domAnchor);
      const docHead = contentFrom + domOffsetToMdOffset(nextText, domHead);

      const expectedTableText =
        docTableText.slice(0, replaceFrom - range.from) +
        fullInsert +
        docTableText.slice(replaceTo - range.from);
      lastSelfSource = expectedTableText;
      activeCellSpan = { row, col, from: contentFrom, to: contentTo };

      isSyncingToCM = true;
      try {
        view.dispatch({
          changes: { from: replaceFrom, to: replaceTo, insert: fullInsert },
          selection: { anchor: docAnchor, head: docHead },
          userEvent: inputType?.startsWith("delete")
            ? "delete.backward"
            : "input.type",
        });
      } finally {
        isSyncingToCM = false;
      }
    };

    const syncCellCaretToCM = (cell: HTMLElement, row: number, col: number) => {
      if (selectedRange || isComposing || isSyncingToCM) return;
      const selOffsets = getCellSelectionOffsets(cell);
      if (!selOffsets) return;
      const range = tableRange();
      const docTableText = view.state.doc.sliceString(range.from, range.to);
      let contentFrom: number;
      if (
        activeCellSpan &&
        activeCellSpan.row === row &&
        activeCellSpan.col === col &&
        activeCellSpan.from >= range.from &&
        activeCellSpan.to <= range.to
      ) {
        contentFrom = activeCellSpan.from;
      } else {
        const spans = parseRowSpans(docTableText, range.from);
        const span = spans[row]?.[col];
        if (!span) return;
        contentFrom = span.from;
        activeCellSpan = { row, col, from: span.from, to: span.to };
      }
      const cellText = serializeCell(cell);
      const docAnchor =
        contentFrom + domOffsetToMdOffset(cellText, selOffsets.anchor);
      const docHead =
        contentFrom + domOffsetToMdOffset(cellText, selOffsets.head);
      const cur = view.state.selection.main;
      if (cur.anchor === docAnchor && cur.head === docHead) return;
      isSyncingToCM = true;
      try {
        view.dispatch({
          selection: { anchor: docAnchor, head: docHead },
          annotations: Transaction.addToHistory.of(false),
        });
      } finally {
        isSyncingToCM = false;
      }
    };

    const onSelectionChange = () => {
      if (!wrap.isConnected || this.readOnly) return;
      const active = document.activeElement;
      if (
        !(active instanceof HTMLElement) ||
        !active.classList.contains("cm-rn-table-cell") ||
        !table.contains(active)
      ) {
        return;
      }
      const info = rowColOf(active);
      if (!info) return;
      syncCellCaretToCM(info.cell, info.row, info.col);
    };
    document.addEventListener("selectionchange", onSelectionChange);

    const addRow = (at: number) => {
      model.rows.splice(at, 0, Array<string>(columnCount(model)).fill(""));
      dispatchWholeTable(model, {
        focusTarget: { row: at, col: 0, edge: "start" },
        userEvent: "input",
      });
    };

    const duplicateRow = (at: number, col = 0) => {
      const copy = [
        ...(model.rows[at] ?? Array<string>(columnCount(model)).fill("")),
      ];
      model.rows.splice(at + 1, 0, copy);
      dispatchWholeTable(model, {
        focusTarget: { row: at + 1, col, edge: "end" },
        userEvent: "input",
      });
    };

    const addColumn = (at: number) => {
      model.align.splice(at, 0, "");
      for (const row of model.rows) row.splice(at, 0, "");
      widths.splice(at, 0, null);
      dispatchWholeTable(model, {
        focusTarget: { row: 0, col: at, edge: "start" },
        userEvent: "input",
      });
    };

    const duplicateColumn = (at: number, row = 0) => {
      const count = columnCount(model);
      while (widths.length < count) widths.push(null);
      model.align.splice(at + 1, 0, model.align[at] ?? "");
      for (const r of model.rows) r.splice(at + 1, 0, r[at] ?? "");
      widths.splice(at + 1, 0, widths[at] ?? null);
      dispatchWholeTable(model, {
        focusTarget: { row, col: at + 1, edge: "end" },
        userEvent: "input",
      });
    };

    const sortByColumn = (col: number, dir: "asc" | "desc") => {
      if (model.rows.length <= 2) return;
      const head = model.rows[0];
      const body = model.rows.slice(1).sort((a, b) => {
        const cmp = (a[col] ?? "").localeCompare(b[col] ?? "", undefined, {
          numeric: true,
          sensitivity: "base",
        });
        return dir === "asc" ? cmp : -cmp;
      });
      model.rows = [head, ...body];
      dispatchWholeTable(model, {
        focusTarget: { row: 0, col, edge: "start" },
        userEvent: "move",
      });
    };

    const deleteRow = (at: number) => {
      if (model.rows.length <= 1) return;
      model.rows.splice(at, 1);
      const nextRow = Math.min(at, model.rows.length - 1);
      dispatchWholeTable(model, {
        focusTarget: { row: nextRow, col: 0, edge: "start" },
        userEvent: "delete",
      });
    };

    const deleteColumn = (at: number) => {
      if (columnCount(model) <= 1) return;
      model.align.splice(at, 1);
      for (const row of model.rows) row.splice(at, 1);
      widths.splice(at, 1);
      const nextCol = Math.min(at, columnCount(model) - 1);
      dispatchWholeTable(model, {
        focusTarget: { row: 0, col: nextCol, edge: "start" },
        userEvent: "delete",
      });
    };

    const reorderColumn = (from: number, to: number) => {
      if (from === to) return;
      const count = columnCount(model);
      while (widths.length < count) widths.push(null);
      const move = <T,>(list: T[]) => {
        const [value] = list.splice(from, 1);
        list.splice(to, 0, value);
      };
      move(model.align);
      for (const row of model.rows) move(row);
      move(widths);
      dispatchWholeTable(model, {
        focusTarget: { row: 0, col: to, edge: "end" },
        userEvent: "move",
      });
    };

    const reorderRow = (from: number, to: number) => {
      if (from === to) return;
      const [value] = model.rows.splice(from, 1);
      model.rows.splice(to, 0, value);
      dispatchWholeTable(model, {
        focusTarget: { row: to, col: 0, edge: "end" },
        userEvent: "move",
      });
    };

    let activeDragCleanup: (() => void) | null = null;

    const getScrollEdgeSpeed = (
      pos: number,
      minEdge: number,
      maxEdge: number,
      zone = 52,
      maxSpeed = 18
    ): number => {
      if (maxEdge <= minEdge) return 0;
      if (pos < minEdge + zone) {
        const t = Math.min(1, Math.max(0, (minEdge + zone - pos) / zone));
        return -Math.max(1.5, t * t * maxSpeed);
      }
      if (pos > maxEdge - zone) {
        const t = Math.min(1, Math.max(0, (pos - (maxEdge - zone)) / zone));
        return Math.max(1.5, t * t * maxSpeed);
      }
      return 0;
    };

    const startColumnDrag = (event: PointerEvent, from: number) => {
      if (this.readOnly) return;
      event.preventDefault();
      event.stopPropagation();
      activeDragCleanup?.();

      const firstRowCells = [
        ...table.querySelectorAll<HTMLTableCellElement>('tr[data-row="0"] td'),
      ];
      if (!firstRowCells[from]) return;
      const initialWrapRect = tableWrap.getBoundingClientRect();
      const colBounds = firstRowCells.map((el) => {
        const r = el.getBoundingClientRect();
        return {
          left: r.left - initialWrapRect.left,
          right: r.right - initialWrapRect.left,
          width: r.width,
        };
      });
      const draggedWidth = colBounds[from].width;
      const startX = event.clientX;
      const startScrollLeft = scroll.scrollLeft;
      let lastClientX = event.clientX;
      let target = from;

      const allRows = [...table.querySelectorAll<HTMLTableRowElement>("tr")];
      const cellsByCol: HTMLTableCellElement[][] = firstRowCells.map(() => []);
      for (const tr of allRows) {
        const tds = tr.querySelectorAll<HTMLTableCellElement>("td");
        tds.forEach((td, colIdx) => {
          if (cellsByCol[colIdx]) cellsByCol[colIdx].push(td);
        });
      }

      table.classList.add("is-table-dragging");
      document.body.style.cursor = "grabbing";
      for (let c = 0; c < cellsByCol.length; c += 1) {
        for (const td of cellsByCol[c]) {
          td.classList.add(c === from ? "is-dragging-cell" : "is-drag-shifting");
        }
      }

      const indicator = document.createElement("div");
      indicator.className = "cm-rn-table-drop-indicator is-col";
      tableWrap.appendChild(indicator);

      const updateVisuals = (clientX: number) => {
        const curWrapRect = tableWrap.getBoundingClientRect();
        const pointerInWrapX = clientX - curWrapRect.left;
        const deltaX =
          clientX - startX + (scroll.scrollLeft - startScrollLeft);
        target = colBounds.length - 1;
        for (let i = 0; i < colBounds.length; i += 1) {
          if (pointerInWrapX < colBounds[i].left + colBounds[i].width / 2) {
            target = i;
            break;
          }
        }
        for (const td of cellsByCol[from]) {
          td.style.transform = `translateX(${deltaX}px)`;
        }
        for (let c = 0; c < cellsByCol.length; c += 1) {
          if (c === from) continue;
          let shift = 0;
          if (target > from && c > from && c <= target) shift = -draggedWidth;
          else if (target < from && c < from && c >= target) shift = draggedWidth;
          const t = shift ? `translateX(${shift}px)` : "";
          for (const td of cellsByCol[c]) {
            td.style.transform = t;
          }
        }
        const edgeX =
          target > from ? colBounds[target].right : colBounds[target].left;
        indicator.style.left = `${edgeX}px`;
      };

      updateVisuals(startX);

      let rafId: number | null = null;
      const tickScroll = () => {
        rafId = null;
        const scrollRect = scroll.getBoundingClientRect();
        const leftBound = Math.max(scrollRect.left, 0);
        const rightBound = Math.min(scrollRect.right, window.innerWidth);
        const vx = getScrollEdgeSpeed(lastClientX, leftBound, rightBound);
        if (vx !== 0) {
          const maxScrollLeft = Math.max(
            0,
            scroll.scrollWidth - scroll.clientWidth
          );
          const nextLeft = Math.max(
            0,
            Math.min(maxScrollLeft, scroll.scrollLeft + vx)
          );
          if (Math.abs(nextLeft - scroll.scrollLeft) >= 0.5) {
            scroll.scrollLeft = nextLeft;
            updateVisuals(lastClientX);
          }
          rafId = requestAnimationFrame(tickScroll);
        }
      };

      const ensureScrollLoop = () => {
        if (rafId === null) rafId = requestAnimationFrame(tickScroll);
      };

      const cleanup = () => {
        if (rafId !== null) {
          cancelAnimationFrame(rafId);
          rafId = null;
        }
        window.removeEventListener("pointermove", onMove);
        window.removeEventListener("pointerup", onUp);
        window.removeEventListener("pointercancel", onCancel);
        table.classList.remove("is-table-dragging");
        document.body.style.cursor = "";
        for (const colCells of cellsByCol) {
          for (const td of colCells) {
            td.classList.remove("is-dragging-cell", "is-drag-shifting");
            td.style.transform = "";
          }
        }
        indicator.remove();
        activeDragCleanup = null;
      };

      const onMove = (move: PointerEvent) => {
        lastClientX = move.clientX;
        updateVisuals(move.clientX);
        ensureScrollLoop();
      };
      const onUp = () => {
        const finalTarget = target;
        cleanup();
        reorderColumn(from, finalTarget);
      };
      const onCancel = () => {
        cleanup();
      };

      activeDragCleanup = cleanup;
      window.addEventListener("pointermove", onMove);
      window.addEventListener("pointerup", onUp);
      window.addEventListener("pointercancel", onCancel);
    };

    const startRowDrag = (event: PointerEvent, from: number) => {
      if (this.readOnly) return;
      event.preventDefault();
      event.stopPropagation();
      activeDragCleanup?.();

      const rowEls = [...table.querySelectorAll<HTMLTableRowElement>("tr")];
      if (!rowEls[from]) return;
      const initialWrapRect = tableWrap.getBoundingClientRect();
      const rowBounds = rowEls.map((el) => {
        const r = el.getBoundingClientRect();
        return {
          top: r.top - initialWrapRect.top,
          bottom: r.bottom - initialWrapRect.top,
          height: r.height,
        };
      });
      const draggedHeight = rowBounds[from].height;
      const startY = event.clientY;
      const scrollShell = wrap.closest<HTMLElement>(".rn-editor-scroll-shell");
      const startScrollTop = scrollShell ? scrollShell.scrollTop : 0;
      let lastClientY = event.clientY;
      let target = from;

      const cellsByRow: HTMLTableCellElement[][] = rowEls.map((tr) => [
        ...tr.querySelectorAll<HTMLTableCellElement>("td"),
      ]);

      table.classList.add("is-table-dragging");
      document.body.style.cursor = "grabbing";
      for (let r = 0; r < cellsByRow.length; r += 1) {
        for (const td of cellsByRow[r]) {
          td.classList.add(r === from ? "is-dragging-cell" : "is-drag-shifting");
        }
      }

      const indicator = document.createElement("div");
      indicator.className = "cm-rn-table-drop-indicator is-row";
      tableWrap.appendChild(indicator);

      const updateVisuals = (clientY: number) => {
        const curWrapRect = tableWrap.getBoundingClientRect();
        const pointerInWrapY = clientY - curWrapRect.top;
        const curScrollTop = scrollShell ? scrollShell.scrollTop : 0;
        const deltaY = clientY - startY + (curScrollTop - startScrollTop);
        target = rowBounds.length - 1;
        for (let i = 0; i < rowBounds.length; i += 1) {
          if (pointerInWrapY < rowBounds[i].top + rowBounds[i].height / 2) {
            target = i;
            break;
          }
        }
        for (const td of cellsByRow[from]) {
          td.style.transform = `translateY(${deltaY}px)`;
        }
        for (let r = 0; r < cellsByRow.length; r += 1) {
          if (r === from) continue;
          let shift = 0;
          if (target > from && r > from && r <= target) shift = -draggedHeight;
          else if (target < from && r < from && r >= target) shift = draggedHeight;
          const t = shift ? `translateY(${shift}px)` : "";
          for (const td of cellsByRow[r]) {
            td.style.transform = t;
          }
        }
        const edgeY =
          target > from ? rowBounds[target].bottom : rowBounds[target].top;
        indicator.style.top = `${edgeY}px`;
      };

      updateVisuals(startY);

      let rafId: number | null = null;
      const tickScroll = () => {
        rafId = null;
        if (!scrollShell) return;
        const vv = window.visualViewport;
        const vvTop = vv ? vv.offsetTop : 0;
        const hasRibbon = Boolean(
          document.querySelector('#rn-editor-surface[data-rn-format-ribbon="true"]')
        );
        const vvBottom =
          (vv ? vv.offsetTop + vv.height : window.innerHeight) -
          (hasRibbon ? 48 : 0);
        const shellRect = scrollShell.getBoundingClientRect();
        const topBound = Math.max(shellRect.top, vvTop);
        const bottomBound = Math.min(shellRect.bottom, vvBottom);
        const vy = getScrollEdgeSpeed(lastClientY, topBound, bottomBound);
        if (vy !== 0) {
          const curWrapRect = tableWrap.getBoundingClientRect();
          const maxDown = Math.max(0, curWrapRect.bottom - bottomBound + 12);
          const maxUp = Math.max(0, topBound - curWrapRect.top + 12);
          const stepY = vy > 0 ? Math.min(vy, maxDown) : Math.max(vy, -maxUp);
          if (Math.abs(stepY) >= 0.5) {
            scrollShell.dataset.rnProgrammaticScroll = "1";
            scrollShell.scrollTop = Math.max(0, scrollShell.scrollTop + stepY);
            requestAnimationFrame(() => {
              if (scrollShell) delete scrollShell.dataset.rnProgrammaticScroll;
            });
            updateVisuals(lastClientY);
          }
          rafId = requestAnimationFrame(tickScroll);
        }
      };

      const ensureScrollLoop = () => {
        if (rafId === null) rafId = requestAnimationFrame(tickScroll);
      };

      const cleanup = () => {
        if (rafId !== null) {
          cancelAnimationFrame(rafId);
          rafId = null;
        }
        window.removeEventListener("pointermove", onMove);
        window.removeEventListener("pointerup", onUp);
        window.removeEventListener("pointercancel", onCancel);
        table.classList.remove("is-table-dragging");
        document.body.style.cursor = "";
        for (const rowCells of cellsByRow) {
          for (const td of rowCells) {
            td.classList.remove("is-dragging-cell", "is-drag-shifting");
            td.style.transform = "";
          }
        }
        indicator.remove();
        activeDragCleanup = null;
      };

      const onMove = (move: PointerEvent) => {
        lastClientY = move.clientY;
        updateVisuals(move.clientY);
        ensureScrollLoop();
      };
      const onUp = () => {
        const finalTarget = target;
        cleanup();
        reorderRow(from, finalTarget);
      };
      const onCancel = () => {
        cleanup();
      };

      activeDragCleanup = cleanup;
      window.addEventListener("pointermove", onMove);
      window.addEventListener("pointerup", onUp);
      window.addEventListener("pointercancel", onCancel);
    };

    const getSelectionTsv = (): string => {
      const box = normalizedSelection();
      if (!box) return "";
      const out: string[] = [];
      for (let r = box.r0; r <= box.r1; r += 1) {
        const line: string[] = [];
        for (let c = box.c0; c <= box.c1; c += 1) {
          line.push(model.rows[r]?.[c] ?? "");
        }
        out.push(line.join("\t"));
      }
      return out.join("\n");
    };

    const clearSelectedCells = (userEvent = "delete") => {
      const box = normalizedSelection();
      if (!box) return;
      for (let r = box.r0; r <= box.r1; r += 1) {
        for (let c = box.c0; c <= box.c1; c += 1) {
          if (model.rows[r]) model.rows[r][c] = "";
        }
      }
      dispatchWholeTable(model, {
        selectRange: selectedRange,
        userEvent,
      });
    };

    const applyGridPaste = (
      startRow: number,
      startCol: number,
      grid: string[][]
    ) => {
      const neededRows = startRow + grid.length;
      const neededCols =
        startCol + Math.max(1, ...grid.map((row) => row.length));
      const curCols = columnCount(model);
      if (neededCols > curCols) {
        const extra = neededCols - curCols;
        model.align.push(...Array<string>(extra).fill(""));
        for (const r of model.rows) r.push(...Array<string>(extra).fill(""));
        widths.push(...Array<null>(extra).fill(null));
      }
      const colsAfter = columnCount(model);
      while (model.rows.length < neededRows) {
        model.rows.push(Array<string>(colsAfter).fill(""));
      }
      for (let dr = 0; dr < grid.length; dr += 1) {
        for (let dc = 0; dc < grid[dr].length; dc += 1) {
          model.rows[startRow + dr][startCol + dc] = grid[dr][dc].replace(
            /\n/g,
            " "
          );
        }
      }
      const endRow = startRow + grid.length - 1;
      const endCol =
        startCol + Math.max(1, ...grid.map((row) => row.length)) - 1;
      dispatchWholeTable(model, {
        selectRange:
          endRow === startRow && endCol === startCol
            ? null
            : { startRow, startCol, endRow, endCol },
        focusTarget:
          endRow === startRow && endCol === startCol
            ? { row: startRow, col: startCol, edge: "end" }
            : undefined,
        userEvent: "input.paste",
      });
    };

    const insertPlainTextIntoCell = (
      cell: HTMLElement,
      row: number,
      col: number,
      plainText: string
    ) => {
      const clean = stripCellNewlines(plainText);
      const curText = serializeCell(cell);
      const offsets = getCellSelectionOffsets(cell) ?? {
        anchor: curText.length,
        head: curText.length,
      };
      const start = Math.min(offsets.anchor, offsets.head);
      const end = Math.max(offsets.anchor, offsets.head);
      const nextText = curText.slice(0, start) + clean + curText.slice(end);
      const nextCursor = start + clean.length;
      cell.textContent = nextText;
      setCellSelectionOffsets(cell, nextCursor, nextCursor);
      syncCellEditToCM(cell, row, col, "insertFromPaste");
    };

    const handlePasteText = (
      rawText: string,
      targetInfo: { cell: HTMLElement; row: number; col: number } | null
    ) => {
      if (readOnly || !rawText) return;
      const box = normalizedSelection();
      if (box) {
        const hasGrid = rawText.includes("\t") || NEWLINE_RE.test(rawText);
        NEWLINE_RE.lastIndex = 0;
        if (hasGrid) {
          applyGridPaste(box.r0, box.c0, parseClipboardGrid(rawText));
        } else {
          const clean = stripCellNewlines(rawText);
          for (let r = box.r0; r <= box.r1; r += 1) {
            for (let c = box.c0; c <= box.c1; c += 1) {
              if (model.rows[r]) model.rows[r][c] = clean;
            }
          }
          dispatchWholeTable(model, {
            selectRange: selectedRange,
            userEvent: "input.paste",
          });
        }
        return;
      }
      if (!targetInfo) return;
      if (rawText.includes("\t")) {
        applyGridPaste(
          targetInfo.row,
          targetInfo.col,
          parseClipboardGrid(rawText)
        );
      } else {
        insertPlainTextIntoCell(
          targetInfo.cell,
          targetInfo.row,
          targetInfo.col,
          rawText
        );
      }
    };

    tableWrap.addEventListener("contextmenu", (event) => {
      const el =
        event.target instanceof Element
          ? event.target
          : event.target instanceof Node
            ? event.target.parentElement
            : null;
      const target = el?.closest("td");
      if (!target || !table.contains(target)) return;
      const row = Number(target.getAttribute("data-row") ?? 0);
      const col = Number(target.getAttribute("data-col") ?? 0);
      const activeCell = cellMap.get(`${row}:${col}`) ?? null;
      const savedOffsets = activeCell
        ? getCellSelectionOffsets(activeCell)
        : null;
      const hasCellTextSel =
        savedOffsets !== null && savedOffsets.anchor !== savedOffsets.head;
      const hasSelection = Boolean(selectedRange) || hasCellTextSel;

      const wrapSelection = (before: string, after: string) => {
        if (!activeCell || readOnly) return;
        activeCell.focus({ preventScroll: true });
        if (savedOffsets) {
          setCellSelectionOffsets(
            activeCell,
            savedOffsets.anchor,
            savedOffsets.head
          );
        }
        const curText = serializeCell(activeCell);
        const offsets = getCellSelectionOffsets(activeCell) ?? {
          anchor: curText.length,
          head: curText.length,
        };
        const start = Math.min(offsets.anchor, offsets.head);
        const end = Math.max(offsets.anchor, offsets.head);
        const selected = curText.slice(start, end);
        const nextText =
          curText.slice(0, start) +
          before +
          selected +
          after +
          curText.slice(end);
        activeCell.textContent = nextText;
        const selStart = start + before.length;
        const selEnd = selStart + selected.length;
        setCellSelectionOffsets(activeCell, selStart, selEnd);
        syncCellEditToCM(activeCell, row, col);
      };

      const box = normalizedSelection();
      const isMultiCellSelection = Boolean(
        box && (box.r1 > box.r0 || box.c1 > box.c0)
      );

      const formatCells = (kind: TableFormatKind) => {
        if (readOnly) return;
        const formatText = (val: string): string => {
          if (kind === "clear") {
            return val
              .replace(/\*\*([\s\S]+?)\*\*/g, "$1")
              .replace(/(?<!\*)\*([^*]+?)\*(?!\*)/g, "$1")
              .replace(/~~([\s\S]+?)~~/g, "$1")
              .replace(/==([\s\S]+?)==/g, "$1")
              .replace(/%%([\s\S]+?)%%/g, "$1")
              .replace(/`([^`]+?)`/g, "$1")
              .replace(/\$([^$]+?)\$/g, "$1");
          }
          if (!val) return val;
          switch (kind) {
            case "bold":
              return `**${val}**`;
            case "italic":
              return `*${val}*`;
            case "strikethrough":
              return `~~${val}~~`;
            case "highlight":
              return `==${val}==`;
            case "code":
              return `\`${val}\``;
            case "math":
              return `$${val}$`;
            case "comment":
              return `%%${val}%%`;
          }
        };

        if (box) {
          for (let r = box.r0; r <= box.r1; r += 1) {
            for (let c = box.c0; c <= box.c1; c += 1) {
              if (model.rows[r]) {
                model.rows[r][c] = formatText(model.rows[r][c] ?? "");
              }
            }
          }
          dispatchWholeTable(model, { selectRange: selectedRange });
          return;
        }
        if (kind === "clear") {
          if (activeCell) {
            const cur = serializeCell(activeCell);
            activeCell.textContent = formatText(cur);
            syncCellEditToCM(activeCell, row, col);
          }
          return;
        }
        const pairs: Record<Exclude<TableFormatKind, "clear">, [string, string]> = {
          bold: ["**", "**"],
          italic: ["*", "*"],
          strikethrough: ["~~", "~~"],
          highlight: ["==", "=="],
          code: ["`", "`"],
          math: ["$", "$"],
          comment: ["%%", "%%"],
        };
        const [before, after] = pairs[kind];
        wrapSelection(before, after);
      };

      const alignColumns = (align: "left" | "center" | "right") => {
        if (readOnly) return;
        const count = columnCount(model);
        model.align = padRow(model.align, count);
        const c0 = box ? box.c0 : col;
        const c1 = box ? box.c1 : col;
        for (let c = c0; c <= c1; c += 1) {
          model.align[c] = align;
        }
        dispatchWholeTable(model, { selectRange: selectedRange });
      };

      const clearCells = () => {
        if (readOnly) return;
        if (box) {
          clearSelectedCells();
        } else if (activeCell) {
          activeCell.textContent = "";
          syncCellEditToCM(activeCell, row, col, "deleteContentBackward");
        }
      };

      const deleteCells = () => {
        if (readOnly) return;
        if (!box) {
          clearCells();
          return;
        }
        const count = columnCount(model);
        const selRows = box.r1 - box.r0 + 1;
        const selCols = box.c1 - box.c0 + 1;
        if (box.c0 === 0 && box.c1 === count - 1 && model.rows.length > selRows) {
          model.rows.splice(box.r0, selRows);
          clearRangeSelection();
          dispatchWholeTable(model, {
            focusTarget: {
              row: Math.min(box.r0, model.rows.length - 1),
              col: 0,
              edge: "start",
            },
          });
          return;
        }
        if (box.r0 === 0 && box.r1 === model.rows.length - 1 && count > selCols) {
          for (const r of model.rows) r.splice(box.c0, selCols);
          model.align.splice(box.c0, selCols);
          clearRangeSelection();
          dispatchWholeTable(model, {
            focusTarget: {
              row: 0,
              col: Math.min(box.c0, columnCount(model) - 1),
              edge: "start",
            },
          });
          return;
        }
        clearSelectedCells("delete");
      };

      setPendingTableContextMenu({
        row,
        col,
        rowCount: model.rows.length,
        colCount: columnCount(model),
        hasSelection,
        isMultiCellSelection,
        wrapSelection,
        formatCells,
        alignColumns,
        clearCells,
        deleteCells,
        cut: () => {
          if (selectedRange) {
            const tsv = getSelectionTsv();
            if (tsv) void writeClipboardText(tsv);
            if (!readOnly) clearSelectedCells("delete.cut");
            return;
          }
          if (!activeCell) return;
          const curText = serializeCell(activeCell);
          const offsets = savedOffsets ?? getCellSelectionOffsets(activeCell);
          if (!offsets) return;
          const start = Math.min(offsets.anchor, offsets.head);
          const end = Math.max(offsets.anchor, offsets.head);
          if (start === end) return;
          void writeClipboardText(curText.slice(start, end));
          if (!readOnly) {
            activeCell.textContent =
              curText.slice(0, start) + curText.slice(end);
            setCellSelectionOffsets(activeCell, start, start);
            syncCellEditToCM(activeCell, row, col, "deleteByCut");
          }
        },
        copy: () => {
          if (selectedRange) {
            const tsv = getSelectionTsv();
            if (tsv) void writeClipboardText(tsv);
            return;
          }
          if (!activeCell) return;
          const curText = serializeCell(activeCell);
          const offsets = savedOffsets ?? getCellSelectionOffsets(activeCell);
          if (!offsets) return;
          const start = Math.min(offsets.anchor, offsets.head);
          const end = Math.max(offsets.anchor, offsets.head);
          const slice = start === end ? curText : curText.slice(start, end);
          if (slice) void writeClipboardText(slice);
        },
        paste: () => {
          if (readOnly) return;
          void readClipboardText().then((text) => {
            if (!text) return;
            if (!selectedRange && activeCell) {
              activeCell.focus({ preventScroll: true });
              if (savedOffsets) {
                setCellSelectionOffsets(
                  activeCell,
                  savedOffsets.anchor,
                  savedOffsets.head
                );
              }
            }
            handlePasteText(
              text,
              activeCell ? { cell: activeCell, row, col } : null
            );
          });
        },
        selectAll: () => {
          setRangeSelection({
            startRow: 0,
            startCol: 0,
            endRow: model.rows.length - 1,
            endCol: columnCount(model) - 1,
          });
        },
        addRowAbove: () => addRow(row),
        addRowBelow: () => addRow(row + 1),
        moveRowUp: () => {
          if (row > 0) reorderRow(row, row - 1);
        },
        moveRowDown: () => {
          if (row < model.rows.length - 1) reorderRow(row, row + 1);
        },
        duplicateRow: () => duplicateRow(row, col),
        deleteRow: () => deleteRow(row),
        addColumnLeft: () => addColumn(col),
        addColumnRight: () => addColumn(col + 1),
        moveColumnLeft: () => {
          if (col > 0) reorderColumn(col, col - 1);
        },
        moveColumnRight: () => {
          if (col < columnCount(model) - 1) reorderColumn(col, col + 1);
        },
        duplicateColumn: () => duplicateColumn(col, row),
        deleteColumn: () => deleteColumn(col),
        sortAscending: () => sortByColumn(col, "asc"),
        sortDescending: () => sortByColumn(col, "desc"),
      });
    });

    const cellValue = (row: number, col: number): string =>
      model.rows[row]?.[col] ?? "";

    const vaultPath = this.vaultPath;
    const allowInlineJs = this.allowInlineJs;
    const getVaultEntries = this.getVaultEntries;
    const renderCell = (cell: HTMLElement, row: number, col: number) => {
      for (const old of cell.querySelectorAll<HTMLElement>("[data-rn-exec-kind]")) {
        (old as HTMLElement & { __rnExecCleanup?: () => void }).__rnExecCleanup?.();
        (old as HTMLElement & { __rnExecCleanup?: () => void }).__rnExecCleanup = undefined;
      }
      const text = cellValue(row, col);
      cell.innerHTML = text.trim() ? renderInlineContent(text) : "";
      for (const execEl of cell.querySelectorAll<HTMLElement>("[data-rn-exec-kind]")) {
        const kind = execEl.dataset.rnExecKind === "js" ? "js" : "sql";
        const code = execEl.dataset.rnExecCode ?? "";
        const target =
          (execEl.firstElementChild as HTMLElement | null) ?? execEl;
        const cleanup = mountRiddleExec(
          target,
          kind,
          code,
          {
            vaultPath,
            relPath: this.relPath,
            allowJs: allowInlineJs,
            vaultEntries: getVaultEntries?.() ?? [],
          },
          () => view.requestMeasure()
        );
        (execEl as HTMLElement & { __rnExecCleanup?: () => void }).__rnExecCleanup = cleanup;
      }
      if (!vaultPath) return;
      resolveDomVaultAssets(cell, vaultPath, this.relPath);
      for (const el of cell.querySelectorAll<HTMLElement>("[data-rn-embed-src]")) {
        const src = el.dataset.rnEmbedSrc;
        if (!src) continue;
        const ext = src.split(".").pop()?.toLowerCase() ?? "";
        void (async () => {
          try {
            if (["png", "jpg", "jpeg", "gif", "webp", "svg", "bmp", "avif"].includes(ext)) {
              const dataUrl = await readVaultBinaryDataUrl(vaultPath, src);
              if (!el.isConnected) return;
              const img = document.createElement("img");
              img.src = dataUrl;
              img.alt = src;
              el.replaceChildren(img);
            } else if (["mp4", "webm", "mov"].includes(ext)) {
              const dataUrl = await readVaultBinaryDataUrl(vaultPath, src);
              if (!el.isConnected) return;
              const video = document.createElement("video");
              video.src = dataUrl;
              video.controls = true;
              el.replaceChildren(video);
            } else if (["mp3", "wav", "ogg", "m4a"].includes(ext)) {
              const dataUrl = await readVaultBinaryDataUrl(vaultPath, src);
              if (!el.isConnected) return;
              const audio = document.createElement("audio");
              audio.src = dataUrl;
              audio.controls = true;
              el.replaceChildren(audio);
            }
          } catch {
            // Keep filename fallback if attachment cannot be loaded.
          }
        })();
      }
    };

    const focusCell = (
      row: number,
      col: number,
      edge: "start" | "end" | "top" | "bottom" = "end",
      clientX: number | null = null
    ): boolean => {
      const cell = cellMap.get(`${row}:${col}`);
      if (!cell) return false;
      clearRangeSelection();
      anchorCell = { row, col };
      if (!cell.dataset.rnRaw) {
        cell.dataset.rnRaw = "1";
        const raw = cellValue(row, col);
        if (cell.querySelector("*")) {
          cell.textContent = raw;
        }
      }
      placeCaretAtX(cell, clientX, edge);
      syncCellCaretToCM(cell, row, col);
      return true;
    };

    const stepCell = (row: number, col: number, step: number) => {
      const count = columnCount(model);
      const total = model.rows.length * count;
      const index = row * count + col + step;
      const wrapped = ((index % total) + total) % total;
      focusCell(Math.floor(wrapped / count), wrapped % count, "end");
    };

    const makeCell = (row: number, col: number) => {
      const cell = document.createElement("div");
      cell.className = "cm-rn-table-cell";
      cell.contentEditable = this.readOnly ? "false" : "true";
      cellMap.set(`${row}:${col}`, cell);
      renderCell(cell, row, col);
      return cell;
    };

    const rowColOf = (target: EventTarget | null) => {
      const el =
        target instanceof Element
          ? target
          : target instanceof Node
            ? target.parentElement
            : null;
      const holder = el?.closest("td") ?? null;
      if (!holder || !table.contains(holder)) return null;
      const cell = holder.querySelector<HTMLElement>(".cm-rn-table-cell");
      if (!cell) return null;
      return {
        row: Number(holder.getAttribute("data-row") ?? 0),
        col: Number(holder.getAttribute("data-col") ?? 0),
        cell,
      };
    };

    const exitTableToEditor = (
      direction: "up" | "down" | "left" | "right",
      clientX: number | null
    ) => {
      clearRangeSelection();
      activeCellSpan = null;
      const range = tableRange();
      const doc = view.state.doc;
      if (direction === "up" || direction === "left") {
        if (range.from <= 0) return;
        const prevLine = doc.lineAt(range.from - 1);
        let anchor = direction === "left" ? prevLine.to : prevLine.from;
        if (direction === "up" && clientX !== null) {
          const coords = view.coordsAtPos(prevLine.from);
          if (coords) {
            const pos = view.posAtCoords({
              x: clientX,
              y: coords.top + (coords.bottom - coords.top) / 2,
            });
            if (pos !== null) {
              anchor = Math.max(prevLine.from, Math.min(pos, prevLine.to));
            }
          }
        }
        view.focus();
        view.dispatch({
          selection: { anchor },
          scrollIntoView: true,
        });
        return;
      }

      if (range.to < doc.length) {
        const nextLine = doc.lineAt(range.to + 1);
        let anchor = nextLine.from;
        if (direction === "down" && clientX !== null) {
          const coords = view.coordsAtPos(nextLine.from);
          if (coords) {
            const pos = view.posAtCoords({
              x: clientX,
              y: coords.top + (coords.bottom - coords.top) / 2,
            });
            if (pos !== null) {
              anchor = Math.max(nextLine.from, Math.min(pos, nextLine.to));
            }
          }
        }
        view.focus();
        view.dispatch({
          selection: { anchor },
          scrollIntoView: true,
        });
      } else {
        const insertText = quotePrefix ? `\n${quotePrefix}` : "\n";
        view.focus();
        view.dispatch({
          changes: { from: range.to, to: range.to, insert: insertText },
          selection: { anchor: range.to + insertText.length },
          scrollIntoView: true,
        });
      }
    };

    const cellAtPoint = (
      clientX: number,
      clientY: number
    ): { row: number; col: number } | null => {
      const hit = document.elementFromPoint(clientX, clientY)?.closest("td");
      if (hit && table.contains(hit)) {
        return {
          row: Number(hit.getAttribute("data-row") ?? 0),
          col: Number(hit.getAttribute("data-col") ?? 0),
        };
      }
      const rowEls = [...table.querySelectorAll<HTMLTableRowElement>("tr")];
      if (rowEls.length === 0) return null;
      let bestRow = rowEls.length - 1;
      for (let r = 0; r < rowEls.length; r += 1) {
        const rect = rowEls[r].getBoundingClientRect();
        if (clientY <= rect.bottom) {
          bestRow = r;
          break;
        }
      }
      const firstRowTds = [
        ...rowEls[0].querySelectorAll<HTMLTableCellElement>("td"),
      ];
      if (firstRowTds.length === 0) return null;
      let bestCol = firstRowTds.length - 1;
      for (let c = 0; c < firstRowTds.length; c += 1) {
        const rect = firstRowTds[c].getBoundingClientRect();
        if (clientX <= rect.right) {
          bestCol = c;
          break;
        }
      }
      return { row: bestRow, col: bestCol };
    };

    table.addEventListener("mousedown", (event) => {
      if (event.button === 0 && event.shiftKey) {
        const targetEl = event.target as HTMLElement | null;
        if (targetEl?.closest("td")) event.preventDefault();
      }
    });

    let cellDragCleanup: (() => void) | null = null;
    table.addEventListener("pointerdown", (event) => {
      if (event.button !== 0) return;
      const targetEl = event.target as HTMLElement | null;
      if (
        targetEl?.closest(
          ".cm-rn-table-grip, .cm-rn-table-col-handle, .cm-rn-table-row-handle, .cm-rn-table-add"
        )
      ) {
        return;
      }
      const td = targetEl?.closest("td");
      if (!td || !table.contains(td)) return;
      const row = Number(td.getAttribute("data-row") ?? 0);
      const col = Number(td.getAttribute("data-col") ?? 0);

      if (event.shiftKey) {
        event.preventDefault();
        setRangeSelection({
          startRow: anchorCell.row,
          startCol: anchorCell.col,
          endRow: row,
          endCol: col,
        });
        return;
      }

      const isTouch = event.pointerType === "touch";
      if (!isTouch) {
        clearRangeSelection();
        anchorCell = { row, col };

        // If clicked directly on <td> padding outside the contenteditable div, focus cell at end.
        if (targetEl === td) {
          event.preventDefault();
          focusCell(row, col, "end");
        }
      }

      cellDragCleanup?.();
      let multiCellDragging = false;
      const startRow = row;
      const startCol = col;
      let lastEndRow = startRow;
      let lastEndCol = startCol;
      const startCell = cellMap.get(`${startRow}:${startCol}`) ?? null;
      const startX = event.clientX;
      const startY = event.clientY;
      let touchDragArmed = !isTouch;
      let touchCancelled = false;
      let longPressTimer: ReturnType<typeof setTimeout> | null = null;

      const clearLongPress = () => {
        if (longPressTimer) {
          clearTimeout(longPressTimer);
          longPressTimer = null;
        }
      };

      const onSelectStart = (selEvent: Event) => {
        if (multiCellDragging) selEvent.preventDefault();
      };

      const updateMultiDragAt = (
        clientX: number,
        clientY: number,
        preventEvent?: Event
      ) => {
        const hovered = cellAtPoint(clientX, clientY);
        if (!hovered) return;
        if (!multiCellDragging) {
          if (hovered.row === startRow && hovered.col === startCol) return;
          multiCellDragging = true;
          if (preventEvent?.cancelable) preventEvent.preventDefault();
          tableWrap.classList.add("is-multi-cell-selecting");
          tableWrap.focus({ preventScroll: true });
          window.getSelection()?.removeAllRanges();
          if (startCell && !readOnly) {
            startCell.contentEditable = "false";
          }
          requestAnimationFrame(() => {
            if (multiCellDragging) window.getSelection()?.removeAllRanges();
          });
        } else {
          if (preventEvent?.cancelable) preventEvent.preventDefault();
          if (hovered.row === lastEndRow && hovered.col === lastEndCol) {
            return;
          }
        }
        lastEndRow = hovered.row;
        lastEndCol = hovered.col;
        setRangeSelection({
          startRow,
          startCol,
          endRow: hovered.row,
          endCol: hovered.col,
        });
      };

      const onMove = (move: MouseEvent) => {
        if (isTouch) {
          if (!touchDragArmed) {
            if (Math.hypot(move.clientX - startX, move.clientY - startY) > 8) {
              touchCancelled = true;
              cleanup();
            }
            return;
          }
          return;
        }
        updateMultiDragAt(move.clientX, move.clientY, move);
      };

      const onTouchMove = (touchEv: TouchEvent) => {
        if (!touchDragArmed || touchCancelled) return;
        if (touchEv.touches.length !== 1) return;
        const touch = touchEv.touches[0];
        updateMultiDragAt(touch.clientX, touch.clientY, touchEv);
      };

      const cleanup = () => {
        clearLongPress();
        window.removeEventListener("pointermove", onMove);
        window.removeEventListener("mousemove", onMove);
        window.removeEventListener("touchmove", onTouchMove);
        window.removeEventListener("pointerup", onUp);
        window.removeEventListener("mouseup", onUp);
        window.removeEventListener("touchend", onUp);
        window.removeEventListener("pointercancel", onUp);
        window.removeEventListener("touchcancel", onUp);
        document.removeEventListener("selectstart", onSelectStart, true);
        tableWrap.classList.remove("is-multi-cell-selecting");
        if (startCell) {
          startCell.contentEditable = readOnly ? "false" : "true";
        }
        cellDragCleanup = null;
      };
      const onUp = () => {
        const wasMulti = multiCellDragging;
        const wasTouchScroll = isTouch && touchCancelled;
        cleanup();
        if (wasMulti) {
          window.getSelection()?.removeAllRanges();
          tableWrap.focus({ preventScroll: true });
        } else if (isTouch && !wasTouchScroll) {
          clearRangeSelection();
          anchorCell = { row, col };
          if (targetEl === td) {
            focusCell(row, col, "end");
          }
        }
      };

      cellDragCleanup = cleanup;
      document.addEventListener("selectstart", onSelectStart, true);
      window.addEventListener("pointermove", onMove);
      if (!isTouch) {
        window.addEventListener("mousemove", onMove);
      } else {
        longPressTimer = setTimeout(() => {
          longPressTimer = null;
          if (touchCancelled) return;
          touchDragArmed = true;
          window.addEventListener("touchmove", onTouchMove, { passive: false });
          window.addEventListener("touchend", onUp);
          window.addEventListener("touchcancel", onUp);
        }, 450);
      }
      window.addEventListener("pointerup", onUp);
      window.addEventListener("mouseup", onUp);
      window.addEventListener("pointercancel", onUp);
    });

    table.addEventListener("compositionstart", () => {
      isComposing = true;
    });

    table.addEventListener("compositionend", (event) => {
      isComposing = false;
      const info = rowColOf(event.target);
      if (info && !this.readOnly) syncCellEditToCM(info.cell, info.row, info.col);
    });

    table.addEventListener("beforeinput", (event) => {
      if (this.readOnly) return;
      if (
        event.inputType === "insertParagraph" ||
        event.inputType === "insertLineBreak"
      ) {
        event.preventDefault();
      }
    });

    table.addEventListener("input", (event) => {
      if (this.readOnly) return;
      const input = event as InputEvent;
      if (!input.isComposing) isComposing = false;
      if (isComposing) return;
      const info = rowColOf(event.target);
      if (!info) return;
      syncCellEditToCM(info.cell, info.row, info.col, input.inputType);
      const offsets = getCellSelectionOffsets(info.cell);
      const raw = serializeCell(info.cell);
      if (
        offsets &&
        offsets.anchor === offsets.head &&
        offsets.head > 0 &&
        /\s$/.test(raw.slice(0, offsets.head)) &&
        /(\$\$[\s\S]+?\$\$|\$[^$\n]+?\$|!\[\[[^\]\n]+\]\]|\[\[[^\]\n]+\]\])\s$/.test(
          raw.slice(0, offsets.head)
        )
      ) {
        renderCell(info.cell, info.row, info.col);
        setCellSelectionOffsets(info.cell, offsets.head, offsets.head);
      }
    });

    table.addEventListener("focusin", (event) => {
      const info = rowColOf(event.target);
      if (!info) return;
      if (!info.cell.dataset.rnRaw) {
        const prevOffsets = getCellSelectionOffsets(info.cell);
        info.cell.dataset.rnRaw = "1";
        const raw = cellValue(info.row, info.col);
        if (info.cell.querySelector("*")) {
          info.cell.textContent = raw;
          const targetOffset = Math.min(
            prevOffsets?.head ?? raw.length,
            raw.length
          );
          setCellSelectionOffsets(info.cell, targetOffset, targetOffset);
        }
      }
      anchorCell = { row: info.row, col: info.col };
      const range = tableRange();
      const spans = parseRowSpans(
        view.state.doc.sliceString(range.from, range.to),
        range.from
      );
      const span = spans[info.row]?.[info.col];
      activeCellSpan = span
        ? { row: info.row, col: info.col, from: span.from, to: span.to }
        : null;
      setTableEdit({
        addRow: () => addRow(model.rows.length),
        deleteRow: () => {
          if (model.rows.length > 1) deleteRow(info.row);
        },
        addColumn: () => addColumn(columnCount(model)),
        deleteColumn: () => deleteColumn(info.col),
      });
    });

    table.addEventListener("focusout", (event) => {
      const info = rowColOf(event.target);
      if (!info) return;
      if (event.relatedTarget === table && info.cell.dataset.rnRaw) {
        delete info.cell.dataset.rnRaw;
        return;
      }
      delete info.cell.dataset.rnRaw;
      renderCell(info.cell, info.row, info.col);
      activeCellSpan = null;
      const nextInside =
        event.relatedTarget instanceof Element &&
        (tableWrap.contains(event.relatedTarget) ||
          Boolean(
            event.relatedTarget.closest(".rn-context-menu, .rn-mobile-ctx-pill, .rn-prop-sheet")
          ));
      if (!nextInside) {
        setTableEdit(null);
        clearRangeSelection();
      }
    });

    tableWrap.addEventListener("focusout", (event) => {
      const next = event.relatedTarget;
      if (
        next instanceof Element &&
        (tableWrap.contains(next) ||
          Boolean(next.closest(".rn-context-menu, .rn-mobile-ctx-pill, .rn-prop-sheet")))
      ) {
        return;
      }
      setTableEdit(null);
      clearRangeSelection();
    });

    tableWrap.addEventListener("copy", (event) => {
      if (selectedRange) {
        event.preventDefault();
        event.stopPropagation();
        event.clipboardData?.setData("text/plain", getSelectionTsv());
        return;
      }
      const info = rowColOf(event.target);
      if (!info) return;
      const curText = serializeCell(info.cell);
      const offsets = getCellSelectionOffsets(info.cell);
      if (!offsets) return;
      const start = Math.min(offsets.anchor, offsets.head);
      const end = Math.max(offsets.anchor, offsets.head);
      if (start === end) return;
      event.preventDefault();
      event.stopPropagation();
      event.clipboardData?.setData("text/plain", curText.slice(start, end));
    });

    tableWrap.addEventListener("cut", (event) => {
      if (this.readOnly) return;
      if (selectedRange) {
        event.preventDefault();
        event.stopPropagation();
        event.clipboardData?.setData("text/plain", getSelectionTsv());
        clearSelectedCells("delete.cut");
        return;
      }
      const info = rowColOf(event.target);
      if (!info) return;
      const curText = serializeCell(info.cell);
      const offsets = getCellSelectionOffsets(info.cell);
      if (!offsets) return;
      const start = Math.min(offsets.anchor, offsets.head);
      const end = Math.max(offsets.anchor, offsets.head);
      if (start === end) return;
      event.preventDefault();
      event.stopPropagation();
      event.clipboardData?.setData("text/plain", curText.slice(start, end));
      info.cell.textContent = curText.slice(0, start) + curText.slice(end);
      setCellSelectionOffsets(info.cell, start, start);
      syncCellEditToCM(info.cell, info.row, info.col, "deleteByCut");
    });

    tableWrap.addEventListener(
      "paste",
      (event) => {
        event.preventDefault();
        event.stopPropagation();
        if (readOnly) return;
        const data = event.clipboardData;
        const imageItem = Array.from(data?.items ?? []).find(
          (item) => item.kind === "file" && item.type.startsWith("image/")
        );
        const imageFile =
          imageItem?.getAsFile() ??
          Array.from(data?.files ?? []).find((f) => f.type.startsWith("image/")) ??
          null;
        const info =
          rowColOf(event.target) ?? rowColOf(document.activeElement);
        if (imageFile && onPasteImage && info) {
          void onPasteImage(imageFile).then((snippet) => {
            if (snippet) {
              insertPlainTextIntoCell(info.cell, info.row, info.col, snippet);
            }
          });
          return;
        }
        let plainText = data?.getData("text/plain") ?? "";
        if (!plainText) {
          const html = data?.getData("text/html") ?? "";
          if (html) {
            const tmp = document.createElement("div");
            tmp.innerHTML = html;
            plainText = tmp.textContent ?? "";
          }
        }
        if (!plainText) return;
        handlePasteText(plainText, info);
      },
      true
    );

    let textReturnAnchor: {
      row: number;
      col: number;
      anchorOffset: number;
      headOffset: number;
    } | null = null;

    tableWrap.addEventListener("keydown", (event) => {
      const mod = event.ctrlKey || event.metaKey;
      const keyLower = event.key.toLowerCase();

      if (mod && !event.altKey && (keyLower === "z" || keyLower === "y")) {
        event.preventDefault();
        event.stopPropagation();
        lastSelfSource = null;
        if (keyLower === "y" || event.shiftKey) redo(view);
        else undo(view);
        return;
      }

      if (mod && !event.altKey && keyLower === "a") {
        event.preventDefault();
        event.stopPropagation();
        const info = rowColOf(event.target);
        if (info && !selectedRange) {
          const len = serializeCell(info.cell).length;
          const offsets = getCellSelectionOffsets(info.cell);
          const allCellSelected =
            len === 0 ||
            (offsets !== null &&
              Math.min(offsets.anchor, offsets.head) === 0 &&
              Math.max(offsets.anchor, offsets.head) === len);
          if (!allCellSelected) {
            setCellSelectionOffsets(info.cell, 0, len);
            syncCellCaretToCM(info.cell, info.row, info.col);
            return;
          }
        }
        setRangeSelection({
          startRow: 0,
          startCol: 0,
          endRow: model.rows.length - 1,
          endCol: columnCount(model) - 1,
        });
        return;
      }

      // While the completion popup (e.g. slash commands) is active, let
      // CodeMirror's keymap handle navigation/accept keys instead of
      // treating them as cell movement.
      if (
        completionStatus(view.state) === "active" &&
        (event.key === "ArrowUp" ||
          event.key === "ArrowDown" ||
          event.key === "Enter" ||
          event.key === "Tab" ||
          event.key === "Escape" ||
          event.key === "PageUp" ||
          event.key === "PageDown")
      ) {
        return;
      }

      // Let global app/editor shortcuts (Mod+S, Mod+P, Mod+E, Mod+, etc.) bubble.
      if (mod) return;

      if (selectedRange) {
        event.stopPropagation();
        const count = columnCount(model);
        if (event.key === "Backspace" || event.key === "Delete") {
          event.preventDefault();
          if (!this.readOnly) clearSelectedCells("delete");
          return;
        }
        if (event.key === "Escape") {
          event.preventDefault();
          focusCell(selectedRange.startRow, selectedRange.startCol, "end");
          return;
        }
        if (event.key === "Tab") {
          event.preventDefault();
          stepCell(
            selectedRange.startRow,
            selectedRange.startCol,
            event.shiftKey ? -1 : 1
          );
          return;
        }
        if (
          event.key === "ArrowUp" ||
          event.key === "ArrowDown" ||
          event.key === "ArrowLeft" ||
          event.key === "ArrowRight"
        ) {
          event.preventDefault();
          const dr =
            event.key === "ArrowUp" ? -1 : event.key === "ArrowDown" ? 1 : 0;
          const dc =
            event.key === "ArrowLeft" ? -1 : event.key === "ArrowRight" ? 1 : 0;
          if (event.shiftKey) {
            const nextEndRow = Math.max(
              0,
              Math.min(model.rows.length - 1, selectedRange.endRow + dr)
            );
            const nextEndCol = Math.max(
              0,
              Math.min(count - 1, selectedRange.endCol + dc)
            );
            if (
              textReturnAnchor &&
              nextEndRow === textReturnAnchor.row &&
              nextEndCol === textReturnAnchor.col &&
              selectedRange.startRow === textReturnAnchor.row &&
              selectedRange.startCol === textReturnAnchor.col
            ) {
              const ret = textReturnAnchor;
              textReturnAnchor = null;
              clearRangeSelection();
              const cell = cellMap.get(`${ret.row}:${ret.col}`);
              if (cell) {
                if (!cell.dataset.rnRaw) {
                  cell.dataset.rnRaw = "1";
                  const raw = cellValue(ret.row, ret.col);
                  if (cell.querySelector("*")) cell.textContent = raw;
                }
                cell.focus({ preventScroll: true });
                setCellSelectionOffsets(cell, ret.anchorOffset, ret.headOffset);
                syncCellCaretToCM(cell, ret.row, ret.col);
              }
              return;
            }
            setRangeSelection({
              startRow: selectedRange.startRow,
              startCol: selectedRange.startCol,
              endRow: nextEndRow,
              endCol: nextEndCol,
            });
            return;
          }
          textReturnAnchor = null;
          const nr = selectedRange.startRow + dr;
          const nc = selectedRange.startCol + dc;
          if (nr < 0) {
            exitTableToEditor("up", null);
          } else if (nr >= model.rows.length) {
            exitTableToEditor("down", null);
          } else if (nc < 0) {
            if (nr > 0) focusCell(nr - 1, count - 1, "end");
            else exitTableToEditor("left", null);
          } else if (nc >= count) {
            if (nr < model.rows.length - 1) focusCell(nr + 1, 0, "start");
            else exitTableToEditor("right", null);
          } else {
            focusCell(nr, nc, "end");
          }
          return;
        }
        if (
          !this.readOnly &&
          !event.altKey &&
          event.key.length === 1
        ) {
          const { startRow, startCol } = selectedRange;
          focusCell(startRow, startCol, "end");
          const cell = cellMap.get(`${startRow}:${startCol}`);
          if (cell) {
            setCellSelectionOffsets(cell, 0, serializeCell(cell).length);
          }
        }
        return;
      }

      const info = rowColOf(event.target);
      if (!info) return;
      event.stopPropagation();

      if (event.key === "Tab") {
        event.preventDefault();
        stepCell(info.row, info.col, event.shiftKey ? -1 : 1);
      } else if (event.key === "Enter") {
        event.preventDefault();
        if (!focusCell(info.row + 1, info.col, "end")) {
          exitTableToEditor("down", null);
        }
      } else if (event.key === "Escape") {
        event.preventDefault();
        renderCell(info.cell, info.row, info.col);
        (event.target as HTMLElement).blur();
        view.focus();
      } else if (
        event.shiftKey &&
        (event.key === "ArrowUp" ||
          event.key === "ArrowDown" ||
          event.key === "ArrowLeft" ||
          event.key === "ArrowRight")
      ) {
        const offsets = getCellSelectionOffsets(info.cell);
        const len = serializeCell(info.cell).length;
        const count = columnCount(model);
        let dr = 0;
        let dc = 0;
        let atEdge = false;
        if (event.key === "ArrowUp") {
          dr = -1;
          atEdge = isCaretOnEdgeLine(info.cell, "first");
        } else if (event.key === "ArrowDown") {
          dr = 1;
          atEdge = isCaretOnEdgeLine(info.cell, "last");
        } else if (event.key === "ArrowLeft") {
          dc = -1;
          atEdge = Boolean(offsets && offsets.head === 0);
        } else if (event.key === "ArrowRight") {
          dc = 1;
          atEdge = Boolean(offsets && offsets.head === len);
        }
        const nextRow = info.row + dr;
        const nextCol = info.col + dc;
        if (
          atEdge &&
          nextRow >= 0 &&
          nextRow < model.rows.length &&
          nextCol >= 0 &&
          nextCol < count
        ) {
          event.preventDefault();
          textReturnAnchor = {
            row: info.row,
            col: info.col,
            anchorOffset: offsets?.anchor ?? 0,
            headOffset: offsets?.head ?? 0,
          };
          window.getSelection()?.removeAllRanges();
          setRangeSelection({
            startRow: info.row,
            startCol: info.col,
            endRow: nextRow,
            endCol: nextCol,
          });
        }
      } else if (event.key === "ArrowUp" && !event.shiftKey) {
        if (isCaretOnEdgeLine(info.cell, "first")) {
          event.preventDefault();
          const sel = window.getSelection();
          const caretRect =
            sel && sel.rangeCount > 0
              ? sel.getRangeAt(0).getBoundingClientRect()
              : null;
          const x =
            caretRect && caretRect.left > 0
              ? caretRect.left
              : info.cell.getBoundingClientRect().left;
          if (info.row > 0) {
            focusCell(info.row - 1, info.col, "bottom", x);
          } else {
            exitTableToEditor("up", x);
          }
        }
      } else if (event.key === "ArrowDown" && !event.shiftKey) {
        if (isCaretOnEdgeLine(info.cell, "last")) {
          event.preventDefault();
          const sel = window.getSelection();
          const caretRect =
            sel && sel.rangeCount > 0
              ? sel.getRangeAt(0).getBoundingClientRect()
              : null;
          const x =
            caretRect && caretRect.left > 0
              ? caretRect.left
              : info.cell.getBoundingClientRect().left;
          if (info.row < model.rows.length - 1) {
            focusCell(info.row + 1, info.col, "top", x);
          } else {
            exitTableToEditor("down", x);
          }
        }
      } else if (event.key === "ArrowLeft" && !event.shiftKey) {
        const offsets = getCellSelectionOffsets(info.cell);
        if (offsets && offsets.anchor === 0 && offsets.head === 0) {
          event.preventDefault();
          if (info.col > 0) {
            focusCell(info.row, info.col - 1, "end");
          } else if (info.row > 0) {
            focusCell(info.row - 1, columnCount(model) - 1, "end");
          } else {
            exitTableToEditor("left", null);
          }
        }
      } else if (event.key === "ArrowRight" && !event.shiftKey) {
        const offsets = getCellSelectionOffsets(info.cell);
        const len = serializeCell(info.cell).length;
        if (offsets && offsets.anchor === len && offsets.head === len) {
          event.preventDefault();
          if (info.col < columnCount(model) - 1) {
            focusCell(info.row, info.col + 1, "start");
          } else if (info.row < model.rows.length - 1) {
            focusCell(info.row + 1, 0, "start");
          } else {
            exitTableToEditor("right", null);
          }
        }
      }
    });

    table.addEventListener("click", (event) => {
      const targetEl = event.target as HTMLElement | null;
      if (readOnly && targetEl instanceof HTMLImageElement) {
        event.preventDefault();
        event.stopPropagation();
        openImageLightbox(targetEl.src, targetEl.alt);
        return;
      }
      if (readOnly) return;
      const math = targetEl?.closest("[data-rn-math]");
      if (!math) return;
      const raw = math.getAttribute("data-rn-math") ?? "";
      const cell = math.closest<HTMLElement>(".cm-rn-table-cell");
      if (!cell) return;
      cell.dataset.rnRaw = "true";
      const text = document.createTextNode(raw);
      math.replaceWith(text);
      cell.focus({ preventScroll: true });
      const range = document.createRange();
      range.setStart(text, Math.min(raw.length, 1));
      range.collapse(true);
      const selection = window.getSelection();
      selection?.removeAllRanges();
      selection?.addRange(range);
      const info = rowColOf(cell);
      if (info) syncCellCaretToCM(cell, info.row, info.col);
    });

    function render() {
      const count = columnCount(model);
      cellMap.clear();
      tdMap.clear();
      tableWrap
        .querySelectorAll(".cm-rn-table-add")
        .forEach((element) => element.remove());
      table.replaceChildren();

      const hasWidths = widths.some((width) => width !== null);
      if (hasWidths) {
        const colgroup = document.createElement("colgroup");
        for (let index = 0; index < count; index += 1) {
          const col = document.createElement("col");
          if (widths[index]) col.style.width = `${widths[index]}px`;
          colgroup.appendChild(col);
        }
        table.appendChild(colgroup);
      }

      const tbody = document.createElement("tbody");
      model.align = padRow(model.align, count);
      model.rows.forEach((row, rowIndex) => {
        const tr = document.createElement("tr");
        tr.dataset.row = String(rowIndex);
        if (rowIndex === 0) tr.className = "cm-rn-table-first-row";

        for (let index = 0; index < count; index += 1) {
          const td = document.createElement("td");
          td.dataset.row = String(rowIndex);
          td.dataset.col = String(index);
          td.style.textAlign = model.align[index] || "left";
          td.appendChild(makeCell(rowIndex, index));
          tdMap.set(`${rowIndex}:${index}`, td);

          if (!readOnly && rowIndex === 0) {
            const grip = document.createElement("span");
            grip.className = "cm-rn-table-grip";
            grip.setAttribute("aria-hidden", "true");
            grip.setAttribute("contenteditable", "false");
            grip.addEventListener("pointerdown", (event) => {
              event.preventDefault();
              event.stopPropagation();
              const startX = event.clientX;
              const startWidth =
                widths[index] ?? td.getBoundingClientRect().width;
              const minColWidth =
                parseFloat(getComputedStyle(td).fontSize || "13") * 4;
              const onMove = (move: PointerEvent) => {
                widths[index] = Math.max(
                  minColWidth,
                  startWidth + move.clientX - startX
                );
                const cols = table.querySelectorAll("col");
                if (!cols.length) {
                  render();
    requestAnimationFrame(() => {
      if (wrap.isConnected) renderRemoteCarets();
    });
                  return;
                }
                if (cols[index]) {
                  (cols[index] as HTMLElement).style.width =
                    `${widths[index]}px`;
                }
              };
              const onUp = () => {
                window.removeEventListener("pointermove", onMove);
                window.removeEventListener("pointerup", onUp);
              };
              window.addEventListener("pointermove", onMove);
              window.addEventListener("pointerup", onUp);
            });
            td.appendChild(grip);

            const colHandle = document.createElement("span");
            colHandle.className = "cm-rn-table-col-handle";
            colHandle.setAttribute("aria-hidden", "true");
            colHandle.setAttribute("contenteditable", "false");
            colHandle.textContent = "⠿";
            colHandle.addEventListener("pointerdown", (event) =>
              startColumnDrag(event, index)
            );
            td.appendChild(colHandle);
          }

          if (!readOnly && index === 0) {
            const rowHandle = document.createElement("span");
            rowHandle.className = "cm-rn-table-row-handle";
            rowHandle.setAttribute("aria-hidden", "true");
            rowHandle.setAttribute("contenteditable", "false");
            rowHandle.textContent = "⠿";
            rowHandle.addEventListener("pointerdown", (event) =>
              startRowDrag(event, rowIndex)
            );
            td.appendChild(rowHandle);
          }
          tr.appendChild(td);
        }
        tbody.appendChild(tr);
      });
      table.appendChild(tbody);

      if (!readOnly) {
        const addColumnButton = document.createElement("button");
        addColumnButton.type = "button";
        addColumnButton.className = "cm-rn-table-add cm-rn-table-add-col";
        addColumnButton.title = "Add column";
        addColumnButton.setAttribute("aria-label", "Add column");
        addColumnButton.textContent = "+";
        addColumnButton.addEventListener("mousedown", (event) =>
          event.preventDefault()
        );
        addColumnButton.addEventListener("click", (event) => {
          event.preventDefault();
          event.stopPropagation();
          addColumn(columnCount(model));
        });
        tableWrap.appendChild(addColumnButton);

        const addRowButton = document.createElement("button");
        addRowButton.type = "button";
        addRowButton.className = "cm-rn-table-add cm-rn-table-add-row";
        addRowButton.title = "Add row";
        addRowButton.setAttribute("aria-label", "Add row");
        addRowButton.textContent = "+";
        addRowButton.addEventListener("mousedown", (event) =>
          event.preventDefault()
        );
        addRowButton.addEventListener("click", (event) => {
          event.preventDefault();
          event.stopPropagation();
          addRow(model.rows.length);
        });
        tableWrap.appendChild(addRowButton);
      }
      applyRangeClasses();
      if (selectedRange) {
        requestAnimationFrame(() => {
          if (wrap.isConnected && selectedRange) applyRangeClasses();
        });
      }
    }

    const restoreSelectionFromCM = () => {
      const sel = view.state.selection.main;
      const range = tableRange();
      if (sel.head < range.from || sel.head > range.to) {
        selectedRange = null;
        applyRangeClasses();
        view.focus();
        return;
      }
      const spans = parseRowSpans(currentSource, range.from);
      const findCell = (pos: number) => {
        for (let r = 0; r < spans.length; r += 1) {
          for (let c = 0; c < spans[r].length; c += 1) {
            const s = spans[r][c];
            if (pos >= s.rawFrom && pos <= s.rawTo) {
              return { row: r, col: c, span: s };
            }
          }
        }
        return null;
      };
      const aHit = findCell(sel.anchor);
      const hHit = findCell(sel.head);
      if (
        aHit &&
        hHit &&
        (aHit.row !== hHit.row || aHit.col !== hHit.col)
      ) {
        selectedRange = {
          startRow: aHit.row,
          startCol: aHit.col,
          endRow: hHit.row,
          endCol: hHit.col,
        };
        applyRangeClasses();
        tableWrap.focus({ preventScroll: true });
        return;
      }
      const hit = hHit ?? aHit;
      if (hit) {
        selectedRange = null;
        applyRangeClasses();
        const cell = cellMap.get(`${hit.row}:${hit.col}`);
        if (!cell) return;
        const aDom = aHit
          ? mdOffsetToDomOffset(
              aHit.span.mdText,
              Math.max(0, sel.anchor - aHit.span.from)
            )
          : 0;
        const hDom = mdOffsetToDomOffset(
          hit.span.mdText,
          Math.max(0, sel.head - hit.span.from)
        );
        cell.focus({ preventScroll: true });
        setCellSelectionOffsets(cell, aDom, hDom);
        activeCellSpan = {
          row: hit.row,
          col: hit.col,
          from: hit.span.from,
          to: hit.span.to,
        };
      }
    };

    const applyExternalSelection = (ext: string) => {
      if (!ext) {
        clearRangeSelection();
        return;
      }
      const lastRow = model.rows.length - 1;
      const lastCol = columnCount(model) - 1;
      if (ext === "all") {
        selectedRange = {
          startRow: 0,
          startCol: 0,
          endRow: lastRow,
          endCol: lastCol,
        };
        applyRangeClasses();
        return;
      }
      const [fromStr, toStr] = ext.split(":");
      const extFrom = Number(fromStr);
      const extTo = Number(toStr);
      const spans = parseRowSpans(currentSource, currentFrom);
      let first: { row: number; col: number } | null = null;
      let last: { row: number; col: number } | null = null;
      for (let r = 0; r < spans.length; r += 1) {
        for (let c = 0; c < spans[r].length; c += 1) {
          const s = spans[r][c];
          if (extFrom <= s.rawTo && extTo >= s.rawFrom) {
            if (!first) first = { row: r, col: c };
            last = { row: r, col: c };
          }
        }
      }
      if (first && last) {
        selectedRange = {
          startRow: first.row,
          startCol: first.col,
          endRow: last.row,
          endCol: last.col,
        };
      } else {
        selectedRange = {
          startRow: 0,
          startCol: 0,
          endRow: lastRow,
          endCol: lastCol,
        };
      }
      applyRangeClasses();
    };

    const renderRemoteCarets = () => {
      remoteCaretLayer.replaceChildren();
      const carets = view.state.field(remoteDocCaretsField, false) ?? [];
      if (carets.length === 0) return;
      const range = tableRange();
      const matching = carets.filter(
        (c) =>
          (c.head >= range.from && c.head <= range.to) ||
          (c.anchor >= range.from && c.anchor <= range.to)
      );
      if (matching.length === 0) return;
      const spans = parseRowSpans(currentSource, range.from);
      const wrapRect = tableWrap.getBoundingClientRect();
      if (wrapRect.width === 0 && wrapRect.height === 0) return;

      const locateDocPos = (
        pos: number
      ): { row: number; col: number; offset: number; cell: HTMLElement } | null => {
        for (let r = 0; r < spans.length; r += 1) {
          for (let c = 0; c < spans[r].length; c += 1) {
            const sp = spans[r][c];
            if (pos >= sp.rawFrom && pos <= sp.rawTo) {
              const cell = cellMap.get(`${r}:${c}`);
              if (!cell) return null;
              const rawOffset = Math.max(0, Math.min(sp.mdText.length, pos - sp.from));
              const plainOffset = sp.mdText.slice(0, rawOffset).replace(/\\\|/g, "|").length;
              return { row: r, col: c, offset: plainOffset, cell };
            }
          }
        }
        return null;
      };

      for (const caret of matching) {
        const headLoc = locateDocPos(caret.head);
        if (!headLoc) continue;

        if (caret.anchor !== caret.head) {
          const anchorLoc = locateDocPos(caret.anchor);
          if (
            anchorLoc &&
            anchorLoc.row === headLoc.row &&
            anchorLoc.col === headLoc.col
          ) {
            try {
              const startPt = cellOffsetToDomPoint(
                headLoc.cell,
                Math.min(anchorLoc.offset, headLoc.offset)
              );
              const endPt = cellOffsetToDomPoint(
                headLoc.cell,
                Math.max(anchorLoc.offset, headLoc.offset)
              );
              const selRange = document.createRange();
              selRange.setStart(startPt.node, startPt.offset);
              selRange.setEnd(endPt.node, endPt.offset);
              for (const rect of selRange.getClientRects()) {
                if (rect.width <= 0 || rect.height <= 0) continue;
                const selBox = document.createElement("div");
                selBox.className = "cm-rn-table-remote-sel";
                selBox.style.left = `${rect.left - wrapRect.left + tableWrap.scrollLeft}px`;
                selBox.style.top = `${rect.top - wrapRect.top + tableWrap.scrollTop}px`;
                selBox.style.width = `${rect.width}px`;
                selBox.style.height = `${rect.height}px`;
                selBox.style.backgroundColor = caret.colorLight || `${caret.color}33`;
                remoteCaretLayer.appendChild(selBox);
              }
            } catch {
              // ignore invalid DOM range
            }
          }
        }

        let left = 0;
        let top = 0;
        let height = 18;
        let positioned = false;
        try {
          const pt = cellOffsetToDomPoint(headLoc.cell, headLoc.offset);
          const r = document.createRange();
          r.setStart(pt.node, pt.offset);
          r.collapse(true);
          const rect = r.getBoundingClientRect();
          if (rect.height > 0 && (rect.left > 0 || rect.top > 0)) {
            left = rect.left - wrapRect.left + tableWrap.scrollLeft;
            top = rect.top - wrapRect.top + tableWrap.scrollTop;
            height = Math.max(14, rect.height);
            positioned = true;
          }
        } catch {
          // fallback below
        }
        if (!positioned) {
          const cellRect = headLoc.cell.getBoundingClientRect();
          left = cellRect.left - wrapRect.left + tableWrap.scrollLeft + 8;
          top = cellRect.top - wrapRect.top + tableWrap.scrollTop + 6;
          height = Math.max(14, cellRect.height - 12);
        }

        const caretEl = document.createElement("div");
        caretEl.className = "cm-rn-table-remote-caret";
        caretEl.style.left = `${left}px`;
        caretEl.style.top = `${top}px`;
        caretEl.style.height = `${height}px`;
        caretEl.style.borderLeftColor = caret.color;

        if (caret.name) {
          const label = document.createElement("div");
          label.className = "cm-rn-table-remote-label";
          label.textContent = caret.name;
          label.style.backgroundColor = caret.color;
          caretEl.appendChild(label);
        }
        remoteCaretLayer.appendChild(caretEl);
      }
    };

    controllers.set(wrap, {
      syncFromWidget(next: TableWidget) {
        currentFrom = next.from;
        wrap.dataset.rnTableFrom = String(currentFrom);
        wrap.classList.toggle("is-in-callout", next.inCallout);
        wrap.classList.toggle(
          "is-quoted",
          !next.inCallout && Boolean(next.quotePrefix)
        );
        if (next.inCallout && next.calloutKind) {
          wrap.setAttribute("data-rn-callout", next.calloutKind);
        } else {
          wrap.removeAttribute("data-rn-callout");
        }
        const sourceChanged = next.source !== currentSource;
        const extChanged = next.externalSelect !== currentExternalSelect;
        currentExternalSelect = next.externalSelect;

        if (!sourceChanged) {
          if (extChanged && !wrap.contains(document.activeElement)) {
            applyExternalSelection(currentExternalSelect);
          }
          return;
        }

        currentSource = next.source;
        if (lastSelfSource !== null && next.source === lastSelfSource) {
          lastSelfSource = null;
          return;
        }
        lastSelfSource = null;

        const wasFocused = wrap.contains(document.activeElement);
        model = parseTable(currentSource);
        activeCellSpan = null;
        render();
    requestAnimationFrame(() => {
      if (wrap.isConnected) renderRemoteCarets();
    });
        if (wasFocused) {
          restoreSelectionFromCM();
        } else {
          applyExternalSelection(currentExternalSelect);
        }
      },
      enterFromOutside(direction, clientX) {
        if (readOnly) return false;
        const count = columnCount(model);
        const lastRow = model.rows.length - 1;
        if (direction === "right") {
          return focusCell(0, 0, "start");
        }
        if (direction === "left") {
          return focusCell(lastRow, count - 1, "end");
        }
        const targetRow = direction === "down" ? 0 : lastRow;
        let targetCol = direction === "down" ? 0 : count - 1;
        if (clientX !== null) {
          let bestDist = Infinity;
          for (let c = 0; c < count; c += 1) {
            const td = tdMap.get(`${targetRow}:${c}`);
            if (!td) continue;
            const rect = td.getBoundingClientRect();
            const dist =
              clientX >= rect.left && clientX <= rect.right
                ? 0
                : Math.min(
                    Math.abs(clientX - rect.left),
                    Math.abs(clientX - rect.right)
                  );
            if (dist < bestDist) {
              bestDist = dist;
              targetCol = c;
            }
          }
        }
        return focusCell(
          targetRow,
          targetCol,
          direction === "down" ? "top" : "bottom",
          clientX
        );
      },
      renderRemoteCarets,
      destroy() {
        for (const el of wrap.querySelectorAll<HTMLElement>("[data-rn-exec-kind]")) {
          (el as HTMLElement & { __rnExecCleanup?: () => void }).__rnExecCleanup?.();
        }
        document.removeEventListener("selectionchange", onSelectionChange);
        activeDragCleanup?.();
        cellDragCleanup?.();
        controllers.delete(wrap);
      },
    });

    render();
    requestAnimationFrame(() => {
      if (wrap.isConnected) renderRemoteCarets();
    });
    if (currentExternalSelect) {
      applyExternalSelection(currentExternalSelect);
    } else if (!readOnly && view.hasFocus) {
      const sel = view.state.selection.main;
      const rangeEnd = currentFrom + currentSource.length;
      if (sel.from >= currentFrom && sel.to <= rangeEnd) {
        requestAnimationFrame(() => {
          if (
            wrap.isConnected &&
            !wrap.contains(document.activeElement) &&
            view.hasFocus
          ) {
            restoreSelectionFromCM();
          }
        });
      }
    }
    return wrap;
  }

  ignoreEvent(): boolean {
    return true;
  }
}
