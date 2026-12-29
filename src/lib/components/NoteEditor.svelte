<script lang="ts">
  import { onDestroy, untrack } from "svelte";
  import { MediaQuery } from "svelte/reactivity";
  import { openExternalUrl } from "$lib/utils/openExternal";
  import { startCompletion } from "@codemirror/autocomplete";
  import {
    defaultKeymap,
    history,
    historyKeymap,
    indentLess,
    indentMore,
    indentWithTab,
    invertedEffects,
    redo,
    undo,
  } from "@codemirror/commands";
  import { markdown, markdownLanguage } from "@codemirror/lang-markdown";
  import { foldedRanges, unfoldEffect } from "@codemirror/language";
  import {
    highlightSelectionMatches,
    openSearchPanel,
    search,
    searchKeymap,
  } from "@codemirror/search";
  import { languages } from "@codemirror/language-data";
  import {
    collabStore,
    findOutOfScopeLinks,
    findShareForPath,
    shareRelativePath,
    shouldStoreImageAsBase64,
  } from "$lib/collab/collab.svelte";
  import { startLiveCollabSession } from "$lib/collab/liveSession";
  import { Compartment, EditorState, Prec, StateEffect } from "@codemirror/state";
  import { EditorView, keymap } from "@codemirror/view";
  import { createRiddlenoteAutocomplete } from "$lib/editor/autocomplete";
  import { createMarkdownFoldingExtension } from "$lib/editor/folding";
  import { createSyntaxHighlightExtension } from "$lib/editor/highlight";
  import {
    createStandaloneCodeIdeExtension,
    resolveMarkdownCodeLanguage,
  } from "$lib/editor/embeddedIde";
  import { createVimExtension, setVimCloseHandler, setVimSaveHandler } from "$lib/editor/vim";
  import { hotkeyRegistry } from "$lib/hotkeys/registry.svelte";
  import {
    ArrowClockwise,
    ArrowCounterClockwise,
    ArrowDown,
    Asterisk,
    ArrowLeft,
    ArrowRight,
    ArrowUp,
    CaretLeft,
    CaretRight,
    CheckSquare,
    ClipboardText,
    Code,
    Columns,
    Copy,
    DotsThreeVertical,
    Eraser,
    Eye,
    Highlighter,
    LinkSimple,
    MathOperations,
    Minus,
    Paperclip,
    Percent,
    Plus,
    PuzzlePiece,
    Quotes,
    Rows,
    Scissors,
    SelectionAll,
    SortAscending,
    SortDescending,
    Table,
    Tag,
    TextAlignCenter,
    TextAlignLeft,
    TextAlignRight,
    TextB,
    TextH,
    TextIndent,
    TextItalic,
    TextOutdent,
    TextStrikethrough,
    Trash,
    X,
  } from "phosphor-svelte";
  import {
    readClipboardImage,
    readClipboardText,
    writeClipboardText,
  } from "$lib/utils/clipboard";
  import {
    createLivePreviewExtension,
    highlightEditorPos,
    refreshPreviewEffect,
    scrollEditorPosToCenter,
    scrollElementToCenter,
    type PreviewFootnoteItem,
  } from "$lib/editor/livePreview";
  import {
    consumePendingTableContextMenu,
    tableEdit,
    type TableContextMenuActions,
  } from "$lib/editor/tableEdit.svelte";
  import {
    collectEditorMenuItems,
    type EditorMenuItem,
  } from "$lib/editor/contextMenu";
  import {
    getPluginEditorMenus,
    runPluginEditorMenu,
  } from "$lib/plugins/contributions";
  import { hydratePluginBlocks } from "$lib/plugins/hydrate";
  import {
    attachCodeCopyButtons,
    resolveDomVaultAssets,
  } from "$lib/markdown/htmlUtils";
  import { escapeHtml } from "$lib/markdown/escapeHtml";
  import {
    buildFrontmatterDoc,
    extractFrontmatter,
    frontmatterBlock,
  } from "$lib/markdown/frontmatter";
  import { renderFootnoteItemHtml } from "$lib/markdown/renderer";
  import { remoteTableCaretsExtension } from "$lib/editor/tableWidget";
  import { extractNoteCssClasses } from "$lib/markdown/propertyTypes";
  import { readVaultFile, writeVaultBinaryFile } from "$lib/api/vault";
  import { openImageLightbox } from "$lib/editor/imageLightbox.svelte";
  import { openMermaidLightbox } from "$lib/markdown/mermaidUtils";
  import CollabAvatarStack from "./CollabAvatarStack.svelte";
  import DatabasePickerDialog from "./DatabasePickerDialog.svelte";
  import { pluginManager } from "$lib/plugins/manager.svelte";
  import MarkdownPreview from "./MarkdownPreview.svelte";
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  let TypstPreviewComp = $state<any>(null);
  import {
    createTypstIdeExtension,
    setTypstDiagnosticsEffect,
    typstDiagnosticsField,
    typstLanguage,
    typstSyntaxHighlighting,
  } from "$lib/editor/typstLang";
  import type { TypstDiagnostic } from "$lib/api/typst";
  import {
    ensureTypstPluginRegistered,
    getTypstPluginSettings,
    setTypstLiveSplitPreview,
  } from "$lib/settings/typstPlugin";
  import PropertiesPanel from "./PropertiesPanel.svelte";
  import type { VaultIndex } from "$lib/markdown/vaultIndex.svelte";
  import type { EditorViewMode, VaultEntry } from "$lib/types";

  interface Props {
    vaultPath: string;
    relPath: string;
    content: string;
    viewMode: EditorViewMode;
    colorScheme?: "light" | "dark";
    showProperties?: boolean;
    attachmentsFolder?: string;
    imagePasteLocation?: "attachments" | "same-folder";
    allowInlineJs?: boolean;
    vimMode?: boolean;
    deviceName?: string;
    vaultEntries?: VaultEntry[];
    vaultIndex?: VaultIndex;
    headingTarget?: { relPath: string; heading: string; nonce: number } | null;
    rawCode?: boolean;
    isDirty?: boolean;
    externalVersion?: number;
    onChange: (next: string) => void;
    onPendingEdit?: (pending: boolean) => void;
    registerFlush?: (flush: () => void) => () => void;
    onSave: () => void;
    onClose?: () => void;
    onOpenWikilink: (target: string) => void;
    onRename?: (nextTitle: string) => Promise<void> | void;
    onToggleViewMode?: () => void;
  }

  let {
    vaultPath,
    relPath,
    content,
    viewMode,
    colorScheme = "light",
    showProperties = true,
    attachmentsFolder = "attachments",
    imagePasteLocation = "same-folder",
    allowInlineJs = false,
    vimMode = false,
    deviceName = "",
    vaultEntries = [],
    vaultIndex,
    headingTarget = null,
    rawCode = false,
    isDirty = false,
    externalVersion = 0,
    onChange,
    onPendingEdit,
    registerFlush,
    onSave,
    onClose,
    onOpenWikilink,
    onRename,
    onToggleViewMode,
  }: Props = $props();

  let ext = $derived(relPath.split(".").pop()?.toLowerCase() ?? "md");
  let isMarkdown = $derived(ext === "md");
  let isTypst = $derived(ext === "typ" && pluginManager.isEnabled("typst"));
  let isCodeIdeFile = $derived(
    ext === "html" || ext === "htm" || ext === "js" || ext === "mjs" || ext === "cjs" || ext === "sql"
  );
  $effect(() => {
    if (!isTypst) {
      TypstPreviewComp = null;
      return;
    }
    let cancelled = false;
    void import("./TypstPreview.svelte").then((mod) => {
      if (!cancelled) TypstPreviewComp = mod.default;
    });
    return () => {
      cancelled = true;
    };
  });
  let usesCodeMirror = $derived(isMarkdown || isTypst || isCodeIdeFile);
  let isPdf = $derived(ext === "pdf");
  let isPreview = $derived(viewMode === "preview");

  ensureTypstPluginRegistered();
  let typstLiveSplit = $state(true);
  let typstSplitPct = $state(50);
  let typstSplitEl = $state<HTMLElement | null>(null);
  let typstLiveSource = $state(untrack(() => content));

  function startTypstSplitResize(e: PointerEvent) {
    if (!typstSplitEl) return;
    e.preventDefault();
    const target = e.currentTarget as HTMLElement;
    target.setPointerCapture(e.pointerId);
    const rect = typstSplitEl.getBoundingClientRect();
    const isStacked = window.innerWidth <= 820;
    const onMove = (ev: PointerEvent) => {
      const ratio = isStacked
        ? ((ev.clientY - rect.top) / Math.max(1, rect.height)) * 100
        : ((ev.clientX - rect.left) / Math.max(1, rect.width)) * 100;
      typstSplitPct = Math.max(20, Math.min(80, ratio));
    };
    const onUp = () => {
      target.removeEventListener("pointermove", onMove);
      target.removeEventListener("pointerup", onUp);
      target.removeEventListener("pointercancel", onUp);
    };
    target.addEventListener("pointermove", onMove);
    target.addEventListener("pointerup", onUp);
    target.addEventListener("pointercancel", onUp);
  }

  $effect(() => {
    const vp = vaultPath;
    if (!isTypst || !vp) return;
    void getTypstPluginSettings(vp).then((s) => {
      typstLiveSplit = s.liveSplitPreview;
    });
    const onToggle = (ev: Event) => {
      const detail = (ev as CustomEvent<{ vaultPath: string; enabled: boolean }>).detail;
      if (detail && detail.vaultPath === vp) {
        typstLiveSplit = detail.enabled;
      }
    };
    window.addEventListener("rn-typst-split-changed", onToggle);
    return () => window.removeEventListener("rn-typst-split-changed", onToggle);
  });

  function toggleBlockquote() {
    if (!cmView || isPreview) return;
    const { from, to } = cmView.state.selection.main;
    const doc = cmView.state.doc;
    const startLine = doc.lineAt(from);
    const endLine = doc.lineAt(to);
    const lines: Array<{ from: number; to: number; text: string }> = [];
    for (let n = startLine.number; n <= endLine.number; n++) {
      const l = doc.line(n);
      lines.push({ from: l.from, to: l.to, text: l.text });
    }
    const allQuoted = lines.every((l) => /^\s*> ?/.test(l.text));
    const changes = lines.map((l) => {
      if (allQuoted) {
        const m = /^(\s*> ?)/.exec(l.text);
        return { from: l.from, to: l.from + (m ? m[1].length : 0), insert: "" };
      }
      return { from: l.from, to: l.from, insert: "> " };
    });
    cmView.dispatch({ changes });
    cmView.focus();
  }

  function toggleWrapRange(prefix: string, suffix: string, fallbackText = ""): boolean {
    if (!cmView || isPreview) return false;
    const { from, to } = cmView.state.selection.main;
    const doc = cmView.state.doc;
    const selected = doc.sliceString(from, to);

    if (
      suffix &&
      selected.length >= prefix.length + suffix.length &&
      selected.startsWith(prefix) &&
      selected.endsWith(suffix)
    ) {
      const inner = selected.slice(prefix.length, selected.length - suffix.length);
      cmView.dispatch({
        changes: { from, to, insert: inner },
        selection: { anchor: from, head: from + inner.length },
      });
      return true;
    }

    const beforeFrom = from - prefix.length;
    const afterTo = to + suffix.length;
    if (
      suffix &&
      beforeFrom >= 0 &&
      afterTo <= doc.length &&
      doc.sliceString(beforeFrom, from) === prefix &&
      doc.sliceString(to, afterTo) === suffix
    ) {
      cmView.dispatch({
        changes: { from: beforeFrom, to: afterTo, insert: selected },
        selection: { anchor: beforeFrom, head: beforeFrom + selected.length },
      });
      return true;
    }

    const inner = selected || fallbackText;
    cmView.dispatch({
      changes: { from, to, insert: `${prefix}${inner}${suffix}` },
      selection: {
        anchor: from + prefix.length,
        head: from + prefix.length + inner.length,
      },
    });
    return true;
  }

  function applyTypstSnippet(before: string, after = "") {
    if (!cmView) return;
    if (after) {
      toggleWrapRange(before, after, "");
      cmView.focus();
      return;
    }
    const sel = cmView.state.selection.main;
    const selected = cmView.state.sliceDoc(sel.from, sel.to);
    const insert = `${before}${selected}`;
    const anchor = sel.from + before.length + selected.length;
    cmView.dispatch({
      changes: { from: sel.from, to: sel.to, insert },
      selection: { anchor },
    });
    cmView.focus();
  }

  function applyTypstLinePrefix(prefix: string) {
    if (!cmView) return;
    const sel = cmView.state.selection.main;
    const line = cmView.state.doc.lineAt(sel.head);
    cmView.dispatch({
      changes: { from: line.from, to: line.from, insert: prefix },
      selection: { anchor: sel.head + prefix.length },
    });
    cmView.focus();
  }

  function applyTypstHeading(level: number) {
    if (!cmView) return;
    const sel = cmView.state.selection.main;
    const line = cmView.state.doc.lineAt(sel.head);
    const m = line.text.match(/^=+\s*/);
    const existingLen = m ? m[0].length : 0;
    const nextPrefix = level > 0 ? `${"=".repeat(level)} ` : "";
    cmView.dispatch({
      changes: { from: line.from, to: line.from + existingLen, insert: nextPrefix },
      selection: { anchor: Math.max(line.from + nextPrefix.length, sel.head - existingLen + nextPrefix.length) },
    });
    headingSheetOpen = false;
    cmView.focus();
  }

  function jumpToTypstLine(line: number, column: number) {
    if (!cmView) return;
    const clampedLine = Math.min(cmView.state.doc.lines, Math.max(1, line));
    const ln = cmView.state.doc.line(clampedLine);
    const pos = Math.min(ln.to, ln.from + Math.max(0, column - 1));
    cmView.dispatch({ selection: { anchor: pos }, scrollIntoView: true });
    cmView.focus();
  }

  function applyTypstDiagnostics(diags: TypstDiagnostic[]) {
    if (!cmView || !isTypst) return;
    cmView.dispatch({ effects: setTypstDiagnosticsEffect.of(diags) });
  }
  let previewFootnotes = $state<PreviewFootnoteItem[]>([]);
  let footnotesEl = $state<HTMLElement | null>(null);
  let highlightedFnId = $state<string | null>(null);
  let fnHighlightTimer: ReturnType<typeof setTimeout> | null = null;
  let renderedFootnotes = $derived.by(() => {
    if (!isPreview || rawCode || previewFootnotes.length === 0) return [];
    const jsAllowed = allowInlineJs;
    return previewFootnotes.map((fn) => {
      const backref = ` <a class="rn-footnote-backref" href="#rn-fnref-${escapeHtml(fn.id)}" data-rn-fn-pos="${fn.refPos}" aria-label="Back to reference">↩</a>`;
      return {
        ...fn,
        html: renderFootnoteItemHtml(fn.rawMarkdown, backref, {
          allowInlineJs: jsAllowed,
        }),
      };
    });
  });

  function jumpToFootnote(id: string) {
    if (!scrollShellEl) return;
    const dest = scrollShellEl.querySelector<HTMLElement>(
      `#rn-fn-${CSS.escape(id)}`
    );
    if (!dest) return;
    scrollElementToCenter(scrollShellEl, dest);
    if (fnHighlightTimer) clearTimeout(fnHighlightTimer);
    highlightedFnId = null;
    requestAnimationFrame(() => {
      highlightedFnId = id;
      fnHighlightTimer = setTimeout(() => {
        highlightedFnId = null;
        fnHighlightTimer = null;
      }, 2100);
    });
  }

  function jumpToFootnoteRef(refPos: number) {
    if (!cmView) return;
    scrollEditorPosToCenter(cmView, refPos);
    highlightEditorPos(cmView, refPos);
  }

  function handleFootnotesClick(event: MouseEvent) {
    const target = event.target as HTMLElement | null;
    const backrefBtn = target?.closest<HTMLElement>(".rn-footnote-backref[data-rn-fn-pos]");
    if (backrefBtn) {
      event.preventDefault();
      const pos = Number(backrefBtn.dataset.rnFnPos);
      if (!Number.isNaN(pos)) jumpToFootnoteRef(pos);
      return;
    }
    const wikiBtn = target?.closest<HTMLElement>("[data-rn-wikilink]");
    if (wikiBtn?.dataset.rnWikilink) {
      event.preventDefault();
      onOpenWikilink(wikiBtn.dataset.rnWikilink);
      return;
    }
    const vaultAnchor = target?.closest<HTMLAnchorElement>("a[data-rn-vault-href]");
    if (vaultAnchor?.dataset.rnVaultHref) {
      event.preventDefault();
      onOpenWikilink(vaultAnchor.dataset.rnVaultHref);
      return;
    }
    const anchor = target?.closest<HTMLAnchorElement>("a[href]");
    const rawHref = anchor?.getAttribute("href") ?? "";
    if (anchor && rawHref && !rawHref.startsWith("#")) {
      event.preventDefault();
      void openExternalUrl(anchor.href);
      return;
    }
    if (target instanceof HTMLImageElement && target.src) {
      event.preventDefault();
      openImageLightbox(target.src, target.alt);
    }
  }

  $effect(() => {
    const el = footnotesEl;
    const _items = renderedFootnotes;
    const vp = vaultPath;
    const rp = relPath;
    if (!el || !isPreview || rawCode) return;
    attachCodeCopyButtons(el);
    if (vp) resolveDomVaultAssets(el, vp, rp);
  });
  let noteTitle = $derived(
    relPath.split("/").pop()?.replace(/\.md$/i, "") ?? relPath
  );
  let titleDraft = $state("");
  let titleInputEl = $state<HTMLInputElement | null>(null);

  $effect(() => {
    titleDraft = noteTitle;
  });

  async function commitTitleEdit() {
    const next = titleDraft.trim();
    if (!onRename || !next) {
      titleDraft = noteTitle;
      return;
    }
    if (next === noteTitle) return;
    await onRename(next);
  }

  function cancelTitleEdit() {
    titleDraft = noteTitle;
    titleInputEl?.blur();
  }

  // The CodeMirror document always mirrors the full markdown file (including
  // frontmatter) so CRDT/file sync and the editor share one source of truth;
  // the live preview hides the frontmatter block, while PropertiesPanel renders it.
  let parsedFm = $derived(
    isMarkdown ? extractFrontmatter(content) : { entries: [], body: content }
  );
  let noteCssClasses = $derived(extractNoteCssClasses(parsedFm.entries));

  function normalizeEditorMarkdown(value: string): string {
    return value.replace(/\r\n/g, "\n");
  }

  function getBodyStartPos(doc: EditorView["state"]["doc"]): number {
    if (!isMarkdown) return 0;
    const text = doc.toString();
    const fm = frontmatterBlock(text);
    if (!fm) return 0;
    return Math.max(0, Math.min(fm.length, doc.length));
  }

  function focusFieldAtEnd(el: HTMLElement) {
    el.focus();
    if (
      el instanceof HTMLTextAreaElement ||
      (el instanceof HTMLInputElement &&
        !["checkbox", "radio", "button", "date", "datetime-local"].includes(el.type))
    ) {
      try {
        el.setSelectionRange(el.value.length, el.value.length);
      } catch {
        // Some input types do not support selection ranges.
      }
    }
  }

  function focusLastPropertyField(): boolean {
    const panel = scrollShellEl?.querySelector<HTMLElement>(".rn-properties-panel");
    if (!panel) return false;
    const rows = panel.querySelectorAll<HTMLElement>(".rn-prop-row");
    for (let i = rows.length - 1; i >= 0; i -= 1) {
      const row = rows[i];
      if (row.classList.contains("is-adding")) {
        const input = row.querySelector<HTMLInputElement>(".rn-prop-key-input");
        if (input) {
          focusFieldAtEnd(input);
          return true;
        }
        continue;
      }
      const valueField = row.querySelector<HTMLElement>(
        ".rn-prop-val-cell textarea, .rn-prop-val-cell input, .rn-prop-val-cell [contenteditable='true']"
      ) as HTMLInputElement | HTMLTextAreaElement | HTMLElement | null;
      const target =
        valueField && !(valueField as HTMLInputElement).disabled
          ? valueField
          : row.querySelector<HTMLElement>(
              ".rn-prop-key-textarea, .rn-prop-key-button"
            );
      if (target) {
        focusFieldAtEnd(target);
        return true;
      }
    }
    return false;
  }

  function focusEditorBodyStart() {
    if (!cmView || isPreview) return;
    const pos = getBodyStartPos(cmView.state.doc);
    cmView.dispatch({ selection: { anchor: pos }, scrollIntoView: true });
    cmView.focus();
  }

  function handleTopOfNoteKey(view: EditorView, key: "ArrowUp" | "ArrowLeft" | "Backspace" | "Mod-Home"): boolean {
    if (rawCode || view.state.readOnly) return false;
    const doc = view.state.doc;
    const text = doc.toString();
    const hasFrontmatter = frontmatterBlock(text) !== null;
    if (key === "Mod-Home") {
      if (!hasFrontmatter) return false;
      const pos = getBodyStartPos(doc);
      view.dispatch({ selection: { anchor: pos }, scrollIntoView: true });
      return true;
    }
    const sel = view.state.selection.main;
    if (!sel.empty) return false;
    const bodyStart = getBodyStartPos(doc);
    if (sel.head !== bodyStart) return false;
    if (key === "ArrowUp") {
      if (focusLastPropertyField()) return true;
      // Keep the caret out of hidden frontmatter when there is no property to focus.
      return hasFrontmatter;
    }
    if (key === "ArrowLeft") return hasFrontmatter;
    if (key === "Backspace") return hasFrontmatter;
    return false;
  }

  const mobileQuery = new MediaQuery("max-width: 768px");
  const isMobile = $derived(mobileQuery.current);
  let editorFocused = $state(false);
  let keyboardOpen = $state(false);
  let keyboardInset = $state(0);
  let headingSheetOpen = $state(false);
  let scrollShellEl = $state<HTMLDivElement | null>(null);

  function getMobileCaretCoords(): { top: number; bottom: number } | null {
    if (!cmView) return null;
    const activeEl = document.activeElement;
    if (
      activeEl instanceof HTMLElement &&
      activeEl !== cmView.contentDOM &&
      cmView.dom.contains(activeEl)
    ) {
      const sel = window.getSelection();
      if (sel && sel.rangeCount > 0 && activeEl.contains(sel.anchorNode)) {
        const range = sel.getRangeAt(0);
        const rects = range.getClientRects();
        if (rects.length > 0) {
          const r = rects[rects.length - 1];
          if (r.height > 0 || r.top > 0 || r.bottom > 0) {
            return { top: r.top, bottom: r.bottom };
          }
        }
        const bounding = range.getBoundingClientRect();
        if (bounding.height > 0 || bounding.top > 0 || bounding.bottom > 0) {
          return { top: bounding.top, bottom: bounding.bottom };
        }
      }
      const cellRect = activeEl.getBoundingClientRect();
      return { top: cellRect.top, bottom: cellRect.bottom };
    }
    const head = cmView.state.selection.main.head;
    return cmView.coordsAtPos(head);
  }

  function applyMobileScrollTop(nextTop: number) {
    if (!scrollShellEl) return;
    if (Math.abs(scrollShellEl.scrollTop - nextTop) < 1) return;
    scrollShellEl.dataset.rnProgrammaticScroll = "1";
    scrollShellEl.scrollTop = nextTop;
    requestAnimationFrame(() => {
      if (scrollShellEl) delete scrollShellEl.dataset.rnProgrammaticScroll;
    });
  }

  function centerCaretInMobileViewport(mode: "center" | "ensure") {
    if (!isMobile || isPreview || !cmView || !scrollShellEl) return;
    const coords = getMobileCaretCoords();
    if (!coords) return;

    const scrollRect = scrollShellEl.getBoundingClientRect();
    const vv = window.visualViewport;
    const ribbonHeight = keyboardOpen ? 48 : 0;
    const visibleTop = Math.max(scrollRect.top, vv ? vv.offsetTop : 0);
    const visibleBottom = Math.min(
      scrollRect.bottom,
      (vv ? vv.offsetTop + vv.height : window.innerHeight) - ribbonHeight
    );
    if (visibleBottom <= visibleTop + 20) return;

    if (mode === "center") {
      const visibleCenter = (visibleTop + visibleBottom) / 2;
      const caretCenter = (coords.top + coords.bottom) / 2;
      const delta = caretCenter - visibleCenter;
      if (Math.abs(delta) > 4) {
        applyMobileScrollTop(Math.max(0, scrollShellEl.scrollTop + delta));
      }
      return;
    }

    const margin = 24;
    if (coords.bottom > visibleBottom - margin) {
      applyMobileScrollTop(
        scrollShellEl.scrollTop + (coords.bottom - (visibleBottom - margin))
      );
    } else if (coords.top < visibleTop + margin) {
      applyMobileScrollTop(
        Math.max(0, scrollShellEl.scrollTop - (visibleTop + margin - coords.top))
      );
    }
  }

  $effect(() => {
    if (!isMobile) {
      keyboardOpen = false;
      keyboardInset = 0;
      return;
    }
    const viewport = window.visualViewport;
    if (!viewport) {
      keyboardOpen = true;
      return;
    }
    let lastHeight = viewport.height;
    const update = () => {
      const height = viewport.height;
      const wasOpen = keyboardOpen;
      if (height < lastHeight - 80) keyboardOpen = true;
      else if (height > lastHeight + 80) keyboardOpen = false;
      lastHeight = height;
      const nextInset = Math.max(
        0,
        window.innerHeight - height - viewport.offsetTop
      );
      const insetChanged = Math.abs(nextInset - keyboardInset) > 2;
      keyboardInset = nextInset;
      if (keyboardOpen && editorFocused && (!wasOpen || insetChanged)) {
        requestAnimationFrame(() => centerCaretInMobileViewport("center"));
      }
    };
    update();
    viewport.addEventListener("resize", update);
    viewport.addEventListener("scroll", update);
    return () => {
      viewport.removeEventListener("resize", update);
      viewport.removeEventListener("scroll", update);
    };
  });

  $effect(() => {
    if (isMobile && editorFocused && keyboardOpen && !isPreview) {
      requestAnimationFrame(() => centerCaretInMobileViewport("center"));
    }
  });

  let cmHostEl = $state<HTMLDivElement | null>(null);
  let cmView = $state.raw<EditorView | null>(null);
  let mountedKey = "";
  const modeCompartment = new Compartment();
  const themeCompartment = new Compartment();
  const collabCompartment = new Compartment();
  const vimCompartment = new Compartment();
  const setFrontmatterEffect = StateEffect.define<{ prev: string; next: string }>();

  const COLLAB_PALETTE = [
    { color: "#b45309", light: "rgba(180, 83, 9, 0.22)" },
    { color: "#0369a1", light: "rgba(3, 105, 161, 0.22)" },
    { color: "#15803d", light: "rgba(21, 128, 61, 0.22)" },
    { color: "#7e22ce", light: "rgba(126, 34, 206, 0.22)" },
    { color: "#be123c", light: "rgba(190, 18, 60, 0.22)" },
    { color: "#0f766e", light: "rgba(15, 118, 110, 0.22)" },
  ];

  function collabColorForId(id: string) {
    let h = 0;
    for (let i = 0; i < id.length; i++) {
      h = (h * 31 + id.charCodeAt(i)) >>> 0;
    }
    return COLLAB_PALETTE[h % COLLAB_PALETTE.length];
  }

  let activeCollabPeers = $derived.by(() => {
    const share = activeCollabShare;
    if (!share) return [];
    const rel = shareRelativePath(share, relPath);
    return collabStore.peerStatuses.filter(
      (p) => p.online && p.openFiles?.[share.id] === rel
    );
  });

  function base64ToBytes(b64: string): Uint8Array {
    const bin = atob(b64);
    const out = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
    return out;
  }

  function bytesToBase64(bytes: Uint8Array): string {
    let bin = "";
    for (const b of bytes) bin += String.fromCharCode(b);
    return btoa(bin);
  }

  let stableVaultPath = $derived(vaultPath);
  let stableRelPath = $derived(relPath);
  let activeCollabShare = $derived(findShareForPath(stableRelPath));
  let activeCollabShareId = $derived(activeCollabShare?.id ?? null);
  let activeCollabShareRel = $derived(
    activeCollabShare ? shareRelativePath(activeCollabShare, stableRelPath) : ""
  );
  let lastPreviewTapAt = 0;
  let lastPreviewTapX = 0;
  let lastPreviewTapY = 0;

  function handlePreviewTouchEnd(event: TouchEvent) {
    if (!isMobile || !isPreview || !onToggleViewMode) return;
    if (event.changedTouches.length !== 1) return;
    const target = event.target as HTMLElement | null;
    if (
      target?.closest(
        "a, button, input, textarea, select, [role='button'], .rn-db-wrap, [data-rn-wikilink]"
      )
    ) {
      return;
    }
    const t = event.changedTouches[0];
    const now = Date.now();
    if (
      now - lastPreviewTapAt < 340 &&
      Math.hypot(t.clientX - lastPreviewTapX, t.clientY - lastPreviewTapY) < 28
    ) {
      lastPreviewTapAt = 0;
      event.preventDefault();
      const pos = cmView?.posAtCoords({ x: t.clientX, y: t.clientY }) ?? null;
      onToggleViewMode();
      requestAnimationFrame(() => {
        if (!cmView) return;
        if (pos !== null) {
          cmView.dispatch({ selection: { anchor: pos }, scrollIntoView: true });
        }
        cmView.focus();
      });
      return;
    }
    lastPreviewTapAt = now;
    lastPreviewTapX = t.clientX;
    lastPreviewTapY = t.clientY;
  }

  let rawTextareaEl = $state<HTMLTextAreaElement | null>(null);
  let collabSessionKey = $derived(
    cmView && activeCollabShareId && stableVaultPath && stableRelPath && usesCodeMirror
      ? `${stableVaultPath}::${stableRelPath}::${activeCollabShareId}::${activeCollabShareRel}`
      : ""
  );
  let outOfScopeWarnings = $derived(findOutOfScopeLinks(stableRelPath, content));
  let yCollabDocActive = false;
  let applyExternalBodyToYDoc: ((nextBody: string) => void) | null = null;
  let lastLocalContent: string | null = null;
  let appliedExternalVersion = 0;
  let pendingChangeValue: string | null = null;
  let pendingChangeTimer: ReturnType<typeof setTimeout> | null = null;
  let suppressTrailingEmit = false;
  let suppressPropSyncEmit = false;
  let pendingChangeMaxTimer: ReturnType<typeof setTimeout> | null = null;

  function computeMinimalDiff(prev: string, next: string) {
    let p = 0;
    const minLen = Math.min(prev.length, next.length);
    while (p < minLen && prev.charCodeAt(p) === next.charCodeAt(p)) p++;
    let s = 0;
    while (
      s < minLen - p &&
      prev.charCodeAt(prev.length - 1 - s) ===
        next.charCodeAt(next.length - 1 - s)
    ) {
      s++;
    }
    return {
      from: p,
      to: prev.length - s,
      insert: next.slice(p, next.length - s),
    };
  }

  function clearPendingTimers() {
    if (pendingChangeTimer) {
      clearTimeout(pendingChangeTimer);
      pendingChangeTimer = null;
    }
    if (pendingChangeMaxTimer) {
      clearTimeout(pendingChangeMaxTimer);
      pendingChangeMaxTimer = null;
    }
  }

  function emitChange(next: string) {
    clearPendingTimers();
    pendingChangeValue = null;
    onPendingEdit?.(false);
    lastLocalContent = next;
    onChange(next);
  }

  function flushPendingChange() {
    if (pendingChangeValue !== null) {
      emitChange(pendingChangeValue);
    } else {
      clearPendingTimers();
      onPendingEdit?.(false);
    }
  }

  function scheduleOnChange(next: string) {
    const wasPending =
      pendingChangeValue !== null ||
      pendingChangeTimer !== null ||
      pendingChangeMaxTimer !== null;
    pendingChangeValue = next;
    if (!wasPending) {
      onPendingEdit?.(true);
    }
    if (pendingChangeTimer) clearTimeout(pendingChangeTimer);
    pendingChangeTimer = setTimeout(() => {
      flushPendingChange();
    }, 120);
    if (!pendingChangeMaxTimer) {
      pendingChangeMaxTimer = setTimeout(() => {
        flushPendingChange();
      }, 400);
    }
  }

  $effect(() => {
    if (!registerFlush) return;
    return registerFlush(flushPendingChange);
  });

  onDestroy(() => {
    flushPendingChange();
    if (cmView) {
      cmView.destroy();
      cmView = null;
    }
  });

  const pastedAttachmentNames = new Set<string>();

  function imageExtension(mime: string): string {
    switch (mime) {
      case "image/jpeg":
        return "jpg";
      case "image/gif":
        return "gif";
      case "image/webp":
        return "webp";
      case "image/svg+xml":
        return "svg";
      case "image/bmp":
        return "bmp";
      case "image/avif":
        return "avif";
      default:
        return "png";
    }
  }

  function clipboardImage(data: DataTransfer | null): File | null {
    if (!data) return null;
    for (const item of Array.from(data.items ?? [])) {
      if (item.kind === "file" && item.type.startsWith("image/")) {
        const file = item.getAsFile();
        if (file) return file;
      }
    }
    return Array.from(data.files ?? []).find((f) => f.type.startsWith("image/")) ?? null;
  }

  function attachmentDir(): string {
    if (imagePasteLocation === "attachments") {
      return attachmentsFolder.replace(/^\/+|\/+$/g, "") || "attachments";
    }
    const slash = relPath.lastIndexOf("/");
    return slash >= 0 ? relPath.slice(0, slash) : "";
  }

  function uniqueAttachmentName(dir: string, ext: string): string {
    const d = new Date();
    const pad = (n: number) => String(n).padStart(2, "0");
    const stamp = `${d.getFullYear()}${pad(d.getMonth() + 1)}${pad(d.getDate())}${pad(d.getHours())}${pad(d.getMinutes())}${pad(d.getSeconds())}`;
    const base = `Pasted image ${stamp}`;
    const taken = new Set(vaultEntries.map((entry) => entry.relPath));
    let name = `${base}.${ext}`;
    let n = 1;
    while (true) {
      const rel = dir ? `${dir}/${name}` : name;
      if (!taken.has(rel) && !pastedAttachmentNames.has(rel)) break;
      name = `${base} ${n++}.${ext}`;
    }
    pastedAttachmentNames.add(dir ? `${dir}/${name}` : name);
    return name;
  }

  async function savePastedImage(file: File): Promise<string | null> {
    if (!isTypst && shouldStoreImageAsBase64(relPath)) {
      const dataUrl = await new Promise<string | null>((resolve) => {
        const reader = new FileReader();
        reader.onload = () =>
          resolve(typeof reader.result === "string" ? reader.result : null);
        reader.onerror = () => resolve(null);
        reader.readAsDataURL(file);
      });
      return dataUrl ? `![Pasted image](${dataUrl})` : null;
    }
    const dir = attachmentDir();
    const name = uniqueAttachmentName(dir, imageExtension(file.type));
    const target = dir ? `${dir}/${name}` : name;
    try {
      const bytes = Array.from(new Uint8Array(await file.arrayBuffer()));
      await writeVaultBinaryFile(vaultPath, target, bytes);
      return isTypst ? `#image("/${target}")` : `![[${target}]]`;
    } catch (err) {
      console.error("Could not save pasted image", err);
      return null;
    }
  }

  async function insertPastedImage(file: File, view: EditorView) {
    const snippet = await savePastedImage(file);
    if (!snippet) return;
    const { from, to } = view.state.selection.main;
    view.dispatch({
      changes: { from, to, insert: snippet },
      selection: { anchor: from + snippet.length },
    });
  }

  // CodeMirror's base theme hard-codes a black caret for the light theme and
  // white for the dark one. Sync its `dark` facet with the app scheme and use
  // the app accent for the caret so it matches the rest of the theme.
  function editorTheme(dark: boolean) {
    return EditorView.theme(
      {
        "&": { overflow: "visible" },
        "&.cm-focused": { outline: "none" },
        // CodeMirror's unlayered base theme sets `font-family: monospace` on
        // .cm-scroller, which beats our layered .cm-editor rule by inheritance
        // rules (a direct declaration always wins over an inherited one), so
        // the editor never used --rn-font-mono. Set family + ligature features
        // here, in the editor's own (unlayered) theme.
        ".cm-scroller": {
          overflow: "visible",
          boxSizing: "border-box",
          padding: "0.5rem var(--rn-doc-pad-x) 48vh",
          fontFamily: "var(--rn-font-mono)",
          fontFeatureSettings: "var(--rn-font-feature-settings)",
        },
        ".cm-content": {
          padding: "0",
          boxSizing: "border-box",
          caretColor: "var(--rn-caret-color, var(--rn-accent))",
          fontFeatureSettings: "var(--rn-font-feature-settings)",
        },
        ".cm-content:focus, .cm-content:focus-visible, [contenteditable]:focus": {
          outline: "none",
        },
        ".cm-line": { padding: "var(--rn-cm-line-padding, 2px 0)" },
        ".cm-line.cm-rn-list-line": {
          paddingLeft: "var(--rn-list-hang, 0px)",
        },
        ".cm-line.cm-rn-codeblock-line": {
          padding: "var(--rn-codeblock-line-padding, 0.14rem 1rem)",
        },
        ".cm-line.cm-rn-codeblock-start": {
          paddingTop: "var(--rn-codeblock-pad-y, 0.65rem)",
        },
        ".cm-line.cm-rn-codeblock-end": {
          paddingBottom: "var(--rn-codeblock-pad-y, 0.65rem)",
        },
        ".cm-line.cm-rn-codeblock-indented": {
          paddingTop: "0.35rem",
          paddingBottom: "0.35rem",
        },
        ".cm-line.cm-rn-blockquote-line": {
          paddingLeft: "var(--rn-blockquote-pad-left, 0.9rem)",
        },
        ".cm-line.cm-rn-callout-editing": {
          paddingLeft: "var(--rn-callout-edit-pad-left, 0.75rem)",
        },
        ".cm-cursor, .cm-dropCursor": {
          borderLeftColor: "var(--rn-caret-color, var(--rn-accent))",
        },
        ".cm-content ::selection": {
          backgroundColor: "color-mix(in srgb, var(--rn-accent) 32%, transparent)",
        },
        ".cm-selectionBackground": {
          backgroundColor: "color-mix(in srgb, var(--rn-accent) 24%, transparent)",
        },
        "&.cm-focused > .cm-scroller > .cm-selectionLayer .cm-selectionBackground": {
          backgroundColor: "color-mix(in srgb, var(--rn-accent) 35%, transparent)",
        },
        ".cm-vimMode .cm-fat-cursor": {
          backgroundColor: "color-mix(in srgb, var(--rn-caret-color, var(--rn-accent)) 65%, transparent)",
        },
        "&:not(.cm-focused) .cm-vimMode .cm-fat-cursor": {
          outlineColor: "var(--rn-caret-color, var(--rn-accent))",
        },
        ".cm-ySelectionCaretDot": {
          transition: "none",
        },
        ".cm-ySelectionInfo": {
          opacity: "0",
          top: "-1.35em",
          left: "-1px",
          fontFamily: "var(--rn-font-mono)",
          fontSize: "0.68rem",
          fontWeight: "600",
          padding: "1px 5px",
          borderRadius: "3px 3px 3px 0",
          pointerEvents: "auto",
          transition: "none",
        },
        ".cm-ySelectionCaret:hover > .cm-ySelectionInfo, .cm-ySelectionCaret:active > .cm-ySelectionInfo, .cm-ySelectionCaret:focus-within > .cm-ySelectionInfo": {
          opacity: "1",
        },
      },
      { dark }
    );
  }

  type SubmenuKind = "format" | "paragraph" | "insert" | "row" | "column";

  let ctxMenu = $state<{
    x: number;
    y: number;
    width: number;
    maxHeight?: number;
    hasSelection: boolean;
    tableMenu: TableContextMenuActions | null;
  } | null>(null);

  let mobileCtxMode = $state<"pill" | "sheet">("pill");
  let mobileSheetSub = $state<SubmenuKind | null>(null);

  $effect(() => {
    if (!ctxMenu && !flyout && !mobileSheetSub && !headingSheetOpen) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.preventDefault();
      e.stopPropagation();
      flyout = null;
      ctxMenu = null;
      mobileSheetSub = null;
      headingSheetOpen = false;
      cmView?.focus();
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  });
  let dbPickerOpen = $state(false);
  let dbPickerInsertPos: number | null = null;

  const SUBMENU_TITLES: Record<SubmenuKind, string> = {
    format: "Format",
    paragraph: "Paragraph",
    insert: "Insert",
    row: "Row",
    column: "Column",
  };

  function getSelectionScreenRect(): {
    left: number;
    right: number;
    top: number;
    bottom: number;
  } | null {
    const activeEl = document.activeElement;
    if (
      cmView &&
      activeEl instanceof HTMLElement &&
      activeEl !== cmView.contentDOM &&
      cmView.dom.contains(activeEl)
    ) {
      const sel = window.getSelection();
      if (sel && sel.rangeCount > 0 && activeEl.contains(sel.anchorNode)) {
        const rect = sel.getRangeAt(0).getBoundingClientRect();
        if (rect.width > 0 || rect.height > 0) return rect;
      }
      const box = activeEl.getBoundingClientRect();
      if (box.width > 0 || box.height > 0) return box;
    }
    if (cmView) {
      const sel = cmView.state.selection.main;
      const fromRect = cmView.coordsAtPos(sel.from);
      const toRect = cmView.coordsAtPos(sel.to);
      if (fromRect && toRect) {
        return {
          left: Math.min(fromRect.left, toRect.left),
          right: Math.max(fromRect.right, toRect.right),
          top: Math.min(fromRect.top, toRect.top),
          bottom: Math.max(fromRect.bottom, toRect.bottom),
        };
      }
      if (fromRect) return fromRect;
    }
    return null;
  }

  function positionMobileCtxPill() {
    if (!ctxMenu || !isMobile || mobileCtxMode !== "pill") return;
    const pill = document.querySelector<HTMLElement>(".rn-mobile-ctx-pill");
    if (!pill) return;
    const pillRect = pill.getBoundingClientRect();
    const selRect = getSelectionScreenRect();
    const anchorX = selRect ? (selRect.left + selRect.right) / 2 : ctxMenu.x + 110;
    const anchorTop = selRect ? selRect.top : ctxMenu.y + 56;
    const anchorBottom = selRect ? selRect.bottom : ctxMenu.y + 56;

    if (selRect && (anchorBottom < 0 || anchorTop > window.innerHeight)) {
      pill.style.opacity = "0";
      pill.style.pointerEvents = "none";
      return;
    }
    pill.style.opacity = "1";
    pill.style.pointerEvents = "auto";

    const margin = 8;
    const preferredTop =
      anchorTop - pillRect.height - 14 >= margin + 40
        ? anchorTop - pillRect.height - 14
        : Math.min(
            anchorBottom + 14,
            window.innerHeight - pillRect.height - margin - 40
          );
    const clampedLeft = Math.max(
      margin,
      Math.min(
        anchorX - pillRect.width / 2,
        window.innerWidth - pillRect.width - margin
      )
    );
    pill.style.left = `${clampedLeft}px`;
    pill.style.top = `${Math.max(margin, preferredTop)}px`;
  }

  $effect(() => {
    if (!isMobile || !ctxMenu || mobileCtxMode !== "pill") return;
    let rafId: number | null = null;
    const schedule = () => {
      if (rafId !== null) return;
      rafId = requestAnimationFrame(() => {
        rafId = null;
        positionMobileCtxPill();
      });
    };
    schedule();
    document.addEventListener("scroll", schedule, { capture: true, passive: true });
    document.addEventListener("selectionchange", schedule);
    window.addEventListener("resize", schedule);
    return () => {
      if (rafId !== null) cancelAnimationFrame(rafId);
      document.removeEventListener("scroll", schedule, true);
      document.removeEventListener("selectionchange", schedule);
      window.removeEventListener("resize", schedule);
    };
  });

  let flyout = $state<{
    kind: SubmenuKind;
    left: number;
    top: number;
    maxHeight: number;
  } | null>(null);

  let flyoutCloseTimer: ReturnType<typeof setTimeout> | null = null;

  function cancelFlyoutClose() {
    if (flyoutCloseTimer) {
      clearTimeout(flyoutCloseTimer);
      flyoutCloseTimer = null;
    }
  }

  function scheduleFlyoutClose() {
    cancelFlyoutClose();
    flyoutCloseTimer = setTimeout(() => {
      flyout = null;
      flyoutCloseTimer = null;
    }, 160);
  }

  function openFlyout(kind: SubmenuKind, anchorEl: HTMLElement) {
    if (isMobile) return;
    cancelFlyoutClose();
    const rect = anchorEl.getBoundingClientRect();
    const margin = 8;
    const estWidth = 200;
    const spaceRight = window.innerWidth - rect.right - margin;
    const spaceLeft = rect.left - margin;
    const initialLeft =
      spaceRight >= estWidth || spaceRight >= spaceLeft
        ? rect.right - 2
        : Math.max(margin, rect.left - estWidth + 2);
    const spaceBelow = window.innerHeight - rect.top - margin;
    const spaceAbove = rect.top - margin;
    flyout = {
      kind,
      left: Math.max(margin, Math.min(initialLeft, window.innerWidth - estWidth - margin)),
      top: Math.max(margin, rect.top),
      maxHeight: Math.max(120, Math.max(spaceBelow, spaceAbove)),
    };
    requestAnimationFrame(() => {
      const el = document.querySelector<HTMLElement>(".rn-ctx-flyout");
      if (!el || !flyout || flyout.kind !== kind) return;
      const size = el.getBoundingClientRect();
      const left =
        spaceRight >= size.width || spaceRight >= spaceLeft
          ? rect.right - 2
          : rect.left - size.width + 2;
      const top =
        spaceBelow >= size.height || spaceBelow >= spaceAbove
          ? rect.top
          : Math.max(margin, rect.bottom - size.height);
      flyout = {
        kind,
        left: Math.max(margin, Math.min(left, window.innerWidth - size.width - margin)),
        top: Math.max(margin, Math.min(top, window.innerHeight - size.height - margin)),
        maxHeight: Math.max(120, Math.max(spaceBelow, spaceAbove)),
      };
    });
  }

  $effect(() => {
    const shell = scrollShellEl;
    if (!shell || isTypst) return;
    const theme = colorScheme;
    const vp = vaultPath;
    const rp = relPath;
    let disposeHydrate = hydratePluginBlocks(shell, {
      vaultPath: vp,
      relPath: rp,
      theme,
    });
    let pending: ReturnType<typeof setTimeout> | null = null;
    const observer = new MutationObserver(() => {
      if (pending) return;
      pending = setTimeout(() => {
        pending = null;
        if (shell.querySelector(".rn-plugin-block[data-rn-plugin-id]:not([data-rn-hydrated])")) {
          disposeHydrate();
          disposeHydrate = hydratePluginBlocks(shell, {
            vaultPath: vp,
            relPath: rp,
            theme,
          });
        }
      }, 120);
    });
    observer.observe(shell, { childList: true, subtree: true });
    return () => {
      if (pending) clearTimeout(pending);
      observer.disconnect();
      disposeHydrate();
    };
  });

  const pluginMenuItems = $derived.by(() => {
    const view = cmView;
    if (!ctxMenu || !view) return [];
    const hasSelection = !view.state.selection.main.empty;
    const runtimeItems = collectEditorMenuItems({
      view,
      vaultPath,
      relPath,
      hasSelection,
    });
    const manifestItems: EditorMenuItem[] = getPluginEditorMenus(hasSelection).map(
      (item) => ({
        id: `manifest:${item.pluginId}:${item.id}`,
        label: item.label,
        section: item.section,
        onSelect: (menuCtx) => {
          void runPluginEditorMenu(item.pluginId, item.id, menuCtx);
        },
      })
    );
    return [...runtimeItems, ...manifestItems];
  });

  function runPluginItem(item: EditorMenuItem) {
    if (!cmView) return;
    item.onSelect({
      view: cmView,
      vaultPath,
      relPath,
      hasSelection: !cmView.state.selection.main.empty,
    });
    ctxMenu = null;
  }

  let submenuTimer: ReturnType<typeof setTimeout> | null = null;

  function closeSubmenus(except?: HTMLElement) {
    for (const details of document.querySelectorAll<HTMLDetailsElement>(
      "details.rn-ctx-submenu[open]"
    )) {
      if (details !== except) details.open = false;
    }
  }

  /** Fly-out submenus must escape the scrolling context menu box. */
  function positionSubmenu(details: HTMLElement) {
    if (window.innerWidth <= 768) return;
    const summary = details.querySelector("summary");
    const panel = details.querySelector<HTMLElement>(".rn-ctx-submenu-panel");
    if (!summary || !panel) return;
    const rect = summary.getBoundingClientRect();
    const previousDisplay = panel.style.display;
    const previousVisibility = panel.style.visibility;
    panel.style.display = "flex";
    panel.style.visibility = "hidden";
    const size = panel.getBoundingClientRect();
    panel.style.display = previousDisplay;
    panel.style.visibility = previousVisibility;

    const margin = 8;
    const width = size.width || 200;
    const height = size.height || 240;
    const spaceRight = window.innerWidth - rect.right - margin;
    const spaceLeft = rect.left - margin;
    const left =
      spaceRight >= width || spaceRight >= spaceLeft
        ? rect.right + 2
        : rect.left - width - 2;
    const spaceBelow = window.innerHeight - rect.top - margin;
    const spaceAbove = rect.top - margin;
    const top =
      spaceBelow >= height || spaceBelow >= spaceAbove
        ? rect.top
        : Math.max(margin, rect.bottom - height);
    const clampedTop = Math.max(
      margin,
      Math.min(top, window.innerHeight - margin - 40)
    );
    panel.style.position = "fixed";
    panel.style.left = `${Math.max(margin, Math.min(left, window.innerWidth - width - margin))}px`;
    panel.style.top = `${clampedTop}px`;
    panel.style.maxHeight = `${Math.max(120, Math.max(spaceBelow, spaceAbove))}px`;
    panel.style.overflowY = "auto";
  }

  function onSubmenuToggle(event: Event) {
    const details = event.currentTarget as HTMLDetailsElement;
    if (!details.open) return;
    closeSubmenus(details);
    positionSubmenu(details);
  }

  function onSubmenuEnter(details: HTMLElement) {
    positionSubmenu(details);
    if (submenuTimer) clearTimeout(submenuTimer);
    submenuTimer = setTimeout(() => {
      submenuTimer = null;
      if (!details.matches(":hover")) return;
      closeSubmenus(details);
      (details as HTMLDetailsElement).open = true;
      positionSubmenu(details);
    }, 600);
  }

  function onSubmenuLeave() {
    if (submenuTimer) {
      clearTimeout(submenuTimer);
      submenuTimer = null;
    }
  }

  $effect(() => {
    const host = cmHostEl;
    // Keyed by vault/mode only: a rename keeps the same tab and editor state.
    // Switching notes remounts this component via its tab-id key in DockPane.
    const key = `${stableVaultPath}::${rawCode ? "raw" : "live"}`;

    if (!usesCodeMirror || !host) {
      previewFootnotes = [];
      if (cmView) {
        cmView.destroy();
        cmView = null;
        mountedKey = "";
      }
      return;
    }

    if (cmView && mountedKey === key) {
      return;
    }

    if (cmView) {
      untrack(() => flushPendingChange());
      cmView.destroy();
      cmView = null;
    }
    if (rawCode) previewFootnotes = [];

    mountedKey = key;
    lastLocalContent = null;
    appliedExternalVersion = untrack(() => externalVersion);
    const initialDoc = untrack(() => normalizeEditorMarkdown(content));
    const initialPreview = untrack(() => isPreview);

    const standaloneIde = isCodeIdeFile
      ? createStandaloneCodeIdeExtension({
          ext,
          getVaultEntries: () => vaultEntries,
          getVaultPath: () => vaultPath,
        })
      : null;

    const state = EditorState.create({
      doc: initialDoc,
      extensions: [
        history(),
        invertedEffects.of((tr) => {
          const out: StateEffect<unknown>[] = [];
          for (const e of tr.effects) {
            if (e.is(setFrontmatterEffect)) {
              out.push(
                setFrontmatterEffect.of({ prev: e.value.next, next: e.value.prev })
              );
            }
          }
          return out;
        }),
        ...(isTypst
          ? [
              typstLanguage,
              typstSyntaxHighlighting,
              typstDiagnosticsField,
              createTypstIdeExtension({
                getVaultPath: () => vaultPath,
                getRelPath: () => relPath,
                onOpenFile: (target) => onOpenWikilink?.(target),
              }),
            ]
          : standaloneIde
            ? standaloneIde.extensions
            : [
                markdown({
                  base: markdownLanguage,
                  codeLanguages: (info) =>
                    resolveMarkdownCodeLanguage(info) ??
                    languages.find((l) => l.name.toLowerCase() === info.trim().toLowerCase()) ??
                    null,
                }),
              ]),
        createSyntaxHighlightExtension(),
        EditorView.lineWrapping,
        EditorView.domEventHandlers({
          paste: (event, view) => {
            const image = clipboardImage(event.clipboardData);
            if (!image) return false;
            event.preventDefault();
            void insertPastedImage(image, view);
            return true;
          },
        }),
        themeCompartment.of(editorTheme(untrack(() => colorScheme === "dark"))),
        collabCompartment.of([]),
        vimCompartment.of(untrack(() => (vimMode && !initialPreview ? createVimExtension() : []))),
        remoteTableCaretsExtension,
        modeCompartment.of([
          EditorView.editable.of(!initialPreview),
          EditorState.readOnly.of(initialPreview),
        ]),
        ...(isTypst || isCodeIdeFile
          ? []
          : [
              createRiddlenoteAutocomplete({
                getVaultEntries: () => vaultEntries,
                getVaultPath: () => vaultPath,
              }),
              createMarkdownFoldingExtension(),
            ]),
        Prec.highest(
          keymap.of([
            {
              key: "ArrowUp",
              run: (view) => handleTopOfNoteKey(view, "ArrowUp"),
            },
            {
              key: "ArrowLeft",
              run: (view) => handleTopOfNoteKey(view, "ArrowLeft"),
            },
            {
              key: "Backspace",
              run: (view) => handleTopOfNoteKey(view, "Backspace"),
            },
            {
              key: "Mod-Home",
              run: (view) => handleTopOfNoteKey(view, "Mod-Home"),
            },
            {
              key: "Shift-ArrowUp",
              run: (view) => {
                if (rawCode) return false;
                const sel = view.state.selection.main;
                return (
                  sel.head === getBodyStartPos(view.state.doc) &&
                  /^---\r?\n[\s\S]*?\r?\n---(?:\r?\n|$)/.test(view.state.doc.toString())
                );
              },
            },
            {
              key: "Shift-ArrowLeft",
              run: (view) => {
                if (rawCode) return false;
                const sel = view.state.selection.main;
                return (
                  sel.head === getBodyStartPos(view.state.doc) &&
                  /^---\r?\n[\s\S]*?\r?\n---(?:\r?\n|$)/.test(view.state.doc.toString())
                );
              },
            },
            {
              key: "Mod-a",
              run: (view) => {
                const bodyStart = getBodyStartPos(view.state.doc);
                if (bodyStart === 0) return false;
                view.dispatch({
                  selection: { anchor: bodyStart, head: view.state.doc.length },
                });
                return true;
              },
            },
          ])
        ),
        Prec.high(
          EditorView.domEventHandlers({
            keydown: (event, view) => hotkeyRegistry.dispatchEditor(event, view),
            focus: () => {
              hotkeyRegistry.setHostHandlers({
                getActiveEditorView: () => cmView,
              });
              setVimSaveHandler(() => {
                flushPendingChange();
                onSave();
              });
              setVimCloseHandler(onClose ? () => onClose() : null);
              return false;
            },
          })
        ),
        search({ top: true }),
        highlightSelectionMatches(),
        keymap.of([
          indentWithTab,
          ...searchKeymap,
          ...defaultKeymap,
          ...historyKeymap,
        ]),
        ...(rawCode || isTypst || isCodeIdeFile
          ? []
          : [
          createLivePreviewExtension({
            getVaultPath: () => vaultPath,
            getRelPath: () => relPath,
            getVaultEntries: () => vaultEntries,
            isPreview: () => isPreview,
            getAllowInlineJs: () => allowInlineJs,
            onOpenWikilink,
            onPasteImage: savePastedImage,
            onJumpToFootnote: jumpToFootnote,
            onFootnotesChange: (items) => {
              previewFootnotes = items;
            },
            onToggleReadOnlyCheckbox: (bracketFrom, nextChar) => {
              if (!cmView) return;
              cmView.dispatch({
                effects: modeCompartment.reconfigure([
                  EditorView.editable.of(true),
                  EditorState.readOnly.of(false),
                ]),
              });
              cmView.dispatch({
                changes: {
                  from: bracketFrom + 1,
                  to: bracketFrom + 2,
                  insert: nextChar,
                },
              });
              cmView.dispatch({
                effects: [
                  modeCompartment.reconfigure([
                    EditorView.editable.of(!isPreview),
                    EditorState.readOnly.of(isPreview),
                  ]),
                  refreshPreviewEffect.of(null),
                ],
              });
            },
          }),
            ]),

        EditorView.updateListener.of((update) => {
          let fmEffect: { prev: string; next: string } | null = null;
          for (const tr of update.transactions) {
            for (const e of tr.effects) {
              if (e.is(setFrontmatterEffect)) {
                fmEffect = e.value;
              }
            }
          }
          if (fmEffect) {
            clearPendingTimers();
            pendingChangeValue = null;
            onPendingEdit?.(false);
            emitChange(update.state.doc.toString());
          } else if (update.docChanged) {
            const nextDoc = update.state.doc.toString();
            if (isTypst) typstLiveSource = nextDoc;
            if (suppressPropSyncEmit) {
              // External or prop sync updates CodeMirror without dirtying the tab.
            } else if (suppressTrailingEmit) {
              suppressTrailingEmit = false;
            } else {
              scheduleOnChange(nextDoc);
            }
          }
          if (update.docChanged && isMarkdown && !update.state.readOnly) {
            ensureTrailingBlockLine(update.view, suppressPropSyncEmit);
          }
          if (
            (update.selectionSet || update.docChanged) &&
            isMobile &&
            editorFocused &&
            keyboardOpen &&
            !isPreview
          ) {
            requestAnimationFrame(() => centerCaretInMobileViewport("ensure"));
          }
        }),
      ],
    });

    cmView = new EditorView({
      state,
      parent: host,
    });
    standaloneIde?.loadLanguage(cmView);
    ensureTrailingBlockLine(cmView, true);
  });

  $effect(() => {
    const _sessionKey = collabSessionKey;
    const view = cmView;
    if (!view || !_sessionKey) {
      yCollabDocActive = false;
      if (view) {
        view.dispatch({ effects: collabCompartment.reconfigure([]) });
      }
      return;
    }
    const shareId = untrack(() => activeCollabShareId);
    const shareRel = untrack(() => activeCollabShareRel);
    const vp = untrack(() => stableVaultPath);
    const rp = untrack(() => stableRelPath);
    if (!shareId || !vp || !rp) {
      yCollabDocActive = false;
      return;
    }
    const stop = startLiveCollabSession({
      view,
      currentView: () => cmView,
      compartment: collabCompartment,
      shareId,
      shareRel,
      vaultPath: vp,
      relPath: rp,
      shareSnapshot: untrack(() => activeCollabShare),
      localNodeId: untrack(() => collabStore.localNodeId),
      deviceName: untrack(() => deviceName),
      colorForId: collabColorForId,
      computeMinimalDiff,
      bytesToBase64,
      base64ToBytes,
      onActiveChange: (active) => {
        yCollabDocActive = active;
      },
      onApplyExternalBody: (fn) => {
        applyExternalBodyToYDoc = fn;
      },
      isDirty: () =>
        untrack(() => isDirty) ||
        pendingChangeValue !== null ||
        pendingChangeTimer !== null ||
        pendingChangeMaxTimer !== null,
      refreshCleanFromDisk: async () => {
        if (
          untrack(() => isDirty) ||
          pendingChangeValue !== null ||
          pendingChangeTimer !== null ||
          pendingChangeMaxTimer !== null
        ) {
          return null;
        }
        try {
          return await readVaultFile(vp, rp);
        } catch {
          return null;
        }
      },
      applyCleanDiskText: (targetView, nextText) => {
        const sel = targetView.state.selection.main;
        const maxPos = nextText.length;
        suppressPropSyncEmit = true;
        try {
          targetView.dispatch({
            changes: { from: 0, to: targetView.state.doc.length, insert: nextText },
            selection: {
              anchor: Math.min(sel.anchor, maxPos),
              head: Math.min(sel.head, maxPos),
            },
          });
        } finally {
          suppressPropSyncEmit = false;
        }
      },
      untrack,
    });
    return stop;
  });

  $effect(() => {
    const fullContent = content;
    const extVer = externalVersion;
    if (!isMarkdown) {
      const el = rawTextareaEl;
      if (!el) return;
      const isExternalReload = extVer !== appliedExternalVersion;
      if (!isExternalReload) {
        if (lastLocalContent !== null && content === lastLocalContent) return;
        if (
          document.activeElement === el ||
          pendingChangeValue !== null ||
          pendingChangeTimer !== null ||
          pendingChangeMaxTimer !== null
        ) {
          return;
        }
      } else {
        if (
          pendingChangeValue !== null ||
          pendingChangeTimer !== null ||
          pendingChangeMaxTimer !== null
        ) {
          return;
        }
        appliedExternalVersion = extVer;
      }
      lastLocalContent = content;
      if (el.value !== content) {
        const start = el.selectionStart;
        const end = el.selectionEnd;
        el.value = content;
        if (document.activeElement === el) {
          const maxPos = content.length;
          el.setSelectionRange(Math.min(start, maxPos), Math.min(end, maxPos));
        }
      }
      return;
    }
    if (!cmView) return;
    const isExternalReload = extVer !== appliedExternalVersion;
    if (!isExternalReload) {
      if (yCollabDocActive) return;
      if (lastLocalContent !== null && content === lastLocalContent) return;
      const activeEl = document.activeElement;
      const editorHasFocus =
        cmView.hasFocus || (activeEl !== null && cmView.dom.contains(activeEl));
      if (
        editorHasFocus ||
        pendingChangeValue !== null ||
        pendingChangeTimer !== null ||
        pendingChangeMaxTimer !== null
      ) {
        return;
      }
    } else {
      const activeEl = document.activeElement;
      const editorHasFocus =
        cmView.hasFocus || (activeEl !== null && cmView.dom.contains(activeEl));
      if (
        (yCollabDocActive && editorHasFocus) ||
        pendingChangeValue !== null ||
        pendingChangeTimer !== null ||
        pendingChangeMaxTimer !== null
      ) {
        return;
      }
      appliedExternalVersion = extVer;
    }
    const normalizedDoc = normalizeEditorMarkdown(fullContent);
    if (isTypst) typstLiveSource = normalizedDoc;
    const currentDoc = cmView.state.doc.toString();
    if (currentDoc === normalizedDoc) {
      lastLocalContent = content;
      return;
    }
    if (yCollabDocActive) {
      if (applyExternalBodyToYDoc) {
        suppressPropSyncEmit = true;
        lastLocalContent = content;
        try {
          applyExternalBodyToYDoc(normalizedDoc);
        } finally {
          suppressPropSyncEmit = false;
          suppressTrailingEmit = false;
        }
      }
      return;
    }
    const diff = computeMinimalDiff(currentDoc, normalizedDoc);
    suppressPropSyncEmit = true;
    lastLocalContent = content;
    try {
      cmView.dispatch({
        changes: diff,
      });
    } finally {
      suppressPropSyncEmit = false;
      suppressTrailingEmit = false;
    }
  });

  $effect(() => {
    const dark = colorScheme === "dark";
    if (!cmView) return;
    cmView.dispatch({
      effects: themeCompartment.reconfigure(editorTheme(dark)),
    });
  });

  $effect(() => {
    const enabled = vimMode && !isPreview;
    if (!cmView) return;
    cmView.dispatch({
      effects: vimCompartment.reconfigure(enabled ? createVimExtension() : []),
    });
    if (enabled) {
      setVimSaveHandler(() => {
        flushPendingChange();
        onSave();
      });
      setVimCloseHandler(onClose ? () => onClose() : null);
    }
  });

  $effect(() => {
    const preview = isPreview;
    if (cmView) {
      cmView.dispatch({
        effects: [
          modeCompartment.reconfigure([
            EditorView.editable.of(!preview),
            EditorState.readOnly.of(preview),
          ]),
          refreshPreviewEffect.of(null),
        ],
      });
    }
  });

  $effect(() => {
    const _allowJs = allowInlineJs;
    if (cmView) {
      cmView.dispatch({ effects: refreshPreviewEffect.of(null) });
    }
  });

  $effect(() => {
    const req = headingTarget;
    if (!req || !cmView || !isMarkdown || req.relPath !== relPath) return;
    const query = req.heading.trim().toLowerCase();
    const doc = cmView.state.doc;
    const bodyStart = getBodyStartPos(doc);
    if (!query) {
      // Empty heading = history navigation back to the plain note entry
      // from a section of the same note: return to the top of the note body.
      cmView.dispatch({ selection: { anchor: bodyStart }, scrollIntoView: true });
      return;
    }
    for (let i = doc.lineAt(bodyStart).number; i <= doc.lines; i++) {
      const line = doc.line(i);
      const m = line.text.match(/^#{1,6}\s+(.+?)\s*#*$/);
      if (m && m[1].trim().toLowerCase() === query) {
        const effects: StateEffect<unknown>[] = [];
        foldedRanges(cmView.state).between(0, line.from + 1, (from, to) => {
          if (from <= line.from && to >= line.from) {
            effects.push(unfoldEffect.of({ from, to }));
          }
        });
        cmView.dispatch({
          effects,
          selection: { anchor: line.from },
          scrollIntoView: true,
        });
        if (!isPreview) cmView.focus();
        break;
      }
    }
  });

  function rebuildFrontmatter(entries: Array<{ key: string; value: string }>) {
    if (!cmView) {
      const current = normalizeEditorMarkdown(content);
      const built = buildFrontmatterDoc(current, entries);
      if (built.text !== current) onChange(built.text);
      return;
    }

    const docText = cmView.state.doc.toString();
    const built = buildFrontmatterDoc(docText, entries);
    if (built.text === docText) return;

    const diff = computeMinimalDiff(docText, built.text);
    cmView.dispatch({
      changes: diff,
      effects: setFrontmatterEffect.of({
        prev: built.prevHeader,
        next: built.nextHeader,
      }),
    });
  }

  function wrapSelection(prefix: string, suffix = prefix) {
    if (!toggleWrapRange(prefix, suffix, "text")) return;
    cmView?.focus();
    ctxMenu = null;
  }

  function insertSnippet(snippet: string) {
    if (!cmView || isPreview) return;
    let { from, to } = cmView.state.selection.main;
    const line = cmView.state.doc.lineAt(from);
    const quoteMatch = line.text.match(/^(\s*(?:>\s*)+)/);
    const quotePrefix = quoteMatch ? quoteMatch[1] : "";
    let finalSnippet = snippet;
    if (quotePrefix) {
      const prefixEnd = line.from + quotePrefix.length;
      const afterPrefix = line.text.slice(quotePrefix.length);
      const normalizedQuote = /\s$/.test(quotePrefix)
        ? quotePrefix
        : `${quotePrefix} `;
      if (from === to) {
        if (
          finalSnippet.startsWith("\n") &&
          /^\[![a-zA-Z0-9_-]+\]/.test(afterPrefix.trimStart())
        ) {
          from = line.to;
          to = line.to;
        } else if (from < prefixEnd) {
          if (afterPrefix.trim() === "") {
            from = line.to;
            to = line.to;
          } else {
            from = prefixEnd;
            to = prefixEnd;
          }
        }
      }
      if (finalSnippet.startsWith("\n") && afterPrefix.trim() === "") {
        finalSnippet = finalSnippet.slice(1);
      }
      if (!/\s$/.test(quotePrefix) && afterPrefix.trim() === "" && from === line.to) {
        finalSnippet = ` ${finalSnippet}`;
      }
      finalSnippet = finalSnippet.replace(/\n/g, `\n${normalizedQuote}`);
    }
    cmView.dispatch({
      changes: { from, to, insert: finalSnippet },
      selection: { anchor: from + finalSnippet.length },
    });
    cmView.focus();
    flyout = null;
    ctxMenu = null;
  }

  function triggerSlashCommand() {
    if (!cmView || isPreview) return;
    const { from, to } = cmView.state.selection.main;
    cmView.dispatch({
      changes: { from, to, insert: "/" },
      selection: { anchor: from + 1 },
    });
    cmView.focus();
    startCompletion(cmView);
  }

  function runIndent() {
    if (!cmView || isPreview) return;
    indentMore(cmView);
    cmView.focus();
  }

  function runOutdent() {
    if (!cmView || isPreview) return;
    indentLess(cmView);
    cmView.focus();
  }

  function insertTable() {
    if (!cmView || isPreview) return;
    const { from } = cmView.state.selection.main;
    const line = cmView.state.doc.lineAt(from);
    const quoteMatch = line.text.match(/^(\s*(?:>\s*)+)/);
    const afterPrefix = quoteMatch ? line.text.slice(quoteMatch[1].length) : line.text;
    const prefix = afterPrefix.trim() === "" ? "" : "\n";
    insertSnippet(`${prefix}| Column | Column |\n| --- | --- |\n| Cell | Cell |\n`);
  }

  function openDatabasePicker() {
    dbPickerInsertPos = cmView?.state.selection.main.from ?? null;
    ctxMenu = null;
    flyout = null;
    mobileSheetSub = null;
    dbPickerOpen = true;
  }

  function insertDatabaseEmbed(dbRelPath: string, tableName: string) {
    if (!cmView || isPreview) return;
    const pos = dbPickerInsertPos ?? cmView.state.selection.main.from;
    dbPickerInsertPos = null;
    const at = Math.max(0, Math.min(pos, cmView.state.doc.length));
    cmView.dispatch({ selection: { anchor: at } });
    const line = cmView.state.doc.lineAt(at);
    const prefix = line.text.trim() === "" ? "" : "\n";
    insertSnippet(`${prefix}![[${dbRelPath}#${tableName}]]\n`);
  }

  function insertFootnote() {
    if (!cmView || isPreview) return;
    const doc = cmView.state.doc.toString();
    const defined = new Set(
      [...doc.matchAll(/^\[\^([^\]]+)\]:/gm)].map((m) => m[1])
    );
    let n = 1;
    while (defined.has(String(n))) n++;
    const label = `[^${n}]`;
    const { from, to } = cmView.state.selection.main;
    const selected = cmView.state.doc.sliceString(from, to).trim();
    cmView.dispatch({
      changes: { from, to, insert: label },
      selection: { anchor: from + label.length },
    });
    const endText = cmView.state.doc.toString();
    const sep = endText.endsWith("\n\n") ? "" : endText.endsWith("\n") ? "\n" : "\n\n";
    const def = `${sep}${label}: ${selected}`;
    const defFrom = cmView.state.doc.length;
    cmView.dispatch({
      changes: { from: defFrom, insert: def },
      // With selected text, the note is already written — keep the caret
      // after the reference. Otherwise land in the empty definition.
      selection: { anchor: selected ? from + label.length : defFrom + def.length },
    });
    cmView.focus();
    flyout = null;
    ctxMenu = null;
  }

  /** True when the doc ends with a renderable block element (table row,
   *  fence/math close, HTML/SVG block, callout/quote, HR, embed) with no
   *  blank line after it — the caret can't be placed below such blocks in
   *  live preview, so the editor keeps one trailing empty line there. */
  function docEndsWithRenderableBlock(text: string): boolean {
    if (!text || text.endsWith("\n")) return false;
    const last = text.slice(text.lastIndexOf("\n") + 1).trim();
    if (!last) return false;
    return (
      last.startsWith("|") ||
      last.startsWith(">") ||
      last.startsWith("```") ||
      last.startsWith("~~~") ||
      last.startsWith("$$") ||
      last.startsWith("<") ||
      last.startsWith("![[") ||
      /^(-{3,}|\*{3,}|_{3,})$/.test(last)
    );
  }

  function ensureTrailingBlockLine(view: EditorView, silent = false) {
    if (view.state.readOnly) return;
    if (!docEndsWithRenderableBlock(view.state.doc.toString())) return;
    if (silent) suppressTrailingEmit = true;
    view.dispatch({
      changes: { from: view.state.doc.length, insert: "\n" },
    });
  }

  function toggleChecklist() {
    if (!cmView || isPreview) return;
    const { from } = cmView.state.selection.main;
    const line = cmView.state.doc.lineAt(from);
    const taskMatch = line.text.match(
      /^(\s*)((?:[-*+])|(?:\d+[.)]))(\s+)\[([^\]]+)\]( ?)/
    );
    if (taskMatch) {
      const [full, indent, marker, space] = taskMatch;
      const replacement = `${indent}${marker}${space}`;
      const delta = replacement.length - full.length;
      const nextAnchor = Math.max(
        line.from + replacement.length,
        from + delta
      );
      cmView.dispatch({
        changes: { from: line.from, to: line.from + full.length, insert: replacement },
        selection: { anchor: nextAnchor },
      });
      cmView.focus();
      return;
    }

    const listMatch = line.text.match(/^(\s*)((?:[-*+])|(?:\d+[.)]))(\s*)(.*)$/);
    if (listMatch) {
      const [, indent, marker, spaces] = listMatch;
      const oldPrefixLen = indent.length + marker.length + spaces.length;
      const replacement = `${indent}${marker} [ ] `;
      const delta = replacement.length - oldPrefixLen;
      const nextAnchor = Math.max(
        line.from + replacement.length,
        from + delta
      );
      cmView.dispatch({
        changes: { from: line.from, to: line.from + oldPrefixLen, insert: replacement },
        selection: { anchor: nextAnchor },
      });
      cmView.focus();
      return;
    }

    const indentMatch = line.text.match(/^(\s*)/);
    const indent = indentMatch?.[1] ?? "";
    const insertPos = line.from + indent.length;
    const insertion = "- [ ] ";
    cmView.dispatch({
      changes: { from: insertPos, to: insertPos, insert: insertion },
      selection: {
        anchor: Math.max(insertPos + insertion.length, from + insertion.length),
      },
    });
    cmView.focus();
  }

  function runUndo() {
    if (!cmView) return;
    const inTable = Boolean(
      document.activeElement?.closest(".cm-rn-table-widget")
    );
    undo(cmView);
    if (!inTable || !document.activeElement?.closest(".cm-rn-table-widget")) {
      cmView.focus();
    }
  }

  function runRedo() {
    if (!cmView) return;
    const inTable = Boolean(
      document.activeElement?.closest(".cm-rn-table-widget")
    );
    redo(cmView);
    if (!inTable || !document.activeElement?.closest(".cm-rn-table-widget")) {
      cmView.focus();
    }
  }

  function setHeading(level: number) {
    if (!cmView || isPreview) return;
    const selection = cmView.state.selection.main;
    const line = cmView.state.doc.lineAt(selection.from);
    const text = line.text.replace(/^#{1,6}\s+/, "");
    const prefix = level > 0 ? `${"#".repeat(level)} ` : "";
    cmView.dispatch({
      changes: { from: line.from, to: line.to, insert: prefix + text },
      selection: { anchor: line.from + prefix.length },
    });
    cmView.focus();
    headingSheetOpen = false;
  }

  function ctxWrap(prefix: string, suffix = prefix) {
    if (ctxMenu?.tableMenu) {
      ctxMenu.tableMenu.wrapSelection(prefix, suffix);
      ctxMenu = null;
      return;
    }
    wrapSelection(prefix, suffix);
  }

  function runTableAction(fn: () => void) {
    ctxMenu = null;
    fn();
  }

  async function execClipboard(
    action: "cut" | "copy" | "paste" | "pastePlain" | "selectAll"
  ) {
    if (ctxMenu?.tableMenu) {
      const tm = ctxMenu.tableMenu;
      ctxMenu = null;
      if (action === "cut") tm.cut();
      else if (action === "copy") tm.copy();
      else if (action === "paste" || action === "pastePlain") tm.paste();
      else if (action === "selectAll") tm.selectAll();
      return;
    }
    if (!cmView) return;
    const { from, to } = cmView.state.selection.main;
    if (action === "selectAll") {
      cmView.dispatch({
        selection: { anchor: getBodyStartPos(cmView.state.doc), head: cmView.state.doc.length },
      });
    } else if (action === "copy") {
      const text = cmView.state.doc.sliceString(from, to);
      if (text) await writeClipboardText(text);
    } else if (action === "cut" && !isPreview) {
      const text = cmView.state.doc.sliceString(from, to);
      // Only delete the selection once the text is safely on the clipboard.
      if (text && (await writeClipboardText(text))) {
        cmView.dispatch({ changes: { from, to, insert: "" } });
      }
    } else if (action === "pastePlain" && !isPreview) {
      const text = await readClipboardText();
      if (text) cmView.dispatch({ changes: { from, to, insert: text } });
    } else if (action === "paste" && !isPreview) {
      let insertedImage = false;
      try {
        const blob = await readClipboardImage();
        if (blob) {
          await insertPastedImage(
            new File([blob], `pasted.${imageExtension(blob.type)}`, {
              type: blob.type,
            }),
            cmView
          );
          insertedImage = true;
        }
      } catch {
        // Image reads are not always permitted; fall back to text.
      }
      if (!insertedImage) {
        const text = await readClipboardText();
        if (text) cmView.dispatch({ changes: { from, to, insert: text } });
      }
    }
    ctxMenu = null;
    if (!isPreview) cmView.focus();
  }

  function handleRawCodeKeydown(event: KeyboardEvent) {
    if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "s") {
      event.preventDefault();
      flushPendingChange();
      onSave();
      return;
    }
    if (event.key === "Tab") {
      event.preventDefault();
      const target = event.currentTarget as HTMLTextAreaElement;
      const start = target.selectionStart;
      const end = target.selectionEnd;
      const currentVal = target.value;
      const next = currentVal.slice(0, start) + "  " + currentVal.slice(end);
      target.value = next;
      target.selectionStart = target.selectionEnd = start + 2;
      scheduleOnChange(next);
    }
  }
