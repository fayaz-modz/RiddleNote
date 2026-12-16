import {
  Prec,
  RangeSetBuilder,
  StateEffect,
  StateField,
  type Extension,
} from "@codemirror/state";
import {
  Decoration,
  EditorView,
  ViewPlugin,
  WidgetType,
  keymap,
  type DecorationSet,
} from "@codemirror/view";
import katex from "katex";
import {
  attachCodeCopyButtons,
  buildSandboxedHtmlSrcdoc,
  createCodeCopyButton,
  findInlineHtmlSpans,
  installIframeHeightListener,
  nextIframeId,
  registerIframeContext,
  resolveDomVaultAssets,
  resolveHtmlStringAssets,
  sanitizeHtmlForNoJs,
  scanHtmlBlock,
} from "$lib/markdown/htmlUtils";
import {
  CALLOUT_FOLD_SVG,
  calloutIconSvg,
  defaultCalloutTitle,
  resolveCalloutSpec,
} from "$lib/markdown/calloutTypes";
import { classifyEmbed, embedPathKey, hydrateEmbeds } from "$lib/markdown/embeds";
import { frontmatterBlock } from "$lib/markdown/frontmatter";
import { renderMermaidInto } from "$lib/markdown/mermaidUtils";
import {
  findInlineMathMatches,
  parseImageSizeAlias,
  parseObsidianOpenUri,
  renderCustomComponentBlock,
  renderInlineMarkdownToHtml,
  renderMarkdownToHtml,
} from "$lib/markdown/renderer";
import { getTaskStatus, type TaskStatus } from "$lib/markdown/taskStatus";
import type { VaultEntry } from "$lib/types";
import {
  buildVaultTables,
  createRiddleHost,
  queryResultTable,
  renderRiddleViewInto,
  riddleSrcdoc,
} from "$lib/markdown/riddle";
import { formatDbValue, vaultQuery } from "$lib/api/database";
import { getActiveVaultIndex, subscribeVaultContentChanges } from "$lib/markdown/vaultIndex.svelte";
import { focusTableFromOutside, TableWidget } from "./tableWidget";

export interface PreviewFootnoteItem {
  id: string;
  num: number;
  rawMarkdown: string;
  refPos: number;
}

export interface LivePreviewCallbacks {
  getVaultPath: () => string;
  getRelPath?: () => string;
  getVaultEntries?: () => VaultEntry[];
  isPreview: () => boolean;
  getAllowInlineJs?: () => boolean;
  onOpenWikilink: (target: string) => void;
  onToggleReadOnlyCheckbox: (bracketFrom: number, nextChar: string) => void;
  onPasteImage?: (file: File) => Promise<string | null>;
  onJumpToFootnote?: (id: string) => void;
  onFootnotesChange?: (footnotes: PreviewFootnoteItem[]) => void;
}

export const refreshPreviewEffect = StateEffect.define<null>();
export const highlightFootnoteLineEffect = StateEffect.define<{
  pos: number;
  key: number;
} | null>();

/** Order shown in the right-click status picker. */
const STATUS_PICKER_ORDER = [
  " ",
  "x",
  "/",
  "-",
  ">",
  "<",
  "?",
  "!",
  "*",
  "i",
  "l",
  "b",
  "u",
  "d",
  '"',
  "n",
  "p",
  "c",
];

let activeStatusPicker: HTMLElement | null = null;
let activeStatusPickerCleanup: (() => void) | null = null;

function closeStatusPicker() {
  activeStatusPicker?.remove();
  activeStatusPicker = null;
  activeStatusPickerCleanup?.();
  activeStatusPickerCleanup = null;
}

function statusOptionMarkup(status: TaskStatus): string {
  if (status.marker === "*") {
    return '<span class="cm-rn-status-glyph" aria-hidden="true">★</span>';
  }
  if (!status.icon) return "";
  return `<svg class="cm-rn-status-icon" viewBox="0 0 256 256" aria-hidden="true"><path fill="currentColor" d="${status.icon}"/></svg>`;
}

function openStatusPicker(opts: {
  x: number;
  y: number;
  current: string;
  mobile?: boolean;
  onPick: (marker: string) => void;
}) {
  closeStatusPicker();

  const useSheet =
    opts.mobile ??
    (typeof window !== "undefined" && window.innerWidth <= 768);

  if (useSheet) {
    const backdrop = document.createElement("div");
    backdrop.className = "rn-prop-sheet-backdrop cm-rn-status-backdrop";
    backdrop.setAttribute("role", "presentation");

    const sheet = document.createElement("div");
    sheet.className = "rn-prop-sheet cm-rn-status-sheet";
    sheet.setAttribute("role", "dialog");
    sheet.setAttribute("aria-label", "Task status");
    sheet.tabIndex = -1;

    const handle = document.createElement("div");
    handle.className = "rn-prop-sheet-handle";
    sheet.appendChild(handle);

    const header = document.createElement("div");
    header.className = "rn-prop-sheet-header";
    const title = document.createElement("span");
    title.className = "rn-prop-sheet-title";
    title.textContent = "Task status";
    header.appendChild(title);
    sheet.appendChild(header);

    const grid = document.createElement("div");
    grid.className = "cm-rn-status-sheet-grid";
    grid.setAttribute("role", "menu");

    for (const marker of STATUS_PICKER_ORDER) {
      const status = getTaskStatus(marker);
      if (!status) continue;
      const option = document.createElement("button");
      option.type = "button";
      option.className = "cm-rn-status-sheet-item";
      option.setAttribute("role", "menuitem");
      if (status.marker === opts.current.toLowerCase()) {
        option.classList.add("is-active");
      }
      const iconWrap = document.createElement("span");
      iconWrap.className = "cm-rn-status-sheet-icon";
      iconWrap.dataset.rnStatus = status.marker;
      iconWrap.innerHTML = statusOptionMarkup(status);
      const labelSpan = document.createElement("span");
      labelSpan.className = "cm-rn-status-sheet-label";
      labelSpan.textContent = status.label;
      option.append(iconWrap, labelSpan);
      option.addEventListener("click", (e) => {
        e.preventDefault();
        e.stopPropagation();
        closeStatusPicker();
        opts.onPick(status.marker);
      });
      grid.appendChild(option);
    }

    sheet.appendChild(grid);
    backdrop.appendChild(sheet);
    document.body.appendChild(backdrop);

    window.getSelection()?.removeAllRanges();

    backdrop.addEventListener("contextmenu", (e) => {
      e.preventDefault();
    });

    backdrop.addEventListener("click", (e) => {
      if (e.target === backdrop) closeStatusPicker();
    });

    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") closeStatusPicker();
    };
    document.addEventListener("keydown", onKeyDown, true);
    window.addEventListener("blur", closeStatusPicker);

    activeStatusPicker = backdrop;
    activeStatusPickerCleanup = () => {
      document.removeEventListener("keydown", onKeyDown, true);
      window.removeEventListener("blur", closeStatusPicker);
    };
    return;
  }

  const menu = document.createElement("div");
  menu.className = "cm-rn-status-picker";
  menu.setAttribute("role", "menu");

  for (const marker of STATUS_PICKER_ORDER) {
    const status = getTaskStatus(marker);
    if (!status) continue;
    const option = document.createElement("button");
    option.type = "button";
    option.className = "cm-rn-status-option";
    option.dataset.rnStatus = status.marker;
    option.title = status.label;
    option.setAttribute("aria-label", status.label);
    option.setAttribute("role", "menuitem");
    if (status.marker === opts.current.toLowerCase()) option.classList.add("is-active");
    option.innerHTML = statusOptionMarkup(status);
    option.addEventListener("mousedown", (e) => {
      e.preventDefault();
      e.stopPropagation();
    });
    option.addEventListener("click", (e) => {
      e.preventDefault();
      e.stopPropagation();
      closeStatusPicker();
      opts.onPick(status.marker);
    });
    menu.appendChild(option);
  }

  document.body.appendChild(menu);

  const pad = 8;
  const rect = menu.getBoundingClientRect();
  menu.style.left = `${Math.max(pad, Math.min(opts.x, window.innerWidth - rect.width - pad))}px`;
  menu.style.top = `${Math.max(pad, Math.min(opts.y, window.innerHeight - rect.height - pad))}px`;

  activeStatusPicker = menu;

  const onPointerDown = (e: MouseEvent) => {
    if (!menu.contains(e.target as Node)) closeStatusPicker();
  };
  const onKeyDown = (e: KeyboardEvent) => {
    if (e.key === "Escape") closeStatusPicker();
  };
  document.addEventListener("mousedown", onPointerDown, true);
  document.addEventListener("keydown", onKeyDown, true);
  window.addEventListener("blur", closeStatusPicker);

  activeStatusPickerCleanup = () => {
    document.removeEventListener("mousedown", onPointerDown, true);
    document.removeEventListener("keydown", onKeyDown, true);
    window.removeEventListener("blur", closeStatusPicker);
  };
}

function changeTaskMarker(
  view: EditorView,
  bracketFrom: number,
  marker: string,
  callbacks: LivePreviewCallbacks
) {
  if (view.state.readOnly) {
    callbacks.onToggleReadOnlyCheckbox(bracketFrom, marker);
  } else {
    view.dispatch({
      changes: { from: bracketFrom + 1, to: bracketFrom + 2, insert: marker },
    });
  }
}

function attachStatusPicker(
  el: HTMLElement,
  view: EditorView,
  bracketFrom: number,
  current: string,
  callbacks: LivePreviewCallbacks
) {
  el.addEventListener("contextmenu", (e) => {
    e.preventDefault();
    e.stopPropagation();
    openStatusPicker({
      x: e.clientX,
      y: e.clientY,
      current,
      onPick: (marker) => changeTaskMarker(view, bracketFrom, marker, callbacks),
    });
  });

  let timer: ReturnType<typeof setTimeout> | null = null;
  let startX = 0;
  let startY = 0;

  const clearTimer = () => {
    if (timer) {
      clearTimeout(timer);
      timer = null;
    }
  };

  el.addEventListener(
    "touchstart",
    (e) => {
      if (e.touches.length !== 1) {
        clearTimer();
        return;
      }
      const touch = e.touches[0];
      startX = touch.clientX;
      startY = touch.clientY;
      delete el.dataset.rnLongPress;
      clearTimer();
      timer = setTimeout(() => {
        timer = null;
        el.dataset.rnLongPress = "1";
        window.getSelection()?.removeAllRanges();
        openStatusPicker({
          x: startX,
          y: startY,
          current,
          mobile: true,
          onPick: (marker) => changeTaskMarker(view, bracketFrom, marker, callbacks),
        });
      }, 450);
    },
    { passive: true }
  );

  el.addEventListener(
    "touchmove",
    (e) => {
      if (!timer || e.touches.length !== 1) return;
      const touch = e.touches[0];
      if (Math.hypot(touch.clientX - startX, touch.clientY - startY) > 8) {
        clearTimer();
      }
    },
    { passive: true }
  );

  el.addEventListener("touchend", (e) => {
    clearTimer();
    if (el.dataset.rnLongPress === "1") {
      e.preventDefault();
      e.stopPropagation();
      setTimeout(() => {
        delete el.dataset.rnLongPress;
      }, 300);
    }
  });

  el.addEventListener("touchcancel", () => {
    clearTimer();
    delete el.dataset.rnLongPress;
  });
}

type MathRenderMode = "block" | "inline-block" | "inline";

class MathWidget extends WidgetType {
  constructor(
    readonly tex: string,
    readonly sourcePos: number,
    readonly mode: MathRenderMode = "block"
  ) {
    super();
  }

  eq(other: MathWidget) {
    return (
      other.tex === this.tex &&
      other.sourcePos === this.sourcePos &&
      other.mode === this.mode
    );
  }

  toDOM(view: EditorView) {
    const isDisplay = this.mode !== "inline";
    const el = document.createElement(this.mode === "block" ? "div" : "span");
    el.className =
      this.mode === "inline"
        ? "cm-rn-math-inline"
        : this.mode === "inline-block"
          ? "cm-rn-math-widget cm-rn-math-inline-block"
          : "cm-rn-math-widget";
    el.innerHTML = katex.renderToString(this.tex, {
      displayMode: isDisplay,
      throwOnError: false,
    });
    el.addEventListener("mousedown", (e) => {
      if (!view.state.readOnly) {
        e.preventDefault();
        e.stopPropagation();
        view.dispatch({
          selection: { anchor: this.sourcePos + (isDisplay ? 2 : 1) },
          scrollIntoView: true,
        });
        view.focus();
      }
    });
    return el;
  }

  ignoreEvent() {
    return false;
  }
}

class CalloutWidget extends WidgetType {
  constructor(
    readonly kind: string,
    readonly title: string,
    readonly body: string,
    readonly sourcePos: number,
    readonly endPos: number,
    readonly fold: string,
    readonly allowInlineJs: boolean,
    readonly vaultPath: string,
    readonly relPath: string,
    readonly onOpenWikilink: (target: string) => void
  ) {
    super();
  }

  eq(other: CalloutWidget) {
    return (
      other.kind === this.kind &&
      other.title === this.title &&
      other.body === this.body &&
      other.sourcePos === this.sourcePos &&
      other.endPos === this.endPos &&
      other.fold === this.fold &&
      other.allowInlineJs === this.allowInlineJs &&
      other.vaultPath === this.vaultPath &&
      other.relPath === this.relPath
    );
  }

