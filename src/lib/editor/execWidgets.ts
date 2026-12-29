import { EditorView, WidgetType } from "@codemirror/view";
import { subscribeDbChanges } from "$lib/api/database";
import { pluginManager } from "$lib/plugins/manager.svelte";
import {
  attachRiddleIframe,
  executeSqlQuery,
  renderRiddleViewInto,
  renderSqlQueryResult,
  riddleSrcdoc,
} from "$lib/markdown/riddle";
import { subscribeVaultContentChanges } from "$lib/markdown/vaultIndex.svelte";
import type { VaultEntry } from "$lib/types";

async function runSqlInto(
  container: HTMLElement,
  code: string,
  view: EditorView,
  asTable: boolean,
  vaultPath: string,
  vaultEntries: VaultEntry[]
) {
  try {
    const res = await executeSqlQuery(vaultPath, vaultEntries, code);
    if (!container.isConnected) return;
    renderSqlQueryResult(container, res, !asTable);
  } catch (e) {
    if (!container.isConnected) return;
    container.className = "rn-sql-error";
    container.textContent = String(e);
  }
  view.requestMeasure();
}

function resolveWidgetPos(
  view: EditorView,
  el: HTMLElement,
  fallback: number
): number {
  try {
    return view.posAtDOM(el);
  } catch {
    return fallback;
  }
}

async function runTypstInto(
  target: HTMLElement,
  vaultPath: string,
  relPath: string,
  code: string | null,
  inline: boolean
) {
  try {
    const sourceOverride =
      code === null
        ? null
        : inline
          ? `#set page(width: auto, height: auto, margin: 0.15em, fill: none)\n${code}`
          : `#set page(width: auto, height: auto, margin: 0.6em, fill: none)\n${code}`;
    if (!pluginManager.isEnabled("typst")) {
      target.className = "rn-sql-error";
      target.textContent = "Typst core plugin is disabled. Enable it in Settings → Core plugins.";
      return;
    }
    const { renderTypstPagesWithText, typstRenderSvg } = await import("$lib/api/typst");
    const res = await typstRenderSvg(vaultPath, relPath, sourceOverride, true);
    if (!target.isConnected) return;
    if (res.pages.length > 0) {
      renderTypstPagesWithText(target, res, { inline });
    } else {
      const errMsg = res.diagnostics.find((d) => d.severity === "error")?.message ?? "Typst error";
      target.innerHTML = "";
      const err = document.createElement(inline ? "span" : "div");
      err.className = "rn-typst-embed-err";
      err.textContent = errMsg;
      target.appendChild(err);
    }
  } catch (err) {
    if (!target.isConnected) return;
    target.textContent = String(err);
    target.classList.add("rn-typst-embed-err");
  }
}

/** ```sql: / ```js: / ```typst: fenced block in Live Preview, collapsed to its result. */
export class ExecBlockWidget extends WidgetType {
  detach: (() => void) | null = null;
  unsubVault: (() => void) | null = null;
  refreshTimer: ReturnType<typeof setTimeout> | null = null;

  constructor(
    readonly kind: "sql" | "js" | "typst",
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
    label.textContent =
      this.kind === "sql" ? "SQL query" : this.kind === "js" ? "JS query" : "Typst";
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
        selection: { anchor: resolveWidgetPos(view, wrap, this.sourcePos) },
        scrollIntoView: true,
      });
      view.focus();
    });
    head.append(label, editBtn);
    const result = document.createElement("div");
    result.className = "rn-exec-result";
    wrap.append(head, result);

    if (this.kind === "typst") {
      result.className = "rn-typst-embed-block";
      result.textContent = "Rendering Typst…";
      void runTypstInto(result, this.vaultPath, this.relPath, this.code, false);
      return wrap;
    }
    if (this.kind === "sql") {
      result.textContent = "Running…";
      void runSqlInto(result, this.code, view, true, this.vaultPath, this.vaultEntries);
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

    // Re-run when any note or .rdb in the vault changes (debounced).
    const scheduleRefresh = () => {
      if (this.refreshTimer) clearTimeout(this.refreshTimer);
      this.refreshTimer = setTimeout(() => {
        if (!wrap.isConnected) return;
        if (this.kind === "sql") {
          void runSqlInto(result, this.code, view, true, this.vaultPath, this.vaultEntries);
        } else if (this.allowJs) {
          const fr = wrap.querySelector("iframe");
          if (fr) fr.srcdoc = riddleSrcdoc(this.code, this.relPath, false);
        }
      }, 300);
    };
    const u1 = subscribeVaultContentChanges(scheduleRefresh);
    const u2 = subscribeDbChanges(scheduleRefresh);
    this.unsubVault = () => {
      u1();
      u2();
    };

    wrap.addEventListener("mousedown", (e) => {
      if (view.state.readOnly) return;
      const target = e.target instanceof HTMLElement ? e.target : null;
      if (target?.closest("a,button")) return;
      e.preventDefault();
      e.stopPropagation();
      view.dispatch({
        selection: { anchor: resolveWidgetPos(view, wrap, this.sourcePos) },
        scrollIntoView: true,
      });
      view.focus();
    });
    return wrap;
  }

  ignoreEvent(event: Event) {
    const el =
      event.target instanceof Element
        ? event.target
        : event.target instanceof Node
          ? event.target.parentElement
          : null;
    return Boolean(el?.closest("a"));
  }

  destroy() {
    this.detach?.();
    this.detach = null;
    this.unsubVault?.();
    this.unsubVault = null;
    if (this.refreshTimer) clearTimeout(this.refreshTimer);
  }
}

/** Inline `sql: …` / `js: …` / `typst: …` line in Live Preview, replaced by its result. */
export class ExecInlineWidget extends WidgetType {
  detach: (() => void) | null = null;
  unsubVault: (() => void) | null = null;
  refreshTimer: ReturnType<typeof setTimeout> | null = null;

  constructor(
    readonly kind: "sql" | "js" | "typst",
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
    if (this.kind === "typst") {
      span.className += " rn-typst-embed-inline";
      span.textContent = "…";
      void runTypstInto(span, this.vaultPath, this.relPath, this.code, true);
      return span;
    }
    if (this.kind === "sql") {
      span.textContent = "…";
      void runSqlInto(span, this.code, view, false, this.vaultPath, this.vaultEntries);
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
          void runSqlInto(span, this.code, view, false, this.vaultPath, this.vaultEntries);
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