</script>

<svelte:window onclick={() => { ctxMenu = null; flyout = null; }} />

<div
  id="rn-editor-surface"
  data-rn-view={viewMode}
  data-rn-format-ribbon={isMobile && editorFocused && keyboardOpen && !isPreview}
  style={isMobile ? `--rn-keyboard-inset: ${keyboardInset}px;` : undefined}
>
  {#if ((!usesCodeMirror || ext === "html" || ext === "htm") && viewMode === "preview") || isPdf}
    <MarkdownPreview
      {vaultPath}
      {relPath}
      {vaultEntries}
      {content}
      {allowInlineJs}
      {onOpenWikilink}
      {onChange}
    />
  {:else if !usesCodeMirror}
    <div class="rn-editor-pane" data-rn-pane="code-editor">
      <textarea
        bind:this={rawTextareaEl}
        class="rn-editor-textarea"
        aria-label="File source editor"
        oninput={(e) => scheduleOnChange((e.currentTarget as HTMLTextAreaElement).value)}
        onkeydown={handleRawCodeKeydown}
        spellcheck="false"
      ></textarea>
    </div>
  {:else if isTypst && isPreview}
    {#if TypstPreviewComp}
      <TypstPreviewComp
        {vaultPath}
        {relPath}
        source={typstLiveSource}
        onJumpToLine={jumpToTypstLine}
        onDiagnostics={applyTypstDiagnostics}
      />
    {:else}
      <div class="rn-pane-empty">Loading Typst preview…</div>
    {/if}
  {:else}
    <div
      bind:this={typstSplitEl}
      class={isTypst && typstLiveSplit ? "rn-typst-split" : "rn-typst-single"}
      style={isTypst && typstLiveSplit ? `--rn-typst-split: ${typstSplitPct}%;` : undefined}
    >
    <div
      class={noteCssClasses ? `rn-editor-scroll-shell ${noteCssClasses}` : "rn-editor-scroll-shell"}
      bind:this={scrollShellEl}
      data-rn-preview-readonly={isPreview ? "true" : "false"}
    >
      <header class="rn-doc-header" data-rn-doc-header="true">
        <div class="rn-doc-title-row">
          {#if onRename}
            <input
              bind:this={titleInputEl}
              bind:value={titleDraft}
              type="text"
              class="rn-doc-title rn-doc-title-input"
              aria-label="Note title"
              spellcheck="false"
              onblur={commitTitleEdit}
              onkeydown={(e) => {
                if (e.key === "Enter") {
                  e.preventDefault();
                  void commitTitleEdit();
                  titleInputEl?.blur();
                } else if (e.key === "Escape") {
                  e.preventDefault();
                  cancelTitleEdit();
                }
              }}
            />
          {:else}
            <h1 class="rn-doc-title">{noteTitle}</h1>
          {/if}
          {#if activeCollabShare}
            <CollabAvatarStack share={activeCollabShare} {vaultPath} {relPath} />
          {/if}
        </div>
        {#if outOfScopeWarnings.length > 0}
          <div class="rn-collab-alert is-warn">
            Links outside shared folder "{outOfScopeWarnings[0].folderPath}":
            {outOfScopeWarnings.map((w) => w.raw).join(", ")}
          </div>
        {/if}
        {#if isMarkdown && showProperties && (!isPreview || parsedFm.entries.length > 0)}
          <PropertiesPanel
            {vaultPath}
            entries={parsedFm.entries}
            {isPreview}
            isMobile={mobileQuery.current}
            {vaultIndex}
            onUpdateEntries={rebuildFrontmatter}
            onExitToEditor={focusEditorBodyStart}
          />
        {/if}
      </header>

      <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
      <div
        class="rn-cm-host"
        data-rn-pane={isPreview ? "reading-view" : "live-editor"}
        bind:this={cmHostEl}
        ontouchend={handlePreviewTouchEnd}
        onclick={(event) => {
          const target = event.target as HTMLElement | null;
          const embedded = isPreview || Boolean(target?.closest(".rn-embed-body"));
          if (target instanceof HTMLImageElement && embedded) {
            event.preventDefault();
            openImageLightbox(target.src, target.alt);
            return;
          }
          const mermaidSvg = target?.closest<SVGSVGElement>(".rn-mermaid svg");
          if (mermaidSvg && embedded) {
            event.preventDefault();
            openMermaidLightbox(mermaidSvg);
          }
        }}
        onfocusin={() => (editorFocused = true)}
        onfocusout={(event) => {
          const next = event.relatedTarget;
          if (
            next instanceof Node &&
            (event.currentTarget as HTMLElement).contains(next)
          ) {
            return;
          }
          if (
            next instanceof Element &&
            next.closest(".rn-format-ribbon, .rn-heading-sheet")
          ) {
            return;
          }
          editorFocused = false;
          headingSheetOpen = false;
        }}
        oncontextmenu={(e) => {
          if (isPreview) return;
          e.preventDefault();
          const insideTable = Boolean(
            (e.target as Element | null)?.closest(".cm-rn-table-widget")
          );
          const tableMenu = insideTable ? consumePendingTableContextMenu() : null;
          if (!insideTable) consumePendingTableContextMenu();
          const hasSelection = tableMenu
            ? tableMenu.hasSelection
            : Boolean(cmView && !cmView.state.selection.main.empty);
          const mobile = window.innerWidth <= 768;
          const width = mobile ? Math.min(window.innerWidth * 0.92, 320) : 245;
          const clickX = e.clientX;
          const clickY = e.clientY;
          flyout = null;
          mobileCtxMode = "pill";
          mobileSheetSub = null;
          ctxMenu = {
            x: Math.max(8, mobile ? clickX - 110 : clickX),
            y: mobile ? Math.max(8, clickY - 56) : clickY,
            width,
            maxHeight: Math.max(120, window.innerHeight - clickY - 8),
            hasSelection,
            tableMenu,
          };
          requestAnimationFrame(() => {
            if (mobile) {
              positionMobileCtxPill();
              return;
            }
            const element = document.querySelector<HTMLElement>(
              ".rn-context-menu"
            );
            if (!element) return;
            const previousMaxHeight = element.style.maxHeight;
            element.style.maxHeight = "none";
            const rect = element.getBoundingClientRect();
            element.style.maxHeight = previousMaxHeight;
            const margin = 8;
            const spaceRight = window.innerWidth - clickX;
            const spaceLeft = clickX;
            const spaceBelow = window.innerHeight - clickY;
            const spaceAbove = clickY;
            const left =
              mobile || spaceRight >= rect.width || spaceRight >= spaceLeft
                ? clickX
                : clickX - rect.width;
            const top =
              spaceBelow >= rect.height || spaceBelow >= spaceAbove
                ? clickY
                : clickY - rect.height;
            const clampedLeft = Math.max(
              margin,
              Math.min(left, window.innerWidth - rect.width - margin)
            );
            const clampedTop = Math.max(
              margin,
              Math.min(top, window.innerHeight - margin - 40)
            );
            element.style.left = `${clampedLeft}px`;
            element.style.top = `${clampedTop}px`;
            element.style.maxHeight = `${Math.max(
              120,
              Math.max(spaceBelow, spaceAbove) - margin
            )}px`;
            element.style.overflowY = "auto";
          });
        }}
      ></div>
      {#if isPreview && !rawCode && renderedFootnotes.length > 0}
        <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions -->
        <section
          class="rn-footnotes rn-prose"
          bind:this={footnotesEl}
          aria-label="Footnotes"
          onclick={handleFootnotesClick}
        >
          <hr />
          <ol>
            {#each renderedFootnotes as fn (fn.id)}
              <li
                id={`rn-fn-${fn.id}`}
                class:is-fn-highlighted={highlightedFnId === fn.id}
              >
                {@html fn.html}
              </li>
            {/each}
          </ol>
        </section>
      {/if}
    </div>
    {#if isTypst && typstLiveSplit}
      <div
        class="rn-typst-resizer"
        role="separator"
        aria-label="Resize Typst preview"
        onpointerdown={startTypstSplitResize}
      ></div>
      {#if TypstPreviewComp}
        <TypstPreviewComp
          {vaultPath}
          {relPath}
          source={typstLiveSource}
          onJumpToLine={jumpToTypstLine}
          onDiagnostics={applyTypstDiagnostics}
          onHidePreview={() => {
            typstLiveSplit = false;
            void setTypstLiveSplitPreview(vaultPath, false);
          }}
        />
      {:else}
        <div class="rn-pane-empty">Loading Typst preview…</div>
      {/if}
    {:else if isTypst}
      <button
        type="button"
        class="rn-typst-show-preview-btn"
        onclick={() => {
          typstLiveSplit = true;
          void setTypstLiveSplitPreview(vaultPath, true);
        }}
      >
        Show preview
      </button>
    {/if}
    </div>
  {/if}
</div>

{#if isMobile && editorFocused && keyboardOpen && !isPreview}
  {#if headingSheetOpen}
    <div
      class="rn-heading-sheet"
      role="menu"
      aria-label="Heading type"
      style={`bottom: calc(env(safe-area-inset-bottom) + ${keyboardInset + 44}px)`}
    >
      <button
        type="button"
        class="rn-heading-option"
        onpointerdown={(event) => event.preventDefault()}
        onclick={() => (isTypst ? applyTypstHeading(0) : setHeading(0))}
      >
        Body
      </button>
      {#each [1, 2, 3, 4, 5, 6] as level (level)}
        <button
          type="button"
          class="rn-heading-option"
          onpointerdown={(event) => event.preventDefault()}
          onclick={() => (isTypst ? applyTypstHeading(level) : setHeading(level))}
        >
          {isTypst ? "=".repeat(level) : `H${level}`}
        </button>
      {/each}
    </div>
  {/if}

  {#if isTypst}
    <div
      class="rn-format-ribbon rn-typst-ribbon"
      role="toolbar"
      aria-label="Typst formatting"
      style={`bottom: calc(env(safe-area-inset-bottom) + ${keyboardInset}px)`}
    >
      <button
        type="button"
        class="rn-format-btn rn-format-text"
        aria-label="Insert hash"
        onpointerdown={(event) => event.preventDefault()}
        onclick={() => applyTypstSnippet("#")}
      >#</button>
      <span class="rn-format-sep" aria-hidden="true"></span>
      <button
        type="button"
        class="rn-format-btn"
        aria-label="Undo"
        onpointerdown={(event) => event.preventDefault()}
        onclick={runUndo}
      ><ArrowCounterClockwise size={17} /></button>
      <button
        type="button"
        class="rn-format-btn"
        aria-label="Redo"
        onpointerdown={(event) => event.preventDefault()}
        onclick={runRedo}
      ><ArrowClockwise size={17} /></button>
      <span class="rn-format-sep" aria-hidden="true"></span>
      <button
        type="button"
        class="rn-format-btn"
        aria-label="Indent"
        onpointerdown={(event) => event.preventDefault()}
        onclick={runIndent}
      ><TextIndent size={17} /></button>
      <button
        type="button"
        class="rn-format-btn"
        aria-label="Outdent"
        onpointerdown={(event) => event.preventDefault()}
        onclick={runOutdent}
      ><TextOutdent size={17} /></button>
      <span class="rn-format-sep" aria-hidden="true"></span>
      <button
        type="button"
        class="rn-format-btn"
        data-rn-active={headingSheetOpen}
        aria-label="Heading"
        aria-expanded={headingSheetOpen}
        onpointerdown={(event) => event.preventDefault()}
        onclick={() => (headingSheetOpen = !headingSheetOpen)}
      ><TextH size={17} /></button>
      <button
        type="button"
        class="rn-format-btn"
        aria-label="Bold"
        onpointerdown={(event) => event.preventDefault()}
        onclick={() => applyTypstSnippet("*", "*")}
      ><TextB size={17} /></button>
      <button
        type="button"
        class="rn-format-btn"
        aria-label="Italic"
        onpointerdown={(event) => event.preventDefault()}
        onclick={() => applyTypstSnippet("_", "_")}
      ><TextItalic size={17} /></button>
      <button
        type="button"
        class="rn-format-btn rn-format-text"
        aria-label="Math"
        onpointerdown={(event) => event.preventDefault()}
        onclick={() => applyTypstSnippet("$", "$")}
      >$</button>
      <button
        type="button"
        class="rn-format-btn"
        aria-label="Raw code"
        onpointerdown={(event) => event.preventDefault()}
        onclick={() => applyTypstSnippet("`", "`")}
      ><Code size={17} /></button>
      <span class="rn-format-sep" aria-hidden="true"></span>
      <button
        type="button"
        class="rn-format-btn rn-format-text"
        aria-label="Parentheses"
        onpointerdown={(event) => event.preventDefault()}
        onclick={() => applyTypstSnippet("(", ")")}
      >()</button>
      <button
        type="button"
        class="rn-format-btn rn-format-text"
        aria-label="Content block"
        onpointerdown={(event) => event.preventDefault()}
        onclick={() => applyTypstSnippet("[", "]")}
      >[]</button>
      <button
        type="button"
        class="rn-format-btn rn-format-text"
        aria-label="Code block"
        onpointerdown={(event) => event.preventDefault()}
        onclick={() => applyTypstSnippet("{", "}")}
      >{"{}"}</button>
      <span class="rn-format-sep" aria-hidden="true"></span>
      <button
        type="button"
        class="rn-format-btn rn-format-text"
        aria-label="Let binding"
        onpointerdown={(event) => event.preventDefault()}
        onclick={() => applyTypstSnippet("#let ")}
      >let</button>
      <button
        type="button"
        class="rn-format-btn rn-format-text"
        aria-label="Set rule"
        onpointerdown={(event) => event.preventDefault()}
        onclick={() => applyTypstSnippet("#set ")}
      >set</button>
      <button
        type="button"
        class="rn-format-btn rn-format-text"
        aria-label="Import"
        onpointerdown={(event) => event.preventDefault()}
        onclick={() => applyTypstSnippet('#import "', '"')}
      >imp</button>
      <button
        type="button"
        class="rn-format-btn rn-format-text"
        aria-label="Comment"
        onpointerdown={(event) => event.preventDefault()}
        onclick={() => applyTypstLinePrefix("// ")}
      >//</button>
    </div>
  {:else}
  <div
    class="rn-format-ribbon"
    role="toolbar"
    aria-label="Formatting"
    style={`bottom: calc(env(safe-area-inset-bottom) + ${keyboardInset}px)`}
  >
    <button
      type="button"
      class="rn-format-btn rn-format-text"
      aria-label="Slash command"
      title="Slash command"
      onpointerdown={(event) => event.preventDefault()}
      onclick={triggerSlashCommand}
    >
      /
    </button>
    <span class="rn-format-sep" aria-hidden="true"></span>
    <button
      type="button"
      class="rn-format-btn"
      aria-label="Undo"
      onpointerdown={(event) => event.preventDefault()}
      onclick={runUndo}
    >
      <ArrowCounterClockwise size={17} />
    </button>
    <button
      type="button"
      class="rn-format-btn"
      aria-label="Redo"
      onpointerdown={(event) => event.preventDefault()}
      onclick={runRedo}
    >
      <ArrowClockwise size={17} />
    </button>
    <button
      type="button"
      class="rn-format-btn"
      aria-label="Find in note"
      title="Find in note"
      onpointerdown={(event) => event.preventDefault()}
      onclick={() => {
        if (cmView) openSearchPanel(cmView);
      }}
    >
      Find
    </button>
    <span class="rn-format-sep" aria-hidden="true"></span>
    <button
      type="button"
      class="rn-format-btn"
      aria-label="Indent"
      title="Indent (Tab)"
      onpointerdown={(event) => event.preventDefault()}
      onclick={runIndent}
    >
      <TextIndent size={17} />
    </button>
    <button
      type="button"
      class="rn-format-btn"
      aria-label="Outdent"
      title="Outdent (Shift+Tab)"
      onpointerdown={(event) => event.preventDefault()}
      onclick={runOutdent}
    >
      <TextOutdent size={17} />
    </button>
    {#if !tableEdit.actions}
    <button
      type="button"
      class="rn-format-btn"
      aria-label="Toggle checklist"
      title="Toggle checklist"
      onpointerdown={(event) => event.preventDefault()}
      onclick={toggleChecklist}
    >
      <CheckSquare size={17} />
    </button>
    <button
      type="button"
      class="rn-format-btn"
      aria-label="Insert table"
      title="Insert table"
      onpointerdown={(event) => event.preventDefault()}
      onclick={insertTable}
    >
      <Table size={17} />
    </button>
    <span class="rn-format-sep" aria-hidden="true"></span>
    <button
      type="button"
      class="rn-format-btn"
      data-rn-active={headingSheetOpen}
      aria-label="Heading"
      aria-expanded={headingSheetOpen}
      onpointerdown={(event) => event.preventDefault()}
      onclick={() => (headingSheetOpen = !headingSheetOpen)}
    >
      <TextH size={17} />
    </button>
    {/if}
    <button
      type="button"
      class="rn-format-btn"
      aria-label="Bold"
      onpointerdown={(event) => event.preventDefault()}
      onclick={() => wrapSelection("**")}
    >
      <TextB size={17} />
    </button>
    <button
      type="button"
      class="rn-format-btn"
      aria-label="Italic"
      onpointerdown={(event) => event.preventDefault()}
      onclick={() => wrapSelection("*")}
    >
      <TextItalic size={17} />
    </button>
    <button
      type="button"
      class="rn-format-btn"
      aria-label="Strikethrough"
      onpointerdown={(event) => event.preventDefault()}
      onclick={() => wrapSelection("~~")}
    >
      <TextStrikethrough size={17} />
    </button>
    <button
      type="button"
      class="rn-format-btn"
      aria-label="Inline code"
      onpointerdown={(event) => event.preventDefault()}
      onclick={() => wrapSelection("`")}
    >
      <Code size={17} />
    </button>
    <button
      type="button"
      class="rn-format-btn"
      aria-label="Link"
      onpointerdown={(event) => event.preventDefault()}
      onclick={() => wrapSelection("[[", "]]")}
    >
      <LinkSimple size={17} />
    </button>
    <button
      type="button"
      class="rn-format-btn"
      aria-label="Attachment"
      onpointerdown={(event) => event.preventDefault()}
      onclick={() => insertSnippet("![[")}
    >
      <Paperclip size={17} />
    </button>
    <button
      type="button"
      class="rn-format-btn"
      aria-label="Quote"
      onpointerdown={(event) => event.preventDefault()}
      onclick={() => toggleBlockquote()}
    >
      <Quotes size={17} />
    </button>
    {#if tableEdit.actions}
      <span class="rn-format-sep" aria-hidden="true"></span>
      <button
        type="button"
        class="rn-format-btn rn-format-text"
        aria-label="Add table row"
        title="Add row"
        onpointerdown={(event) => event.preventDefault()}
        onclick={() => tableEdit.actions?.addRow()}
      >
        +R
      </button>
      <button
        type="button"
        class="rn-format-btn rn-format-text"
        aria-label="Delete table row"
        title="Delete row"
        onpointerdown={(event) => event.preventDefault()}
        onclick={() => tableEdit.actions?.deleteRow()}
      >
        −R
      </button>
      <button
        type="button"
        class="rn-format-btn rn-format-text"
        aria-label="Add table column"
        title="Add column"
        onpointerdown={(event) => event.preventDefault()}
        onclick={() => tableEdit.actions?.addColumn()}
      >
        +C
      </button>
      <button
        type="button"
        class="rn-format-btn rn-format-text"
        aria-label="Delete table column"
        title="Delete column"
        onpointerdown={(event) => event.preventDefault()}
        onclick={() => tableEdit.actions?.deleteColumn()}
      >
        −C
      </button>
    {/if}
    {#if onToggleViewMode}
      <span class="rn-format-sep" aria-hidden="true"></span>
      <button
        type="button"
        class="rn-format-btn"
        aria-label="Reading preview"
        title="Reading preview"
        onpointerdown={(event) => event.preventDefault()}
        onclick={() => onToggleViewMode?.()}
      >
        <Eye size={17} />
      </button>
    {/if}
  </div>
  {/if}
{/if}

{#if ctxMenu}
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  {#snippet submenuContent(kind: SubmenuKind)}
    {#if kind === "format"}
      {#if ctxMenu?.tableMenu?.isMultiCellSelection}
        {@const tm = ctxMenu.tableMenu}
        <button type="button" class="rn-ctx-item" onclick={() => runTableAction(() => tm.formatCells("bold"))}>
          <TextB size={15} />
          <span>Bold</span>
        </button>
        <button type="button" class="rn-ctx-item" onclick={() => runTableAction(() => tm.formatCells("italic"))}>
          <TextItalic size={15} />
          <span>Italic</span>
        </button>
        <button type="button" class="rn-ctx-item" onclick={() => runTableAction(() => tm.formatCells("strikethrough"))}>
          <TextStrikethrough size={15} />
          <span>Strikethrough</span>
        </button>
        <button type="button" class="rn-ctx-item" onclick={() => runTableAction(() => tm.formatCells("highlight"))}>
          <Highlighter size={15} />
          <span>Highlight</span>
        </button>
        <div class="rn-ctx-sep"></div>
        <button type="button" class="rn-ctx-item" onclick={() => runTableAction(() => tm.formatCells("code"))}>
          <Code size={15} />
          <span>Code</span>
        </button>
        <button type="button" class="rn-ctx-item" onclick={() => runTableAction(() => tm.formatCells("math"))}>
          <MathOperations size={15} />
          <span>Math</span>
        </button>
        <button type="button" class="rn-ctx-item" onclick={() => runTableAction(() => tm.formatCells("comment"))}>
          <Percent size={15} />
          <span>Comment</span>
        </button>
        <div class="rn-ctx-sep"></div>
        <button type="button" class="rn-ctx-item" onclick={() => runTableAction(() => tm.formatCells("clear"))}>
          <Eraser size={15} />
          <span>Clear formatting</span>
        </button>
      {:else}
        <button type="button" class="rn-ctx-item" onclick={() => ctxWrap("**")}>
          <TextB size={15} />
          <span>Bold</span>
        </button>
        <button type="button" class="rn-ctx-item" onclick={() => ctxWrap("*")}>
          <TextItalic size={15} />
          <span>Italic</span>
        </button>
        <button type="button" class="rn-ctx-item" onclick={() => ctxWrap("~~")}>
          <TextStrikethrough size={15} />
          <span>Strikethrough</span>
        </button>
        <button type="button" class="rn-ctx-item" onclick={() => ctxWrap("`")}>
          <Code size={15} />
          <span>Inline code</span>
        </button>
        <button type="button" class="rn-ctx-item" onclick={() => ctxWrap("==")}>
          <Highlighter size={15} />
          <span>Highlight</span>
        </button>
        <button type="button" class="rn-ctx-item" onclick={() => ctxWrap("$")}>
          <MathOperations size={15} />
          <span>Inline math</span>
        </button>
        <button type="button" class="rn-ctx-item" onclick={() => ctxWrap("%%")}>
          <Percent size={15} />
          <span>Comment</span>
        </button>
      {/if}
    {:else if kind === "paragraph"}
      {#each [1, 2, 3, 4, 5, 6] as level (level)}
        <button
          type="button"
          class="rn-ctx-item"
          onclick={() => setHeading(level)}
        >
          <span>Heading {level}</span>
        </button>
      {/each}
      <div class="rn-ctx-sep"></div>
      <button
        type="button"
        class="rn-ctx-item"
        onclick={() => toggleBlockquote()}
      >
        <Quotes size={15} />
        <span>Quote</span>
      </button>
      <button
        type="button"
        class="rn-ctx-item"
        onclick={() => insertSnippet("\n> [!note] Note\n> \n")}
      >
        <Quotes size={15} />
        <span>Callout</span>
      </button>
    {:else if kind === "insert"}
      <button
        type="button"
        class="rn-ctx-item"
        onclick={insertTable}
      >
        <Table size={15} />
        <span>Table</span>
      </button>
      <button
        type="button"
        class="rn-ctx-item"
        onclick={openDatabasePicker}
      >
        <Table size={15} />
        <span>Database table</span>
      </button>
      <button
        type="button"
        class="rn-ctx-item"
        onclick={() => insertSnippet("\n$$ x^2 $$\n")}
      >
        <MathOperations size={15} />
        <span>Math block</span>
      </button>
      <button
        type="button"
        class="rn-ctx-item"
        onclick={() => insertSnippet("$x$")}
      >
        <MathOperations size={15} />
        <span>Inline math</span>
      </button>
      <button
        type="button"
        class="rn-ctx-item"
        onclick={() => insertSnippet("![[")}
      >
        <Paperclip size={15} />
        <span>Attachment</span>
      </button>
      <button
        type="button"
        class="rn-ctx-item"
        onclick={insertFootnote}
      >
        <Asterisk size={15} />
        <span>Footnote</span>
      </button>
      <div class="rn-ctx-sep"></div>
      <button
        type="button"
        class="rn-ctx-item"
        onclick={() => insertSnippet("\n\n---\n")}
      >
        <Minus size={15} />
        <span>Horizontal rule</span>
      </button>
      <button
        type="button"
        class="rn-ctx-item"
        onclick={() => insertSnippet("\n> [!note] Note\n> \n")}
      >
        <Quotes size={15} />
        <span>Callout</span>
      </button>
      <button
        type="button"
        class="rn-ctx-item"
        onclick={() =>
          insertSnippet("```rn-component:callout-card\ntitle: \n```")}
      >
        <PuzzlePiece size={15} />
        <span>Custom component</span>
      </button>
    {:else if kind === "row" && ctxMenu?.tableMenu}
      {@const tm = ctxMenu.tableMenu}
      <button type="button" class="rn-ctx-item" onclick={() => runTableAction(tm.addRowAbove)}>
        <ArrowUp size={15} />
        <span>Add row above</span>
      </button>
      <button type="button" class="rn-ctx-item" onclick={() => runTableAction(tm.addRowBelow)}>
        <ArrowDown size={15} />
        <span>Add row below</span>
      </button>
      <div class="rn-ctx-sep"></div>
      <button
        type="button"
        class="rn-ctx-item"
        disabled={tm.row <= 0}
        onclick={() => runTableAction(tm.moveRowUp)}
      >
        <ArrowUp size={15} />
        <span>Move row up</span>
      </button>
      <button
        type="button"
        class="rn-ctx-item"
        disabled={tm.row >= tm.rowCount - 1}
        onclick={() => runTableAction(tm.moveRowDown)}
      >
        <ArrowDown size={15} />
        <span>Move row down</span>
      </button>
      <div class="rn-ctx-sep"></div>
      <button type="button" class="rn-ctx-item" onclick={() => runTableAction(tm.duplicateRow)}>
        <Copy size={15} />
        <span>Duplicate row</span>
      </button>
      <button
        type="button"
        class="rn-ctx-item"
        disabled={tm.rowCount <= 1}
        onclick={() => runTableAction(tm.deleteRow)}
      >
        <Trash size={15} />
        <span>Delete row</span>
      </button>
    {:else if kind === "column" && ctxMenu?.tableMenu}
      {@const tm = ctxMenu.tableMenu}
      <button type="button" class="rn-ctx-item" onclick={() => runTableAction(tm.addColumnLeft)}>
        <ArrowLeft size={15} />
        <span>Add column left</span>
      </button>
      <button type="button" class="rn-ctx-item" onclick={() => runTableAction(tm.addColumnRight)}>
        <ArrowRight size={15} />
        <span>Add column right</span>
      </button>
      <div class="rn-ctx-sep"></div>
      <button
        type="button"
        class="rn-ctx-item"
        disabled={tm.col <= 0}
        onclick={() => runTableAction(tm.moveColumnLeft)}
      >
        <ArrowLeft size={15} />
        <span>Move column left</span>
      </button>
      <button
        type="button"
        class="rn-ctx-item"
        disabled={tm.col >= tm.colCount - 1}
        onclick={() => runTableAction(tm.moveColumnRight)}
      >
        <ArrowRight size={15} />
        <span>Move column right</span>
      </button>
      <div class="rn-ctx-sep"></div>
      <button type="button" class="rn-ctx-item" onclick={() => runTableAction(tm.duplicateColumn)}>
        <Copy size={15} />
        <span>Duplicate column</span>
      </button>
      <button
        type="button"
        class="rn-ctx-item"
        disabled={tm.colCount <= 1}
        onclick={() => runTableAction(tm.deleteColumn)}
      >
        <Trash size={15} />
        <span>Delete column</span>
      </button>
    {/if}
  {/snippet}

  {#snippet ctxMenuItems(isSheet: boolean)}
    {#if ctxMenu?.tableMenu?.isMultiCellSelection}
      {@const tm = ctxMenu.tableMenu}
      <button type="button" class="rn-ctx-item" onclick={() => execClipboard("cut")}>
        <Scissors size={15} />
        <span>Cut</span>
      </button>
      <button type="button" class="rn-ctx-item" onclick={() => execClipboard("copy")}>
        <Copy size={15} />
        <span>Copy</span>
      </button>
      <button type="button" class="rn-ctx-item" onclick={() => execClipboard("paste")}>
        <ClipboardText size={15} />
        <span>Paste</span>
      </button>
      <div class="rn-ctx-sep"></div>

      {#if isSheet}
        <button
          type="button"
          class="rn-ctx-item"
          onclick={() => (mobileSheetSub = "format")}
        >
          <TextB size={15} />
          <span>Format</span>
          <CaretRight size={12} class="rn-ctx-chevron" />
        </button>
      {:else}
        <details
          class="rn-ctx-submenu"
          onmouseenter={(event) => openFlyout("format", event.currentTarget)}
          onmouseleave={scheduleFlyoutClose}
          ontoggle={onSubmenuToggle}
        >
          <summary class="rn-ctx-item">
            <TextB size={15} />
            <span>Format</span>
            <CaretRight size={12} class="rn-ctx-chevron" />
          </summary>
          <div class="rn-ctx-submenu-panel">
            {@render submenuContent("format")}
          </div>
        </details>
      {/if}

      <div class="rn-ctx-sep"></div>
      <button type="button" class="rn-ctx-item" onclick={() => runTableAction(() => tm.alignColumns("left"))}>
        <TextAlignLeft size={15} />
        <span>Align left</span>
      </button>
      <button type="button" class="rn-ctx-item" onclick={() => runTableAction(() => tm.alignColumns("center"))}>
        <TextAlignCenter size={15} />
        <span>Align center</span>
      </button>
      <button type="button" class="rn-ctx-item" onclick={() => runTableAction(() => tm.alignColumns("right"))}>
        <TextAlignRight size={15} />
        <span>Align right</span>
      </button>

      <div class="rn-ctx-sep"></div>
      <button type="button" class="rn-ctx-item" onclick={() => runTableAction(tm.clearCells)}>
        <Eraser size={15} />
        <span>Clear cells</span>
      </button>
      <button type="button" class="rn-ctx-item" onclick={() => runTableAction(tm.deleteCells)}>
        <Trash size={15} />
        <span>Delete cells</span>
      </button>
    {:else}
    <button type="button" class="rn-ctx-item" onclick={() => ctxWrap("[[", "]]")}>
      <LinkSimple size={15} />
      <span>Add link</span>
    </button>
    <button
      type="button"
      class="rn-ctx-item"
      onclick={() => ctxWrap("[", "](https://)")}
    >
      <LinkSimple size={15} />
      <span>Add external link</span>
    </button>
    <div class="rn-ctx-sep"></div>

    {#if isSheet}
      <button
        type="button"
        class="rn-ctx-item"
        onclick={() => (mobileSheetSub = "format")}
      >
        <TextB size={15} />
        <span>Format</span>
        <CaretRight size={12} class="rn-ctx-chevron" />
      </button>
    {:else}
      <details
        class="rn-ctx-submenu"
        onmouseenter={(event) => openFlyout("format", event.currentTarget)}
        onmouseleave={scheduleFlyoutClose}
        ontoggle={onSubmenuToggle}
      >
        <summary class="rn-ctx-item">
          <TextB size={15} />
          <span>Format</span>
          <CaretRight size={12} class="rn-ctx-chevron" />
        </summary>
        <div class="rn-ctx-submenu-panel">
          {@render submenuContent("format")}
        </div>
      </details>
    {/if}

    {#if ctxMenu?.tableMenu}
      <div class="rn-ctx-item is-disabled" aria-disabled="true">
        <TextH size={15} />
        <span>Paragraph</span>
        <CaretRight size={12} class="rn-ctx-chevron" />
      </div>
      <div class="rn-ctx-item is-disabled" aria-disabled="true">
        <Plus size={15} />
        <span>Insert</span>
        <CaretRight size={12} class="rn-ctx-chevron" />
      </div>
    {:else if isSheet}
      <button
        type="button"
        class="rn-ctx-item"
        onclick={() => (mobileSheetSub = "paragraph")}
      >
        <TextH size={15} />
        <span>Paragraph</span>
        <CaretRight size={12} class="rn-ctx-chevron" />
      </button>
      <button
        type="button"
        class="rn-ctx-item"
        onclick={() => (mobileSheetSub = "insert")}
      >
        <Plus size={15} />
        <span>Insert</span>
        <CaretRight size={12} class="rn-ctx-chevron" />
      </button>
    {:else}
      <details
        class="rn-ctx-submenu"
        onmouseenter={(event) => openFlyout("paragraph", event.currentTarget)}
        onmouseleave={scheduleFlyoutClose}
        ontoggle={onSubmenuToggle}
      >
        <summary class="rn-ctx-item">
          <TextH size={15} />
          <span>Paragraph</span>
          <CaretRight size={12} class="rn-ctx-chevron" />
        </summary>
        <div class="rn-ctx-submenu-panel">
          {@render submenuContent("paragraph")}
        </div>
      </details>

      <details
        class="rn-ctx-submenu"
        onmouseenter={(event) => openFlyout("insert", event.currentTarget)}
        onmouseleave={scheduleFlyoutClose}
        ontoggle={onSubmenuToggle}
      >
        <summary class="rn-ctx-item">
          <Plus size={15} />
          <span>Insert</span>
          <CaretRight size={12} class="rn-ctx-chevron" />
        </summary>
        <div class="rn-ctx-submenu-panel">
          {@render submenuContent("insert")}
        </div>
      </details>
    {/if}

    <div class="rn-ctx-sep"></div>
    <button
      type="button"
      class="rn-ctx-item"
      disabled={!ctxMenu?.hasSelection}
      onclick={() => execClipboard("cut")}
    >
      <Scissors size={15} />
      <span>Cut</span>
    </button>
    <button
      type="button"
      class="rn-ctx-item"
      disabled={!ctxMenu?.hasSelection}
      onclick={() => execClipboard("copy")}
    >
      <Copy size={15} />
      <span>Copy</span>
    </button>
    <button type="button" class="rn-ctx-item" onclick={() => execClipboard("paste")}>
      <ClipboardText size={15} />
      <span>Paste</span>
    </button>
    <button type="button" class="rn-ctx-item" onclick={() => execClipboard("pastePlain")}>
      <ClipboardText size={15} />
      <span>Paste as plain text</span>
    </button>
    <button
      type="button"
      class="rn-ctx-item"
      onclick={() => execClipboard("selectAll")}
    >
      <SelectionAll size={15} />
      <span>Select all</span>
    </button>

    {#if ctxMenu?.tableMenu}
      {@const tm = ctxMenu.tableMenu}
      <div class="rn-ctx-sep"></div>
      {#if isSheet}
        <button
          type="button"
          class="rn-ctx-item"
          onclick={() => (mobileSheetSub = "row")}
        >
          <Rows size={15} />
          <span>Row</span>
          <CaretRight size={12} class="rn-ctx-chevron" />
        </button>
        <button
          type="button"
          class="rn-ctx-item"
          onclick={() => (mobileSheetSub = "column")}
        >
          <Columns size={15} />
          <span>Column</span>
          <CaretRight size={12} class="rn-ctx-chevron" />
        </button>
      {:else}
        <details
          class="rn-ctx-submenu"
          onmouseenter={(event) => openFlyout("row", event.currentTarget)}
          onmouseleave={scheduleFlyoutClose}
          ontoggle={onSubmenuToggle}
        >
          <summary class="rn-ctx-item">
            <Rows size={15} />
            <span>Row</span>
            <CaretRight size={12} class="rn-ctx-chevron" />
          </summary>
          <div class="rn-ctx-submenu-panel">
            {@render submenuContent("row")}
          </div>
        </details>

        <details
          class="rn-ctx-submenu"
          onmouseenter={(event) => openFlyout("column", event.currentTarget)}
          onmouseleave={scheduleFlyoutClose}
          ontoggle={onSubmenuToggle}
        >
          <summary class="rn-ctx-item">
            <Columns size={15} />
            <span>Column</span>
            <CaretRight size={12} class="rn-ctx-chevron" />
          </summary>
          <div class="rn-ctx-submenu-panel">
            {@render submenuContent("column")}
          </div>
        </details>
      {/if}

      <div class="rn-ctx-sep"></div>
      <button
        type="button"
        class="rn-ctx-item"
        disabled={tm.rowCount <= 2}
        onclick={() => runTableAction(tm.sortAscending)}
      >
        <SortAscending size={15} />
        <span>Sort by column (A to Z)</span>
      </button>
      <button
        type="button"
        class="rn-ctx-item"
        disabled={tm.rowCount <= 2}
        onclick={() => runTableAction(tm.sortDescending)}
      >
        <SortDescending size={15} />
        <span>Sort by column (Z to A)</span>
      </button>
    {/if}
    {/if}
    {#if pluginMenuItems.length > 0}
      <div class="rn-ctx-sep"></div>
      <div class="rn-ctx-section">Plugins</div>
      {#each pluginMenuItems as item (item.id)}
        {#if item.section}
          <div class="rn-ctx-section">{item.section}</div>
        {/if}
        <button
          type="button"
          class="rn-ctx-item"
          onclick={() => runPluginItem(item)}
        >
          {#if item.icon}
            <span class="rn-ctx-icon">{@html item.icon}</span>
          {/if}
          <span>{item.label}</span>
        </button>
      {/each}
    {/if}
  {/snippet}

  {#if isMobile && mobileCtxMode === "pill"}
    <div
      class="rn-mobile-ctx-pill"
      style={`left: ${ctxMenu.x}px; top: ${ctxMenu.y}px;`}
      role="toolbar"
      tabindex="-1"
      aria-label="Selection actions"
      onclick={(e) => e.stopPropagation()}
      onkeydown={(e) => {
        if (e.key === "Escape") ctxMenu = null;
      }}
    >
      {#if ctxMenu.hasSelection}
        <button
          type="button"
          class="rn-mobile-ctx-pill-btn"
          onpointerdown={(e) => e.preventDefault()}
          onclick={() => execClipboard("cut")}
        >
          Cut
        </button>
        <button
          type="button"
          class="rn-mobile-ctx-pill-btn"
          onpointerdown={(e) => e.preventDefault()}
          onclick={() => execClipboard("copy")}
        >
          Copy
        </button>
      {/if}
      <button
        type="button"
        class="rn-mobile-ctx-pill-btn"
        onpointerdown={(e) => e.preventDefault()}
        onclick={() => execClipboard("paste")}
      >
        Paste
      </button>
      {#if !ctxMenu.hasSelection}
        <button
          type="button"
          class="rn-mobile-ctx-pill-btn"
          onpointerdown={(e) => e.preventDefault()}
          onclick={() => execClipboard("selectAll")}
        >
          Select all
        </button>
      {/if}
      <button
        type="button"
        class="rn-mobile-ctx-pill-btn rn-mobile-ctx-pill-more"
        aria-label="More actions"
        title="More actions"
        onpointerdown={(e) => e.preventDefault()}
        onclick={(e) => {
          e.stopPropagation();
          mobileSheetSub = null;
          mobileCtxMode = "sheet";
        }}
      >
        <DotsThreeVertical size={16} />
      </button>
    </div>
  {:else if isMobile && mobileCtxMode === "sheet"}
    <div
      class="rn-prop-sheet-backdrop"
      role="presentation"
      onclick={() => {
        ctxMenu = null;
        mobileSheetSub = null;
      }}
      onkeydown={(e) => {
        if (e.key === "Escape") {
          ctxMenu = null;
          mobileSheetSub = null;
        }
      }}
    >
      <div
        class="rn-prop-sheet"
        role="menu"
        tabindex="-1"
        onclick={(e) => e.stopPropagation()}
        onkeydown={(e) => {
          if (e.key === "Escape") {
            ctxMenu = null;
            mobileSheetSub = null;
          }
        }}
      >
        <div class="rn-prop-sheet-handle" aria-hidden="true"></div>
        <div class="rn-prop-sheet-header">
          {#if mobileSheetSub}
            <button
              type="button"
              class="rn-prop-sheet-back"
              onclick={() => (mobileSheetSub = null)}
            >
              <CaretLeft size={16} />
              <span>{SUBMENU_TITLES[mobileSheetSub]}</span>
            </button>
          {:else}
            <span class="rn-prop-sheet-title">Actions</span>
          {/if}
        </div>
        <div class="rn-prop-sheet-list">
          {#if mobileSheetSub}
            {@render submenuContent(mobileSheetSub)}
          {:else}
            {@render ctxMenuItems(true)}
          {/if}
        </div>
      </div>
    </div>
  {:else}
    <div
      class="rn-context-menu"
      style={`left: ${ctxMenu.x}px; top: ${ctxMenu.y}px; width: ${ctxMenu.width}px; max-height: ${ctxMenu.maxHeight ?? window.innerHeight - ctxMenu.y - 8}px; overflow-y: auto;`}
      role="menu"
      tabindex="-1"
      onclick={(e) => e.stopPropagation()}
      onscroll={() => (flyout = null)}
      onkeydown={(e) => {
        if (e.key === "Escape") {
          flyout = null;
          ctxMenu = null;
        }
      }}
    >
      {@render ctxMenuItems(false)}
    </div>
    {#if flyout}
      <div
        class="rn-ctx-submenu-panel rn-ctx-flyout"
        role="menu"
        tabindex="-1"
        style={`left: ${flyout.left}px; top: ${flyout.top}px; max-height: ${flyout.maxHeight}px;`}
        onmouseenter={cancelFlyoutClose}
        onmouseleave={scheduleFlyoutClose}
        onmousedown={(e) => {
          e.preventDefault();
          e.stopPropagation();
        }}
        onclick={(e) => e.stopPropagation()}
        onkeydown={(e) => {
          if (e.key === "Escape") {
            flyout = null;
            ctxMenu = null;
          }
        }}
      >
        {@render submenuContent(flyout.kind)}
      </div>
    {/if}
  {/if}
{/if}

<DatabasePickerDialog
  bind:open={dbPickerOpen}
  {vaultPath}
  {vaultEntries}
  onPick={insertDatabaseEmbed}
/>


