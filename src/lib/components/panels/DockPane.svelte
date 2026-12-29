<script lang="ts">
  import { save } from "@tauri-apps/plugin-dialog";
  import { pluginManager } from "$lib/plugins/manager.svelte";
  import {
    getTypstPluginSettings,
    setTypstLiveSplitPreview,
  } from "$lib/settings/typstPlugin";
  import { onDestroy, type Snippet } from "svelte";
  import { MediaQuery } from "svelte/reactivity";
  import { Tabs, TabsList, TabsTab } from "@ui-sdk/svelte/tabs";
  import {
    Dialog,
    DialogBackdrop,
    DialogContent,
    DialogTitle,
  } from "@ui-sdk/svelte/dialog";
  import {
    Menu,
    MenuContent,
    MenuItem,
    MenuSeparator,
    MenuTrigger,
  } from "@ui-sdk/svelte/menu";
  import {
    ArrowLeft,
    ArrowRight,
    CirclesThreePlus,
    Code,
    Database,
    DotsSixVertical,
    DotsThreeVertical,
    Eye,
    FileCode,
    FileHtml,
    FileText,
    Graph,
    Image,
    LinkSimple,
    LockKey,
    MagnifyingGlass,
    Note,
    NotePencil,
    PencilSimple,
    Plus,
    Tag,
    Trash,
    UsersThree,
    X,
  } from "phosphor-svelte";
  import { getDockContext } from "$lib/panels/context";
  import {
    clearExplorerDrag,
    clearTabDrag,
    dropTarget,
    explorerDrag,
    setDropTarget,
    tabDrag,
  } from "$lib/panels/drag.svelte";
  import { makeNoteTab, makeViewTab } from "$lib/panels/layout.svelte";
  import {
    DOCK_VIEWS,
    DOCK_VIEW_LABELS,
    SIDEBAR_VIEWS,
    type DockTab,
    type DockViewKind,
    type DropZone,
    type PaneNode,
  } from "$lib/panels/types";
  import NoteEditor from "../NoteEditor.svelte";
  import DatabaseGrid from "../DatabaseGrid.svelte";
  import PluginFileHost from "../PluginFileHost.svelte";
  import PluginViewHost from "../PluginViewHost.svelte";
  import { classifyFileSupport, findPluginForExtension, findPluginView } from "$lib/plugins/contributions";
  import MediaViewer from "../MediaViewer.svelte";
  import SidebarView from "./views/SidebarView.svelte";

  interface Props {
    pane: PaneNode;
    /** Shell controls rendered at the start/end of the tab strip. */
    headerLead?: Snippet<[string]>;
    headerTrail?: Snippet<[string]>;
  }

  let { pane, headerLead, headerTrail }: Props = $props();
  const ctx = getDockContext();

  let addMenuOpen = $state(false);
  let editorMenuOpen = $state(false);
  let rawCodeTabId = $state<string | null>(null);

  const activeTab = $derived(
    pane.tabs.find((tab) => tab.id === pane.activeTabId) ?? null
  );
  const activeDocument = $derived(
    activeTab?.kind === "note"
      ? (ctx.documents.find((doc) => doc.relPath === activeTab.relPath) ?? null)
      : null
  );
  const activeDocRelPath = $derived(
    activeTab?.relPath ?? activeDocument?.relPath ?? ""
  );
  const activeFileSupport = $derived(
    activeDocRelPath ? classifyFileSupport(activeDocRelPath) : null
  );
  const rawCode = $derived(rawCodeTabId === activeTab?.id);
  const focused = $derived(ctx.layout.focusedPaneId === pane.id);
  const isSidebarPane = $derived(ctx.sidebarPaneId === pane.id);
  const compactTabs = $derived(isSidebarPane || !!pane.sidebar);
  const availableViews = $derived(
    isSidebarPane ? SIDEBAR_VIEWS : DOCK_VIEWS
  );
  const drop = $derived(
    dropTarget.current?.paneId === pane.id ? dropTarget.current : null
  );
  const placeholderWidth = $derived(Math.max(tabDrag.current?.width ?? 90, 48));

  const VIEW_LABELS = DOCK_VIEW_LABELS;

  const missingViews = $derived(
    availableViews.filter(
      (view) => !pane.tabs.some((tab) => tab.kind === "view" && tab.view === view)
    )
  );

  function createDocHandlers(targetPath: string) {
    return {
      onChange: (next: string) => ctx.updateContent(targetPath, next),
      onPendingEdit: (pending: boolean) => ctx.setTabPendingEdit(targetPath, pending),
      registerFlush: (flush: () => void) => ctx.registerEditorFlush(targetPath, flush),
      onSave: () => ctx.saveTab(targetPath),
      onRename: (nextTitle: string) => ctx.renameNoteTitle(targetPath, nextTitle),
    };
  }

  function tabLabel(tab: DockTab): string {
    if (tab.kind === "view" && tab.view) return VIEW_LABELS[tab.view];
    if (tab.kind === "plugin-view" && tab.pluginId && tab.pluginViewId) {
      return (
        tab.pluginViewTitle ??
        findPluginView(tab.pluginId, tab.pluginViewId)?.title ??
        tab.pluginViewId
      );
    }
    const doc = ctx.documents.find((entry) => entry.relPath === tab.relPath);
    return doc?.name ?? tab.relPath?.split("/").pop() ?? "Note";
  }

  function noteExt(tab: DockTab): string {
    const rel = tab.relPath ?? "";
    const dot = rel.lastIndexOf(".");
    return dot >= 0 ? rel.slice(dot + 1).toLowerCase() : "";
  }

  function tabDirty(tab: DockTab): boolean {
    if (tab.kind !== "note") return false;
    return (
      ctx.documents.find((entry) => entry.relPath === tab.relPath)?.dirty ?? false
    );
  }

  let closingTabIds = $state<Set<string>>(new Set());

  function closeTab(tab: DockTab) {
    if (closingTabIds.has(tab.id)) return;
    if (compactTabs || isMobile) {
      ctx.closeTab(tab);
      return;
    }
    const next = new Set(closingTabIds);
    next.add(tab.id);
    closingTabIds = next;
    setTimeout(() => {
      const cleaned = new Set(closingTabIds);
      cleaned.delete(tab.id);
      closingTabIds = cleaned;
      ctx.closeTab(tab);
    }, 160);
  }

  function zoneFor(event: DragEvent): DropZone {
    const rect = (event.currentTarget as HTMLElement).getBoundingClientRect();
    const x = (event.clientX - rect.left) / rect.width;
    const y = (event.clientY - rect.top) / rect.height;
    const edge = 0.28;
    if (x < edge) return "left";
    if (x > 1 - edge) return "right";
    if (y < edge) return "top";
    if (y > 1 - edge) return "bottom";
    return "center";
  }

  function handlePaneDragOver(event: DragEvent) {
    if (!tabDrag.current && !explorerDrag.current) return;
    if (
      event.target instanceof Element &&
      event.target.closest(".rn-pane-tabbar-row")
    ) {
      return;
    }
    event.preventDefault();
    event.stopPropagation();
    if (event.dataTransfer) event.dataTransfer.dropEffect = "move";
    setDropTarget({ paneId: pane.id, tabIndex: null, zone: zoneFor(event) });
  }

  function handlePaneDragLeave(event: DragEvent) {
    const next = event.relatedTarget;
    if (next instanceof Node && (event.currentTarget as HTMLElement).contains(next)) {
      return;
    }
    if (dropTarget.current?.paneId === pane.id && dropTarget.current.zone) {
      setDropTarget(null);
    }
  }

  function existingNoteTab(relPath: string): DockTab | null {
    return (
      ctx.layout
        .panes()
        .flatMap((p) => p.tabs)
        .find((t) => t.kind === "note" && t.relPath === relPath) ?? null
    );
  }

  /** Explorer file drags: center opens in this pane, edges split. */
  function handleExplorerPaneDrop(event: DragEvent) {
    const exp = explorerDrag.current;
    if (!exp) return false;
    event.preventDefault();
    event.stopPropagation();
    const overTabbar =
      event.target instanceof Element &&
      event.target.closest(".rn-pane-tabbar-row");
    const zone: DropZone = overTabbar
      ? "center"
      : (drop?.zone ?? zoneFor(event));
    const relPath = exp.relPath;
    clearExplorerDrag();
    const existing = existingNoteTab(relPath);
    if (zone === "center") {
      if (existing) {
        const p = ctx.layout.findPaneByTab(existing.id);
        if (p) ctx.activateTab(p.id, existing.id);
      } else {
        ctx.openNote(relPath, pane.id);
      }
    } else if (existing) {
      ctx.layout.moveTabToSide(existing.id, pane.id, zone);
    } else {
      const newPaneId = ctx.layout.splitPane(pane.id, zone, makeNoteTab(relPath));
      if (newPaneId) ctx.openNote(relPath, newPaneId);
    }
    return true;
  }

  function handlePaneDrop(event: DragEvent) {
    if (handleExplorerPaneDrop(event)) return;
    const drag = tabDrag.current;
    const zone = drop?.zone ?? null;
    if (!drag || !zone) return;
    event.preventDefault();
    event.stopPropagation();
    if (zone === "center") {
      ctx.layout.moveTab(drag.tabId, pane.id);
    } else {
      ctx.layout.moveTabToSide(drag.tabId, pane.id, zone);
    }
    clearTabDrag();
  }

  function handleTabDragStart(event: DragEvent, tab: DockTab) {
    tabDrag.current = {
      tabId: tab.id,
      fromPaneId: pane.id,
      width: (event.currentTarget as HTMLElement).offsetWidth,
    };
    if (event.dataTransfer) {
      event.dataTransfer.effectAllowed = "move";
      event.dataTransfer.setData("text/plain", tab.id);
    }
  }

  /** Placeholder index for the tab strip under the pointer. */
  function placeholderIndexFor(event: DragEvent): number {
    const bar = event.currentTarget as HTMLElement;
    const tabs = Array.from(bar.querySelectorAll<HTMLElement>(".rn-tab"));
    const x = event.clientX;
    for (let index = 0; index < tabs.length; index += 1) {
      const rect = tabs[index].getBoundingClientRect();
      if (x < rect.left + rect.width / 2) return index;
    }
    return tabs.length;
  }

  function handleBarDragOver(event: DragEvent) {
    if (!tabDrag.current && explorerDrag.current) {
      event.preventDefault();
      event.stopPropagation();
      if (event.dataTransfer) event.dataTransfer.dropEffect = "move";
      setDropTarget({
        paneId: pane.id,
        tabIndex: placeholderIndexFor(event),
        zone: null,
      });
      return;
    }
    if (!tabDrag.current) return;
    event.preventDefault();
    event.stopPropagation();
    if (event.dataTransfer) event.dataTransfer.dropEffect = "move";
    setDropTarget({
      paneId: pane.id,
      tabIndex: placeholderIndexFor(event),
      zone: null,
    });
  }

  function handleBarDrop(event: DragEvent) {
    if (explorerDrag.current) {
      event.preventDefault();
      event.stopPropagation();
      const relPath = explorerDrag.current.relPath;
      const index = drop?.tabIndex ?? pane.tabs.length;
      clearExplorerDrag();
      const existing = existingNoteTab(relPath);
      if (existing) {
        ctx.layout.moveTab(existing.id, pane.id, index);
      } else {
        ctx.layout.addTab(pane.id, makeNoteTab(relPath), index);
        ctx.openNote(relPath, pane.id);
      }
      return;
    }
    const drag = tabDrag.current;
    if (!drag) return;
    event.preventDefault();
    event.stopPropagation();
    const index = drop?.tabIndex ?? pane.tabs.length;
    ctx.layout.moveTab(drag.tabId, pane.id, index);
    clearTabDrag();
  }

  // --- Mobile tab overview dialog (cards: tap, reorder, drag out to split) ---
  const mobileQuery = new MediaQuery("max-width: 768px");
  const isMobile = $derived(mobileQuery.current);
  let tabsDialogOpen = $state(false);

  type CardZone = DropZone | "tabs";
  interface CardDragState {
    tabId: string;
    pointerId: number;
    startY: number;
    x: number;
    y: number;
    mode: "maybe" | "reorder" | "outside";
    insertIndex: number;
    zone: CardZone | null;
    targetPaneId: string | null;
    zoneRect: { left: number; top: number; width: number; height: number } | null;
    drawerArmed: boolean;
    drawerTimer: ReturnType<typeof setTimeout> | null;
    openedDrawer: boolean;
  }
  let cardDrag = $state<CardDragState | null>(null);
  let suppressCardClick = false;

  const dragTab = $derived(
    cardDrag ? (pane.tabs.find((t) => t.id === cardDrag!.tabId) ?? null) : null
  );

  function removeCardDragListeners() {
    delete document.body.dataset.rnTabDragging;
    window.removeEventListener("pointermove", onCardPointerMove);
    window.removeEventListener("pointerup", onCardPointerUp);
    window.removeEventListener("pointercancel", onCardPointerCancel);
    window.removeEventListener("pointerdown", onSecondFingerPointerDown, true);
    if (cardDrag?.drawerTimer) clearTimeout(cardDrag.drawerTimer);
  }

  function rightDrawerToggleBtn(): HTMLElement | null {
    return document.querySelector<HTMLElement>('[data-rn-drawer-toggle="right"]');
  }

  function isRightDrawerOpen(): boolean {
    return (
      document.querySelector<HTMLElement>('[data-rn-drawer="right"]')?.dataset.open ===
      "true"
    );
  }

  function isNearRightDrawerToggle(x: number, y: number): boolean {
    const btn = rightDrawerToggleBtn();
    const r = btn?.getBoundingClientRect();
    if (r && r.width > 0 && r.height > 0) {
      return (
        x >= r.left - 28 &&
        x <= window.innerWidth &&
        y >= 0 &&
        y <= r.bottom + 24
      );
    }
    return x >= window.innerWidth - 64 && y >= 0 && y <= 84;
  }

  /** Android WebView suppresses click synthesis for a second finger while
   *  one pointer is dragging, so during a card drag the right drawer toggle
   *  is activated on pointerdown (capture) instead of click. */
  function onSecondFingerPointerDown(event: PointerEvent) {
    const drag = cardDrag;
    if (!drag || drag.mode !== "outside" || event.pointerId === drag.pointerId) return;
    const btn = (event.target as Element | null)?.closest?.(
      '[data-rn-drawer-toggle="right"]'
    );
    if (btn instanceof HTMLElement) {
      event.preventDefault();
      event.stopPropagation();
      btn.click();
    }
  }

  function setRightDrawer(open: boolean) {
    const btn = rightDrawerToggleBtn();
    if (!btn) return;
    if (isRightDrawerOpen() !== open) btn.click();
  }

  function startCardDrag(event: PointerEvent, tab: DockTab) {
    if (event.pointerType === "mouse" && event.button !== 0) return;
    event.preventDefault();
    // Lets CSS make the modal backdrop pointer-transparent during the drag
    // so the right drawer toggle stays tappable with a second finger.
    document.body.dataset.rnTabDragging = "true";
    cardDrag = {
      tabId: tab.id,
      pointerId: event.pointerId,
      startY: event.clientY,
      x: event.clientX,
      y: event.clientY,
      mode: "maybe",
      insertIndex: pane.tabs.findIndex((t) => t.id === tab.id),
      zone: null,
      targetPaneId: null,
      zoneRect: null,
      drawerArmed: false,
      drawerTimer: null,
      openedDrawer: false,
    };
    window.addEventListener("pointermove", onCardPointerMove, { passive: false });
    window.addEventListener("pointerup", onCardPointerUp);
    window.addEventListener("pointercancel", onCardPointerCancel);
    window.addEventListener("pointerdown", onSecondFingerPointerDown, true);
  }

  function reorderIndexFor(y: number): number {
    const cards = document.querySelectorAll<HTMLElement>(".rn-tab-card");
    for (let i = 0; i < cards.length; i += 1) {
      const rect = cards[i].getBoundingClientRect();
      if (y < rect.top + rect.height / 2) return i;
    }
    return cards.length;
  }

  function zoneForPoint(x: number, y: number): {
    zone: CardZone | null;
    targetPaneId: string | null;
    zoneRect: CardDragState["zoneRect"];
  } {
    if (!isRightDrawerOpen() && isNearRightDrawerToggle(x, y)) {
      return { zone: null, targetPaneId: null, zoneRect: null };
    }
    const el = document.elementFromPoint(x, y);
    if (el?.closest(".rn-drawer-backdrop")) {
      return { zone: null, targetPaneId: null, zoneRect: null };
    }
    const tabbarEl = el?.closest<HTMLElement>(".rn-pane-tabbar-row");
    if (tabbarEl) {
      const drawerPane = tabbarEl.closest('[data-rn-drawer="right"]')
        ? tabbarEl.closest<HTMLElement>("[data-rn-pane-id]")
        : null;
      if (drawerPane) {
        const r = drawerPane.getBoundingClientRect();
        return {
          zone: "center",
          targetPaneId: drawerPane.dataset.rnPaneId ?? null,
          zoneRect: { left: r.left, top: r.top, width: r.width, height: r.height },
        };
      }
      // Dropping back onto a main tab bar cancels the split (tab stays put).
      const r = tabbarEl.getBoundingClientRect();
      return {
        zone: "tabs",
        targetPaneId:
          tabbarEl.closest<HTMLElement>("[data-rn-pane-id]")?.dataset.rnPaneId ?? pane.id,
        zoneRect: { left: r.left, top: r.top, width: r.width, height: r.height },
      };
    }
    const rightDrawerEl = el?.closest<HTMLElement>('[data-rn-drawer="right"]');
    const paneEl =
      el?.closest<HTMLElement>("[data-rn-pane-id]") ??
      rightDrawerEl?.querySelector<HTMLElement>("[data-rn-pane-id]") ??
      document.querySelector<HTMLElement>(`[data-rn-pane-id="${pane.id}"]`);
    if (!paneEl) return { zone: null, targetPaneId: null, zoneRect: null };
    if (rightDrawerEl && !el?.closest("[data-rn-pane-id]")) {
      const r = paneEl.getBoundingClientRect();
      return {
        zone: "center",
        targetPaneId: paneEl.dataset.rnPaneId ?? null,
        zoneRect: { left: r.left, top: r.top, width: r.width, height: r.height },
      };
    }
    const r = paneEl.getBoundingClientRect();
    if (x < r.left || x > r.right || y < r.top || y > r.bottom) {
      return { zone: null, targetPaneId: null, zoneRect: null };
    }
    const nx = (x - r.left) / r.width;
    const ny = (y - r.top) / r.height;
    const edge = 0.28;
    const zone: DropZone =
      nx < edge ? "left" : nx > 1 - edge ? "right" : ny < edge ? "top" : ny > 1 - edge ? "bottom" : "center";
    // Overlay shows the exact region the split will occupy.
    const halfW = r.width / 2;
    const halfH = r.height / 2;
    const zoneRect =
      zone === "left"
        ? { left: r.left, top: r.top, width: halfW, height: r.height }
        : zone === "right"
          ? { left: r.left + halfW, top: r.top, width: halfW, height: r.height }
          : zone === "top"
            ? { left: r.left, top: r.top, width: r.width, height: halfH }
            : zone === "bottom"
              ? { left: r.left, top: r.top + halfH, width: r.width, height: halfH }
              : { left: r.left, top: r.top, width: r.width, height: r.height };
    return { zone, targetPaneId: paneEl.dataset.rnPaneId ?? pane.id, zoneRect };
  }

  function updateOutsideZone(drag: CardDragState) {
    const z = zoneForPoint(drag.x, drag.y);
    drag.zone = z.zone;
    drag.targetPaneId = z.targetPaneId;
    if (z.zoneRect) drag.zoneRect = z.zoneRect;
  }

  function onCardPointerMove(event: PointerEvent) {
    const drag = cardDrag;
    if (!drag || event.pointerId !== drag.pointerId) return;
    drag.x = event.clientX;
    drag.y = event.clientY;
    if (drag.mode === "maybe") {
      if (Math.abs(event.clientY - drag.startY) < 10) return;
      drag.mode = "reorder";
    }
    const dialogEl = document.querySelector<HTMLElement>(".rn-tabs-dialog");
    const rect = dialogEl?.getBoundingClientRect();
    const insideDialog =
      drag.mode !== "outside" &&
      rect !== undefined &&
      event.clientX >= rect.left &&
      event.clientX <= rect.right &&
      event.clientY >= rect.top &&
      event.clientY <= rect.bottom;
    if (insideDialog) {
      event.preventDefault();
      drag.mode = "reorder";
      drag.insertIndex = reorderIndexFor(event.clientY);
      drag.zone = null;
      drag.zoneRect = null;
    } else {
      // Dragged out of the dialog: the dialog fades out (CSS) and the
      // backdrop is pointer-transparent, so panes and the right drawer toggle
      // stay reachable — including a second-finger tap while dragging.
      event.preventDefault();
      drag.mode = "outside";
      document.body.dataset.rnTabDragging = "outside";
      updateOutsideZone(drag);
      // Top-right corner hold: hovering near the right-drawer toggle icon
      // auto-opens the right drawer so the tab can be split or dropped there.
      const nearToggle = isNearRightDrawerToggle(event.clientX, event.clientY);
      if (nearToggle && !drag.drawerArmed && !isRightDrawerOpen()) {
        drag.drawerArmed = true;
        drag.drawerTimer = setTimeout(() => {
          if (cardDrag !== drag) return;
          const wasOpen = isRightDrawerOpen();
          setRightDrawer(true);
          if (!wasOpen) drag.openedDrawer = true;
          updateOutsideZone(drag);
          setTimeout(() => {
            if (cardDrag === drag && drag.mode === "outside") {
              updateOutsideZone(drag);
            }
          }, 220);
        }, 220);
      } else if (!nearToggle && drag.drawerArmed) {
        drag.drawerArmed = false;
        if (drag.drawerTimer) clearTimeout(drag.drawerTimer);
        drag.drawerTimer = null;
      }
    }
  }

  function onCardPointerUp(event: PointerEvent) {
    const drag = cardDrag;
    if (!drag || event.pointerId !== drag.pointerId) return;
    removeCardDragListeners();
    const tab = pane.tabs.find((t) => t.id === drag.tabId);
    const mode = drag.mode;
    const { insertIndex } = drag;
    const resolved = mode === "outside" ? zoneForPoint(event.clientX, event.clientY) : null;
    const zone = resolved?.zone ?? drag.zone;
    const targetPaneId = resolved?.targetPaneId ?? drag.targetPaneId;
    cardDrag = null;
    if (!tab) return;
    if (mode === "maybe") return; // plain tap on the handle: card click activates
    suppressCardClick = true;
    setTimeout(() => (suppressCardClick = false), 0);
    if (mode === "reorder") {
      ctx.layout.moveTab(tab.id, pane.id, insertIndex);
      return;
    }
    tabsDialogOpen = false;
    const targetIsSidebar = Boolean(targetPaneId && ctx.layout.pane(targetPaneId)?.sidebar);
    // Drawer auto-opened during this drag: close it again unless the drop
    // landed inside it.
    if (drag.openedDrawer && (!targetIsSidebar || !zone || zone === "tabs")) {
      setRightDrawer(false);
    }
    if (!zone || zone === "tabs") return; // released over nothing/the tab bar: cancel
    if (zone === "center") {
      ctx.layout.moveTab(tab.id, targetPaneId ?? pane.id);
    } else {
      ctx.layout.moveTabToSide(tab.id, targetPaneId ?? pane.id, zone);
    }
  }

  function onCardPointerCancel(event: PointerEvent) {
    const drag = cardDrag;
    if (!drag || event.pointerId !== drag.pointerId) return;
    removeCardDragListeners();
    if (drag.openedDrawer) setRightDrawer(false);
    cardDrag = null;
  }

  onDestroy(removeCardDragListeners);