  toDOM(view: EditorView) {
    const spec = resolveCalloutSpec(this.kind);
    const wrap = document.createElement("div");
    wrap.className = "cm-rn-block-wrap cm-rn-callout-wrap";
    const isFoldable = this.fold === "+" || this.fold === "-";
    const card = document.createElement(isFoldable ? "details" : "div");
    card.className = "rn-callout cm-rn-callout-widget";
    card.setAttribute("data-rn-callout", spec.canonical);
    card.setAttribute("data-rn-callout-raw", this.kind);
    if (isFoldable && this.fold === "+") {
      (card as HTMLDetailsElement).open = true;
    }
    const titleEl = document.createElement(isFoldable ? "summary" : "div");
    titleEl.className = "rn-callout-title";
    titleEl.innerHTML = `${calloutIconSvg(this.kind)}<span class="rn-callout-title-text">${renderInlineMarkdownToHtml(this.title)}</span>${isFoldable ? CALLOUT_FOLD_SVG : ""}`;
    const bodyEl = document.createElement("div");
    bodyEl.className = "rn-callout-body";
    if (this.body.trim()) {
      bodyEl.innerHTML = renderMarkdownToHtml(this.body, {
        allowInlineJs: this.allowInlineJs,
      }).html;
      if (this.vaultPath) {
        void resolveDomVaultAssets(bodyEl, this.vaultPath, this.relPath);
      }
    }
    card.append(titleEl, bodyEl);
    wrap.appendChild(card);
    let downX = 0;
    let downY = 0;
    wrap.addEventListener("mousedown", (e) => {
      downX = e.clientX;
      downY = e.clientY;
      const target = e.target instanceof HTMLElement ? e.target : null;
      if (isFoldable && e.button === 0 && target?.closest(".rn-callout-fold")) {
        return;
      }
      if (e.button === 2) {
        if (!view.state.readOnly) {
          e.preventDefault();
          e.stopPropagation();
          view.dispatch({
            selection: { anchor: this.endPos },
            scrollIntoView: true,
          });
          view.focus();
        }
        return;
      }
      const wikilink = target?.closest<HTMLElement>("[data-rn-wikilink]");
      if (wikilink) {
        e.preventDefault();
        e.stopPropagation();
        const dest = wikilink.getAttribute("data-rn-wikilink");
        if (dest) this.onOpenWikilink(dest);
        return;
      }
      const vaultAnchor = target?.closest<HTMLAnchorElement>("a[data-rn-vault-href]");
      if (vaultAnchor?.dataset.rnVaultHref) {
        e.preventDefault();
        e.stopPropagation();
        this.onOpenWikilink(vaultAnchor.dataset.rnVaultHref);
        return;
      }
      if (target?.closest("a[href]")) {
        e.stopPropagation();
      }
    });
    wrap.addEventListener("click", (e) => {
      if (view.state.readOnly) return;
      const target = e.target instanceof HTMLElement ? e.target : null;
      if (target?.closest("[data-rn-wikilink], a[href], summary")) return;
      if (Math.hypot(e.clientX - downX, e.clientY - downY) > 4) return;
      const sel = window.getSelection();
      if (sel && !sel.isCollapsed) return;
      e.preventDefault();
      e.stopPropagation();
      view.dispatch({
        selection: { anchor: this.sourcePos },
        scrollIntoView: true,
      });
      view.focus();
    });
    return wrap;
  }

  ignoreEvent(event: Event) {
    const target = event.target as HTMLElement | null;
    if (target?.closest("summary")) return true;
    return event.type === "mousedown" || event.type === "mousemove" || event.type === "mouseup";
  }
}

class CustomComponentWidget extends WidgetType {
  constructor(
    readonly name: string,
    readonly rawBody: string,
    readonly sourcePos: number
  ) {
    super();
  }

  eq(other: CustomComponentWidget) {
    return (
      other.name === this.name &&
      other.rawBody === this.rawBody &&
      other.sourcePos === this.sourcePos
    );
  }

  toDOM(view: EditorView) {
    const wrap = document.createElement("div");
    wrap.className = "cm-rn-block-wrap cm-rn-component-widget";
    wrap.innerHTML = renderCustomComponentBlock(this.name, this.rawBody);
    wrap.addEventListener("mousedown", (e) => {
      if (!view.state.readOnly) {
        e.preventDefault();
        e.stopPropagation();
        view.dispatch({
          selection: { anchor: this.sourcePos },
          scrollIntoView: true,
        });
        view.focus();
      }
    });
    return wrap;
  }

  ignoreEvent() {
    return false;
  }
}

class MermaidWidget extends WidgetType {
  constructor(
    readonly code: string,
    readonly sourcePos: number,
    readonly onOpenWikilink: (target: string) => void
  ) {
    super();
  }

  eq(other: MermaidWidget) {
    return other.code === this.code && other.sourcePos === this.sourcePos;
  }

  toDOM(view: EditorView) {
    const wrap = document.createElement("div");
    wrap.className = "cm-rn-block-wrap cm-rn-mermaid-wrap";
    const box = document.createElement("div");
    box.className = "rn-mermaid";
    wrap.appendChild(box);
    void renderMermaidInto(box, this.code, this.onOpenWikilink).then(() => {
      view.requestMeasure();
    });
    wrap.addEventListener("mousedown", (e) => {
      if (view.state.readOnly) return;
      const target = e.target instanceof HTMLElement ? e.target : null;
      if (target?.closest(".node.internal-link")) return;
      e.preventDefault();
      e.stopPropagation();
      view.dispatch({
        selection: { anchor: this.sourcePos },
        scrollIntoView: true,
      });
      view.focus();
    });
    return wrap;
  }

  ignoreEvent(event: Event) {
    const target = event.target as HTMLElement | null;
    return Boolean(target?.closest(".node.internal-link"));
  }
}


function attachRiddleIframe(
  iframe: HTMLIFrameElement,
  opts: { vaultPath: string; relPath: string; vaultEntries: VaultEntry[] },
  onView: (data: Record<string, unknown>) => void
): () => void {
  const host = createRiddleHost(opts);
  const handler = (event: MessageEvent) => {
    if (event.source !== iframe.contentWindow) return;
    const d = event.data as Record<string, unknown> | null;
    if (!d || typeof d !== "object") return;
    if (d.type === "rn-riddle-call") {
      void (async () => {
        try {
          const result = await host.handle(String(d.method ?? ""), d);
          iframe.contentWindow?.postMessage(
            { type: "rn-riddle-response", id: d.id, result },
            "*"
          );
        } catch (e) {
          iframe.contentWindow?.postMessage(
            { type: "rn-riddle-response", id: d.id, error: String(e) },
            "*"
          );
        }
      })();
    } else if (d.type === "rn-riddle-view") {
      onView(d);
    }
  };
  window.addEventListener("message", handler);
  return () => window.removeEventListener("message", handler);
}

async function runSqlInto(
  container: HTMLElement,
  code: string,
  view: EditorView,
  asTable: boolean
) {
  try {
    const res = await vaultQuery(buildVaultTables(getActiveVaultIndex()), code);
    if (!container.isConnected) return;
    if (!asTable && res.rows.length === 1 && res.rows[0].length === 1) {
      container.textContent = formatDbValue(res.rows[0][0]);
    } else {
      container.replaceChildren(queryResultTable(res));
      if (res.truncated) {
        const note = document.createElement("div");
        note.className = "rn-sql-note";
        note.textContent = "… (result truncated)";
        container.appendChild(note);
      }
    }
  } catch (e) {
    if (!container.isConnected) return;
    container.className = "rn-sql-error";
    container.textContent = String(e);
  }
  view.requestMeasure();
}

/** ```sql: / ```js: fenced block in Live Preview, collapsed to its result. */
class ExecBlockWidget extends WidgetType {
  detach: (() => void) | null = null;
  unsubVault: (() => void) | null = null;
  refreshTimer: ReturnType<typeof setTimeout> | null = null;

  constructor(
    readonly kind: "sql" | "js",
    readonly code: string,
    readonly sourcePos: number,
    readonly vaultPath: string,
    readonly relPath: string,
    readonly allowJs: boolean,
    readonly vaultKey: string,
    readonly vaultEntries: VaultEntry[]
  ) {
    super();
  }

  eq(other: ExecBlockWidget) {
    return (
      other.kind === this.kind &&
      other.code === this.code &&
      other.sourcePos === this.sourcePos &&
      other.allowJs === this.allowJs &&
      other.vaultPath === this.vaultPath &&
      other.relPath === this.relPath &&
      other.vaultKey === this.vaultKey
    );
  }

  toDOM(view: EditorView) {
    const wrap = document.createElement("div");
    wrap.className = `cm-rn-block-wrap rn-exec-widget rn-exec-${this.kind}`;
    const head = document.createElement("div");
    head.className = "rn-exec-head";
    const label = document.createElement("span");
    label.className = "rn-exec-label";
    label.textContent = this.kind === "sql" ? "SQL query" : "JS query";
    const editBtn = document.createElement("button");
    editBtn.type = "button";
    editBtn.className = "rn-exec-edit";
    editBtn.textContent = "Edit source";
    editBtn.addEventListener("mousedown", (e) => {
      e.preventDefault();
      e.stopPropagation();
    });
    editBtn.addEventListener("click", (e) => {
      e.preventDefault();
      e.stopPropagation();
      if (view.state.readOnly) return;
      view.dispatch({
        selection: { anchor: this.sourcePos },
        scrollIntoView: true,
      });
      view.focus();
    });
    head.append(label, editBtn);
    const result = document.createElement("div");
    result.className = "rn-exec-result";
    wrap.append(head, result);

    if (this.kind === "sql") {
      result.textContent = "Running…";
      void runSqlInto(result, this.code, view, true);
    } else if (!this.allowJs) {
      result.className = "rn-sql-error";
      result.textContent =
        "JavaScript is disabled in Settings → Security (js: blocks are shown as code).";
    } else {
      const iframe = document.createElement("iframe");
      iframe.className = "rn-js-frame";
      iframe.setAttribute("sandbox", "allow-scripts");
      iframe.title = "js block";
      iframe.style.height = "1px";
      iframe.style.opacity = "0.01";
      iframe.srcdoc = riddleSrcdoc(this.code, this.relPath, false);
      const viewBox = document.createElement("div");
      viewBox.className = "rn-js-result";
      wrap.append(iframe, viewBox);
      this.detach = attachRiddleIframe(
        iframe,
        { vaultPath: this.vaultPath, relPath: this.relPath, vaultEntries: this.vaultEntries },
        (d) => {
          renderRiddleViewInto(viewBox, d);
          view.requestMeasure();
        }
      );
    }

    // Re-run when any note in the vault changes (index updates are debounced
    // by callers; we debounce again before hitting the query engine).
    this.unsubVault = subscribeVaultContentChanges(() => {
      if (this.refreshTimer) clearTimeout(this.refreshTimer);
      this.refreshTimer = setTimeout(() => {
        if (!wrap.isConnected) return;
        if (this.kind === "sql") {
          void runSqlInto(result, this.code, view, true);
        } else if (this.allowJs) {
          const fr = wrap.querySelector("iframe");
          if (fr) fr.srcdoc = riddleSrcdoc(this.code, this.relPath, false);
        }
      }, 600);
    });

    wrap.addEventListener("mousedown", (e) => {
      if (view.state.readOnly) return;
      const target = e.target instanceof HTMLElement ? e.target : null;
      if (target?.closest("a,button")) return;
      e.preventDefault();
      e.stopPropagation();
      view.dispatch({
        selection: { anchor: this.sourcePos },
        scrollIntoView: true,
      });
      view.focus();
    });
    return wrap;
  }

  ignoreEvent(event: Event) {
    const target = event.target as HTMLElement | null;
    return Boolean(target?.closest("a"));
  }

  destroy() {
    this.detach?.();
    this.detach = null;
    this.unsubVault?.();
    this.unsubVault = null;
    if (this.refreshTimer) clearTimeout(this.refreshTimer);
  }
}

/** Inline `sql: …` / `js: …` line in Live Preview, replaced by its result. */
class ExecInlineWidget extends WidgetType {
  detach: (() => void) | null = null;
  unsubVault: (() => void) | null = null;
  refreshTimer: ReturnType<typeof setTimeout> | null = null;

  constructor(
    readonly kind: "sql" | "js",
    readonly code: string,
    readonly sourcePos: number,
    readonly vaultPath: string,
    readonly relPath: string,
    readonly allowJs: boolean,
    readonly vaultKey: string,
    readonly vaultEntries: VaultEntry[]
  ) {
    super();
  }

  eq(other: ExecInlineWidget) {
    return (
      other.kind === this.kind &&
      other.code === this.code &&
      other.sourcePos === this.sourcePos &&
      other.allowJs === this.allowJs &&
      other.vaultPath === this.vaultPath &&
      other.relPath === this.relPath &&
      other.vaultKey === this.vaultKey
    );
  }

  toDOM(view: EditorView) {
    const span = document.createElement("span");
    span.className = `rn-exec-inline rn-exec-inline-${this.kind}`;
    span.title = `${this.kind}: ${this.code}`;
    if (this.kind === "sql") {
      span.textContent = "…";
      void runSqlInto(span, this.code, view, false);
    } else if (!this.allowJs) {
      span.className += " rn-sql-error";
      span.textContent = "(js disabled)";
    } else {
      const iframe = document.createElement("iframe");
      iframe.className = "rn-js-frame";
      iframe.setAttribute("sandbox", "allow-scripts");
      iframe.title = "js inline";
      iframe.style.height = "1px";
      iframe.style.opacity = "0.01";
      iframe.srcdoc = riddleSrcdoc(this.code, this.relPath, true);
      const result = document.createElement("span");
      result.className = "rn-js-result";
      span.append(iframe, result);
      this.detach = attachRiddleIframe(
        iframe,
        { vaultPath: this.vaultPath, relPath: this.relPath, vaultEntries: this.vaultEntries },
        (d) => {
          renderRiddleViewInto(result, d);
          view.requestMeasure();
        }
      );
    }
    this.unsubVault = subscribeVaultContentChanges(() => {
      if (this.refreshTimer) clearTimeout(this.refreshTimer);
      this.refreshTimer = setTimeout(() => {
        if (!span.isConnected) return;
        if (this.kind === "sql") {
          void runSqlInto(span, this.code, view, false);
        } else if (this.allowJs) {
          const fr = span.querySelector("iframe");
          if (fr) fr.srcdoc = riddleSrcdoc(this.code, this.relPath, true);
        }
      }, 600);
    });
    return span;
  }

  destroy() {
    this.detach?.();
    this.detach = null;
    this.unsubVault?.();
    this.unsubVault = null;
    if (this.refreshTimer) clearTimeout(this.refreshTimer);
  }
}

let activeFnPopover: HTMLElement | null = null;
let fnPopoverHideTimer: ReturnType<typeof setTimeout> | null = null;

function showEditorFootnotePopover(
  anchor: HTMLElement,
  mdText: string,
  allowInlineJs = false
) {
  if (fnPopoverHideTimer) {
    clearTimeout(fnPopoverHideTimer);
    fnPopoverHideTimer = null;
  }
  activeFnPopover?.remove();
  const pop = document.createElement("div");
  pop.className = "rn-footnote-popover rn-prose";
  pop.innerHTML = renderMarkdownToHtml(mdText, {
    allowInlineJs,
    _calloutDepth: 1,
  }).html;
  const rect = anchor.getBoundingClientRect();
  pop.style.left = `${Math.max(12, Math.min(rect.left, window.innerWidth - 360))}px`;
  pop.style.top = `${rect.bottom + 6}px`;
  pop.addEventListener("mouseenter", () => {
    if (fnPopoverHideTimer) {
      clearTimeout(fnPopoverHideTimer);
      fnPopoverHideTimer = null;
    }
  });
  pop.addEventListener("mouseleave", () => {
    pop.remove();
    if (activeFnPopover === pop) activeFnPopover = null;
  });
  document.body.appendChild(pop);
  activeFnPopover = pop;
}

