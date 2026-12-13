<script lang="ts">
  import type { Snippet } from "svelte";
  import { Tabs, TabsList, TabsTab } from "@ui-sdk/svelte/tabs";
  import {
    ArrowLeft,
    ArrowRight,
    CirclesThreePlus,
    Code,
    Database,
    DotsThreeVertical,
    Eye,
    Graph,
    LinkSimple,
    LockKey,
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
    clearTabDrag,
    dropTarget,
    setDropTarget,
    tabDrag,
  } from "$lib/panels/drag.svelte";
  import { makeViewTab } from "$lib/panels/layout.svelte";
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
  const rawCode = $derived(rawCodeTabId === activeTab?.id);
  const focused = $derived(ctx.layout.focusedPaneId === pane.id);
  const isSidebarPane = $derived(ctx.sidebarPaneId === pane.id);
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

  function tabLabel(tab: DockTab): string {
    if (tab.kind === "view" && tab.view) return VIEW_LABELS[tab.view];
    const doc = ctx.documents.find((entry) => entry.relPath === tab.relPath);
    return doc?.name ?? tab.relPath?.split("/").pop() ?? "Note";
  }

  function tabDirty(tab: DockTab): boolean {
    if (tab.kind !== "note") return false;
    return (
      ctx.documents.find((entry) => entry.relPath === tab.relPath)?.dirty ?? false
    );
  }

  function closeTab(tab: DockTab) {
    ctx.closeTab(tab);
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
    if (!tabDrag.current) return;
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

  function handlePaneDrop(event: DragEvent) {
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
    const drag = tabDrag.current;
    if (!drag) return;
    event.preventDefault();
    event.stopPropagation();
    const index = drop?.tabIndex ?? pane.tabs.length;
    ctx.layout.moveTab(drag.tabId, pane.id, index);
    clearTabDrag();
  }
</script>

{#snippet viewIcon(view: DockViewKind)}
  {#if view === "graph"}
    <Graph size={13} />
  {:else if view === "global-graph"}
    <CirclesThreePlus size={13} />
  {:else if view === "all-properties"}
    <Database size={13} />
  {:else if view === "file-properties"}
    <Note size={13} />
  {:else if view === "file-permissions"}
    <LockKey size={13} />
  {:else if view === "collab"}
    <UsersThree size={13} />
  {:else if view === "tags"}
    <Tag size={13} />
  {:else if view === "links"}
    <LinkSimple size={13} />
  {/if}
{/snippet}

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div
  class="rn-pane"
  data-rn-focused={focused}
  onclick={() => {
    if (pane.activeTabId) ctx.activateTab(pane.id, pane.activeTabId);
    else ctx.layout.setFocused(pane.id);
    addMenuOpen = false;
    editorMenuOpen = false;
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
    <Tabs
      class="rn-tabs-root"
      value={pane.activeTabId ?? ""}
      onValueChange={(value) => {
        if (value) ctx.activateTab(pane.id, value);
      }}
    >
      <TabsList aria-label="Open notes and panels" class="rn-pane-tabbar">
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
                data-rn-active={pane.activeTabId === tab.id}
                title={tabLabel(tab)}
                ondragstart={(event) => handleTabDragStart(event, tab)}
                ondragend={clearTabDrag}
                oncontextmenu={(event) => {
                  event.preventDefault();
                  event.stopPropagation();
                  ctx.showTabMenu(event, pane.id, tab.id);
                }}
              >
                {#if tab.kind === "view" && tab.view}
                  <span class="rn-tab-view-icon">{@render viewIcon(tab.view)}</span>
                {:else}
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
                    <X size={11} />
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
      </TabsList>
    </Tabs>

    <div class="rn-pane-add-wrap">
      <button
        type="button"
        class="rn-icon-btn rn-pane-add"
        title="Add note or panel"
        aria-label="Add note or panel"
        aria-expanded={addMenuOpen}
        onclick={(event) => {
          event.stopPropagation();
          addMenuOpen = !addMenuOpen;
        }}
      >
        <Plus size={14} />
      </button>
      {#if addMenuOpen}
        <div class="rn-add-menu" role="menu">
          <button
            type="button"
            class="rn-ctx-item"
            onclick={() => {
              addMenuOpen = false;
              ctx.createNote(pane.id);
            }}
          >
            <NotePencil size={14} />
            <span>New note</span>
          </button>
          {#if missingViews.length > 0}
            <div class="rn-ctx-sep"></div>
          {/if}
          {#each missingViews as view (view)}
            <button
              type="button"
              class="rn-ctx-item"
              onclick={() => {
                addMenuOpen = false;
                ctx.layout.addTab(pane.id, makeViewTab(view));
              }}
            >
              <span>{VIEW_LABELS[view]}</span>
            </button>
          {/each}
        </div>
      {/if}
    </div>
    {#if headerTrail}
      <div class="rn-pane-header-controls">
        {@render headerTrail(pane.id)}
      </div>
    {/if}
  </div>

  {#if activeTab?.kind === "note" && activeDocument}
    <div class="rn-editor-toolbar rn-editor-nav">
      <button
        type="button"
        class="rn-icon-btn"
        aria-label="Back"
        title="Back"
        disabled={!ctx.canGoBack}
        onclick={() => ctx.goBack()}
      >
        <ArrowLeft size={15} />
      </button>
      <button
        type="button"
        class="rn-icon-btn"
        aria-label="Forward"
        title="Forward"
        disabled={!ctx.canGoForward}
        onclick={() => ctx.goForward()}
      >
        <ArrowRight size={15} />
      </button>
      <span class="rn-note-path">{activeDocument.relPath}</span>
      <button
        type="button"
        class="rn-icon-btn"
        aria-label={ctx.viewMode === "edit" ? "Preview" : "Edit"}
        title={ctx.viewMode === "edit" ? "Preview" : "Edit"}
        onclick={() =>
          ctx.setViewMode(ctx.viewMode === "edit" ? "preview" : "edit")}
      >
        {#if ctx.viewMode === "edit"}
          <Eye size={15} />
        {:else}
          <PencilSimple size={15} />
        {/if}
      </button>
      <div class="rn-editor-menu-wrap">
        <button
          type="button"
          class="rn-icon-btn"
          aria-label="More file actions"
          title="More"
          aria-expanded={editorMenuOpen}
          onclick={(event) => {
            event.stopPropagation();
            editorMenuOpen = !editorMenuOpen;
          }}
        >
          <DotsThreeVertical size={16} />
        </button>
        {#if editorMenuOpen}
          <div class="rn-add-menu" role="menu">
            <button
              type="button"
              class="rn-ctx-item"
              onclick={() => {
                editorMenuOpen = false;
                ctx.renameFile(activeDocument.relPath);
              }}
            >
              <PencilSimple size={14} />
              <span>Rename file</span>
            </button>
            <button
              type="button"
              class="rn-ctx-item rn-ctx-danger"
              onclick={() => {
                editorMenuOpen = false;
                ctx.deleteFile(activeDocument.relPath);
              }}
            >
              <Trash size={14} />
              <span>Delete file</span>
            </button>
            <div class="rn-ctx-sep"></div>
            <button
              type="button"
              class="rn-ctx-item"
              onclick={() => {
                editorMenuOpen = false;
                rawCodeTabId = rawCode ? null : (activeTab?.id ?? null);
              }}
            >
              <Code size={14} />
              <span>{rawCode ? "Hide raw code" : "Show raw code"}</span>
            </button>
          </div>
        {/if}
      </div>
    </div>

    <div class="rn-pane-body">
      <NoteEditor
        vaultPath={ctx.vaultPath}
        relPath={activeDocument.relPath}
        content={activeDocument.content}
        viewMode={ctx.viewMode}
        colorScheme={ctx.colorScheme}
        showProperties={ctx.settings.showProperties}
        attachmentsFolder={ctx.settings.attachmentsFolder}
        imagePasteLocation={ctx.settings.imagePasteLocation}
        allowInlineJs={ctx.settings.allowInlineJs}
        deviceName={ctx.deviceName}
        vaultEntries={ctx.entries}
        vaultIndex={ctx.index}
        headingTarget={ctx.headingTarget}
        rawCode={rawCode}
        onChange={(next) => ctx.updateContent(activeDocument.relPath, next)}
        onSave={() => ctx.saveTab(activeDocument.relPath)}
        onOpenWikilink={(target) => ctx.openWikilink(target, pane.id)}
        onRename={(nextTitle) => ctx.renameNoteTitle(activeDocument.relPath, nextTitle)}
        onToggleViewMode={() =>
          ctx.setViewMode(ctx.viewMode === "edit" ? "preview" : "edit")}
      />
    </div>
  {:else if activeTab?.kind === "view" && activeTab.view}
    <div class="rn-pane-body">
      <SidebarView view={activeTab.view} />
    </div>
  {:else}
    <div class="rn-pane-body">
      <div class="rn-pane-empty">
        <p>Drop a note or panel here.</p>
        <button type="button" class="rn-sel-btn" onclick={() => ctx.createNote(pane.id)}>
          <NotePencil size={14} />
          <span>New note</span>
        </button>
      </div>
    </div>
  {/if}
</div>