</script>

{#snippet viewIcon(view: DockViewKind)}
  {#if view === "graph"}
    <Graph size="1em" />
  {:else if view === "global-graph"}
    <CirclesThreePlus size="1em" />
  {:else if view === "all-properties"}
    <Database size="1em" />
  {:else if view === "file-properties"}
    <Note size="1em" />
  {:else if view === "file-permissions"}
    <LockKey size="1em" />
  {:else if view === "collab"}
    <UsersThree size="1em" />
  {:else if view === "tags"}
    <Tag size="1em" />
  {:else if view === "links"}
    <LinkSimple size="1em" />
  {/if}
{/snippet}

{#snippet noteIcon(tab: DockTab)}
  {@const ext = noteExt(tab)}
  {#if ext === "html" || ext === "htm"}
    <FileHtml size="1em" />
  {:else if ["png", "jpg", "jpeg", "gif", "webp", "svg"].includes(ext)}
    <Image size="1em" />
  {:else if ["css", "js", "json", "csv"].includes(ext)}
    <FileCode size="1em" />
  {:else}
    <FileText size="1em" />
  {/if}
{/snippet}

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div
  class="rn-pane"
  data-rn-pane-id={pane.id}
  data-rn-focused={focused}
  data-rn-sidebar={isSidebarPane}
  onclick={() => {
    if (pane.activeTabId) ctx.activateTab(pane.id, pane.activeTabId);
    else ctx.layout.setFocused(pane.id);
  }}
  onkeydown={(event) => {
    if (event.key === "Enter") ctx.layout.setFocused(pane.id);
  }}
  ondragover={handlePaneDragOver}
  ondragleave={handlePaneDragLeave}
  ondrop={handlePaneDrop}
>
  {#if drop?.zone}
    <div class="rn-drop-overlay" data-zone={drop.zone} aria-hidden="true"></div>
  {/if}

  <div
    class="rn-pane-tabbar-row"
    role="presentation"
    ondragover={handleBarDragOver}
    ondrop={handleBarDrop}
  >
    {#if headerLead}
      <div class="rn-pane-header-controls">
        {@render headerLead(pane.id)}
      </div>
    {/if}
    {#if isMobile && !pane.sidebar}
      <button
        type="button"
        class="rn-tab-count"
        aria-label={`Open tabs (${pane.tabs.length})`}
        onclick={() => (tabsDialogOpen = true)}
      >
        <span class="rn-tab-count-title">
          {activeTab ? tabLabel(activeTab) : "No tabs"}
        </span>
        <span class="rn-tab-count-badge" aria-hidden="true">{pane.tabs.length}</span>
      </button>
    {:else}
    <Tabs
      class="rn-tabs-root"
      value={pane.activeTabId ?? ""}
      onValueChange={(value) => {
        if (value) ctx.activateTab(pane.id, value);
      }}
    >
      <TabsList aria-label="Open notes and panels" class="rn-pane-tabbar">
        {#if pane.tabs.length === 0 && !compactTabs}
          <div
            class="rn-tab"
            data-rn-active="true"
            data-rn-icon-only="false"
            aria-current="page"
          >
            <span class="rn-tab-label">New tab</span>
          </div>
        {/if}
        {#each pane.tabs as tab, index (tab.id)}
          {#if drop?.tabIndex === index}
            <div
              class="rn-tab-placeholder"
              style={`width: ${placeholderWidth}px`}
              role="presentation"
              aria-hidden="true"
            ></div>
          {/if}
          <TabsTab value={tab.id}>
            {#snippet render({ props })}
              <!-- svelte-ignore a11y_no_static_element_interactions -->
              <div
                {...props}
                class="rn-tab"
                draggable="true"
                data-rn-kind={tab.kind}
                data-rn-icon-only={compactTabs}
                data-rn-active={pane.activeTabId === tab.id}
                data-rn-closing={closingTabIds.has(tab.id)}
                title={tabLabel(tab)}
                ondragstart={(event) => handleTabDragStart(event, tab)}
                ondragend={clearTabDrag}
                oncontextmenu={(event) => {
                  event.preventDefault();
                  event.stopPropagation();
                  ctx.showTabMenu(event, pane.id, tab.id);
                }}
              >
                <span class="rn-tab-view-icon">
                  {#if tab.kind === "view" && tab.view}
                    {@render viewIcon(tab.view)}
                  {:else if tab.kind === "plugin-view"}
                    <CirclesThreePlus size={13} aria-hidden="true" />
                  {:else}
                    {@render noteIcon(tab)}
                  {/if}
                </span>
                {#if !compactTabs}
                  <span class="rn-tab-label">{tabLabel(tab)}</span>
                {/if}
                {#if tabDirty(tab)}
                  <span class="rn-tab-dirty" title="Unsaved changes"></span>
                {/if}
                {#if tab.kind !== "view" || !isSidebarPane}
                  <button
                    type="button"
                    class="rn-tab-close"
                    aria-label={`Close ${tabLabel(tab)}`}
                    onclick={(event) => {
                      event.stopPropagation();
                      closeTab(tab);
                    }}
                  >
                    <X size="0.72rem" />
                  </button>
                {/if}
              </div>
            {/snippet}
          </TabsTab>
        {/each}
        {#if drop?.tabIndex === pane.tabs.length}
          <div
            class="rn-tab-placeholder"
            style={`width: ${placeholderWidth}px`}
            role="presentation"
            aria-hidden="true"
          ></div>
        {/if}
        <div class="rn-pane-add-wrap">
          <Menu bind:open={addMenuOpen}>
            <MenuTrigger
              class="rn-icon-btn rn-pane-add"
              title="Add note or panel"
              aria-label="Add note or panel"
            >
              <Plus size="1em" />
            </MenuTrigger>
            <MenuContent class="rn-add-menu">
              <MenuItem class="rn-ctx-item" onSelect={() => ctx.createNote(pane.id)}>
                <NotePencil size={14} />
                <span>New note</span>
              </MenuItem>
              {#if missingViews.length > 0}
                <MenuSeparator class="rn-ctx-sep" />
              {/if}
              {#each missingViews as view (view)}
                <MenuItem
                  class="rn-ctx-item"
                  onSelect={() => ctx.layout.addTab(pane.id, makeViewTab(view))}
                >
                  <span>{VIEW_LABELS[view]}</span>
                </MenuItem>
              {/each}
            </MenuContent>
          </Menu>
        </div>
      </TabsList>
    </Tabs>
    {/if}

    {#if isMobile && !pane.sidebar}
      <div class="rn-pane-add-wrap">
        <Menu bind:open={addMenuOpen}>
          <MenuTrigger
            class="rn-icon-btn rn-pane-add"
            title="Add note or panel"
            aria-label="Add note or panel"
          >
            <Plus size="1em" />
          </MenuTrigger>
          <MenuContent class="rn-add-menu">
            <MenuItem class="rn-ctx-item" onSelect={() => ctx.createNote(pane.id)}>
              <NotePencil size={14} />
              <span>New note</span>
            </MenuItem>
            {#if missingViews.length > 0}
              <MenuSeparator class="rn-ctx-sep" />
            {/if}
            {#each missingViews as view (view)}
              <MenuItem
                class="rn-ctx-item"
                onSelect={() => ctx.layout.addTab(pane.id, makeViewTab(view))}
              >
                <span>{VIEW_LABELS[view]}</span>
              </MenuItem>
            {/each}
          </MenuContent>
        </Menu>
      </div>
    {/if}
    {#if headerTrail}
      <div class="rn-pane-header-controls">
        {@render headerTrail(pane.id)}
      </div>
    {/if}
  </div>

  {#if activeTab?.kind === "note"}
    <div class="rn-editor-toolbar rn-editor-nav">
      <button
        type="button"
        class="rn-icon-btn"
        aria-label="Back"
        title="Back"
        disabled={!ctx.canGoBack}
        onclick={() => ctx.goBack()}
      >
        <ArrowLeft size="1em" />
      </button>
      <button
        type="button"
        class="rn-icon-btn"
        aria-label="Forward"
        title="Forward"
        disabled={!ctx.canGoForward}
        onclick={() => ctx.goForward()}
      >
        <ArrowRight size="1em" />
      </button>
      <span class="rn-note-path">{activeDocRelPath}</span>
      {#if !activeDocRelPath.toLowerCase().endsWith(".rdb")}
        {@const paneMode = ctx.getViewMode(pane.id)}
        <button
          type="button"
          class="rn-icon-btn"
          aria-label={paneMode === "edit" ? "Preview" : "Edit"}
          title={paneMode === "edit" ? "Preview" : "Edit"}
          onclick={() =>
            ctx.setViewMode(paneMode === "edit" ? "preview" : "edit", pane.id)}
        >
          {#if paneMode === "edit"}
            <Eye size="1em" />
          {:else}
            <PencilSimple size="1em" />
          {/if}
        </button>
      {/if}
      <div class="rn-editor-menu-wrap">
        <Menu bind:open={editorMenuOpen}>
          <MenuTrigger
            class="rn-icon-btn"
            aria-label="More file actions"
            title="More"
          >
            <DotsThreeVertical size="1em" />
          </MenuTrigger>
          <MenuContent class="rn-add-menu">
            <MenuItem class="rn-ctx-item" onSelect={() => ctx.renameFile(activeDocRelPath)}>
              <PencilSimple size={14} />
              <span>Rename file</span>
            </MenuItem>
            <MenuItem
              class="rn-ctx-item rn-ctx-danger"
              onSelect={() => ctx.deleteFile(activeDocRelPath)}
            >
              <Trash size={14} />
              <span>Delete file</span>
            </MenuItem>
            {#if activeDocRelPath.toLowerCase().endsWith(".typ") && activeDocument}
              <MenuSeparator class="rn-ctx-sep" />
              <MenuItem
                class="rn-ctx-item"
                onSelect={() => {
                  void (async () => {
                    const { typstFormat } = await import("$lib/api/typst");
                    const formatted = await typstFormat(activeDocument.content);
                    if (formatted !== activeDocument.content) {
                      ctx.updateContent(activeDocRelPath, formatted);
                    }
                  })();
                }}
              >
                <Code size={14} />
                <span>Format document</span>
              </MenuItem>
              <MenuItem
                class="rn-ctx-item"
                onSelect={() => {
                  void (async () => {
                    const base = activeDocRelPath.split("/").pop()?.replace(/\.typ$/i, "") || "document";
                    const outPath = await save({
                      defaultPath: `${base}.pdf`,
                      filters: [{ name: "PDF", extensions: ["pdf"] }],
                    });
                    if (!outPath) return;
                    const s = await getTypstPluginSettings(ctx.vaultPath);
                    const { typstExportPdf } = await import("$lib/api/typst");
                    await typstExportPdf(
                      ctx.vaultPath,
                      activeDocRelPath,
                      activeDocument.content,
                      outPath,
                      s.autoFetchPackages
                    );
                  })();
                }}
              >
                <FileText size={14} />
                <span>Export as PDF</span>
              </MenuItem>
              <MenuItem
                class="rn-ctx-item"
                onSelect={() => {
                  void (async () => {
                    const base = activeDocRelPath.split("/").pop()?.replace(/\.typ$/i, "") || "document";
                    const outPath = await save({
                      defaultPath: `${base}.svg`,
                      filters: [{ name: "SVG", extensions: ["svg"] }],
                    });
                    if (!outPath) return;
                    const s = await getTypstPluginSettings(ctx.vaultPath);
                    const { typstExportSvg } = await import("$lib/api/typst");
                    await typstExportSvg(
                      ctx.vaultPath,
                      activeDocRelPath,
                      activeDocument.content,
                      outPath,
                      s.autoFetchPackages
                    );
                  })();
                }}
              >
                <Image size={14} />
                <span>Export as SVG</span>
              </MenuItem>
              <MenuItem
                class="rn-ctx-item"
                onSelect={() => {
                  void (async () => {
                    const s = await getTypstPluginSettings(ctx.vaultPath);
                    await setTypstLiveSplitPreview(ctx.vaultPath, !s.liveSplitPreview);
                  })();
                }}
              >
                <Eye size={14} />
                <span>Toggle live split preview</span>
              </MenuItem>
            {/if}
            {#if !activeDocRelPath.toLowerCase().endsWith(".rdb")}
              <MenuSeparator class="rn-ctx-sep" />
              <MenuItem
                class="rn-ctx-item"
                onSelect={() => {
                  rawCodeTabId = rawCode ? null : (activeTab?.id ?? null);
                }}
              >
                <Code size={14} />
                <span>{rawCode ? "Hide raw code" : "Show raw code"}</span>
              </MenuItem>
            {/if}
          </MenuContent>
        </Menu>
      </div>
    </div>

    <div class="rn-pane-body">
      {#if activeFileSupport?.kind === "database"}
        <DatabaseGrid vaultPath={ctx.vaultPath} relPath={activeDocRelPath} />
      {:else if activeFileSupport?.kind === "media"}
        <MediaViewer vaultPath={ctx.vaultPath} relPath={activeDocRelPath} />
      {:else if activeFileSupport?.kind === "plugin-disabled" && !rawCode}
        <div class="rn-pane-empty rn-file-guard">
          <strong>Plugin "{activeFileSupport.manifest.name}" is disabled</strong>
          <span>Enable it in Settings to open or preview this file.</span>
        </div>
      {:else if activeFileSupport?.kind === "unsupported"}
        <div class="rn-pane-empty rn-file-guard">
          <strong>Unsupported file type</strong>
          <span>{activeFileSupport.ext ? `.${activeFileSupport.ext}` : activeDocRelPath} cannot be opened directly in RiddleNote.</span>
        </div>
      {:else if !activeDocument && activeFileSupport?.kind === "plugin"}
        <div class="rn-pane-empty rn-file-guard">
          <span>Plugin "{activeFileSupport.manifest.name}" is now enabled.</span>
          <button
            type="button"
            class="rn-btn-neutral"
            onclick={() => ctx.openNote(activeDocRelPath, pane.id)}
          >
            Load file
          </button>
        </div>
      {:else if activeDocument && !rawCode && activeFileSupport?.kind === "plugin"}
        {@const pluginMatch = activeFileSupport}
        {#key activeTab?.id ?? activeDocRelPath}
          {@const docPath = activeDocRelPath}
          {@const docHandlers = createDocHandlers(docPath)}
          <PluginFileHost
            pluginId={pluginMatch.manifest.id}
            vaultPath={ctx.vaultPath}
            relPath={docPath}
            content={activeDocument.content}
            colorScheme={ctx.colorScheme}
            onChange={docHandlers.onChange}
            onSave={docHandlers.onSave}
          />
        {/key}
      {:else if activeDocument}
      {#key activeTab?.id ?? activeDocRelPath}
        {@const docPath = activeDocRelPath}
        {@const docHandlers = createDocHandlers(docPath)}
        <NoteEditor
          vaultPath={ctx.vaultPath}
          relPath={docPath}
          content={activeDocument.content}
          isDirty={activeDocument.dirty}
          externalVersion={activeDocument.externalVersion ?? 0}
          viewMode={ctx.getViewMode(pane.id)}
          colorScheme={ctx.colorScheme}
          showProperties={ctx.settings.showProperties}
          attachmentsFolder={ctx.settings.attachmentsFolder}
          imagePasteLocation={ctx.settings.imagePasteLocation}
          allowInlineJs={ctx.settings.allowInlineJs}
          vimMode={Boolean(ctx.settings.vimMode)}
          deviceName={ctx.deviceName}
          vaultEntries={ctx.entries}
          vaultIndex={ctx.index}
          headingTarget={ctx.headingTarget}
          rawCode={rawCode}
          onChange={docHandlers.onChange}
          onPendingEdit={docHandlers.onPendingEdit}
          registerFlush={docHandlers.registerFlush}
          onSave={docHandlers.onSave}
          onClose={() => closeTab(activeTab)}
          onOpenWikilink={(target) => ctx.openWikilink(target, pane.id)}
          onRename={docHandlers.onRename}
          onToggleViewMode={() => {
            const cur = ctx.getViewMode(pane.id);
            ctx.setViewMode(cur === "edit" ? "preview" : "edit", pane.id);
          }}
        />
      {/key}
      {:else}
        <div class="rn-pane-empty">Loading note…</div>
      {/if}
    </div>
  {:else if activeTab?.kind === "view" && activeTab.view}
    <div class="rn-pane-body">
      <SidebarView view={activeTab.view} />
    </div>
  {:else if activeTab?.kind === "plugin-view" && activeTab.pluginId && activeTab.pluginViewId}
    {@const pvTab = activeTab}
    <div class="rn-pane-body">
      {#key `${pvTab.id}:${pvTab.pluginId}:${pvTab.pluginViewId}`}
        <PluginViewHost
          pluginId={pvTab.pluginId!}
          viewId={pvTab.pluginViewId!}
          vaultPath={ctx.vaultPath}
          colorScheme={ctx.colorScheme}
          openFile={(relPath) => ctx.openNote(relPath, pane.id)}
          onTitleChange={(title) => {
            pvTab.pluginViewTitle = title;
          }}
        />
      {/key}
    </div>
  {:else}
    <div class="rn-pane-body">
      <div class="rn-newtab-page">
        <div class="rn-newtab-actions">
          <button
            type="button"
            class="rn-newtab-btn"
            onclick={() => ctx.createNote(pane.id)}
          >
            <NotePencil size={16} />
            <span>New note</span>
            <kbd class="rn-newtab-kbd">Ctrl + N</kbd>
          </button>
          {#if ctx.createDatabase}
            <button
              type="button"
              class="rn-newtab-btn"
              onclick={() => ctx.createDatabase?.("")}
            >
              <Database size={16} />
              <span>New database</span>
            </button>
          {/if}
          <button
            type="button"
            class="rn-newtab-btn"
            onclick={() => ctx.layout.addTab(pane.id, makeViewTab("global-graph"))}
          >
            <CirclesThreePlus size={16} />
            <span>Open global graph</span>
          </button>
          {#if ctx.openCommandPalette}
            <button
              type="button"
              class="rn-newtab-btn"
              onclick={() => ctx.openCommandPalette?.()}
            >
              <MagnifyingGlass size={16} />
              <span>Go to file</span>
              <kbd class="rn-newtab-kbd">Ctrl + P</kbd>
            </button>
          {/if}
        </div>
      </div>
    </div>
  {/if}

  {#if isMobile && !pane.sidebar}
    <Dialog bind:open={tabsDialogOpen}>
      {#if cardDrag?.mode !== "outside"}
        <DialogBackdrop />
      {/if}
      <DialogContent
        class={cardDrag?.mode === "outside"
          ? "rn-tabs-dialog is-dragging-outside"
          : "rn-tabs-dialog"}
      >
        <DialogTitle>Open tabs</DialogTitle>
        <div class="rn-tab-cards">
          {#each pane.tabs as tab, index (tab.id)}
            <!-- svelte-ignore a11y_no_static_element_interactions -->
            <div
              class="rn-tab-card"
              data-tab-card
              data-rn-active={pane.activeTabId === tab.id}
              data-rn-drop-before={cardDrag?.mode === "reorder" &&
                cardDrag.insertIndex === index}
              data-rn-dragging={cardDrag?.tabId === tab.id &&
                cardDrag.mode === "reorder"}
              style={cardDrag?.tabId === tab.id && cardDrag.mode === "reorder"
                ? `transform: translateY(${cardDrag.y - cardDrag.startY}px);`
                : ""}
              role="button"
              tabindex="0"
              onclick={() => {
                if (suppressCardClick) return;
                ctx.activateTab(pane.id, tab.id);
                tabsDialogOpen = false;
              }}
              onkeydown={(e) => {
                if (e.key === "Enter") {
                  ctx.activateTab(pane.id, tab.id);
                  tabsDialogOpen = false;
                }
              }}
            >
              {#if tab.kind === "view" && tab.view}
                <span class="rn-tab-view-icon">{@render viewIcon(tab.view)}</span>
              {/if}
              <span class="rn-tab-card-label">{tabLabel(tab)}</span>
              {#if tabDirty(tab)}
                <span class="rn-tab-dirty" title="Unsaved changes"></span>
              {/if}
              <span
                class="rn-tab-card-handle"
                role="presentation"
                aria-hidden="true"
                onpointerdown={(e) => startCardDrag(e, tab)}
              >
                <DotsSixVertical size={16} />
              </span>
              <button
                type="button"
                class="rn-tab-card-close"
                aria-label={`Close ${tabLabel(tab)}`}
                onpointerdown={(e) => e.stopPropagation()}
                onclick={(e) => {
                  e.stopPropagation();
                  closeTab(tab);
                }}
              >
                <X size={14} />
              </button>
            </div>
          {/each}
        </div>
        <p class="rn-tab-cards-hint">
          Drag the handle to reorder, drag a tab out to split the screen or
          to the top-right icon to open the right drawer — drop it on the tab bar to cancel.
        </p>
      </DialogContent>
    </Dialog>

    {#if cardDrag?.mode === "outside" && dragTab && cardDrag.zoneRect}
      <div
        class="rn-tab-drag-zone"
        data-zone={cardDrag.zone ?? "center"}
        data-hidden={!cardDrag.zone}
        style={`left: ${cardDrag.zoneRect.left}px; top: ${cardDrag.zoneRect.top}px; width: ${cardDrag.zoneRect.width}px; height: ${cardDrag.zoneRect.height}px;`}
        aria-hidden="true"
      ></div>
      <div
        class="rn-tab-drag-clone"
        style={`left: ${cardDrag.x}px; top: ${cardDrag.y}px;`}
        aria-hidden="true"
      >
        <span class="rn-tab-card-label">{tabLabel(dragTab)}</span>
      </div>
    {/if}
  {/if}
</div>