function scheduleHideEditorFootnotePopover() {
  if (fnPopoverHideTimer) clearTimeout(fnPopoverHideTimer);
  fnPopoverHideTimer = setTimeout(() => {
    activeFnPopover?.remove();
    activeFnPopover = null;
    fnPopoverHideTimer = null;
  }, 180);
}

/** Smoothly scroll a container so the target element sits centered vertically. */
export function scrollElementToCenter(scroller: HTMLElement | null, el: HTMLElement) {
  if (!scroller) {
    el.scrollIntoView({ behavior: "smooth", block: "center" });
    return;
  }
  const scrollerRect = scroller.getBoundingClientRect();
  const elRect = el.getBoundingClientRect();
  const visibleH = scroller.clientHeight;
  const offset =
    elRect.height <= visibleH * 0.6
      ? (visibleH - elRect.height) / 2
      : visibleH * 0.25;
  const targetTop = scroller.scrollTop + (elRect.top - scrollerRect.top) - offset;
  scroller.scrollTo({
    top: Math.max(0, targetTop),
    behavior: "smooth",
  });
}

/** Smoothly scroll the editor's scroll container so `pos` sits centered vertically. */
export function scrollEditorPosToCenter(view: EditorView, pos: number) {
  const clamped = Math.max(0, Math.min(pos, view.state.doc.length));
  const scroller = view.dom.closest<HTMLElement>(".rn-editor-scroll-shell");
  if (!scroller) {
    view.dispatch({ effects: EditorView.scrollIntoView(clamped, { y: "center" }) });
    return;
  }
  const coords = view.coordsAtPos(clamped);
  const block = view.lineBlockAt(clamped);
  const elemTop = coords ? coords.top : view.documentTop + block.top;
  const elemHeight = coords ? Math.max(1, coords.bottom - coords.top) : block.height;
  const scrollerRect = scroller.getBoundingClientRect();
  const visibleH = scroller.clientHeight;
  const offset =
    elemHeight <= visibleH * 0.6
      ? (visibleH - elemHeight) / 2
      : visibleH * 0.25;
  const targetTop = scroller.scrollTop + (elemTop - scrollerRect.top) - offset;
  scroller.scrollTo({
    top: Math.max(0, targetTop),
    behavior: "smooth",
  });
  if (!coords) {
    setTimeout(() => {
      const settled = view.coordsAtPos(clamped);
      if (!settled) return;
      const sr = scroller.getBoundingClientRect();
      const ch = scroller.clientHeight;
      const h = Math.max(1, settled.bottom - settled.top);
      const desiredOffset = h <= ch * 0.6 ? (ch - h) / 2 : ch * 0.25;
      const delta = settled.top - sr.top - desiredOffset;
      if (Math.abs(delta) > 24) {
        scroller.scrollTo({
          top: Math.max(0, scroller.scrollTop + delta),
          behavior: "smooth",
        });
      }
    }, 450);
  }
}

const editorHighlightState = new WeakMap<
  EditorView,
  { timer: ReturnType<typeof setTimeout>; seq: number }
>();

/** Highlight the line at `pos` with a CSS fade transition managed through CodeMirror state. */
export function highlightEditorPos(view: EditorView, pos: number) {
  const prev = editorHighlightState.get(view);
  const seq = (prev?.seq ?? 0) + 1;
  if (prev) {
    clearTimeout(prev.timer);
    view.dispatch({ effects: highlightFootnoteLineEffect.of(null) });
  }
  const clamped = Math.max(0, Math.min(pos, view.state.doc.length));
  const apply = () => {
    view.dispatch({ effects: highlightFootnoteLineEffect.of({ pos: clamped, key: seq }) });
  };
  if (prev) {
    requestAnimationFrame(apply);
  } else {
    apply();
  }
  const timer = setTimeout(() => {
    editorHighlightState.delete(view);
    view.dispatch({ effects: highlightFootnoteLineEffect.of(null) });
  }, 2300);
  editorHighlightState.set(view, { timer, seq });
}

function jumpAndHighlightEditorPos(
  view: EditorView,
  pos: number,
  opts?: { moveSelection?: boolean; focus?: boolean }
) {
  const clamped = Math.max(0, Math.min(pos, view.state.doc.length));
  if (opts?.moveSelection) {
    view.dispatch({ selection: { anchor: clamped } });
  }
  if (opts?.focus) {
    view.focus();
  }
  scrollEditorPosToCenter(view, clamped);
  highlightEditorPos(view, clamped);
}

class HiddenBlockWidget extends WidgetType {
  get estimatedHeight() {
    return 0;
  }

  eq() {
    return true;
  }

  toDOM() {
    const div = document.createElement("div");
    div.className = "cm-rn-hidden-block";
    div.setAttribute("aria-hidden", "true");
    return div;
  }
}

class FootnoteRefWidget extends WidgetType {
  constructor(
    readonly label: string,
    readonly sourcePos: number,
    readonly targetPos: number | null = null,
    readonly defText = "",
    readonly fnId = "",
    readonly isFirstRef = false,
    readonly isPreviewMode = false,
    readonly allowJs = false,
    readonly onJumpToFootnote?: (id: string) => void
  ) {
    super();
  }

  eq(other: FootnoteRefWidget) {
    return (
      other.label === this.label &&
      other.sourcePos === this.sourcePos &&
      other.targetPos === this.targetPos &&
      other.defText === this.defText &&
      other.fnId === this.fnId &&
      other.isFirstRef === this.isFirstRef &&
      other.isPreviewMode === this.isPreviewMode &&
      other.allowJs === this.allowJs
    );
  }

  toDOM(view: EditorView) {
    const sup = document.createElement("sup");
    sup.className = "cm-rn-footnote-ref";
    if (this.fnId) {
      sup.dataset.rnFnId = this.fnId;
      if (this.isFirstRef) sup.id = `rn-fnref-${this.fnId}`;
    }
    sup.textContent = `[${this.label}]`;
    if (this.defText) {
      sup.addEventListener("mouseenter", () =>
        showEditorFootnotePopover(sup, this.defText, this.allowJs)
      );
      sup.addEventListener("mouseleave", scheduleHideEditorFootnotePopover);
    }
    sup.addEventListener("mousedown", (e) => {
      e.preventDefault();
      e.stopPropagation();
    });
    sup.addEventListener("click", (e) => {
      e.preventDefault();
      e.stopPropagation();
      activeFnPopover?.remove();
      activeFnPopover = null;
      if (this.isPreviewMode && this.fnId && this.onJumpToFootnote) {
        this.onJumpToFootnote(this.fnId);
        return;
      }
      const dest = this.targetPos ?? (view.state.readOnly ? null : this.sourcePos);
      if (dest === null) return;
      jumpAndHighlightEditorPos(view, dest, {
        moveSelection: !view.state.readOnly,
        focus: !view.state.readOnly,
      });
    });
    return sup;
  }

  ignoreEvent() {
    return true;
  }
}

class CodeCopyWidget extends WidgetType {
  constructor(readonly code: string) {
    super();
  }

  eq(other: CodeCopyWidget) {
    return other.code === this.code;
  }

  toDOM() {
    const btn = createCodeCopyButton(() => this.code);
    btn.classList.add("cm-rn-code-copy-btn");
    return btn;
  }

  ignoreEvent() {
    return true;
  }
}

class HrWidget extends WidgetType {
  toDOM() {
    const wrap = document.createElement("div");
    wrap.className = "cm-rn-block-wrap cm-rn-hr-wrap";
    const hr = document.createElement("div");
    hr.className = "cm-rn-hr";
    wrap.appendChild(hr);
    return wrap;
  }
}

class ExternalImageWidget extends WidgetType {
  constructor(
    readonly src: string,
    readonly alt: string,
    readonly sourcePos: number
  ) {
    super();
  }

  eq(other: ExternalImageWidget) {
    return (
      other.src === this.src &&
      other.alt === this.alt &&
      other.sourcePos === this.sourcePos
    );
  }

  toDOM(view: EditorView) {
    const wrap = document.createElement("div");
    wrap.className = "cm-rn-block-wrap cm-rn-embed-wrap";
    const img = document.createElement("img");
    img.src = this.src;
    const sizeInfo = parseImageSizeAlias(this.alt);
    img.alt = sizeInfo.label;
    if (sizeInfo.width) {
      img.width = sizeInfo.width;
      img.style.width = `${sizeInfo.width}px`;
      if (!sizeInfo.height) img.style.height = "auto";
    }
    if (sizeInfo.height) {
      img.height = sizeInfo.height;
      img.style.height = `${sizeInfo.height}px`;
    }
    img.addEventListener("load", () => view.requestMeasure());
    wrap.appendChild(img);
    wrap.addEventListener("mousedown", (e) => {
      if (view.state.readOnly) return;
      e.preventDefault();
      e.stopPropagation();
      view.dispatch({
        selection: { anchor: this.sourcePos },
        scrollIntoView: true,
      });
      view.focus();
    });
    return wrap;
  }
}

class IndentGuideWidget extends WidgetType {
  constructor(readonly level: number) {
    super();
  }

  eq(other: IndentGuideWidget) {
    return other.level === this.level;
  }

  toDOM() {
    const wrap = document.createElement("span");
    wrap.className = "cm-rn-indent-guides";
    for (let i = 0; i < this.level; i++) {
      const guide = document.createElement("span");
      guide.className = "cm-rn-indent-guide";
      wrap.appendChild(guide);
    }
    return wrap;
  }
}

class TaskCheckboxWidget extends WidgetType {
  constructor(
    readonly checked: boolean,
    readonly bracketFrom: number,
    readonly callbacks: LivePreviewCallbacks
  ) {
    super();
  }

  eq(other: TaskCheckboxWidget) {
    return other.checked === this.checked && other.bracketFrom === this.bracketFrom;
  }

  toDOM(view: EditorView) {
    const marker = this.checked ? "x" : " ";
    const status = getTaskStatus(marker);
    const wrap = document.createElement("span");
    wrap.className = "cm-rn-marker cm-rn-marker-check";
    wrap.dataset.rnStatus = marker;
    wrap.title = status?.label ?? "Task";
    wrap.setAttribute("role", "checkbox");
    wrap.setAttribute("aria-checked", String(this.checked));
    wrap.setAttribute("aria-label", this.checked ? "Mark as not done" : "Mark as done");
    wrap.innerHTML = `<svg class="cm-rn-status-icon" viewBox="0 0 256 256" aria-hidden="true"><path fill="currentColor" d="${status?.icon ?? ""}"/></svg>`;
    wrap.addEventListener("mousedown", (e) => {
      if (e.button !== 0 || wrap.dataset.rnLongPress === "1") return;
      e.preventDefault();
      e.stopPropagation();
      changeTaskMarker(view, this.bracketFrom, this.checked ? " " : "x", this.callbacks);
    });
    attachStatusPicker(wrap, view, this.bracketFrom, marker, this.callbacks);
    return wrap;
  }

  ignoreEvent() {
    return true;
  }
}

class BulletWidget extends WidgetType {
  toDOM() {
    const span = document.createElement("span");
    span.className = "cm-rn-marker cm-rn-marker-bullet";
    const dot = document.createElement("span");
    dot.className = "cm-rn-dot";
    span.appendChild(dot);
    return span;
  }
}

class OrderedNumWidget extends WidgetType {
  constructor(readonly label: string) {
    super();
  }

  eq(other: OrderedNumWidget) {
    return other.label === this.label;
  }

  toDOM() {
    const span = document.createElement("span");
    span.className = "cm-rn-marker cm-rn-marker-num";
    span.textContent = this.label;
    return span;
  }
}

class StarTaskWidget extends WidgetType {
  constructor(
    readonly bracketFrom: number,
    readonly callbacks: LivePreviewCallbacks
  ) {
    super();
  }

  eq(other: StarTaskWidget) {
    return other.bracketFrom === this.bracketFrom;
  }

  toDOM(view: EditorView) {
    const span = document.createElement("span");
    span.className = "cm-rn-marker cm-rn-marker-star";
    const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    svg.setAttribute("class", "cm-rn-star-icon");
    svg.setAttribute("viewBox", "0 0 24 24");
    svg.setAttribute("aria-hidden", "true");
    const path = document.createElementNS("http://www.w3.org/2000/svg", "path");
    path.setAttribute("fill", "currentColor");
    path.setAttribute(
      "d",
      "M12 2.4l2.88 5.84 6.45.94-4.66 4.54 1.1 6.42L12 17.1l-5.77 3.04 1.1-6.42L2.67 9.18l6.45-.94z"
    );
    svg.appendChild(path);
    span.appendChild(svg);
    attachStatusPicker(span, view, this.bracketFrom, "*", this.callbacks);
    return span;
  }

  ignoreEvent() {
    return true;
  }
}

class TaskStatusWidget extends WidgetType {
  constructor(
    readonly marker: string,
    readonly label: string,
    readonly icon: string,
    readonly done: boolean,
    readonly bracketFrom: number,
    readonly callbacks: LivePreviewCallbacks
  ) {
    super();
  }

  eq(other: TaskStatusWidget) {
    return (
      other.marker === this.marker &&
      other.icon === this.icon &&
      other.done === this.done &&
      other.bracketFrom === this.bracketFrom
    );
  }

  toDOM(view: EditorView) {
    const span = document.createElement("span");
    span.className = "cm-rn-marker cm-rn-marker-status";
    span.dataset.rnStatus = this.marker;
    span.title = this.label;
    span.setAttribute("aria-label", this.label);
    span.innerHTML = `<svg class="cm-rn-status-icon" viewBox="0 0 256 256" aria-hidden="true"><path fill="currentColor" d="${this.icon}"/></svg>`;
    attachStatusPicker(span, view, this.bracketFrom, this.marker, this.callbacks);
    return span;
  }

  ignoreEvent() {
    return true;
  }
}

class EmbedWidget extends WidgetType {
  constructor(
    readonly src: string,
    readonly vaultPath: string,
    readonly sourcePos: number,
    readonly allowJs: boolean,
    readonly relPath = "",
    readonly alias = "",
    readonly vaultFiles: string[] = []
  ) {
    super();
  }

