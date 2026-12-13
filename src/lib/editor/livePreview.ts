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
  WidgetType,
  keymap,
  type DecorationSet,
} from "@codemirror/view";
import katex from "katex";
import { readVaultBinaryDataUrl, readVaultFile } from "$lib/api/vault";
import {
  buildSandboxedHtmlSrcdoc,
  findInlineHtmlSpans,
  installIframeHeightListener,
  nextIframeId,
  registerIframeContext,
  resolveDomVaultAssets,
  resolveHtmlStringAssets,
  resolveVaultRelPath,
  sanitizeHtmlForNoJs,
  scanHtmlBlock,
} from "$lib/markdown/htmlUtils";
import {
  findInlineMathMatches,
  renderCustomComponentBlock,
  renderMarkdownToHtml,
} from "$lib/markdown/renderer";
import { getTaskStatus, type TaskStatus } from "$lib/markdown/taskStatus";
import { focusTableFromOutside, TableWidget } from "./tableWidget";

export interface LivePreviewCallbacks {
  getVaultPath: () => string;
  getRelPath?: () => string;
  isPreview: () => boolean;
  getAllowInlineJs?: () => boolean;
  onOpenWikilink: (target: string) => void;
  onToggleReadOnlyCheckbox: (bracketFrom: number, nextChar: string) => void;
  onPasteImage?: (file: File) => Promise<string | null>;
}

