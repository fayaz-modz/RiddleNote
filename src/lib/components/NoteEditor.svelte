<script lang="ts">
  import { onDestroy, untrack } from "svelte";
  import { MediaQuery } from "svelte/reactivity";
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
  import { languages } from "@codemirror/language-data";
  import { listen } from "@tauri-apps/api/event";
  import * as Y from "yjs";
  import { yCollab } from "y-codemirror.next";
  import {
    Awareness,
    applyAwarenessUpdate,
    encodeAwarenessUpdate,
  } from "y-protocols/awareness";
  import {
    collabOpenDoc,
    collabSendAwareness,
    collabSendDocUpdate,
  } from "$lib/api/collab";
  import {
    collabStore,
    findOutOfScopeLinks,
    findShareForPath,
    shareLocalPath,
    shareRelativePath,
    shouldStoreImageAsBase64,
  } from "$lib/collab/collab.svelte";
  import { Compartment, EditorState, StateEffect } from "@codemirror/state";
  import { EditorView, keymap } from "@codemirror/view";
  import { createRiddlenoteAutocomplete } from "$lib/editor/autocomplete";
  import { createMarkdownFoldingExtension } from "$lib/editor/folding";
  import { createSyntaxHighlightExtension } from "$lib/editor/highlight";
  import {
    ArrowClockwise,
    ArrowCounterClockwise,
    ArrowDown,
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
    createLivePreviewExtension,
    refreshPreviewEffect,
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
  import { extractFrontmatter } from "$lib/markdown/renderer";
  import { extractNoteCssClasses } from "$lib/markdown/propertyTypes";
  import { writeVaultBinaryFile } from "$lib/api/vault";
  import { openImageLightbox } from "$lib/editor/imageLightbox.svelte";
  import CollabAvatarStack from "./CollabAvatarStack.svelte";
  import ImageLightbox from "./ImageLightbox.svelte";
  import MarkdownPreview from "./MarkdownPreview.svelte";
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
    deviceName?: string;
    vaultEntries?: VaultEntry[];
    vaultIndex?: VaultIndex;
    headingTarget?: { relPath: string; heading: string; nonce: number } | null;
    rawCode?: boolean;
    onChange: (next: string) => void;
    onSave: () => void;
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
    deviceName = "",
    vaultEntries = [],
    vaultIndex,
    headingTarget = null,
    rawCode = false,
    onChange,
    onSave,
    onOpenWikilink,
    onRename,
    onToggleViewMode,
  }: Props = $props();

  let ext = $derived(relPath.split(".").pop()?.toLowerCase() ?? "md");
  let isMarkdown = $derived(ext === "md");
  let isPdf = $derived(ext === "pdf");
  let isPreview = $derived(viewMode === "preview");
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

  let parsedFm = $derived(
    isMarkdown ? extractFrontmatter(content) : { entries: [], body: content }
  );
  let noteCssClasses = $derived(extractNoteCssClasses(parsedFm.entries));
  let frontmatterPrefix = $derived.by(() => {
    if (!isMarkdown) return "";
    const m = content.match(/^---\r?\n[\s\S]*?\r?\n---\r?\n*/);
    return m ? m[0] : "";
  });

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

  let activeCollabShare = $derived(findShareForPath(relPath));
  let activeCollabShareId = $derived(activeCollabShare?.id ?? null);
  let activeCollabShareRel = $derived(
    activeCollabShare ? shareRelativePath(activeCollabShare, relPath) : ""
  );
  let outOfScopeWarnings = $derived(findOutOfScopeLinks(relPath, content));
  let yCollabDocActive = false;
  let lastLocalContent: string | null = null;
  let pendingChangeValue: string | null = null;
  let pendingChangeTimer: ReturnType<typeof setTimeout> | null = null;
  let pendingChangeMaxTimer: ReturnType<typeof setTimeout> | null = null;

  function emitChange(next: string) {
    lastLocalContent = next;
    onChange(next);
  }

  function flushPendingChange() {
    if (pendingChangeTimer) {
      clearTimeout(pendingChangeTimer);
      pendingChangeTimer = null;
    }
    if (pendingChangeMaxTimer) {
      clearTimeout(pendingChangeMaxTimer);
      pendingChangeMaxTimer = null;
    }
    if (pendingChangeValue !== null) {
      const next = pendingChangeValue;
      pendingChangeValue = null;
      emitChange(next);
    }
  }

  function scheduleOnChange(next: string) {
    pendingChangeValue = next;
    if (pendingChangeTimer) clearTimeout(pendingChangeTimer);
    pendingChangeTimer = setTimeout(() => {
      flushPendingChange();
    }, 120);
    if (!pendingChangeMaxTimer) {
      pendingChangeMaxTimer = setTimeout(() => {
        flushPendingChange();
      }, 500);
    }
  }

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
    if (shouldStoreImageAsBase64(relPath)) {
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
      return `![[${target}]]`;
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
        ".cm-scroller": { overflow: "visible" },
        ".cm-content": {
          padding: "0 var(--rn-doc-pad-x)",
          boxSizing: "border-box",
          caretColor: "var(--rn-accent)",
        },
        ".cm-line": { padding: "2px 0" },
        ".cm-cursor, .cm-dropCursor": {
          borderLeftColor: "var(--rn-accent)",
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

  const pluginMenuItems = $derived.by(() => {
    const view = cmView;
    if (!ctxMenu || !view) return [];
    return collectEditorMenuItems({
      view,
      vaultPath,
      relPath,
      hasSelection: !view.state.selection.main.empty,
    });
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
    const key = `${vaultPath}::${relPath}::${rawCode ? "raw" : "live"}`;

    if (!isMarkdown || !host) {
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
      cmView.destroy();
      cmView = null;
    }

    mountedKey = key;
    lastLocalContent = null;
    const initialDoc = untrack(() => parsedFm.body);
    const initialPreview = untrack(() => isPreview);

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
        markdown({ base: markdownLanguage, codeLanguages: languages }),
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
        modeCompartment.of([
          EditorView.editable.of(!initialPreview),
          EditorState.readOnly.of(initialPreview),
        ]),
        createRiddlenoteAutocomplete({
          getVaultEntries: () => vaultEntries,
          getVaultPath: () => vaultPath,
        }),
        createMarkdownFoldingExtension(),
        keymap.of([
          {
            key: "Mod-s",
            run: () => {
              flushPendingChange();
              onSave();
              return true;
            },
          },
          indentWithTab,
          ...defaultKeymap,
          ...historyKeymap,
        ]),
        ...(rawCode
          ? []
          : [
          createLivePreviewExtension({
            getVaultPath: () => vaultPath,
            getRelPath: () => relPath,
            isPreview: () => isPreview,
            getAllowInlineJs: () => allowInlineJs,
            onOpenWikilink,
            onPasteImage: savePastedImage,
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
            if (pendingChangeTimer) {
              clearTimeout(pendingChangeTimer);
              pendingChangeTimer = null;
            }
            if (pendingChangeMaxTimer) {
              clearTimeout(pendingChangeMaxTimer);
              pendingChangeMaxTimer = null;
            }
            pendingChangeValue = null;
            emitChange(`${fmEffect.next}${update.state.doc.toString()}`);
          } else if (update.docChanged) {
            const nextBody = update.state.doc.toString();
            const prefix = untrack(() => frontmatterPrefix);
            scheduleOnChange(prefix ? `${prefix}${nextBody}` : nextBody);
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
  });

  $effect(() => {
    const shareId = activeCollabShareId;
    const shareRel = activeCollabShareRel;
    const view = cmView;
    const vp = vaultPath;
    const rp = relPath;
    if (!view || !shareId || !vp || !rp || !isMarkdown || rawCode) {
      yCollabDocActive = false;
      if (view) {
        view.dispatch({ effects: collabCompartment.reconfigure([]) });
      }
      return;
    }
    const shareSnapshot = untrack(() => activeCollabShare);

    let cancelled = false;
    let yCollabAttached = false;
    const ydoc = new Y.Doc();
    const ytext = ydoc.getText("content");
    const awareness = new Awareness(ydoc);
    const shortId = untrack(() => collabStore.localNodeId.slice(0, 6) || "Me");
    const myColor = untrack(() => collabColorForId(collabStore.localNodeId || shortId));
    awareness.setLocalStateField("user", {
      name: untrack(() => deviceName) || shortId,
      color: myColor.color,
      colorLight: myColor.light,
    });

    let unlistenUpdate: (() => void) | null = null;
    let unlistenAwareness: (() => void) | null = null;
    let unlistenPresence: (() => void) | null = null;
    let pendingYUpdates: Uint8Array[] = [];
    let yUpdateTimer: ReturnType<typeof setTimeout> | null = null;
    let pendingAwarenessIds = new Set<number>();
    let awarenessTimer: ReturnType<typeof setTimeout> | null = null;

    const flushYUpdates = () => {
      if (yUpdateTimer) {
        clearTimeout(yUpdateTimer);
        yUpdateTimer = null;
      }
      if (pendingYUpdates.length === 0) return;
      const merged =
        pendingYUpdates.length === 1
          ? pendingYUpdates[0]
          : Y.mergeUpdates(pendingYUpdates);
      pendingYUpdates = [];
      void collabSendDocUpdate(vp, shareRel, shareId, bytesToBase64(merged));
    };

    const flushAwareness = () => {
      if (awarenessTimer) {
        clearTimeout(awarenessTimer);
        awarenessTimer = null;
      }
      if (cancelled || pendingAwarenessIds.size === 0) {
        pendingAwarenessIds.clear();
        return;
      }
      const ids = Array.from(pendingAwarenessIds);
      pendingAwarenessIds.clear();
      const encoded = encodeAwarenessUpdate(awareness, ids);
      void collabSendAwareness(vp, shareRel, shareId, bytesToBase64(encoded));
    };

    const broadcastCurrentAwareness = () => {
      if (cancelled) return;
      const encoded = encodeAwarenessUpdate(awareness, [ydoc.clientID]);
      void collabSendAwareness(vp, shareRel, shareId, bytesToBase64(encoded));
    };

    const onYUpdate = (update: Uint8Array, origin: unknown) => {
      if (origin === "remote" || cancelled) return;
      pendingYUpdates.push(update);
      if (!yUpdateTimer) {
        yUpdateTimer = setTimeout(flushYUpdates, 60);
      }
    };
    const onAwarenessUpdate = (
      changes: { added: number[]; updated: number[]; removed: number[] },
      origin: unknown
    ) => {
      if (origin === "remote" || cancelled) return;
      for (const id of changes.added) pendingAwarenessIds.add(id);
      for (const id of changes.updated) pendingAwarenessIds.add(id);
      for (const id of changes.removed) pendingAwarenessIds.add(id);
      if (pendingAwarenessIds.size === 0) return;
      if (!awarenessTimer) {
        awarenessTimer = setTimeout(flushAwareness, 60);
      }
    };

    ydoc.on("update", onYUpdate);
    awareness.on("update", onAwarenessUpdate);

    void (async () => {
      try {
        const beforeDoc = view.state.doc.toString();
        const init = await collabOpenDoc(
          vp,
          shareId,
          shareRel,
          beforeDoc.replace(/\r\n/g, "\n")
        );
        if (cancelled || cmView !== view) return;
        Y.applyUpdate(ydoc, base64ToBytes(init.updateB64), "remote");

        const currentDoc = view.state.doc.toString();
        let yStr = ytext.toString();
        if (currentDoc !== beforeDoc && yStr === beforeDoc) {
          // User typed while collabOpenDoc was opening: apply local delta onto Y.Text instead of discarding keystrokes.
          let p = 0;
          const minLen = Math.min(beforeDoc.length, currentDoc.length);
          while (p < minLen && beforeDoc.charCodeAt(p) === currentDoc.charCodeAt(p)) p++;
          let s = 0;
          while (
            s < minLen - p &&
            beforeDoc.charCodeAt(beforeDoc.length - 1 - s) ===
              currentDoc.charCodeAt(currentDoc.length - 1 - s)
          ) {
            s++;
          }
          const delCount = beforeDoc.length - p - s;
          const insText = currentDoc.slice(p, currentDoc.length - s);
          ydoc.transact(() => {
            if (delCount > 0) ytext.delete(p, delCount);
            if (insText.length > 0) ytext.insert(p, insText);
          }, "local-init");
          yStr = ytext.toString();
        } else if (currentDoc !== yStr) {
          const sel = view.state.selection.main;
          const maxPos = yStr.length;
          view.dispatch({
            changes: { from: 0, to: view.state.doc.length, insert: yStr },
            selection: {
              anchor: Math.min(sel.anchor, maxPos),
              head: Math.min(sel.head, maxPos),
            },
          });
        }

        view.dispatch({
          effects: collabCompartment.reconfigure(
            yCollab(ytext, awareness, { undoManager: false })
          ),
        });
        yCollabAttached = true;
        yCollabDocActive = true;
        broadcastCurrentAwareness();

        unlistenUpdate = await listen<{
          shareId: string;
          relPath: string;
          updateB64: string;
        }>("collab-doc-update", (ev) => {
          if (cancelled || ev.payload.shareId !== shareId) return;
          if (
            ev.payload.relPath !== shareRel &&
            (!shareSnapshot || shareLocalPath(shareSnapshot, ev.payload.relPath) !== rp)
          ) {
            return;
          }
          Y.applyUpdate(ydoc, base64ToBytes(ev.payload.updateB64), "remote");
        });

        unlistenAwareness = await listen<{
          shareId: string;
          relPath: string;
          updateB64: string;
        }>("collab-awareness", (ev) => {
          if (cancelled || ev.payload.shareId !== shareId) return;
          if (
            ev.payload.relPath !== shareRel &&
            (!shareSnapshot || shareLocalPath(shareSnapshot, ev.payload.relPath) !== rp)
          ) {
            return;
          }
          applyAwarenessUpdate(
            awareness,
            base64ToBytes(ev.payload.updateB64),
            "remote"
          );
        });

        // Whenever another peer opens this same file, share our full Yjs state + cursor right away.
        unlistenPresence = await listen<{
          shareId: string;
          relPath: string;
        }>("collab-presence", (ev) => {
          if (cancelled || ev.payload.shareId !== shareId) return;
          if (ev.payload.relPath !== shareRel) return;
          const fullState = Y.encodeStateAsUpdate(ydoc);
          void collabSendDocUpdate(vp, shareRel, shareId, bytesToBase64(fullState));
          broadcastCurrentAwareness();
        });
      } catch {
        // Fallback to local editing if iroh collab doc init fails.
      }
    })();

    return () => {
      cancelled = true;
      yCollabDocActive = false;
      flushYUpdates();
      if (awarenessTimer) {
        clearTimeout(awarenessTimer);
        awarenessTimer = null;
      }
      if (yCollabAttached) {
        awareness.setLocalState(null);
      }
      ydoc.off("update", onYUpdate);
      awareness.off("update", onAwarenessUpdate);
      unlistenUpdate?.();
      unlistenAwareness?.();
      unlistenPresence?.();
      awareness.destroy();
      ydoc.destroy();
      if (cmView === view) {
        view.dispatch({ effects: collabCompartment.reconfigure([]) });
      }
    };
  });

  $effect(() => {
    const body = parsedFm.body;
    if (!cmView || !isMarkdown) return;
    if (lastLocalContent !== null && content === lastLocalContent) return;
    const activeEl = document.activeElement;
    const editorHasFocus =
      cmView.hasFocus || (activeEl !== null && cmView.dom.contains(activeEl));
    if (
      editorHasFocus ||
      pendingChangeValue !== null ||
      pendingChangeTimer !== null ||
      pendingChangeMaxTimer !== null ||
      yCollabDocActive
    ) {
      return;
    }
    if (cmView.state.doc.toString() === body) return;
    const sel = cmView.state.selection.main;
    const maxPos = body.length;
    cmView.dispatch({
      changes: { from: 0, to: cmView.state.doc.length, insert: body },
      selection: {
        anchor: Math.min(sel.anchor, maxPos),
        head: Math.min(sel.head, maxPos),
      },
    });
  });

  $effect(() => {
    const dark = colorScheme === "dark";
    if (!cmView) return;
    cmView.dispatch({
      effects: themeCompartment.reconfigure(editorTheme(dark)),
    });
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
    if (!query) return;
    const doc = cmView.state.doc;
    for (let i = 1; i <= doc.lines; i++) {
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
    const prevPrefix = frontmatterPrefix;
    const nextPrefix =
      entries.length === 0
        ? ""
        : `---\n${entries
            .map((e) => (e.value ? `${e.key}: ${e.value}` : `${e.key}:`))
            .join("\n")}\n---\n\n`;
    if (prevPrefix === nextPrefix) return;

    if (!cmView) {
      const body = parsedFm.body;
      onChange(nextPrefix ? `${nextPrefix}${body.replace(/^\n+/, "")}` : body);
      return;
    }

    const body = cmView.state.doc.toString();
    const leadingMatch = nextPrefix ? body.match(/^\n+/) : null;
    cmView.dispatch({
      ...(leadingMatch
        ? { changes: { from: 0, to: leadingMatch[0].length, insert: "" } }
        : {}),
      effects: setFrontmatterEffect.of({ prev: prevPrefix, next: nextPrefix }),
    });
  }

  function wrapSelection(prefix: string, suffix = prefix) {
    if (!cmView || isPreview) return;
    const { from, to } = cmView.state.selection.main;
    const selected = cmView.state.doc.sliceString(from, to) || "text";
    cmView.dispatch({
      changes: { from, to, insert: `${prefix}${selected}${suffix}` },
      selection: {
        anchor: from + prefix.length,
        head: from + prefix.length + selected.length,
      },
    });
    cmView.focus();
    ctxMenu = null;
  }

  function insertSnippet(snippet: string) {
    if (!cmView || isPreview) return;
    const { from, to } = cmView.state.selection.main;
    const line = cmView.state.doc.lineAt(from);
    const quoteMatch = line.text.match(/^(\s*(?:>\s*)+)/);
    const quotePrefix = quoteMatch ? quoteMatch[1] : "";
    let finalSnippet = snippet;
    if (quotePrefix) {
      const afterPrefix = line.text.slice(quotePrefix.length).trim();
      if (finalSnippet.startsWith("\n") && afterPrefix === "") {
        finalSnippet = finalSnippet.slice(1);
      }
      finalSnippet = finalSnippet.replace(/\n/g, `\n${quotePrefix}`);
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
        selection: { anchor: 0, head: cmView.state.doc.length },
      });
    } else if (action === "copy") {
      const text = cmView.state.doc.sliceString(from, to);
      if (text) await navigator.clipboard.writeText(text);
    } else if (action === "cut" && !isPreview) {
      const text = cmView.state.doc.sliceString(from, to);
      if (text) {
        await navigator.clipboard.writeText(text);
        cmView.dispatch({ changes: { from, to, insert: "" } });
      }
    } else if (action === "pastePlain" && !isPreview) {
      const text = await navigator.clipboard.readText();
      if (text) cmView.dispatch({ changes: { from, to, insert: text } });
    } else if (action === "paste" && !isPreview) {
      let insertedImage = false;
      try {
        const clipboardItems = await navigator.clipboard.read();
        for (const item of clipboardItems) {
          const imageType = item.types.find((t) => t.startsWith("image/"));
          if (!imageType) continue;
          const blob = await item.getType(imageType);
          await insertPastedImage(
            new File([blob], `pasted.${imageExtension(imageType)}`, {
              type: imageType,
            }),
            cmView
          );
          insertedImage = true;
          break;
        }
      } catch {
        // Rich clipboard reads are not always permitted; fall back to text.
      }
      if (!insertedImage) {
        const text = await navigator.clipboard.readText();
        if (text) cmView.dispatch({ changes: { from, to, insert: text } });
      }
    }
    ctxMenu = null;
    if (!isPreview) cmView.focus();
  }

  function handleRawCodeKeydown(event: KeyboardEvent) {
    if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "s") {
      event.preventDefault();
      onSave();
      return;
    }
    if (event.key === "Tab") {
      event.preventDefault();
      const target = event.currentTarget as HTMLTextAreaElement;
      const start = target.selectionStart;
      const end = target.selectionEnd;
      const next = content.slice(0, start) + "  " + content.slice(end);
      onChange(next);
      requestAnimationFrame(() => {
        target.selectionStart = target.selectionEnd = start + 2;
      });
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
  {#if (!isMarkdown && viewMode === "preview") || isPdf}
    <MarkdownPreview
      {vaultPath}
      {relPath}
      {content}
      {allowInlineJs}
      {onOpenWikilink}
      {onChange}
    />
  {:else if !isMarkdown}
    <div class="rn-editor-pane" data-rn-pane="code-editor">
      <textarea
        class="rn-editor-textarea"
        aria-label="File source editor"
        value={content}
        oninput={(e) => onChange((e.currentTarget as HTMLTextAreaElement).value)}
        onkeydown={handleRawCodeKeydown}
        spellcheck="false"
      ></textarea>
    </div>
  {:else}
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
        {#if showProperties && (!isPreview || parsedFm.entries.length > 0)}
          <PropertiesPanel
            {vaultPath}
            entries={parsedFm.entries}
            {isPreview}
            isMobile={mobileQuery.current}
            {vaultIndex}
            onUpdateEntries={rebuildFrontmatter}
          />
        {/if}
      </header>

      <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
      <div
        class="rn-cm-host"
        data-rn-pane={isPreview ? "reading-view" : "live-editor"}
        bind:this={cmHostEl}
        onclick={(event) => {
          const target = event.target as HTMLElement | null;
          if (
            target instanceof HTMLImageElement &&
            (isPreview || target.closest(".cm-rn-embed-body"))
          ) {
            event.preventDefault();
            openImageLightbox(target.src, target.alt);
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
        onclick={() => setHeading(0)}
      >
        Body
      </button>
      {#each [1, 2, 3, 4, 5, 6] as level (level)}
        <button
          type="button"
          class="rn-heading-option"
          onpointerdown={(event) => event.preventDefault()}
          onclick={() => setHeading(level)}
        >
          H{level}
        </button>
      {/each}
    </div>
  {/if}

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
      onclick={() => insertSnippet("> ")}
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
        onclick={() => insertSnippet("> ")}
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
        onclick={() => insertSnippet("\n| Column | Column |\n| --- | --- |\n| Cell | Cell |\n")}
      >
        <Table size={15} />
        <span>Table</span>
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

<ImageLightbox />