  eq(other: EmbedWidget) {
    return (
      other.src === this.src &&
      other.vaultPath === this.vaultPath &&
      other.sourcePos === this.sourcePos &&
      other.allowJs === this.allowJs &&
      other.relPath === this.relPath &&
      other.alias === this.alias
    );
  }

  toDOM(view: EditorView) {
    const wrap = document.createElement("div");
    wrap.className = "cm-rn-block-wrap cm-rn-embed-wrap";
    const widget = document.createElement("div");
    widget.className = `rn-embed rn-embed-${classifyEmbed(this.src)} cm-rn-embed-widget`;

    const body = document.createElement("div");
    body.className = "rn-embed-body";
    body.textContent = `Loading ${this.src}…`;
    widget.append(body);
    wrap.appendChild(widget);

    wrap.addEventListener("mousedown", (e) => {
      if (view.state.readOnly) return;
      if (
        closestFromEventTarget(
          e.target,
          "iframe, video, audio, a, button, input, select, textarea, [contenteditable='true'], .rn-db-wrap, .rn-db-wrap *"
        )
      ) {
        return;
      }
      e.preventDefault();
      e.stopPropagation();
      view.dispatch({
        selection: { anchor: this.sourcePos },
        scrollIntoView: true,
      });
      view.focus();
    });

    // Delegate loading (all kinds, plus embeds nested inside embedded
    // notes) to the shared recursive hydrator used by the reading preview.
    // The widget element doubles as the renderer's embed placeholder.
    widget.dataset.rnEmbed = classifyEmbed(this.src);
    widget.dataset.rnSrc = this.src;
    const sizeInfo = parseImageSizeAlias(this.alias);
    if (sizeInfo.width) widget.dataset.rnWidth = String(sizeInfo.width);
    if (sizeInfo.height) widget.dataset.rnHeight = String(sizeInfo.height);
    void hydrateEmbeds(widget, {
      vaultPath: this.vaultPath,
      relPath: this.relPath,
      vaultFiles: this.vaultFiles,
      allowJs: this.allowJs,
      ancestors: this.relPath ? [embedPathKey(this.relPath)] : [],
      onMeasure: () => view.requestMeasure(),
    });

    return wrap;
  }

  ignoreEvent(event: Event) {
    return Boolean(
      closestFromEventTarget(
        event.target,
        "iframe, video, audio, a, button, input, select, textarea, [contenteditable='true'], .rn-db-wrap, .rn-db-wrap *"
      )
    );
  }
}

function closestFromEventTarget(target: EventTarget | null, selector: string): Element | null {
  const el =
    target instanceof Element
      ? target
      : target instanceof Node
        ? target.parentElement
        : null;
  return el?.closest(selector) ?? null;
}

function isInteractiveHtmlTarget(target: HTMLElement | null): boolean {
  return Boolean(
    target?.closest(
      "button, a, input, select, textarea, summary, details, label, iframe, video, audio, [role='button']"
    )
  );
}

class BlockHtmlWidget extends WidgetType {
  constructor(
    readonly rawHtml: string,
    readonly needsIframe: boolean,
    readonly allowJs: boolean,
    readonly sourcePos: number,
    readonly vaultPath = "",
    readonly relPath = ""
  ) {
    super();
  }

  eq(other: BlockHtmlWidget) {
    return (
      other.rawHtml === this.rawHtml &&
      other.needsIframe === this.needsIframe &&
      other.allowJs === this.allowJs &&
      other.sourcePos === this.sourcePos &&
      other.vaultPath === this.vaultPath &&
      other.relPath === this.relPath
    );
  }

  toDOM(view: EditorView) {
    const wrap = document.createElement("div");
    wrap.className = "cm-rn-block-wrap cm-rn-html-block-wrap";

    if (this.needsIframe) {
      const { html: strippedOnly } = sanitizeHtmlForNoJs(this.rawHtml);
      const frameId = nextIframeId("rn-cm-html");
      registerIframeContext(frameId, this.vaultPath, this.relPath);
      const { srcdoc, hadBlockedJs } = buildSandboxedHtmlSrcdoc(
        this.rawHtml,
        this.allowJs,
        frameId
      );

      if (!this.allowJs && !strippedOnly.trim() && hadBlockedJs) {
        const notice = document.createElement("div");
        notice.className = "rn-js-blocked";
        notice.textContent = "JavaScript is disabled (enable in Settings → Security)";
        wrap.appendChild(notice);
      } else {
        const box = document.createElement("div");
        box.className = "rn-embed rn-embed-html";
        box.setAttribute("data-rn-inline-html", "true");

        if (hadBlockedJs) {
          const notice = document.createElement("div");
          notice.className = "rn-js-blocked";
          notice.textContent = "JavaScript is disabled (enable in Settings → Security)";
          box.appendChild(notice);
        }

        const editBtn = document.createElement("button");
        editBtn.type = "button";
        editBtn.className = "cm-rn-html-edit-btn";
        editBtn.textContent = "Edit HTML";
        editBtn.addEventListener("mousedown", (e) => {
          if (view.state.readOnly) return;
          e.preventDefault();
          e.stopPropagation();
          view.dispatch({
            selection: { anchor: this.sourcePos },
            scrollIntoView: true,
          });
          view.focus();
        });
        box.appendChild(editBtn);

        const iframe = document.createElement("iframe");
        iframe.setAttribute("sandbox", this.allowJs ? "allow-scripts" : "");
        iframe.setAttribute("data-rn-iframe-id", frameId);
        iframe.setAttribute("title", "Inline HTML");
        iframe.srcdoc = srcdoc;
        if (!this.allowJs && this.vaultPath) {
          void resolveHtmlStringAssets(srcdoc, this.vaultPath, this.relPath).then(
            (resolvedDoc) => {
              if (iframe.isConnected) iframe.srcdoc = resolvedDoc;
            }
          );
        }
        iframe.addEventListener("load", () => view.requestMeasure());
        box.appendChild(iframe);
        wrap.appendChild(box);
      }
    } else {
      const box = document.createElement("div");
      box.className = "cm-rn-html-block";
      if (this.allowJs) {
        box.innerHTML = this.rawHtml;
      } else {
        const { html: cleanHtml, hadBlockedJs } = sanitizeHtmlForNoJs(this.rawHtml);
        if (hadBlockedJs) {
          const notice = document.createElement("div");
          notice.className = "rn-js-blocked";
          notice.textContent = "JavaScript is disabled (enable in Settings → Security)";
          wrap.appendChild(notice);
        }
        box.innerHTML = cleanHtml;
      }
      resolveDomVaultAssets(box, this.vaultPath, this.relPath, () =>
        view.requestMeasure()
      );
      attachCodeCopyButtons(box);
      wrap.appendChild(box);
    }

    wrap.addEventListener("mousedown", (e) => {
      if (view.state.readOnly) return;
      if (isInteractiveHtmlTarget(e.target as HTMLElement | null)) return;
      e.preventDefault();
      e.stopPropagation();
      view.dispatch({
        selection: { anchor: this.sourcePos },
        scrollIntoView: true,
      });
      view.focus();
    });

    return wrap;
  }

  ignoreEvent(event: Event) {
    return isInteractiveHtmlTarget(event.target as HTMLElement | null);
  }
}

class InlineHtmlWidget extends WidgetType {
  constructor(
    readonly rawHtml: string,
    readonly allowJs: boolean,
    readonly sourcePos: number,
    readonly vaultPath = "",
    readonly relPath = ""
  ) {
    super();
  }

  eq(other: InlineHtmlWidget) {
    return (
      other.rawHtml === this.rawHtml &&
      other.allowJs === this.allowJs &&
      other.sourcePos === this.sourcePos &&
      other.vaultPath === this.vaultPath &&
      other.relPath === this.relPath
    );
  }

  toDOM(view: EditorView) {
    const span = document.createElement("span");
    span.className = "cm-rn-html-inline";

    if (this.allowJs) {
      span.innerHTML = this.rawHtml;
    } else {
      const { html: cleanHtml, hadBlockedJs } = sanitizeHtmlForNoJs(this.rawHtml);
      if (!cleanHtml.trim() && hadBlockedJs) {
        span.className = "cm-rn-html-inline rn-js-blocked";
        span.textContent = "JS disabled";
      } else {
        span.innerHTML = cleanHtml;
      }
    }
    resolveDomVaultAssets(span, this.vaultPath, this.relPath, () =>
      view.requestMeasure()
    );

    span.addEventListener("mousedown", (e) => {
      if (view.state.readOnly) return;
      if (isInteractiveHtmlTarget(e.target as HTMLElement | null)) return;
      e.preventDefault();
      e.stopPropagation();
      view.dispatch({
        selection: { anchor: this.sourcePos },
        scrollIntoView: true,
      });
      view.focus();
    });

    return span;
  }

  ignoreEvent(event: Event) {
    return isInteractiveHtmlTarget(event.target as HTMLElement | null);
  }
}

interface BlockRange {
  from: number;
  to: number;
  kind?: "table";
}

interface LivePreviewState {
  decorations: DecorationSet;
  collapsedBlocks: BlockRange[];
  footnotes: PreviewFootnoteItem[];
}

