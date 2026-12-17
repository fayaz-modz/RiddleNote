import { EditorView, WidgetType } from "@codemirror/view";
import { vaultQuery } from "$lib/api/database";
import {
  attachRiddleIframe,
  buildVaultTables,
  renderRiddleViewInto,
  renderSqlQueryResult,
  riddleSrcdoc,
} from "$lib/markdown/riddle";
import { getActiveVaultIndex, subscribeVaultContentChanges } from "$lib/markdown/vaultIndex.svelte";
import type { VaultEntry } from "$lib/types";

async function runSqlInto(
  container: HTMLElement,
  code: string,
  view: EditorView,
  asTable: boolean
) {
  try {
    const res = await vaultQuery(buildVaultTables(getActiveVaultIndex()), code);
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

/** ```sql: / ```js: fenced block in Live Preview, collapsed to its result. */
export class ExecBlockWidget extends WidgetType {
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
        selection: { anchor: resolveWidgetPos(view, wrap, this.sourcePos) },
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

/** Inline `sql: …` / `js: …` line in Live Preview, replaced by its result. */
export class ExecInlineWidget extends WidgetType {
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