export const refreshPreviewEffect = StateEffect.define<null>();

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
      other.allowInlineJs === this.allowInlineJs &&
      other.vaultPath === this.vaultPath &&
      other.relPath === this.relPath
    );
  }

  toDOM(view: EditorView) {
    const wrap = document.createElement("div");
    wrap.className = "cm-rn-block-wrap cm-rn-callout-wrap";
    const card = document.createElement("div");
    card.className = "rn-callout cm-rn-callout-widget";
    card.setAttribute("data-rn-callout", this.kind);
    const titleEl = document.createElement("div");
    titleEl.className = "rn-callout-title";
    titleEl.textContent = this.title;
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
    wrap.addEventListener("mousedown", (e) => {
      const target = e.target instanceof HTMLElement ? e.target : null;
      const wikilink = target?.closest<HTMLElement>("[data-rn-wikilink]");
      if (wikilink) {
        e.preventDefault();
        e.stopPropagation();
        const dest = wikilink.getAttribute("data-rn-wikilink");
        if (dest) this.onOpenWikilink(dest);
        return;
      }
      if (target?.closest("a[href]")) {
        e.stopPropagation();
        return;
      }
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
    readonly relPath = ""
  ) {
    super();
  }

  eq(other: EmbedWidget) {
    return (
      other.src === this.src &&
      other.vaultPath === this.vaultPath &&
      other.sourcePos === this.sourcePos &&
      other.allowJs === this.allowJs &&
      other.relPath === this.relPath
    );
  }

  toDOM(view: EditorView) {
    const wrap = document.createElement("div");
    wrap.className = "cm-rn-block-wrap cm-rn-embed-wrap";
    const widget = document.createElement("div");
    widget.className = "rn-embed cm-rn-embed-widget";

    const body = document.createElement("div");
    body.className = "rn-embed-body";
    body.textContent = `Loading ${this.src}…`;
    widget.append(body);
    wrap.appendChild(widget);

    wrap.addEventListener("mousedown", (e) => {
      if (view.state.readOnly) return;
      const target = e.target as HTMLElement | null;
      if (target?.closest("iframe, video, audio, a, button")) return;
      e.preventDefault();
      e.stopPropagation();
      view.dispatch({
        selection: { anchor: this.sourcePos },
        scrollIntoView: true,
      });
      view.focus();
    });

    const ext = this.src.split(".").pop()?.toLowerCase() ?? "";
    const vp = this.vaultPath;
    const src = this.src;

    (async () => {
      try {
        if (ext === "html" || ext === "htm") {
          const resolvedSrc = resolveVaultRelPath(this.relPath, src) ?? src;
          const rawHtml = await readVaultFile(vp, resolvedSrc);
          const frameId = nextIframeId("rn-cm-embed");
          registerIframeContext(frameId, vp, resolvedSrc);
          const { srcdoc, hadBlockedJs } = buildSandboxedHtmlSrcdoc(
            rawHtml,
            this.allowJs,
            frameId
          );
          const finalDoc = this.allowJs
            ? srcdoc
            : await resolveHtmlStringAssets(srcdoc, vp, resolvedSrc);
          const iframe = document.createElement("iframe");
          iframe.setAttribute("sandbox", this.allowJs ? "allow-scripts" : "");
          iframe.setAttribute("data-rn-iframe-id", frameId);
          iframe.setAttribute("title", src);
          iframe.srcdoc = finalDoc;
          iframe.addEventListener("load", () => view.requestMeasure());
          if (hadBlockedJs) {
            const notice = document.createElement("div");
            notice.className = "rn-js-blocked";
            notice.textContent = "JavaScript is disabled (enable in Settings → Security)";
            body.replaceChildren(notice, iframe);
          } else {
            body.replaceChildren(iframe);
          }
        } else if (ext === "svg") {
          const rawSvg = await readVaultFile(vp, src);
          body.innerHTML = rawSvg;
        } else if (["png", "jpg", "jpeg", "gif", "webp", "avif"].includes(ext)) {
          const dataUrl = await readVaultBinaryDataUrl(vp, src);
          const img = document.createElement("img");
          img.src = dataUrl;
          img.alt = src;
          img.addEventListener("load", () => view.requestMeasure());
          body.replaceChildren(img);
        } else if (["mp4", "webm", "mov"].includes(ext)) {
          const dataUrl = await readVaultBinaryDataUrl(vp, src);
          const video = document.createElement("video");
          video.src = dataUrl;
          video.controls = true;
          video.addEventListener("loadedmetadata", () => view.requestMeasure());
          body.replaceChildren(video);
        } else if (["mp3", "wav", "ogg", "m4a"].includes(ext)) {
          const dataUrl = await readVaultBinaryDataUrl(vp, src);
          const audio = document.createElement("audio");
          audio.src = dataUrl;
          audio.controls = true;
          body.replaceChildren(audio);
        } else if (ext === "pdf") {
          const dataUrl = await readVaultBinaryDataUrl(vp, src);
          const frame = document.createElement("iframe");
          frame.src = dataUrl;
          frame.title = src;
          body.replaceChildren(frame);
        } else {
          const notePath = src.endsWith(".md") ? src : `${src}.md`;
          const rawMd = await readVaultFile(vp, notePath);
          const sub = renderMarkdownToHtml(rawMd);
          const div = document.createElement("div");
          div.style.padding = "0.75rem 1rem";
          div.innerHTML = sub.html;
          body.replaceChildren(div);
        }
      } catch (err) {
        body.textContent = `Could not load "${src}": ${String(err)}`;
      } finally {
        view.requestMeasure();
      }
    })();

    return wrap;
  }

  ignoreEvent(event: Event) {
    const target = event.target as HTMLElement | null;
    return !!target?.closest("iframe, video, audio, a, button");
  }
}

function isInteractiveHtmlTarget(target: HTMLElement | null): boolean {
  return !!target?.closest(
    "button, a, input, select, textarea, summary, details, label, iframe, video, audio, [role='button']"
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

  let lineNo = 1;
  while (lineNo <= doc.lines) {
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
          items.push({
            from: l.from,
            to: l.from,
            deco: Decoration.line({ class: "cm-rn-codeblock-line" }),
          });
        }
        if (!inside) {
          items.push({
            from: line.from,
            to: line.to,
            deco: Decoration.mark({ class: "cm-rn-syntax" }),
          });
          items.push({
            from: endLine.from,
            to: endLine.to,
            deco: Decoration.mark({ class: "cm-rn-syntax" }),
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

    // Multi-line block math: $$ ... $$
    if (trimmed === "$$") {
      let endLineNo = lineNo + 1;
      const buf: string[] = [];
      while (endLineNo <= doc.lines && doc.line(endLineNo).text.trim() !== "$$") {
        buf.push(doc.line(endLineNo).text);
        endLineNo++;
      }
      if (endLineNo <= doc.lines) {
        const endLine = doc.line(endLineNo);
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

    // Callout block: > [!type] Title + following > lines
    const calloutMatch = line.text.match(/^>\s*\[!([a-zA-Z0-9_-]+)\]([^\n]*)$/);
    if (calloutMatch) {
      let endLineNo = lineNo;
      const bodyLines: string[] = [];
      while (
        endLineNo + 1 <= doc.lines &&
        /^>\s?/.test(doc.line(endLineNo + 1).text)
      ) {
        endLineNo++;
        bodyLines.push(doc.line(endLineNo).text.replace(/^>\s?/, ""));
      }
      const endLine = doc.line(endLineNo);
      const inside = cursorOverlaps(line.from, endLine.to);
      if (!inside) {
        pushCollapsedBlock(
          line.from,
          endLine.to,
          new CalloutWidget(
            calloutMatch[1].toLowerCase(),
            calloutMatch[2].trim() || calloutMatch[1],
            bodyLines.join("\n"),
            line.from,
            callbacks.getAllowInlineJs?.() ?? false,
            callbacks.getVaultPath(),
            callbacks.getRelPath?.() ?? "",
            callbacks.onOpenWikilink
          )
        );
        lineNo = endLineNo + 1;
        continue;
      } else {
        for (let k = lineNo; k <= endLineNo; k++) {
          const l = doc.line(k);
          items.push({
            from: l.from,
            to: l.from,
            deco: Decoration.line({ class: "cm-rn-callout-editing" }),
          });
        }
        lineNo += 1;
        continue;
      }
    }

    // Embed line: ![[path]]
    const embedMatch = trimmed.match(/^!\[\[([^\]|]+)(?:\|([^\]]+))?\]\]$/);
    if (embedMatch) {
      const src = embedMatch[1].trim();
      const inside = cursorOverlaps(line.from, line.to);
      if (!inside) {
        pushCollapsedBlock(
          line.from,
          line.to,
          new EmbedWidget(src, vaultPath, line.from, allowJs, relPath)
        );
      } else {
        items.push({
          from: line.to,
          to: line.to,
          deco: Decoration.widget({
            widget: new EmbedWidget(src, vaultPath, line.from, allowJs, relPath),
            block: true,
            side: 1,
          }),
        });
      }
      lineNo++;
      continue;
    }

    // Horizontal rule
    if (/^---+$/.test(trimmed)) {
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
      const separator = stripQuote(doc.line(lineNo + 1).text).trim();
      if (
        /^(\|(?:\s*:?-{3,}:?\s*\|)+|\|?\s*:?-{3,}:?\s*(\|\s*:?-{3,}:?\s*)+\|?)$/.test(
          separator
        )
      ) {
        let endLineNo = lineNo + 1;
        while (endLineNo < doc.lines) {
          const nextRaw = doc.line(endLineNo + 1).text;
          if (quotePrefix && !/^\s*>/.test(nextRaw)) break;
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
            quotePrefix
          ),
          "table"
        );
        lineNo = endLineNo + 1;
        continue;
      }
    }

    const lineActive = cursorOverlaps(line.from, line.to);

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

    // Inline code `...`
    const codeRe = /`([^`]+)`/g;
    let cm: RegExpExecArray | null;
    while ((cm = codeRe.exec(line.text)) !== null) {
      const start = line.from + cm.index;
      const end = start + cm[0].length;
      protectedRanges.push({ from: start, to: end });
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

    // Inline bold **...**
    const boldRe = /\*\*([^*]+)\*\*/g;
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

    // Inline italic *...*
    const italicRe = /(?<!\*)\*([^*]+)\*(?!\*)/g;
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
            attributes: { "data-rn-wikilink": target },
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
            attributes: { "data-rn-wikilink": target },
          }),
        });
        items.push({
          from: end - 2,
          to: end,
          deco: Decoration.mark({ class: "cm-rn-syntax" }),
        });
      }
    }

    lineNo++;
  }

  items.sort((a, b) => a.from - b.from || a.to - b.to);
  const builder = new RangeSetBuilder<Decoration>();
  for (const item of items) {
    builder.add(item.from, item.to, item.deco);
  }
  return {
    decorations: builder.finish(),
    collapsedBlocks,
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
      return false;
    },
  });

  return [field, navAndQuoteKeymap, clickHandler];
}