function buildDecorations(
  state: EditorView["state"],
  callbacks: LivePreviewCallbacks
): LivePreviewState {
  const doc = state.doc;
  const sel = state.selection.main;
  const preview = callbacks.isPreview();
  const items: Array<{ from: number; to: number; deco: Decoration }> = [];
  const collapsedBlocks: BlockRange[] = [];
  const allowJs = callbacks.getAllowInlineJs?.() ?? false;
  const vaultPath = callbacks.getVaultPath();
  const relPath = callbacks.getRelPath?.() ?? "";
  const vaultFiles = (callbacks.getVaultEntries?.() ?? [])
    .filter((e) => !e.isDir)
    .map((e) => e.relPath);
  let docLinesCache: string[] | null = null;
  const getDocLines = () => {
    if (!docLinesCache) docLinesCache = doc.toString().split("\n");
    return docLinesCache;
  };
  installIframeHeightListener();

  const cursorOverlaps = (from: number, to: number) =>
    !preview && sel.from <= to && sel.to >= from;

  const pushCollapsedBlock = (
    from: number,
    to: number,
    widget: WidgetType,
    kind?: "table"
  ) => {
    items.push({
      from,
      to,
      deco: Decoration.replace({ widget, block: true }),
    });
    collapsedBlocks.push({ from, to, kind });
  };

  const decorateMathSyntax = (innerFrom: number, innerText: string) => {
    const cmdRe = /\\[a-zA-Z]+/g;
    let m: RegExpExecArray | null;
    while ((m = cmdRe.exec(innerText)) !== null) {
      items.push({
        from: innerFrom + m.index,
        to: innerFrom + m.index + m[0].length,
        deco: Decoration.mark({ class: "cm-rn-tex-cmd" }),
      });
    }
    const braceRe = /[{}^_&]/g;
    while ((m = braceRe.exec(innerText)) !== null) {
      items.push({
        from: innerFrom + m.index,
        to: innerFrom + m.index + 1,
        deco: Decoration.mark({ class: "cm-rn-tex-brace" }),
      });
    }
  };

  const calloutEditingLineNos = new Map<number, string>();
  let activeCalloutEndLine = 0;
  let activeCalloutKind = "";
  let activeBlockquoteEndLine = 0;
  let footnoteDefEndLine = 0;
  let inlineFootnoteCount = 0;

  const fnDefs = new Map<
    string,
    { startLine: number; endLine: number; pos: number; text: string }
  >();
  const rawDefBlocks: Array<{ startLine: number; endLine: number }> = [];
  const fnLineSet = new Set<number>();
  const fenceLineSet = new Set<number>();

  // Leading YAML frontmatter is rendered by the Properties panel outside the
  // editor's editable body. Keep it in the CodeMirror document (so CRDT/file
  // sync stay aligned) but collapse it to a zero-height block here and skip it
  // in every markdown scan below.
  let frontmatterEndLine = 0;
  {
    const fullText = getDocLines().join("\n");
    const fm = frontmatterBlock(fullText);
    if (fm) {
      // Only the YAML block itself is hidden. Any blank lines between the
      // closing delimiter and the note body stay visible/editable.
      frontmatterEndLine = doc.lineAt(fm.length - 1).number;
    }
  }

  {
    let fenceChar = "";
    let fenceLen = 0;
    for (let i = 1; i <= doc.lines; i++) {
      if (i <= frontmatterEndLine) continue;
      const l = doc.line(i);
      const fenceM = l.text.match(/^\s*(`{3,}|~{3,})(.*)$/);
      if (fenceM) {
        const ch = fenceM[1][0];
        const len = fenceM[1].length;
        if (!fenceChar) {
          fenceChar = ch;
          fenceLen = len;
          fenceLineSet.add(i);
          continue;
        }
        if (ch === fenceChar && len >= fenceLen && fenceM[2].trim() === "") {
          fenceLineSet.add(i);
          fenceChar = "";
          fenceLen = 0;
          continue;
        }
      }
      if (fenceChar) {
        fenceLineSet.add(i);
        continue;
      }

      const defM = l.text.match(/^ {0,3}\[\^([a-zA-Z0-9_-]+)\]:[ \t]*(.*)$/);
      if (defM) {
        const buf = [defM[2]];
        let j = i;
        while (j + 1 <= doc.lines) {
          const nxt = doc.line(j + 1).text;
          if (/^(?: {4}|\t)/.test(nxt)) {
            buf.push(nxt.replace(/^(?: {4}|\t)/, ""));
            j++;
          } else if (nxt.trim() === "") {
            let k = j + 2;
            while (k <= doc.lines && doc.line(k).text.trim() === "") k++;
            if (k <= doc.lines && /^(?: {4}|\t)/.test(doc.line(k).text)) {
              buf.push("");
              j++;
            } else {
              break;
            }
          } else {
            break;
          }
        }
        fnDefs.set(defM[1], {
          startLine: i,
          endLine: j,
          pos: l.from,
          text: buf.join("\n").trim(),
        });
        rawDefBlocks.push({ startLine: i, endLine: j });
        for (let k = i; k <= j; k++) fnLineSet.add(k);
        i = j;
      }
    }
  }

  const footnotes: PreviewFootnoteItem[] = [];
  const fnItemById = new Map<string, PreviewFootnoteItem>();
  const inlineFnByPos = new Map<number, PreviewFootnoteItem>();
  {
    let scanInlineCount = 0;
    const scanRe =
      /(`[^`\n]*`)|\[\^([a-zA-Z0-9_-]+)\](?!:)|\^\[((?:[^\[\]\n`]|`[^`\n]*`|\[[^\]\n]*\])+)\]/g;
    for (let i = 1; i <= doc.lines; i++) {
      if (i <= frontmatterEndLine) continue;
      if (fenceLineSet.has(i) || fnLineSet.has(i)) continue;
      const l = doc.line(i);
      scanRe.lastIndex = 0;
      let rm: RegExpExecArray | null;
      while ((rm = scanRe.exec(l.text)) !== null) {
        if (rm[1] !== undefined) continue;
        const start = l.from + rm.index;
        if (rm[2]) {
          const refId = rm[2];
          if (fnDefs.has(refId) && !fnItemById.has(refId)) {
            const item: PreviewFootnoteItem = {
              id: refId,
              num: footnotes.length + 1,
              rawMarkdown: fnDefs.get(refId)!.text,
              refPos: start,
            };
            footnotes.push(item);
            fnItemById.set(refId, item);
          }
        } else if (rm[3] !== undefined) {
          const id = `inline-${++scanInlineCount}`;
          const item: PreviewFootnoteItem = {
            id,
            num: footnotes.length + 1,
            rawMarkdown: rm[3].trim(),
            refPos: start,
          };
          footnotes.push(item);
          inlineFnByPos.set(start, item);
        }
      }
    }
  }

  const strippedByStartLine = new Map<number, number>();
  if (preview && rawDefBlocks.length > 0) {
    const isBlank = (ln: number) => doc.line(ln).text.trim() === "";
    const strippedRanges: Array<{ fromLine: number; toLine: number }> = [];
    for (const blk of rawDefBlocks) {
      let fromLine = blk.startLine;
      let toLine = blk.endLine;
      const prev = strippedRanges[strippedRanges.length - 1];
      const prevIsBlankOrStripped =
        fromLine === 1 ||
        isBlank(fromLine - 1) ||
        (prev !== undefined && fromLine - 1 <= prev.toLine);
      if (prevIsBlankOrStripped && toLine < doc.lines && isBlank(toLine + 1)) {
        toLine++;
      }
      if (toLine < doc.lines) {
        let k = toLine + 1;
        while (k <= doc.lines && isBlank(k)) k++;
        if (k > doc.lines) toLine = doc.lines;
      }
      if (prev && fromLine <= prev.toLine + 1) {
        prev.toLine = Math.max(prev.toLine, toLine);
      } else {
        strippedRanges.push({ fromLine, toLine });
      }
    }
    const last = strippedRanges[strippedRanges.length - 1];
    if (last && last.toLine === doc.lines) {
      const prevEnd =
        strippedRanges.length > 1
          ? strippedRanges[strippedRanges.length - 2].toLine
          : 0;
      while (last.fromLine > prevEnd + 1 && isBlank(last.fromLine - 1)) {
        last.fromLine--;
      }
      if (strippedRanges.length > 1 && last.fromLine <= prevEnd + 1) {
        strippedRanges[strippedRanges.length - 2].toLine = last.toLine;
        strippedRanges.pop();
      }
    }
    for (const r of strippedRanges) {
      strippedByStartLine.set(r.fromLine, r.toLine);
    }
  }

  let lineNo = 1;
  while (lineNo <= doc.lines) {
    if (frontmatterEndLine > 0 && lineNo === 1) {
      const lastFmLine = doc.line(frontmatterEndLine);
      items.push({
        from: 0,
        to: lastFmLine.to,
        deco: Decoration.replace({
          widget: new HiddenBlockWidget(),
          block: true,
        }),
      });
      lineNo = frontmatterEndLine + 1;
      continue;
    }
    const strippedEndLine = strippedByStartLine.get(lineNo);
    if (strippedEndLine !== undefined) {
      pushCollapsedBlock(
        doc.line(lineNo).from,
        doc.line(strippedEndLine).to,
        new HiddenBlockWidget()
      );
      lineNo = strippedEndLine + 1;
      continue;
    }
    const line = doc.line(lineNo);
    const trimmed = line.text.trim();

    // Custom plugin component fenced block: ```rn-component:<name>
    const compStart = trimmed.match(/^```rn-component:([a-zA-Z0-9_-]+)$/);
    if (compStart) {
      let endLineNo = lineNo + 1;
      const buf: string[] = [];
      while (endLineNo <= doc.lines && doc.line(endLineNo).text.trim() !== "```") {
        buf.push(doc.line(endLineNo).text);
        endLineNo++;
      }
      if (endLineNo <= doc.lines) {
        const endLine = doc.line(endLineNo);
        const inside = cursorOverlaps(line.from, endLine.to);
        if (!inside) {
          pushCollapsedBlock(
            line.from,
            endLine.to,
            new CustomComponentWidget(compStart[1], buf.join("\n"), line.from)
          );
        } else {
          items.push({
            from: endLine.to,
            to: endLine.to,
            deco: Decoration.widget({
              widget: new CustomComponentWidget(compStart[1], buf.join("\n"), line.from),
              block: true,
              side: 1,
            }),
          });
        }
        lineNo = endLineNo + 1;
        continue;
      }
    }

    // Mermaid fenced block: ```mermaid ... ```
    if (trimmed === "```mermaid") {
      let endLineNo = lineNo + 1;
      const buf: string[] = [];
      while (endLineNo <= doc.lines && !doc.line(endLineNo).text.trim().startsWith("```")) {
        buf.push(doc.line(endLineNo).text);
        endLineNo++;
      }
      if (endLineNo <= doc.lines) {
        const endLine = doc.line(endLineNo);
        const code = buf.join("\n").trim();
        const inside = cursorOverlaps(line.from, endLine.to);
        if (!inside && code) {
          pushCollapsedBlock(
            line.from,
            endLine.to,
            new MermaidWidget(code, line.from, callbacks.onOpenWikilink)
          );
          lineNo = endLineNo + 1;
          continue;
        } else if (code) {
          for (let k = lineNo; k <= endLineNo; k++) {
            const l = doc.line(k);
            items.push({
              from: l.from,
              to: l.from,
              deco: Decoration.line({ class: "cm-rn-codeblock-line" }),
            });
          }
          items.push({
            from: endLine.to,
            to: endLine.to,
            deco: Decoration.widget({
              widget: new MermaidWidget(code, line.from, callbacks.onOpenWikilink),
              block: true,
              side: 1,
            }),
          });
          lineNo = endLineNo + 1;
          continue;
        }
      }
    }

    // Executable ```sql: / ```js: fenced blocks (collapsed to their result)
    const execFence = trimmed.match(/^```(sql|js):$/);
    if (execFence) {
      let endLineNo = lineNo + 1;
      const buf: string[] = [];
      while (endLineNo <= doc.lines && !doc.line(endLineNo).text.trim().startsWith("```")) {
        buf.push(doc.line(endLineNo).text);
        endLineNo++;
      }
      if (endLineNo <= doc.lines) {
        const endLine = doc.line(endLineNo);
        const code = buf.join("\n").trim();
        const entriesNow = callbacks.getVaultEntries?.() ?? [];
        const widget = new ExecBlockWidget(
          execFence[1] as "sql" | "js", code, line.from, vaultPath, relPath, allowJs,
          entriesNow.map((e) => e.relPath).join("|"), entriesNow
        );
        const inside = cursorOverlaps(line.from, endLine.to);
        if (!inside) {
          pushCollapsedBlock(line.from, endLine.to, widget);
        } else {
          for (let k = lineNo; k <= endLineNo; k++) {
            const l = doc.line(k);
            items.push({ from: l.from, to: l.from, deco: Decoration.line({ class: "cm-rn-codeblock-line" }) });
          }
          items.push({
            from: endLine.to, to: endLine.to,
            deco: Decoration.widget({ widget, block: true, side: 1 }),
          });
        }
        lineNo = endLineNo + 1;
        continue;
      }
    }

    // Fenced code blocks ``` ... ```
    if (trimmed.startsWith("```")) {
      let endLineNo = lineNo + 1;
      while (endLineNo <= doc.lines && !doc.line(endLineNo).text.trim().startsWith("```")) {
        endLineNo++;
      }
      if (endLineNo <= doc.lines) {
        const endLine = doc.line(endLineNo);
        const inside = cursorOverlaps(line.from, endLine.to);
        for (let k = lineNo; k <= endLineNo; k++) {
          const l = doc.line(k);
          const cls = [
            "cm-rn-codeblock-line",
            k === lineNo ? "cm-rn-codeblock-start" : "",
            k === endLineNo ? "cm-rn-codeblock-end" : "",
          ]
            .filter(Boolean)
            .join(" ");
          items.push({
            from: l.from,
            to: l.from,
            deco: Decoration.line({ class: cls }),
          });
        }
        if (!inside) {
          const lang = trimmed.slice(3).trim();
          const codeLines: string[] = [];
          for (let k = lineNo + 1; k < endLineNo; k++) {
            codeLines.push(doc.line(k).text);
          }
          items.push({
            from: line.from,
            to: line.from + Math.min(line.text.length, line.text.indexOf("```") + 3),
            deco: Decoration.replace({}),
          });
          if (lang) {
            items.push({
              from: line.from + line.text.indexOf("```") + 3,
              to: line.to,
              deco: Decoration.mark({ class: "cm-rn-codeblock-lang" }),
            });
          }
          items.push({
            from: line.to,
            to: line.to,
            deco: Decoration.widget({
              widget: new CodeCopyWidget(codeLines.join("\n")),
              side: 1,
            }),
          });
          items.push({
            from: endLine.from,
            to: endLine.to,
            deco: Decoration.replace({}),
          });
        }
        lineNo = endLineNo + 1;
        continue;
      }
    }

    // Single-line or multi-line HTML block (<div...>, <style>...</style>, <script>...</script>, etc.)
    if (trimmed.startsWith("<")) {
      const htmlBlock = scanHtmlBlock(getDocLines(), lineNo - 1);
      if (htmlBlock) {
        const endLine = doc.line(htmlBlock.endLineIdx + 1);
        const inside = cursorOverlaps(line.from, endLine.to);
        if (!inside) {
          pushCollapsedBlock(
            line.from,
            endLine.to,
            new BlockHtmlWidget(
              htmlBlock.rawHtml,
              htmlBlock.needsIframe,
              allowJs,
              line.from,
              vaultPath,
              relPath
            )
          );
        }
        lineNo = htmlBlock.endLineIdx + 2;
        continue;
      }
    }

    // Single-line block math: $$ x^2 $$
    const singleMath = trimmed.match(/^\$\$((?:(?!\$\$).)+)\$\$$/);
    if (singleMath && singleMath[1].trim()) {
      const tex = singleMath[1].trim();
      const inside = cursorOverlaps(line.from, line.to);
      if (!inside) {
        pushCollapsedBlock(line.from, line.to, new MathWidget(tex, line.from));
      } else {
        const openIdx = line.text.indexOf("$$");
        const closeIdx = line.text.lastIndexOf("$$");
        if (openIdx >= 0) {
          items.push({
            from: line.from + openIdx,
            to: line.from + openIdx + 2,
            deco: Decoration.mark({ class: "cm-rn-syntax" }),
          });
        }
        if (closeIdx > openIdx) {
          items.push({
            from: line.from + closeIdx,
            to: line.from + closeIdx + 2,
            deco: Decoration.mark({ class: "cm-rn-syntax" }),
          });
          decorateMathSyntax(
            line.from + openIdx + 2,
            line.text.slice(openIdx + 2, closeIdx)
          );
        }
        items.push({
          from: line.to,
          to: line.to,
          deco: Decoration.widget({
            widget: new MathWidget(tex, line.from),
            block: true,
            side: 1,
          }),
        });
      }
      lineNo++;
      continue;
    }

    // Multi-line block math: $$ ... $$ (supports content on opening/closing $$ lines)
    if (trimmed.startsWith("$$") && (trimmed === "$$" || !trimmed.endsWith("$$"))) {
      let endLineNo = lineNo + 1;
      const firstInner = trimmed.slice(2).trim();
      const buf: string[] = firstInner ? [firstInner] : [];
      while (endLineNo <= doc.lines && !doc.line(endLineNo).text.trim().endsWith("$$")) {
        buf.push(doc.line(endLineNo).text);
        endLineNo++;
      }
      if (endLineNo <= doc.lines) {
        const endLine = doc.line(endLineNo);
        const lastInner = endLine.text.trim().slice(0, -2).trim();
        if (lastInner) buf.push(lastInner);
        const tex = buf.join("\n").trim();
        const inside = cursorOverlaps(line.from, endLine.to);
        if (!inside && tex) {
          pushCollapsedBlock(line.from, endLine.to, new MathWidget(tex, line.from));
        } else if (tex) {
          items.push({
            from: line.from,
            to: line.to,
            deco: Decoration.mark({ class: "cm-rn-syntax" }),
          });
          for (let k = lineNo + 1; k < endLineNo; k++) {
            const innerLine = doc.line(k);
            decorateMathSyntax(innerLine.from, innerLine.text);
          }
          items.push({
            from: endLine.from,
            to: endLine.to,
            deco: Decoration.mark({ class: "cm-rn-syntax" }),
          });
          items.push({
            from: endLine.to,
            to: endLine.to,
            deco: Decoration.widget({
              widget: new MathWidget(tex, line.from),
              block: true,
              side: 1,
            }),
          });
        }
        lineNo = endLineNo + 1;
        continue;
      }
    }

    // Multi-line block comment: %% ... %%
    if (trimmed === "%%") {
      let endLineNo = lineNo + 1;
      while (endLineNo <= doc.lines && doc.line(endLineNo).text.trim() !== "%%") {
        endLineNo++;
      }
      if (endLineNo <= doc.lines) {
        for (let k = lineNo; k <= endLineNo; k++) {
          const l = doc.line(k);
          items.push({
            from: l.from,
            to: l.from,
            deco: Decoration.line({ class: "cm-rn-comment-line" }),
          });
        }
        lineNo = endLineNo + 1;
        continue;
      }
    }

    // Callout block: > [!type][+-]? Title + following lines (supports lazy continuation until blank line)
    const calloutMatch = line.text.match(/^>\s*\[!([a-zA-Z0-9_-]+)\]([+-])?([^\n]*)$/);
    if (calloutMatch) {
      let endLineNo = lineNo;
      const bodyLines: string[] = [];
      while (endLineNo + 1 <= doc.lines) {
        const nextText = doc.line(endLineNo + 1).text;
        if (nextText.trim() === "" || /^>\s*\[!/.test(nextText)) break;
        endLineNo++;
        bodyLines.push(nextText.replace(/^>\s?/, ""));
      }
      const endLine = doc.line(endLineNo);
      const inside = cursorOverlaps(line.from, endLine.to);
      if (!inside) {
        pushCollapsedBlock(
          line.from,
          endLine.to,
          new CalloutWidget(
            calloutMatch[1].toLowerCase(),
            calloutMatch[3].trim() || defaultCalloutTitle(calloutMatch[1]),
            bodyLines.join("\n"),
            line.from,
            endLine.to,
            calloutMatch[2] ?? "",
            callbacks.getAllowInlineJs?.() ?? false,
            callbacks.getVaultPath(),
            callbacks.getRelPath?.() ?? "",
            callbacks.onOpenWikilink
          )
        );
        lineNo = endLineNo + 1;
        continue;
      } else {
        const canonicalKind = resolveCalloutSpec(calloutMatch[1]).canonical;
        activeCalloutEndLine = Math.max(activeCalloutEndLine, endLineNo);
        activeCalloutKind = canonicalKind;
        for (let k = lineNo; k <= endLineNo; k++) {
          calloutEditingLineNos.set(k, canonicalKind);
        }
        lineNo += 1;
        continue;
      }
    }

    // Embed line: ![[path]]
    const embedMatch = trimmed.match(/^!\[\[([^\]|]+)(?:\|([^\]]+))?\]\]$/);
    if (embedMatch) {
      const src = embedMatch[1].trim();
      const alias = embedMatch[2]?.trim() ?? "";
      const inside = cursorOverlaps(line.from, line.to);
      if (!inside) {
        pushCollapsedBlock(
          line.from,
          line.to,
          new EmbedWidget(src, vaultPath, line.from, allowJs, relPath, alias, vaultFiles)
        );
      } else {
        items.push({
          from: line.to,
          to: line.to,
          deco: Decoration.widget({
            widget: new EmbedWidget(src, vaultPath, line.from, allowJs, relPath, alias, vaultFiles),
            block: true,
            side: 1,
          }),
        });
      }
      lineNo++;
      continue;
    }

    // External markdown image line: ![alt|200](https://...)
    const extImgMatch = trimmed.match(/^!\[([^\]\n]*)\]\((https?:\/\/[^)\s]+)\)$/);
    if (extImgMatch) {
      const inside = cursorOverlaps(line.from, line.to);
      if (!inside) {
        pushCollapsedBlock(
          line.from,
          line.to,
          new ExternalImageWidget(extImgMatch[2], extImgMatch[1], line.from)
        );
        lineNo++;
        continue;
      }
    }

    // Horizontal rule (---, ***, ___)
    if (/^(?:([*\-_])(?:\s*\1){2,})\s*$/.test(trimmed)) {
      if (!cursorOverlaps(line.from, line.to)) {
        pushCollapsedBlock(line.from, line.to, new HrWidget());
        lineNo++;
        continue;
      }
    }

    // Markdown tables render as an interactive widget unless the cursor is
    // inside the block, where the raw markdown stays editable.
    if (line.text.includes("|") && lineNo < doc.lines) {
      const quoteMatch = line.text.match(/^(\s*(?:>\s*)+)/);
      const quotePrefix = quoteMatch ? quoteMatch[1] : "";
      const stripQuote = (raw: string) =>
        quotePrefix && raw.startsWith(quotePrefix)
          ? raw.slice(quotePrefix.length)
          : quotePrefix
            ? raw.replace(/^\s*(?:>\s*)+/, "")
            : raw;
      const inCallout = lineNo <= activeCalloutEndLine;
      const secondLineRaw = doc.line(lineNo + 1).text;
      const separator =
        quotePrefix && !inCallout && !/^\s*>/.test(secondLineRaw)
          ? ""
          : stripQuote(secondLineRaw).trim();
      if (
        /^(\|(?:\s*:?-{3,}:?\s*\|)+|\|?\s*:?-{3,}:?\s*(\|\s*:?-{3,}:?\s*)+\|?)$/.test(
          separator
        )
      ) {
        let endLineNo = lineNo + 1;
        while (endLineNo < doc.lines) {
          const nextRaw = doc.line(endLineNo + 1).text;
          if (quotePrefix && !inCallout && !/^\s*>/.test(nextRaw)) break;
          const next = stripQuote(nextRaw);
          if (!next.trim() || !next.includes("|")) break;
          endLineNo += 1;
        }
        const endLine = doc.line(endLineNo);
        let externalSelect = "";
        if (
          !sel.empty &&
          sel.from < endLine.to &&
          sel.to > line.from &&
          (sel.from < line.from || sel.to > endLine.to)
        ) {
          externalSelect =
            sel.from <= line.from && sel.to >= endLine.to
              ? "all"
              : `${Math.max(sel.from, line.from)}:${Math.min(sel.to, endLine.to)}`;
        }
        pushCollapsedBlock(
          line.from,
          endLine.to,
          new TableWidget(
            doc.sliceString(line.from, endLine.to),
            line.from,
            callbacks.isPreview(),
            externalSelect,
            vaultPath,
            callbacks.onPasteImage,
            relPath,
            quotePrefix,
            inCallout,
            inCallout ? activeCalloutKind : "",
            allowJs,
            callbacks.getVaultEntries
          ),
          "table"
        );
        lineNo = endLineNo + 1;
        continue;
      }
    }

    const lineActive = cursorOverlaps(line.from, line.to);

    // Blockquotes (outside callouts & tables; supports lazy continuation until blank line)
    if (
      lineNo > activeCalloutEndLine &&
      ((/^>\s?/.test(line.text) && !/^>\s*\[!/.test(line.text)) ||
        (lineNo <= activeBlockquoteEndLine && trimmed !== ""))
    ) {
      if (lineNo > activeBlockquoteEndLine) {
        let bEnd = lineNo;
        while (bEnd + 1 <= doc.lines) {
          const nxt = doc.line(bEnd + 1).text;
          if (nxt.trim() === "" || /^>\s*\[!/.test(nxt) || /^(?:#{1,6}\s|```)/.test(nxt.trim())) break;
          bEnd++;
        }
        activeBlockquoteEndLine = bEnd;
      }
      items.push({
        from: line.from,
        to: line.from,
        deco: Decoration.line({ class: "cm-rn-blockquote-line" }),
      });
      const qm = line.text.match(/^>\s?/);
      if (qm) {
        items.push({
          from: line.from,
          to: line.from + qm[0].length,
          deco: lineActive
            ? Decoration.mark({ class: "cm-rn-syntax" })
            : Decoration.replace({}),
        });
      }
    }

    // Footnote definition [^id]: ... and its indented continuation lines (edit mode)
    const fnDefMatch = line.text.match(/^( {0,3})(\[\^[a-zA-Z0-9_-]+\]:)/);
    if (fnDefMatch) {
      let endFn = lineNo;
      while (endFn + 1 <= doc.lines) {
        const nextTxt = doc.line(endFn + 1).text;
        if (/^(?: {4}|\t)/.test(nextTxt)) {
          endFn++;
        } else if (nextTxt.trim() === "") {
          let k = endFn + 2;
          while (k <= doc.lines && doc.line(k).text.trim() === "") k++;
          if (k <= doc.lines && /^(?: {4}|\t)/.test(doc.line(k).text)) {
            endFn++;
          } else {
            break;
          }
        } else {
          break;
        }
      }
      footnoteDefEndLine = Math.max(footnoteDefEndLine, endFn);
      items.push({
        from: line.from,
        to: line.from,
        deco: Decoration.line({ class: "cm-rn-footnote-def-line" }),
      });
      const markerStart = line.from + fnDefMatch[1].length;
      const markerEnd = markerStart + fnDefMatch[2].length;
      items.push({
        from: markerStart,
        to: markerEnd,
        deco: Decoration.mark({ class: "cm-rn-footnote-def-marker" }),
      });
    } else if (lineNo <= footnoteDefEndLine && line.text.trim() !== "") {
      items.push({
        from: line.from,
        to: line.from,
        deco: Decoration.line({ class: "cm-rn-footnote-def-line" }),
      });
      if (!lineActive && !/^[ \t]*(?:[-*+]|\d+[.)])\s/.test(line.text)) {
        const indentMatch = line.text.match(/^(?: {4}|\t)/);
        if (indentMatch) {
          items.push({
            from: line.from,
            to: line.from + indentMatch[0].length,
            deco: Decoration.replace({ widget: new IndentGuideWidget(1) }),
          });
        }
      }
    }

    // Indented code lines (4 spaces or tab, outside lists/callouts/footnotes)
    if (
      lineNo > activeCalloutEndLine &&
      lineNo > footnoteDefEndLine &&
      /^(?: {4}|\t)\S/.test(line.text) &&
      !/^[ \t]*(?:[-*+]|\d+[.)])\s/.test(line.text)
    ) {
      items.push({
        from: line.from,
        to: line.from,
        deco: Decoration.line({ class: "cm-rn-codeblock-line cm-rn-codeblock-indented" }),
      });
      if (!lineActive && !/^[ \t]*(?:[-*+]|\d+[.)])\s/.test(line.text)) {
        const indentMatch = line.text.match(/^(?: {4}|\t)/);
        if (indentMatch) {
          items.push({
            from: line.from,
            to: line.from + indentMatch[0].length,
            deco: Decoration.replace({}),
          });
        }
      }
      lineNo++;
      continue;
    }

    // Headings
    const hMatch = line.text.match(/^(#{1,6})(\s+)(.*)$/);
    if (hMatch) {
      const level = hMatch[1].length;
      items.push({
        from: line.from,
        to: line.from,
        deco: Decoration.line({ class: `cm-rn-h${level}` }),
      });
      const markerEnd = line.from + hMatch[1].length + hMatch[2].length;
      if (!lineActive) {
        items.push({
          from: line.from,
          to: markerEnd,
          deco: Decoration.replace({}),
        });
      } else {
        items.push({
          from: line.from,
          to: markerEnd,
          deco: Decoration.mark({ class: "cm-rn-syntax" }),
        });
      }
    }

    // Lists + Unified Indent Guides + Hanging Indent for wrapped lines
    const listLineMatch = line.text.match(/^([ \t]*)(?:([-*+]\s+)|(\d+[.)]\s+))/);
    if (listLineMatch) {
      const leading = listLineMatch[1];
      const bulletMarker = listLineMatch[2];
      const orderedMarker = listLineMatch[3];
      const markerText = bulletMarker ?? orderedMarker ?? "";
      const expandedLen = leading.replace(/\t/g, "    ").length;
      const indentLevel = expandedLen > 0 ? Math.max(1, Math.round(expandedLen / 3)) : 0;
      const hangParts: string[] = [];

      if (indentLevel > 0 && leading.length > 0 && !cursorOverlaps(line.from, line.from + leading.length)) {
        items.push({
          from: line.from,
          to: line.from + leading.length,
          deco: Decoration.replace({ widget: new IndentGuideWidget(indentLevel) }),
        });
        hangParts.push(`${(indentLevel * 2.35).toFixed(2)}em`);
      } else if (expandedLen > 0) {
        hangParts.push(`${expandedLen}ch`);
      }

      const afterMarker = line.text.slice(leading.length + markerText.length);
      const taskMatch = afterMarker.match(/^(\[([^\]\n])\])(\s+|$)/);
      const taskStatus = taskMatch ? getTaskStatus(taskMatch[2]) : null;
      if (taskMatch && taskStatus) {
        const markerStart = line.from + leading.length;
        const bracketStart = markerStart + markerText.length;
        const bracketEnd = bracketStart + 3;
        const afterSpaceEnd = bracketEnd + taskMatch[3].length;

        if (orderedMarker) {
          const numLabel = orderedMarker.trim();
          const orderedHang = numLabel.length > 3 ? `${numLabel.length}ch + 0.45em` : "2.35em";
          if (!cursorOverlaps(markerStart, bracketStart)) {
            items.push({
              from: markerStart,
              to: bracketStart,
              deco: Decoration.replace({ widget: new OrderedNumWidget(numLabel) }),
            });
            hangParts.push(orderedHang);
          } else {
            items.push({
              from: markerStart,
              to: bracketStart,
              deco: Decoration.mark({
                class: taskStatus.done ? "cm-rn-list-num cm-rn-task-done" : "cm-rn-list-num",
              }),
            });
            hangParts.push(`${orderedMarker.length}ch`);
          }
        }

        // Always replace the marker: leaving it as raw text when the cursor is
        // nearby makes the markdown parser treat `[x]`, `[/]`, ... as links
        // (shortcut reference syntax) and underline them. Editing goes through
        // the right-click status picker instead.
        items.push({
          from: orderedMarker ? bracketStart : markerStart,
          to: afterSpaceEnd,
          deco: Decoration.replace({
            widget:
              taskStatus.marker === "*"
                ? new StarTaskWidget(bracketStart, callbacks)
                : taskStatus.marker === " " || taskStatus.marker === "x"
                  ? new TaskCheckboxWidget(
                      taskStatus.marker === "x",
                      bracketStart,
                      callbacks
                    )
                  : new TaskStatusWidget(
                      taskStatus.marker,
                      taskStatus.label,
                      taskStatus.icon ?? "",
                      taskStatus.done,
                      bracketStart,
                      callbacks
                    ),
          }),
        });
        hangParts.push("1.6em");
        if (taskStatus.done && afterSpaceEnd < line.to) {
          items.push({
            from: afterSpaceEnd,
            to: line.to,
            deco: Decoration.mark({ class: "cm-rn-task-done" }),
          });
        }
      } else if (bulletMarker) {
        const bStart = line.from + leading.length;
        const bEnd = bStart + bulletMarker.length;
        if (!cursorOverlaps(bStart, bEnd)) {
          items.push({
            from: bStart,
            to: bEnd,
            deco: Decoration.replace({ widget: new BulletWidget() }),
          });
          hangParts.push("2.35em");
        } else {
          items.push({
            from: bStart,
            to: bEnd,
            deco: Decoration.mark({ class: "cm-rn-syntax" }),
          });
          hangParts.push(`${bulletMarker.length}ch`);
        }
      } else if (orderedMarker) {
        const oStart = line.from + leading.length;
        const oEnd = oStart + orderedMarker.length;
        const numLabel = orderedMarker.trim();
        const orderedHang = numLabel.length > 3 ? `${numLabel.length}ch + 0.45em` : "2.35em";
        if (!cursorOverlaps(oStart, oEnd)) {
          items.push({
            from: oStart,
            to: oEnd,
            deco: Decoration.replace({ widget: new OrderedNumWidget(numLabel) }),
          });
          hangParts.push(orderedHang);
        } else {
          items.push({
            from: oStart,
            to: oEnd,
            deco: Decoration.mark({ class: "cm-rn-list-num" }),
          });
          hangParts.push(`${orderedMarker.length}ch`);
        }
      }

      if (hangParts.length > 0) {
        items.push({
          from: line.from,
          to: line.from,
          deco: Decoration.line({
            class: "cm-rn-list-line",
            attributes: {
              style: `--rn-list-hang: calc(${hangParts.join(" + ")});`,
            },
          }),
        });
      }
    }

    const protectedRanges: Array<{ from: number; to: number }> = [];
    const overlapsProtected = (from: number, to: number) =>
      protectedRanges.some((r) => Math.max(from, r.from) < Math.min(to, r.to));
    const crossesProtected = (from: number, to: number) =>
      protectedRanges.some(
        (r) => Math.max(from, r.from) < Math.min(to, r.to) && !(from < r.from && to > r.to)
      );

    // Pre-scan collapsed inline footnotes ^[...] in preview so inline code inside doesn't split the widget
    const collapsedInlineFnRanges: Array<{ from: number; to: number }> = [];
    if (preview) {
      const preScanRe =
        /(`[^`\n]*`)|\^\[((?:[^\[\]\n`]|`[^`\n]*`|\[[^\]\n]*\])+)\]/g;
      let pm: RegExpExecArray | null;
      while ((pm = preScanRe.exec(line.text)) !== null) {
        if (pm[1] !== undefined || pm[2] === undefined) continue;
        const start = line.from + pm.index;
        const end = start + pm[0].length;
        collapsedInlineFnRanges.push({ from: start, to: end });
      }
    }

    // Inline code `...`
    const codeRe = /`([^`]+)`/g;
    let cm: RegExpExecArray | null;
    while ((cm = codeRe.exec(line.text)) !== null) {
      const start = line.from + cm.index;
      const end = start + cm[0].length;
      if (
        collapsedInlineFnRanges.some((r) => start >= r.from && end <= r.to)
      ) {
        continue;
      }
      protectedRanges.push({ from: start, to: end });
      const execInline = /^(sql|js):[ \t]+(\S.*)$/.exec(cm[1]);
      if (execInline) {
        if (!cursorOverlaps(start, end)) {
          const entriesNow = callbacks.getVaultEntries?.() ?? [];
          items.push({
            from: start, to: end,
            deco: Decoration.replace({
              widget: new ExecInlineWidget(
                execInline[1] as "sql" | "js", execInline[2].trim(), start, vaultPath, relPath, allowJs,
                entriesNow.map((e) => e.relPath).join("|"), entriesNow
              ),
            }),
          });
        } else {
          items.push({
            from: start + 1,
            to: end - 1,
            deco: Decoration.mark({ class: "cm-rn-code" }),
          });
        }
        continue;
      }
      items.push({
        from: start + 1,
        to: end - 1,
        deco: Decoration.mark({ class: "cm-rn-code" }),
      });
      if (!lineActive) {
        items.push({ from: start, to: start + 1, deco: Decoration.replace({}) });
        items.push({ from: end - 1, to: end, deco: Decoration.replace({}) });
      }
    }

    // Inline-line display/block math $$ ... $$ (e.g. inside list items or text)
    const displayMathRe = /(?<!\\)\$\$((?:\\.|(?!\$\$)[^\n])+?)\$\$/g;
    let dm: RegExpExecArray | null;
    while ((dm = displayMathRe.exec(line.text)) !== null) {
      const start = line.from + dm.index;
      const end = start + dm[0].length;
      const tex = dm[1].trim();
      if (!tex || overlapsProtected(start, end)) continue;
      protectedRanges.push({ from: start, to: end });
      if (!cursorOverlaps(start, end)) {
        items.push({
          from: start,
          to: end,
          deco: Decoration.replace({ widget: new MathWidget(tex, start, "inline-block") }),
        });
      } else {
        items.push({
          from: start,
          to: start + 2,
          deco: Decoration.mark({ class: "cm-rn-syntax" }),
        });
        decorateMathSyntax(start + 2, dm[1]);
        items.push({
          from: end - 2,
          to: end,
          deco: Decoration.mark({ class: "cm-rn-syntax" }),
        });
        items.push({
          from: line.to,
          to: line.to,
          deco: Decoration.widget({
            widget: new MathWidget(tex, start, "block"),
            block: true,
            side: 1,
          }),
        });
      }
    }

    // Inline math $...$ (no whitespace immediately after opening $ or before closing $)
    for (const mm of findInlineMathMatches(line.text)) {
      const start = line.from + mm.index;
      const end = start + mm.length;
      if (overlapsProtected(start, end)) continue;
      protectedRanges.push({ from: start, to: end });
      if (!cursorOverlaps(start, end)) {
        items.push({
          from: start,
          to: end,
          deco: Decoration.replace({ widget: new MathWidget(mm.tex, start, "inline") }),
        });
      } else {
        items.push({
          from: start,
          to: start + 1,
          deco: Decoration.mark({ class: "cm-rn-syntax" }),
        });
        decorateMathSyntax(start + 1, mm.tex);
        items.push({
          from: end - 1,
          to: end,
          deco: Decoration.mark({ class: "cm-rn-syntax" }),
        });
      }
    }

    // Inline HTML tags (<span ...>...</span>, <mark>...</mark>, <svg>...</svg>, <br>, ...)
    const lineBlocked: Array<[number, number]> = [];
    for (const r of protectedRanges) {
      if (r.to > line.from && r.from < line.to) {
        lineBlocked.push([
          Math.max(0, r.from - line.from),
          Math.min(line.length, r.to - line.from),
        ]);
      }
    }
    for (const span of findInlineHtmlSpans(line.text, lineBlocked)) {
      const start = line.from + span.from;
      const end = line.from + span.to;
      if (overlapsProtected(start, end)) continue;
      protectedRanges.push({ from: start, to: end });
      if (!cursorOverlaps(start, end)) {
        items.push({
          from: start,
          to: end,
          deco: Decoration.replace({
            widget: new InlineHtmlWidget(span.html, allowJs, start, vaultPath, relPath),
          }),
        });
      }
    }

    // Inline comments %%...%% (kept visible in Live Preview)
    const commentRe = /%%([^%\n]+)%%/g;
    let cmtMatch: RegExpExecArray | null;
    while ((cmtMatch = commentRe.exec(line.text)) !== null) {
      const start = line.from + cmtMatch.index;
      const end = start + cmtMatch[0].length;
      if (overlapsProtected(start, end)) continue;
      protectedRanges.push({ from: start, to: end });
      items.push({
        from: start,
        to: end,
        deco: Decoration.mark({ class: "cm-rn-comment" }),
      });
    }

    // Inline footnotes [^id] and ^[inline]
    const insideProtected = (pos: number) =>
      protectedRanges.some((r) => pos >= r.from && pos < r.to);
    const fnRefRe =
      /\[\^([a-zA-Z0-9_-]+)\](?!:)|\^\[((?:[^\[\]\n`]|`[^`\n]*`|\[[^\]\n]*\])+)\]/g;
    let fnm: RegExpExecArray | null;
    while ((fnm = fnRefRe.exec(line.text)) !== null) {
      const start = line.from + fnm.index;
      const end = start + fnm[0].length;
      if (insideProtected(start) || insideProtected(end - 1)) continue;
      protectedRanges.push({ from: start, to: end });
      if (!preview) {
        items.push({
          from: start,
          to: end,
          deco: Decoration.mark({ class: "cm-rn-footnote-syntax" }),
        });
        continue;
      }
      if (fnm[1]) {
        const refId = fnm[1];
        const def = fnDefs.get(refId);
        const item = fnItemById.get(refId);
        if (def) {
          const label = item ? String(item.num) : refId;
          const isFirstRef = item ? item.refPos === start : false;
          items.push({
            from: start,
            to: end,
            deco: Decoration.replace({
              widget: new FootnoteRefWidget(
                label,
                start,
                def.pos,
                def.text,
                item?.id ?? refId,
                isFirstRef,
                true,
                allowJs,
                callbacks.onJumpToFootnote
              ),
            }),
          });
        } else {
          items.push({
            from: start,
            to: end,
            deco: Decoration.mark({ class: "cm-rn-footnote-syntax" }),
          });
        }
      } else if (fnm[2] !== undefined) {
        inlineFootnoteCount++;
        const item = inlineFnByPos.get(start);
        items.push({
          from: start,
          to: end,
          deco: Decoration.replace({
            widget: new FootnoteRefWidget(
              String(item?.num ?? inlineFootnoteCount),
              start,
              start,
              fnm[2].trim(),
              item?.id ?? `inline-${inlineFootnoteCount}`,
              true,
              true,
              allowJs,
              callbacks.onJumpToFootnote
            ),
          }),
        });
      }
    }

    // Inline highlights ==...==
    const highlightRe = /==([^=\n]+)==/g;
    let hm: RegExpExecArray | null;
    while ((hm = highlightRe.exec(line.text)) !== null) {
      const start = line.from + hm.index;
      const end = start + hm[0].length;
      if (crossesProtected(start, end)) continue;
      items.push({
        from: start + 2,
        to: end - 2,
        deco: Decoration.mark({ class: "cm-rn-highlight" }),
      });
      if (!lineActive) {
        items.push({ from: start, to: start + 2, deco: Decoration.replace({}) });
        items.push({ from: end - 2, to: end, deco: Decoration.replace({}) });
      } else {
        items.push({
          from: start,
          to: start + 2,
          deco: Decoration.mark({ class: "cm-rn-syntax" }),
        });
        items.push({
          from: end - 2,
          to: end,
          deco: Decoration.mark({ class: "cm-rn-syntax" }),
        });
      }
    }

    // Inline bold **...** and __...__
    const boldRe = /\*\*([^*]+)\*\*|(?<![\w\\])__([^_\n]+?)__(?!\w)/g;
    let bm: RegExpExecArray | null;
    while ((bm = boldRe.exec(line.text)) !== null) {
      const start = line.from + bm.index;
      const end = start + bm[0].length;
      if (crossesProtected(start, end)) continue;
      items.push({
        from: start + 2,
        to: end - 2,
        deco: Decoration.mark({ class: "cm-rn-bold" }),
      });
      if (!lineActive) {
        items.push({ from: start, to: start + 2, deco: Decoration.replace({}) });
        items.push({ from: end - 2, to: end, deco: Decoration.replace({}) });
      } else {
        items.push({
          from: start,
          to: start + 2,
          deco: Decoration.mark({ class: "cm-rn-syntax" }),
        });
        items.push({
          from: end - 2,
          to: end,
          deco: Decoration.mark({ class: "cm-rn-syntax" }),
        });
      }
    }

    // Inline italic *...* and _..._
    const italicRe = /(?<!\*)\*([^*]+)\*(?!\*)|(?<![\w\\*])_([^_\n]+?)_(?![\w*])/g;
    let im: RegExpExecArray | null;
    while ((im = italicRe.exec(line.text)) !== null) {
      const start = line.from + im.index;
      const end = start + im[0].length;
      if (crossesProtected(start, end)) continue;
      items.push({
        from: start + 1,
        to: end - 1,
        deco: Decoration.mark({ class: "cm-rn-italic" }),
      });
      if (!lineActive) {
        items.push({ from: start, to: start + 1, deco: Decoration.replace({}) });
        items.push({ from: end - 1, to: end, deco: Decoration.replace({}) });
      } else {
        items.push({
          from: start,
          to: start + 1,
          deco: Decoration.mark({ class: "cm-rn-syntax" }),
        });
        items.push({
          from: end - 1,
          to: end,
          deco: Decoration.mark({ class: "cm-rn-syntax" }),
        });
      }
    }

    // Inline strikethrough ~~...~~
    const strikeRe = /~~([^~]+)~~/g;
    let sm: RegExpExecArray | null;
    while ((sm = strikeRe.exec(line.text)) !== null) {
      const start = line.from + sm.index;
      const end = start + sm[0].length;
      if (crossesProtected(start, end)) continue;
      items.push({
        from: start + 2,
        to: end - 2,
        deco: Decoration.mark({ class: "cm-rn-strike" }),
      });
      if (!lineActive) {
        items.push({ from: start, to: start + 2, deco: Decoration.replace({}) });
        items.push({ from: end - 2, to: end, deco: Decoration.replace({}) });
      } else {
        items.push({
          from: start,
          to: start + 2,
          deco: Decoration.mark({ class: "cm-rn-syntax" }),
        });
        items.push({
          from: end - 2,
          to: end,
          deco: Decoration.mark({ class: "cm-rn-syntax" }),
        });
      }
    }

    // Inline embeds ![[path|alias]] mid-line
    const inlineEmbedRe = /!\[\[([^\]|\n]+)(?:\|([^\]\n]+))?\]\]/g;
    let iem: RegExpExecArray | null;
    while ((iem = inlineEmbedRe.exec(line.text)) !== null) {
      const start = line.from + iem.index;
      const end = start + iem[0].length;
      if (overlapsProtected(start, end)) continue;
      protectedRanges.push({ from: start, to: end });
      const rawTarget = iem[1].trim();
      const alias = iem[2]?.trim() ?? "";
      if (!cursorOverlaps(start, end)) {
        items.push({
          from: start,
          to: end,
          deco: Decoration.replace({
            widget: new EmbedWidget(rawTarget, vaultPath, start, allowJs, relPath, alias, vaultFiles),
          }),
        });
      }
    }

    // Inline wikilinks [[target]] or [[target|alias]]
    const wikiRe = /\[\[([^\]|]+)(?:\|([^\]]+))?\]\]/g;
    let wm: RegExpExecArray | null;
    while ((wm = wikiRe.exec(line.text)) !== null) {
      const start = line.from + wm.index;
      const end = start + wm[0].length;
      if (overlapsProtected(start, end)) continue;
      const target = wm[1].trim();
      const hasAlias = wm[2] !== undefined;
      if (!lineActive) {
        let labelStart = start + 2;
        if (hasAlias) {
          labelStart = start + 2 + wm[1].length + 1;
        } else if (target.includes("/") && !target.startsWith("#")) {
          labelStart = start + 2 + wm[1].lastIndexOf("/") + 1;
        }
        items.push({ from: start, to: labelStart, deco: Decoration.replace({}) });
        items.push({
          from: labelStart,
          to: end - 2,
          deco: Decoration.mark({
            class: "cm-rn-wikilink",
            attributes: { "data-rn-link": "wikilink", "data-rn-wikilink": target },
          }),
        });
        items.push({ from: end - 2, to: end, deco: Decoration.replace({}) });
      } else {
        items.push({
          from: start,
          to: start + 2,
          deco: Decoration.mark({ class: "cm-rn-syntax" }),
        });
        items.push({
          from: start + 2,
          to: end - 2,
          deco: Decoration.mark({
            class: "cm-rn-wikilink",
            attributes: { "data-rn-link": "wikilink", "data-rn-wikilink": target },
          }),
        });
        items.push({
          from: end - 2,
          to: end,
          deco: Decoration.mark({ class: "cm-rn-syntax" }),
        });
      }
    }

    // Inline markdown links [label](href)
    const mdLinkRe = /(?<!!)\[([^\]\n]+)\]\((?:<([^>\n]+)>|([^)\s\n]+))(?:\s+["'][^"']*["'])?\)/g;
    let lm: RegExpExecArray | null;
    while ((lm = mdLinkRe.exec(line.text)) !== null) {
      const start = line.from + lm.index;
      const end = start + lm[0].length;
      if (overlapsProtected(start, end)) continue;
      protectedRanges.push({ from: start, to: end });
      const labelLen = lm[1].length;
      const rawHref = (lm[2] ?? lm[3] ?? "").trim();
      const obsidianTarget = parseObsidianOpenUri(rawHref);
      let vaultTarget: string | null = obsidianTarget;
      if (!vaultTarget && rawHref && !rawHref.startsWith("#") && !/^[a-z][a-z0-9+.-]*:/i.test(rawHref)) {
        try {
          vaultTarget = decodeURIComponent(rawHref);
        } catch {
          vaultTarget = rawHref;
        }
      }
      const attrs: Record<string, string> = vaultTarget
        ? { "data-rn-link": "vault", "data-rn-vault-href": vaultTarget }
        : { "data-rn-link": "external", "data-rn-external-href": rawHref };
      if (!lineActive) {
        items.push({ from: start, to: start + 1, deco: Decoration.replace({}) });
        items.push({
          from: start + 1,
          to: start + 1 + labelLen,
          deco: Decoration.mark({ class: "cm-rn-wikilink", attributes: attrs }),
        });
        items.push({ from: start + 1 + labelLen, to: end, deco: Decoration.replace({}) });
      } else {
        items.push({
          from: start,
          to: start + 1,
          deco: Decoration.mark({ class: "cm-rn-syntax" }),
        });
        items.push({
          from: start + 1,
          to: start + 1 + labelLen,
          deco: Decoration.mark({ class: "cm-rn-wikilink", attributes: attrs }),
        });
        items.push({
          from: start + 1 + labelLen,
          to: end,
          deco: Decoration.mark({ class: "cm-rn-syntax" }),
        });
      }
    }

    // Bare URLs http(s)://...
    const bareUrlRe = /\bhttps?:\/\/[^\s<>()]+/g;
    let um: RegExpExecArray | null;
    while ((um = bareUrlRe.exec(line.text)) !== null) {
      const start = line.from + um.index;
      const end = start + um[0].length;
      if (overlapsProtected(start, end)) continue;
      items.push({
        from: start,
        to: end,
        deco: Decoration.mark({
          class: "cm-rn-wikilink",
          attributes: { "data-rn-link": "external", "data-rn-external-href": um[0] },
        }),
      });
    }

    // Trailing block ID (^block-id)
    const blockIdMatch = line.text.match(/(?:^|\s)(\^[a-zA-Z0-9_-]+)\s*$/);
    if (blockIdMatch) {
      const idx = line.text.lastIndexOf(blockIdMatch[1]);
      if (idx >= 0) {
        const start = line.from + idx;
        const end = start + blockIdMatch[1].length;
        if (!overlapsProtected(start, end)) {
          items.push({
            from: start,
            to: end,
            deco: Decoration.mark({ class: "cm-rn-block-id" }),
          });
        }
      }
    }

    // Backslash escapes (\-, \*, \#, ...) hidden when not editing the line
    if (!lineActive) {
      const escRe = /\\([\\`*_{}[\]()#+\-.!~=|])/g;
      let em: RegExpExecArray | null;
      while ((em = escRe.exec(line.text)) !== null) {
        const start = line.from + em.index;
        if (overlapsProtected(start, start + 2)) continue;
        items.push({
          from: start,
          to: start + 1,
          deco: Decoration.replace({}),
        });
      }
    }

    lineNo++;
  }

  for (const [k, calloutKind] of calloutEditingLineNos) {
    const l = doc.line(k);
    if (collapsedBlocks.some((b) => l.from >= b.from && l.from <= b.to)) {
      continue;
    }
    items.push({
      from: l.from,
      to: l.from,
      deco: Decoration.line({
        class: "cm-rn-callout-editing",
        attributes: { "data-rn-callout": calloutKind },
      }),
    });
  }

  items.sort(
    (a, b) =>
      a.from - b.from ||
      a.deco.startSide - b.deco.startSide ||
      a.to - b.to
  );
  const builder = new RangeSetBuilder<Decoration>();
  for (const item of items) {
    builder.add(item.from, item.to, item.deco);
  }
  return {
    decorations: builder.finish(),
    collapsedBlocks,
    footnotes,
  };
}

function enterCollapsedBlock(
  view: EditorView,
  field: StateField<LivePreviewState>,
  callbacks: LivePreviewCallbacks,
  direction: "down" | "up" | "right" | "left"
): boolean {
  if (view.state.readOnly || callbacks.isPreview()) return false;
  const sel = view.state.selection.main;
  if (!sel.empty) return false;

  const { collapsedBlocks } = view.state.field(field);
  if (collapsedBlocks.length === 0) return false;

  const doc = view.state.doc;
  const curLine = doc.lineAt(sel.head);

  if (direction === "down" || direction === "right") {
    if (curLine.number >= doc.lines) return false;
    if (direction === "right" && sel.head !== curLine.to) return false;
    if (direction === "down") {
      const headCoords = view.coordsAtPos(sel.head);
      const endCoords = view.coordsAtPos(curLine.to, -1);
      if (headCoords && endCoords && headCoords.bottom < endCoords.bottom - 4) {
        return false;
      }
    }
    const nextLine = doc.line(curLine.number + 1);
    const block = collapsedBlocks.find(
      (b) => b.from <= nextLine.from && b.to >= nextLine.from
    );
    if (!block) return false;
    if (block.kind === "table") {
      const coords = view.coordsAtPos(sel.head);
      const clientX = coords?.left ?? null;
      if (focusTableFromOutside(view, block.from, direction, clientX)) {
        return true;
      }
      view.dispatch({
        selection: { anchor: nextLine.from },
        scrollIntoView: true,
      });
      requestAnimationFrame(() => {
        focusTableFromOutside(view, block.from, direction, clientX);
      });
      return true;
    }
    const col = direction === "right" ? 0 : sel.head - curLine.from;
    const anchor = nextLine.from + Math.min(col, nextLine.length);
    view.dispatch({
      selection: { anchor },
      scrollIntoView: true,
    });
    return true;
  }

  if (curLine.number <= 1) return false;
  if (direction === "left" && sel.head !== curLine.from) return false;
  if (direction === "up") {
    const headCoords = view.coordsAtPos(sel.head);
    const startCoords = view.coordsAtPos(curLine.from, 1);
    if (headCoords && startCoords && headCoords.top > startCoords.top + 4) {
      return false;
    }
  }
  const prevLine = doc.line(curLine.number - 1);
  const block = collapsedBlocks.find(
    (b) => b.from <= prevLine.to && b.to >= prevLine.to
  );
  if (!block) return false;
  if (block.kind === "table") {
    const coords = view.coordsAtPos(sel.head);
    const clientX = coords?.left ?? null;
    if (focusTableFromOutside(view, block.from, direction, clientX)) {
      return true;
    }
    view.dispatch({
      selection: { anchor: prevLine.to },
      scrollIntoView: true,
    });
    requestAnimationFrame(() => {
      focusTableFromOutside(view, block.from, direction, clientX);
    });
    return true;
  }
  const col = sel.head - curLine.from;
  const anchor =
    direction === "left"
      ? prevLine.to
      : prevLine.from + Math.min(col, prevLine.length);
  view.dispatch({
    selection: { anchor },
    scrollIntoView: true,
  });
  return true;
}

function exitEmptyQuoteLine(
  view: EditorView,
  callbacks: LivePreviewCallbacks
): boolean {
  if (view.state.readOnly || callbacks.isPreview()) return false;
  const sel = view.state.selection.main;
  if (!sel.empty) return false;

  const line = view.state.doc.lineAt(sel.head);
  if (!/^[ \t]*(?:>[ \t]*)+$/.test(line.text)) return false;

  const lastQuoteIdx = line.text.lastIndexOf(">");
  if (lastQuoteIdx < 0 || sel.head < line.from + lastQuoteIdx + 1) return false;

  const quoteCount = (line.text.match(/>/g) ?? []).length;
  const replacement =
    quoteCount > 1 ? `${line.text.slice(0, lastQuoteIdx).trimEnd()} ` : "";

  view.dispatch({
    changes: { from: line.from, to: line.to, insert: replacement },
    selection: { anchor: line.from + replacement.length },
    scrollIntoView: true,
    userEvent: "input",
  });
  return true;
}

function footnotesEqual(a: PreviewFootnoteItem[], b: PreviewFootnoteItem[]): boolean {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) {
    if (
      a[i].id !== b[i].id ||
      a[i].num !== b[i].num ||
      a[i].rawMarkdown !== b[i].rawMarkdown ||
      a[i].refPos !== b[i].refPos
    ) {
      return false;
    }
  }
  return true;
}

export function createLivePreviewExtension(
  callbacks: LivePreviewCallbacks
): Extension {
  const field = StateField.define<LivePreviewState>({
    create(state) {
      return buildDecorations(state, callbacks);
    },
    update(value, tr) {
      if (
        tr.docChanged ||
        tr.selection ||
        tr.effects.some((e) => e.is(refreshPreviewEffect))
      ) {
        return buildDecorations(tr.state, callbacks);
      }
      return value;
    },
    provide(f) {
      return EditorView.decorations.from(f, (v) => v.decorations);
    },
  });

  const highlightField = StateField.define<{
    lineFrom: number;
    key: number;
    decos: DecorationSet;
  } | null>({
    create: () => null,
    update(value, tr) {
      for (const e of tr.effects) {
        if (e.is(highlightFootnoteLineEffect)) {
          if (!e.value) return null;
          const pos = Math.max(0, Math.min(e.value.pos, tr.state.doc.length));
          const line = tr.state.doc.lineAt(pos);
          return {
            lineFrom: line.from,
            key: e.value.key,
            decos: Decoration.set([
              Decoration.line({
                class: "is-fn-highlighted",
                attributes: { "data-rn-fn-flash": String(e.value.key) },
              }).range(line.from),
            ]),
          };
        }
      }
      if (value && tr.docChanged) {
        const mapped = tr.changes.mapPos(value.lineFrom, 1);
        const line = tr.state.doc.lineAt(
          Math.max(0, Math.min(mapped, tr.state.doc.length))
        );
        return {
          lineFrom: line.from,
          key: value.key,
          decos: Decoration.set([
            Decoration.line({
              class: "is-fn-highlighted",
              attributes: { "data-rn-fn-flash": String(value.key) },
            }).range(line.from),
          ]),
        };
      }
      return value;
    },
    provide: (f) => EditorView.decorations.from(f, (v) => v?.decos ?? Decoration.none),
  });

  let lastEmittedFootnotes: PreviewFootnoteItem[] = [];
  const footnoteSyncPlugin = ViewPlugin.define((view) => {
    const initial = view.state.field(field).footnotes;
    lastEmittedFootnotes = initial;
    if (callbacks.onFootnotesChange) {
      queueMicrotask(() => callbacks.onFootnotesChange?.(initial));
    }
    return {
      update(update) {
        const next = update.state.field(field).footnotes;
        if (!footnotesEqual(lastEmittedFootnotes, next)) {
          lastEmittedFootnotes = next;
          callbacks.onFootnotesChange?.(next);
        }
      },
    };
  });

  const navAndQuoteKeymap = Prec.highest(
    keymap.of([
      {
        key: "ArrowDown",
        run: (view) => enterCollapsedBlock(view, field, callbacks, "down"),
      },
      {
        key: "ArrowUp",
        run: (view) => enterCollapsedBlock(view, field, callbacks, "up"),
      },
      {
        key: "ArrowRight",
        run: (view) => enterCollapsedBlock(view, field, callbacks, "right"),
      },
      {
        key: "ArrowLeft",
        run: (view) => enterCollapsedBlock(view, field, callbacks, "left"),
      },
      {
        key: "Enter",
        run: (view) => exitEmptyQuoteLine(view, callbacks),
      },
    ])
  );

  const clickHandler = EditorView.domEventHandlers({
    mousedown(event) {
      const target = event.target as HTMLElement | null;
      const wikiEl = target?.closest<HTMLElement>("[data-rn-wikilink]");
      if (wikiEl?.dataset.rnWikilink) {
        if (callbacks.isPreview() || event.ctrlKey || event.metaKey) {
          event.preventDefault();
          callbacks.onOpenWikilink(wikiEl.dataset.rnWikilink);
          return true;
        }
      }
      const vaultAnchor = target?.closest<HTMLAnchorElement>("a[data-rn-vault-href]");
      if (vaultAnchor?.dataset.rnVaultHref) {
        event.preventDefault();
        callbacks.onOpenWikilink(vaultAnchor.dataset.rnVaultHref);
        return true;
      }
      const mdVaultEl = target?.closest<HTMLElement>("[data-rn-vault-href]");
      if (mdVaultEl?.dataset.rnVaultHref && (callbacks.isPreview() || event.ctrlKey || event.metaKey)) {
        event.preventDefault();
        callbacks.onOpenWikilink(mdVaultEl.dataset.rnVaultHref);
        return true;
      }
      const extEl = target?.closest<HTMLElement>("[data-rn-external-href]");
      if (extEl?.dataset.rnExternalHref && (callbacks.isPreview() || event.ctrlKey || event.metaKey)) {
        event.preventDefault();
        window.open(extEl.dataset.rnExternalHref, "_blank", "noopener,noreferrer");
        return true;
      }
      return false;
    },
  });

  return [field, highlightField, footnoteSyncPlugin, navAndQuoteKeymap, clickHandler];
}
