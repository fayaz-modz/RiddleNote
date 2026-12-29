<script lang="ts">
  import { onDestroy, onMount, untrack } from "svelte";
  import { pushState } from "$app/navigation";
  import { MediaQuery } from "svelte/reactivity";
  import { exit, onBackButtonPress } from "@tauri-apps/api/app";
  import { addPluginListener, invoke, type PluginListener } from "@tauri-apps/api/core";
  import {
    vaultIndexRebuild,
    vaultIndexUpdateFile,
    type TagIndexStatus,
  } from "$lib/api/tagIndex";
  import { listen } from "@tauri-apps/api/event";
  import TagsPanel from "$lib/components/panels/views/TagsPanel.svelte";
  import { Tag } from "phosphor-svelte";
  import { getCurrentWebview, type DragDropEvent } from "@tauri-apps/api/webview";
  import { getCurrentWindow } from "@tauri-apps/api/window";
  import {
    AlertDialog,
    AlertDialogBackdrop,
    AlertDialogClose,
    AlertDialogContent,
    AlertDialogDescription,
    AlertDialogTitle,
  } from "@ui-sdk/svelte/alert-dialog";
  import { Button } from "@ui-sdk/svelte/button";
  import {
    Dialog,
    DialogBackdrop,
    DialogClose,
    DialogContent,
    DialogTitle,
  } from "@ui-sdk/svelte/dialog";
  import {
    Drawer,
    DrawerBackdrop,
    DrawerContent,
    DrawerTitle,
  } from "@ui-sdk/svelte/drawer";
  import {
    Menu,
    MenuContent,
    MenuItem,
    MenuSeparator,
    MenuSub,
    MenuSubContent,
    MenuSubTrigger,
    MenuTrigger,
  } from "@ui-sdk/svelte/menu";
  import {
    Popover,
    PopoverContent,
  } from "@ui-sdk/svelte/popover";
  import { Input } from "@ui-sdk/svelte/input";
  import {
    SegmentedControl,
    SegmentedControlIndicator,
    SegmentedControlItem,
  } from "@ui-sdk/svelte/segmented-control";
  import {
    ArrowsClockwise,
    ArrowsLeftRight,
    Bell,
    CornersIn,
    CornersOut,
    CalendarBlank,
    CaretDown,
    CaretRight,
    Check,
    CirclesThreePlus,
    Clock,
    CloudCheck,
    CloudSlash,
    Database,
    DotsThreeVertical,
    Copy,
    FileCode,
    FileHtml,
    FileText,
    Folder,
    FolderOpen,
    FolderPlus,
    Gear,
    Image,
    LinkSimple,
    MagnifyingGlass,
    NotePencil,
    PencilSimple,
    ShareNetwork,
    SidebarSimple,
    SquaresFour,
    Trash,
    UploadSimple,
    UsersThree,
    X,
  } from "phosphor-svelte";
  import { getCurrent as getDeepLinkUrls, onOpenUrl } from "@tauri-apps/plugin-deep-link";
  import { collabSaveShare } from "$lib/api/collab";
  import type {
    CollabStateResponse,
    DirectShareOffer,
    SyncStatusPayload,
  } from "$lib/types";
  import { avatarDataUrl } from "$lib/collab/avatars";
  import { resolveFileIcon } from "$lib/explorer/fileIcons";
  import {
    pluginManager,
    installPluginRuntimeHost,
    classifyFileSupport,
    findPluginForExtension,
    getPluginExplorerMenus,
    getPluginSidebarMenus,
    findPluginView,
    runPluginCommand,
    runPluginSidebarMenu,
    emitPluginEvent,
    registerPluginNavigator,
    pluginNotifications,
    dismissPluginNotification,
  } from "$lib/plugins";
  import { groupPendingApprovals } from "$lib/collab/pendingApprovals";
  import {
    applyCollabState,
    beginCollabScan,
    clearPresence,
    closeShareDialog,
    collabStore,
    findOverlappingShares,
    findShareForPath,
    getPeerDisplayName,
    onlinePeerCount,
    openShareDialog,
    decideMassDeleteV2,
    decidePendingDeleteFolderV2,
    decidePendingDeleteV2,
    refreshCollabState,
    refreshSyncV2,
    refreshSyncV2Versions,
    restoreVersionV2,
    syncNowV2,
    respondCollabJoin,
    respondDeleteNotice,
    restoreRejectedDelete,
    dismissRejectedDelete,
    respondShareOffer,
    setOpenCollabFile,
    setSyncStatus,
    shareLocalRoot,
    shareRelativePath,
    syncCollabShare,
    totalKnownPeers,
    upsertPresence,
  } from "$lib/collab/collab.svelte";
  import { collabAckDiskSaved } from "$lib/api/collab";
  import { TabSaveState } from "$lib/workspace/tabSaveState";
  import ShareModal from "./ShareModal.svelte";
  import { clampFixedMenu } from "$lib/utils/clampMenu";
  import { writeClipboardText } from "$lib/utils/clipboard";
  import {
    closeVault,
    configureSyncOnboarding,
    createVault,
    createVaultEntry,
    deleteVaultEntries,
    forgetVault,
    getDefaultVaultParent,
    listVaultTree,
    copyExternalFilesToVault,
    importFileBytes,
    moveVaultEntries,
    pickImportPaths,
    openVault,
    pickDirectory,
    readVaultFile,
    readVaultSettings,
    setStatusBarAppearance,
    setSystemBarsHidden,
    renameVaultEntry,
    writeVaultFile,
    writeVaultSettings,
  } from "$lib/api/vault";
  import { dbAbsolutePath, dbCreate } from "$lib/api/database";
  import {
    VaultIndex,
    getActiveVaultIndex,
    setActiveVaultIndex,
  } from "$lib/markdown/vaultIndex.svelte";
  import { hotkeyRegistry } from "$lib/hotkeys/registry.svelte";
  import { buildSystemHotkeys } from "$lib/hotkeys/defaults";
  import { notifyPreviewFileChanged } from "$lib/markdown/embeds";
  import { riddleEventBus } from "$lib/markdown/riddleEvents";
  import { notifyDbFileChanged } from "$lib/api/database";
  import {
    loadLayeredSettings,
    persistLayeredSettings,
    resolveLayeredSettings,
    type DeviceSettingsPartials,
    type SettingsDeviceId,
  } from "$lib/settings/layeredSettings";
  import { setDockContext, type DockContext } from "$lib/panels/context";
  import {
    clearExplorerDrag,
    clearTabDrag,
    explorerDrag,
  } from "$lib/panels/drag.svelte";
  import {
    collectPanes,
    defaultSidebarPane,
    detachSidebar,
    DockLayout,
    filterLayout,
    makeId,
    makeNoteTab,
    makePane,
    makePluginViewTab,
    makeViewTab,
    type SerializedLayout,
  } from "$lib/panels/layout.svelte";
  import {
    DOCK_VIEWS,
    type DockTab,
    type DockViewKind,
    type LayoutNode,
    type PaneNode,
  } from "$lib/panels/types";
  import CommandPalette from "./CommandPalette.svelte";
  import DockNode from "./panels/DockNode.svelte";
  import SettingsModal from "./SettingsModal.svelte";
  import { clearVaultFonts, loadVaultFonts } from "$lib/styles/vaultFonts";
  import {
    applyInlineUserCss,
    applySettingsVars,
    applyThemeCss,
    applyUserSnippetsCss,
    clearVaultThemesAndSnippets,
    loadVaultSnippets,
    loadVaultThemes,
    type VaultSnippet,
    type VaultTheme,
  } from "$lib/styles/vaultThemes";
  import type {
    AppConfig,
    EditorViewMode,
    LayoutPreset,
    MovedEntry,
    OpenTab,
    VaultEntry,
    VaultFontEntry,
    VaultSettings,
  } from "$lib/types";

  interface Props {
    config: AppConfig;
    onConfigChange: (next: AppConfig) => void;
  }

  let { config, onConfigChange }: Props = $props();

  let entries = $state<VaultEntry[]>([]);
  let vaultFonts = $state<VaultFontEntry[]>([]);
  let vaultFontFamilies = $state<string[]>([]);
  let vaultThemes = $state<VaultTheme[]>([]);
  let vaultSnippets = $state<VaultSnippet[]>([]);
  let expandedDirs = $state<Record<string, boolean>>({ attachments: true });
  let tabs = $state<OpenTab[]>([]);
  let activeNotePath = $state<string | null>(null);
  let viewMode = $state<EditorViewMode>("edit");
  let paneViewModes = $state<Record<string, EditorViewMode>>({});

  function getPaneViewMode(paneId?: string | null): EditorViewMode {
    if (paneId && paneViewModes[paneId]) return paneViewModes[paneId];
    return viewMode;
  }

  function setPaneViewMode(mode: EditorViewMode, paneId?: string | null) {
    const targetId = paneId ?? layout.focusedPaneId;
    if (targetId) {
      paneViewModes = { ...paneViewModes, [targetId]: mode };
    } else {
      viewMode = mode;
    }
  }
  let sidebarOpen = $state(true);
  let leftSidebarWidth = $state(
    (() => {
      try {
        const saved = Number(localStorage.getItem("rn:left-sidebar-w"));
        return Number.isFinite(saved) && saved >= 180 && saved <= 520 ? saved : 260;
      } catch {
        return 260;
      }
    })()
  );
  let leftResizing = $state(false);
  let rightSidebarWidth = $state(
    (() => {
      try {
        const saved = Number(localStorage.getItem("rn:right-sidebar-w"));
        return Number.isFinite(saved) && saved >= 200 && saved <= 520 ? saved : 280;
      } catch {
        return 280;
      }
    })()
  );
  let rightResizing = $state(false);

  function startRightResize(event: PointerEvent) {
    event.preventDefault();
    const startX = event.clientX;
    const startW = rightSidebarWidth;
    rightResizing = true;
    const target = event.currentTarget as HTMLElement;
    target.setPointerCapture(event.pointerId);

    const onMove = (e: PointerEvent) => {
      const next = Math.min(520, Math.max(200, startW - (e.clientX - startX)));
      rightSidebarWidth = next;
    };
    const onUp = () => {
      rightResizing = false;
      try {
        localStorage.setItem("rn:right-sidebar-w", String(Math.round(rightSidebarWidth)));
      } catch {
        // ignore storage errors
      }
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      window.removeEventListener("pointercancel", onUp);
    };
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    window.addEventListener("pointercancel", onUp);
  }

  function startLeftResize(event: PointerEvent) {
    event.preventDefault();
    const startX = event.clientX;
    const startW = leftSidebarWidth;
    leftResizing = true;
    const target = event.currentTarget as HTMLElement;
    target.setPointerCapture(event.pointerId);

    const onMove = (e: PointerEvent) => {
      const next = Math.min(520, Math.max(180, startW + (e.clientX - startX)));
      leftSidebarWidth = next;
    };
    const onUp = () => {
      leftResizing = false;
      try {
        localStorage.setItem("rn:left-sidebar-w", String(Math.round(leftSidebarWidth)));
      } catch {
        // ignore storage errors
      }
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      window.removeEventListener("pointercancel", onUp);
    };
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    window.addEventListener("pointercancel", onUp);
  }
  let colorScheme = $state<"light" | "dark">("dark");

  let newItemMode = $state<"note" | "typst" | "folder" | null>(null);
  let typstInitOpen = $state(false);
  let typstInitSpec = $state("");
  let typstInitDir = $state("");
  let typstInitBusy = $state(false);
  let typstInitError = $state("");

  const TYPST_POPULAR_TEMPLATES = [
    "@preview/charged-ieee",
    "@preview/clean-academic",
    "@preview/basic-resume",
    "@preview/modern-cv",
    "@preview/touying",
  ];

  async function confirmTypstInit() {
    const spec = typstInitSpec.trim();
    if (!spec) {
      typstInitError = "Enter a package spec like @preview/charged-ieee.";
      return;
    }
    typstInitBusy = true;
    typstInitError = "";
    try {
      const { typstInitTemplate } = await import("$lib/api/typst");
      const res = await typstInitTemplate(
        vaultPath,
        spec,
        typstInitDir.trim() || undefined
      );
      typstInitOpen = false;
      typstInitSpec = "";
      typstInitDir = "";
      await refreshTree(true);
      expandedDirs = { ...expandedDirs, [res.dir]: true };
      await openFile(res.entrypoint, layout.focusedPaneId);
      statusMsg = `Initialized ${spec} in ${res.dir}`;
    } catch (err) {
      typstInitError = String(err);
    } finally {
      typstInitBusy = false;
    }
  }
  let newItemParent = $state<string>("");
  let newItemName = $state("");

  let renamingEntry = $state<VaultEntry | null>(null);
  let renameValue = $state("");
  let renameFileOpen = $state(false);
  let renameFileTarget = $state<string | null>(null);
  let renameFileValue = $state("");

  let selectedPaths = $state<string[]>([]);
  let leftExplorerMode = $state<"files" | "collab" | "tags">("files");
  let multiSelectMode = $state(false);
  $effect(() => {
    if (multiSelectMode && selectedPaths.length === 0) {
      multiSelectMode = false;
    }
  });
  let longPressTimer: ReturnType<typeof setTimeout> | null = null;
  let longPressHandled = false;
  let importFileInput = $state<HTMLInputElement | null>(null);
  let importDestDir = $state("");
  let selectionAnchor = $state<string | null>(null);
  let draggedPaths = $state<string[]>([]);
  let dropTarget = $state<string | null>(null);

  let deleteTargets = $state<VaultEntry[]>([]);
  let deleteDialogOpen = $state(false);
  let settingsOpen = $state(false);
  let requestedSettingsSection = $state<string | null>(null);
  let requestedPluginSettingsId = $state<string | null>(null);
  let settingsSection = $state<string | null>(null);
  let vaultMenuOpen = $state(false);
  let vaultManagerOpen = $state(false);
  let defaultVaultParent = $state("");
  let vaultDeleteConfirmOpen = $state(false);
  let vaultDeleteTarget = $state<{
    name: string;
    path: string;
    isInternal: boolean;
  } | null>(null);
  let presetDialogOpen = $state(false);
  let presetName = $state("");
  let settings = $state<VaultSettings>({
    colorScheme: "system",
    accentColor: "",
    activeTheme: "",
    enabledSnippets: [],
    fontSize: 15,
    uiFontSize: 16,
    fontFamily: "",
    uiFontFamily: "",
    textFontFamily: "",
    monoFontFamily: "",
    defaultViewMode: "edit",
    tabSize: 2,
    vimMode: false,
    hotkeys: {},
    showProperties: true,
    showFileExtensions: true,
    confirmDelete: true,
    attachmentsFolder: "attachments",
    imagePasteLocation: "same-folder",
    customCss: "",
    layoutPresets: [],
    allowInlineJs: false,
  });

  let fileCtxMenu = $state<{ x: number; y: number; entry: VaultEntry } | null>(null);
  let mobileNewOpen = $state(false);
  let emptyExplorerCtxMenu = $state<{ x: number; y: number } | null>(null);
  let mobileToolsOpen = $state(false);
  let tabCtxMenu = $state<{ x: number; y: number; paneId: string; tabId: string } | null>(
    null
  );
  let statusMsg = $state("Ready");
  let syncPopoverOpen = $state(false);
  let syncBtnEl = $state<HTMLButtonElement | null>(null);

  function formatSyncRate(bps: number): string {
    if (!bps || bps < 1024) return `${Math.max(0, Math.round(bps))} B/s`;
    if (bps < 1024 * 1024) return `${(bps / 1024).toFixed(1)} KB/s`;
    if (bps < 1024 * 1024 * 1024) return `${(bps / (1024 * 1024)).toFixed(1)} MB/s`;
    return `${(bps / (1024 * 1024 * 1024)).toFixed(2)} GB/s`;
  }
  const tabSave = new TabSaveState();
  const indexTimers = new Map<string, ReturnType<typeof setTimeout>>();

  const layout = new DockLayout();
  const index = new VaultIndex();
  setActiveVaultIndex(index);
  const mobileQuery = new MediaQuery("max-width: 768px");
  const isMobile = $derived(mobileQuery.current);
  const tabletQuery = new MediaQuery("(min-width: 769px) and (max-width: 1100px)");
  const isTablet = $derived(!isMobile && tabletQuery.current);
  const settingsDevice = $derived<SettingsDeviceId>(
    isMobile ? "mobile" : isTablet ? "tablet" : "desktop"
  );
  let baseSettings: VaultSettings | null = null;
  let devicePartials: DeviceSettingsPartials = { mobile: {}, tablet: {} };
  let appliedSettingsDevice: SettingsDeviceId = "desktop";
  let layeredSettingsLoaded = false;
  let stashedSidebar = $state<LayoutNode | null>(null);
  let workspaceRestored = $state(false);
  let leftDrawerOpen = $state(false);
  let rightDrawerOpen = $state(false);
  let mobileChromeHidden = $state(false);
  let quickMenuPull = $state(0);
  let drawerDrag = $state<{ side: "left" | "right"; offset: number } | null>(
    null
  );
  let paletteOpen = $state(false);
  let exitDialogOpen = $state(false);
  let isFullscreen = $state(false);
  let prevLeftBeforeFs = true;
  let prevRightBeforeFs = true;

  async function toggleFullscreen() {
    const next = !isFullscreen;
    isFullscreen = next;
    if (isMobile) {
      mobileChromeHidden = next;
    } else {
      if (next) {
        prevLeftBeforeFs = sidebarOpen;
        prevRightBeforeFs = rightSidebarOpen;
        sidebarOpen = false;
        if (rightSidebarOpen) toggleSidebarViews();
      } else {
        sidebarOpen = prevLeftBeforeFs;
        if (prevRightBeforeFs && !rightSidebarOpen) toggleSidebarViews();
      }
    }
    void setSystemBarsHidden(next);
    try {
      await getCurrentWindow().setFullscreen(next);
      return;
    } catch {
      // Fallback to browser Fullscreen API (e.g. mobile webview or browser preview)
    }
    try {
      if (next && !document.fullscreenElement) {
        await document.documentElement.requestFullscreen();
      } else if (!next && document.fullscreenElement) {
        await document.exitFullscreen();
      }
    } catch {
      // Focus mode (hidden sidebars / mobile chrome) stays active even without OS fullscreen
    }
  }
  let navHistory = $state<Array<{ path: string; heading?: string }>>([]);
  let navIndex = $state(-1);
  let navExpected: string | null = null;
  let notificationsOpen = $state(false);
  let notifBellEl = $state<HTMLButtonElement | null>(null);
  let notifAnchor = $state<{ left: number; top: number }>({ left: 8, top: 44 });
  let offerLocalPaths = $state<Record<string, string>>({});
  const folderPickerAvailable =
    typeof navigator === "undefined" ||
    !/iPhone|iPad|iPod/i.test(navigator.userAgent);
  let acceptOfferOpen = $state(false);
  let acceptOfferTarget = $state<DirectShareOffer | null>(null);
  let acceptOfferMode = $state<"new-vault" | "merge" | "subfolder">("new-vault");
  let acceptVaultName = $state("");
  let acceptParentDir = $state("");
  let acceptDefaultParent = $state("");
  let acceptSubfolder = $state("");
  let acceptOfferBusy = $state(false);
  let acceptOfferError = $state("");

  let acceptOfferOverlaps = $derived.by(() => {
    if (!acceptOfferTarget || acceptOfferMode === "new-vault") return [];
    const localRoot = acceptOfferMode === "merge" ? "" : acceptSubfolder.trim();
    return findOverlappingShares({
      shareId: acceptOfferTarget.shareId,
      scope: acceptOfferTarget.scope,
      localRoot,
      targetPath: acceptOfferTarget.targetPath,
      peerNodeIds: [acceptOfferTarget.ownerNodeId],
    });
  });

  async function openAcceptVaultModal(offer: DirectShareOffer) {
    acceptOfferTarget = offer;
    acceptOfferMode = "new-vault";
    acceptVaultName = offer.shareName || "Shared Vault";
    acceptParentDir = "";
    acceptSubfolder = `Shared/${offer.shareName || "Vault"}`;
    acceptOfferError = "";
    acceptOfferBusy = false;
    notificationsOpen = false;
    acceptOfferOpen = true;
    if (!acceptDefaultParent) {
      try {
        acceptDefaultParent = await getDefaultVaultParent();
      } catch {
        acceptDefaultParent = "";
      }
    }
  }

  async function pickAcceptParentDir() {
    const picked = await pickDirectory("Choose Parent Folder for New Vault");
    if (picked) acceptParentDir = picked;
  }

  async function confirmAcceptVaultModal() {
    const offer = acceptOfferTarget;
    if (!offer || acceptOfferBusy) return;
    acceptOfferBusy = true;
    acceptOfferError = "";
    try {
      if (acceptOfferMode === "new-vault") {
        const vName = acceptVaultName.trim() || offer.shareName || "Shared Vault";
        const nextCfg = await createVault(vName, acceptParentDir || null, false);
        if (nextCfg.activeVaultPath) {
          await collabSaveShare(nextCfg.activeVaultPath, {
            id: offer.shareId,
            name: offer.shareName,
            scope: offer.scope,
            targetPath: offer.targetPath,
            topicId: offer.topicId,
            ownerNodeId: offer.ownerNodeId,
            ownerName: offer.ownerName,
            shareMedia: offer.shareMedia,
            peers: [
              {
                nodeId: offer.ownerNodeId,
                name: offer.ownerName || "Owner",
                role: "editor",
                allowedPaths: [],
              },
            ],
            localRoot: "",
            createdAt: offer.createdAt,
          });
        }
        await respondShareOffer(vaultPath, offer.id, false);
        acceptOfferOpen = false;
        acceptOfferTarget = null;
        onConfigChange(nextCfg);
        return;
      }

      const supersedeIds = acceptOfferOverlaps.map((o) => o.share.id);
      if (acceptOfferMode === "merge") {
        await respondShareOffer(vaultPath, offer.id, true, "", supersedeIds);
      } else {
        const sub = acceptSubfolder.trim();
        if (!sub) {
          acceptOfferError = "Enter a subfolder path inside the current vault.";
          acceptOfferBusy = false;
          return;
        }
        await respondShareOffer(vaultPath, offer.id, true, sub, supersedeIds);
      }
      acceptOfferOpen = false;
      acceptOfferTarget = null;
    } catch (e) {
      acceptOfferError = e instanceof Error ? e.message : String(e);
    } finally {
      acceptOfferBusy = false;
    }
  }

  let pendingShareOffers = $derived(
    collabStore.incomingOffers.filter((o) => o.status === "pending")
  );
  let pendingPairRequests = $derived(
    collabStore.pendingRequests.filter((r) => r.status === "pending")
  );
  let pendingDeleteNotices = $derived(
    collabStore.incomingDeletes.filter((d) => d.status === "pending")
  );
  let pendingRejectedDeletes = $derived(collabStore.rejectedDeletes);
  let notificationCount = $derived(
    pendingShareOffers.length +
      pendingPairRequests.length +
      pendingDeleteNotices.length +
      pendingRejectedDeletes.length
  );

  let pushedDepth = 0;
  let ignorePopCount = 0;

  let stackDepth = $derived.by(() => {
    let depth = 0;
    if (isMobile && isFullscreen) depth += 1;
    if (settingsOpen) depth += 1;
    if (settingsOpen && isMobile && settingsSection) depth += 1;
    if (vaultManagerOpen) depth += 1;
    if (paletteOpen) depth += 1;
    if (presetDialogOpen) depth += 1;
    if (acceptOfferOpen) depth += 1;
    if (exitDialogOpen) depth += 1;
    if (collabStore.dialogRequest) depth += 1;
    return depth;
  });

  function popTopModalLayer(): boolean {
    if (exitDialogOpen) {
      exitDialogOpen = false;
      return true;
    }
    if (acceptOfferOpen) {
      acceptOfferOpen = false;
      return true;
    }
    if (collabStore.dialogRequest) {
      closeShareDialog();
      return true;
    }
    if (vaultManagerOpen) {
      vaultManagerOpen = false;
      return true;
    }
    if (presetDialogOpen) {
      presetDialogOpen = false;
      return true;
    }
    if (paletteOpen) {
      paletteOpen = false;
      return true;
    }
    if (settingsOpen && isMobile && settingsSection) {
      settingsSection = null;
      return true;
    }
    if (settingsOpen) {
      settingsOpen = false;
      return true;
    }
    if (leftDrawerOpen || rightDrawerOpen || vaultMenuOpen) {
      leftDrawerOpen = false;
      rightDrawerOpen = false;
      vaultMenuOpen = false;
      return true;
    }
    if (isMobile && isFullscreen) {
      void toggleFullscreen();
      return true;
    }
    return false;
  }

  $effect(() => {
    if (!settingsOpen) settingsSection = null;
  });

  $effect(() => {
    const target = stackDepth;
    while (pushedDepth < target) {
      pushedDepth += 1;
      try {
        pushState("", { rnStack: pushedDepth });
      } catch {
        pushedDepth -= 1;
        break;
      }
    }
    while (pushedDepth > target) {
      pushedDepth -= 1;
      ignorePopCount += 1;
      try {
        history.back();
      } catch {
        ignorePopCount = Math.max(0, ignorePopCount - 1);
        break;
      }
    }
  });

  $effect(() => {
    const onPop = () => {
      if (ignorePopCount > 0) {
        ignorePopCount -= 1;
        return;
      }
      if (pushedDepth > 0) pushedDepth -= 1;
      popTopModalLayer();
    };
    window.addEventListener("popstate", onPop);
    return () => window.removeEventListener("popstate", onPop);
  });

  function pushNavEntry(entry: { path: string; heading?: string }) {
    const cur = navHistory[navIndex];
    if (cur && cur.path === entry.path && (cur.heading ?? "") === (entry.heading ?? "")) return;
    const next = navHistory.slice(0, navIndex + 1);
    next.push(entry);
    navHistory = next;
    navIndex = next.length - 1;
  }

  $effect(() => {
    const path = activeNotePath;
    if (!path) return;
    if (navExpected === path) {
      navExpected = null;
      return;
    }
    if (navHistory[navIndex]?.path === path) return;
    pushNavEntry({ path });
  });

  function navigateToNote(relPath: string) {
    for (const pane of layout.panes()) {
      const tab = pane.tabs.find(
        (entry) => entry.kind === "note" && entry.relPath === relPath
      );
      if (tab) {
        layout.setActive(pane.id, tab.id);
        activeNotePath = relPath;
        return;
      }
    }
    void openFile(relPath);
  }

  function applyNavEntry(
    entry: { path: string; heading?: string },
    fromEntry?: { path: string; heading?: string }
  ) {
    navigateToNote(entry.path);
    if (entry.heading) {
      headingTarget = { relPath: entry.path, heading: entry.heading, nonce: ++headingNonce };
    } else if (fromEntry && fromEntry.path === entry.path) {
      // Back from a section of the same note to its plain entry: go to top.
      headingTarget = { relPath: entry.path, heading: "", nonce: ++headingNonce };
    } else {
      headingTarget = null;
    }
  }

  function goBack() {
    if (navIndex <= 0) return;
    const from = navHistory[navIndex];
    navIndex -= 1;
    const entry = navHistory[navIndex];
    navExpected = entry.path;
    applyNavEntry(entry, from);
  }

  function goForward() {
    if (navIndex >= navHistory.length - 1) return;
    const from = navHistory[navIndex];
    navIndex += 1;
    const entry = navHistory[navIndex];
    navExpected = entry.path;
    applyNavEntry(entry, from);
  }

  let vaultPath = $derived(config.activeVaultPath ?? "");
  let vaultName = $derived(
    config.recentVaults.find((v) => v.path === vaultPath)?.name ?? "Vault"
  );
  let activeDocument = $derived(
    tabs.find((tab) => tab.relPath === activeNotePath) ?? null
  );
  let wordCount = $derived(
    activeDocument
      ? activeDocument.content.trim().split(/\s+/).filter(Boolean).length
      : 0
  );

  function isExplicitlySharedEntry(relPath: string): boolean {
    const clean = relPath.replace(/^\/+|\/+$/g, "");
    return collabStore.shares.some((s) => {
      if (s.scope === "vault") return false;
      const root = shareLocalRoot(s).replace(/^\/+|\/+$/g, "");
      if (!root) return false;
      if (s.scope === "file") return clean === root;
      return clean === root || clean.startsWith(`${root}/`);
    });
  }

  let visibleEntries = $derived.by(() => {
    const base =
      leftExplorerMode === "collab"
        ? entries.filter((entry) => {
            if (isExplicitlySharedEntry(entry.relPath)) return true;
            if (!entry.isDir) return false;
            const prefix = `${entry.relPath}/`;
            return entries.some(
              (other) =>
                other.relPath.startsWith(prefix) && isExplicitlySharedEntry(other.relPath)
            );
          })
        : entries;
    return base.filter((entry) => {
      const parts = entry.relPath.split("/");
      if (parts.length <= 1) return true;
      for (let i = 1; i < parts.length; i++) {
        const ancestor = parts.slice(0, i).join("/");
        if (!expandedDirs[ancestor]) return false;
      }
      return true;
    });
  });

  const emptyMobilePane: LayoutNode = {
    type: "pane",
    id: "rn-mobile-empty",
    tabs: [],
    activeTabId: null,
  };

  const rawPanes = $derived(collectPanes(layout.root));
  const primaryPaneId = $derived(rawPanes[0]?.id ?? null);

  // The sidebar pane carries a stable `sidebar` flag; the heuristic below
  // (last view pane) is only a fallback for layouts saved before the flag
  // existed. Never mistake a view opened in the central pane (e.g. the
  // global graph) for the sidebar.
  const sidebarPane = $derived.by(() => {
    const flagged = rawPanes.filter((pane) => pane.sidebar);
    if (flagged.length > 0) {
      return (
        flagged.find((pane) =>
          pane.tabs.some((tab) => tab.kind === "view" && tab.view !== "global-graph")
        ) ?? flagged[0]
      );
    }
    for (let index = rawPanes.length - 1; index >= 0; index -= 1) {
      const pane = rawPanes[index];
      if (pane.id === primaryPaneId) continue;
      if (pane.tabs.some((tab) => tab.kind === "view" && tab.view !== "global-graph")) {
        return pane;
      }
    }
    return null;
  });

  // Heal legacy layouts: once the heuristic identifies the sidebar, tag it
  // so detection stays stable across future layout normalizations.
  $effect(() => {
    const sp = sidebarPane;
    if (sp && !sp.sidebar) sp.sidebar = true;
  });

  $effect(() => {
    if (isMobile && rightDrawerOpen && !sidebarPane) {
      untrack(() => {
        if (stashedSidebar) {
          layout.attachRight(stashedSidebar);
          stashedSidebar = null;
        } else {
          layout.attachRight(defaultSidebarPane());
        }
      });
    }
  });

  let mobileRoot = $derived(
    filterLayout(layout.root, (pane) => !pane.sidebar) ?? emptyMobilePane
  );
  let desktopSidebarRoot = $derived(
    filterLayout(layout.root, (pane) => !!pane.sidebar)
  );

  let mobileSidebarRoot = $derived(
    isMobile ? filterLayout(layout.root, (pane) => Boolean(pane.sidebar)) : null
  );

  let paletteNotes = $derived(
    entries
      .filter((entry) => !entry.isDir && ["md", "markdown"].includes(entry.ext))
      .map((entry) => entry.relPath)
  );

  function findTopRightMainPaneId(node: LayoutNode, sidebarId: string | null): string | null {
    if (node.type === "pane") {
      return node.sidebar || node.id === sidebarId ? null : node.id;
    }
    const order = node.orientation === "horizontal"
      ? [...node.children].reverse()
      : node.children;
    for (const child of order) {
      const found = findTopRightMainPaneId(child, sidebarId);
      if (found) return found;
    }
    return null;
  }

  const shellPaneId = $derived(
    collectPanes(isMobile ? mobileRoot : layout.root)[0]?.id ?? null
  );
  const trailPaneId = $derived(
    findTopRightMainPaneId(
      isMobile ? mobileRoot : layout.root,
      sidebarPane?.id ?? null
    ) ?? shellPaneId
  );
  const rightSidebarOpen = $derived(
    isMobile ? rightDrawerOpen : sidebarPane !== null
  );
  const layoutPresets = $derived<LayoutPreset[]>(settings.layoutPresets ?? []);

  function resolveColorScheme(scheme: VaultSettings["colorScheme"]): "light" | "dark" {
    if (scheme === "light" || scheme === "dark") return scheme;
    return window.matchMedia?.("(prefers-color-scheme: dark)").matches ? "dark" : "light";
  }

  function applyVaultSettings(s: VaultSettings) {
    const root = document.documentElement;
    const resolvedScheme = resolveColorScheme(s.colorScheme);
    root.setAttribute("data-color-scheme", resolvedScheme);
    root.setAttribute("data-rn-color-mode", s.colorScheme);
    void setStatusBarAppearance(resolvedScheme === "dark");
    root.setAttribute("data-rn-mobile", isMobile ? "true" : "false");
    colorScheme = resolvedScheme;

    const activeThemeObj = vaultThemes.find(
      (t) =>
        t.valid &&
        (t.fileName === s.activeTheme || t.meta.id === s.activeTheme)
    );
    root.setAttribute("data-rn-theme", activeThemeObj ? activeThemeObj.meta.id : "default");

    applyThemeCss(activeThemeObj ? activeThemeObj.css : "");
    applySettingsVars({
      uiFontSize: s.uiFontSize,
      fontSize: s.fontSize,
      fontFamily: s.fontFamily,
      uiFontFamily: s.uiFontFamily ?? "",
      textFontFamily: s.textFontFamily ?? "",
      monoFontFamily: s.monoFontFamily ?? "",
      accentColor: s.accentColor,
      resolvedScheme,
    });
    applyUserSnippetsCss(vaultSnippets, s.enabledSnippets ?? []);
    applyInlineUserCss(s.customCss);
  }

  async function handleUpdateSettings(next: VaultSettings) {
    const prev = settings;
    settings = next;
    applyVaultSettings(next);
    if (vaultPath && baseSettings) {
      const persisted = await persistLayeredSettings({
        vaultPath,
        device: appliedSettingsDevice,
        prev,
        next,
        base: baseSettings,
        partials: devicePartials,
      });
      baseSettings = persisted.base;
      devicePartials = persisted.partials;
    } else if (vaultPath && layeredSettingsLoaded) {
      await writeVaultSettings(vaultPath, next);
    }
  }

  // Re-resolve the effective settings when the form factor changes
  // (desktop ↔ tablet ↔ mobile), e.g. on window resize/orientation change.
  $effect(() => {
    const device = settingsDevice;
    if (!layeredSettingsLoaded || !baseSettings) return;
    if (device === appliedSettingsDevice) return;
    appliedSettingsDevice = device;
    settings = resolveLayeredSettings({ base: baseSettings, partials: devicePartials, device });
    applyVaultSettings(settings);
  });

  $effect(() => {
    // A drag can end anywhere (or after its source pane re-rendered), so the
    // shared drop indicator is cleared at the window level.
    const clear = () => clearTabDrag();
    window.addEventListener("dragend", clear);
    window.addEventListener("drop", clear);
    return () => {
      window.removeEventListener("dragend", clear);
      window.removeEventListener("drop", clear);
    };
  });

  function saveLayoutToBrowser() {
    if (!workspaceRestored || !vaultPath) return;
    try {
      localStorage.setItem(
        `rn:panels:${vaultPath}`,
        JSON.stringify(layout.serialize())
      );
    } catch {
      // ignore storage quota errors
    }
  }

  $effect(() => {
    if (!workspaceRestored || !vaultPath) return;
    const json = JSON.stringify(layout.serialize());
    const timer = setTimeout(() => {
      try {
        localStorage.setItem(`rn:panels:${vaultPath}`, json);
      } catch {
        // ignore storage quota errors
      }
    }, 200);
    return () => clearTimeout(timer);
  });

  $effect(() => {
    if (!workspaceRestored || !vaultPath) return;
    const payload = JSON.stringify({
      sidebarOpen,
      viewMode,
      paneViewModes,
      expandedDirs,
      stashedSidebar,
    });
    const timer = setTimeout(() => {
      try {
        localStorage.setItem(`rn:ui:${vaultPath}`, payload);
      } catch {
        // ignore storage quota errors
      }
    }, 150);
    return () => clearTimeout(timer);
  });

  $effect(() => {
    // Flush the debounced layout save when the window goes away.
    const flush = () => saveLayoutToBrowser();
    const applyForegroundState = (foreground: boolean) => {
      if (!foreground) {
        flush();
        void invoke("collab_set_app_foreground", { foreground: false }).catch(() => {});
      } else {
        void invoke("collab_set_app_foreground", { foreground: true }).catch(() => {});
        if (vaultPath) {
          scheduleTreeRefresh();
          scheduleTabReload();
        }
      }
    };
    // Sync initial foreground state immediately on mount (visibilitychange does not fire on load).
    void invoke("collab_set_app_foreground", {
      foreground: document.visibilityState === "visible",
    }).catch(() => {});

    const onVisibilityChange = () => {
      applyForegroundState(document.visibilityState === "visible");
    };
    const onOnline = () => {
      void invoke("sync_v2_network_reconnected").catch(() => {});
    };
    window.addEventListener("beforeunload", flush);
    window.addEventListener("pagehide", flush);
    window.addEventListener("online", onOnline);
    document.addEventListener("visibilitychange", onVisibilityChange);

    // Subscribe to native Android BackgroundSyncPlugin events (network-available,
    // app-lifecycle, alarm-wake) so Android Doze/network switches rebind Iroh sockets
    // and trigger an event-driven catch-up pass. No-op on desktop.
    let disposed = false;
    const pluginListeners: PluginListener[] = [];
    void (async () => {
      try {
        const netL = await addPluginListener<{ atMs?: number }>(
          "android-background-sync",
          "network-available",
          () => {
            void invoke("sync_v2_network_reconnected").catch(() => {});
          }
        );
        if (disposed) {
          void netL.unregister();
        } else {
          pluginListeners.push(netL);
        }
        const lifeL = await addPluginListener<{ foreground?: boolean }>(
          "android-background-sync",
          "app-lifecycle",
          (ev) => {
            applyForegroundState(Boolean(ev?.foreground));
          }
        );
        if (disposed) {
          void lifeL.unregister();
        } else {
          pluginListeners.push(lifeL);
        }
        const alarmL = await addPluginListener<{ atMs?: number }>(
          "android-background-sync",
          "alarm-wake",
          () => {
            void invoke("sync_v2_run_bg_window").catch(() => {});
          }
        );
        if (disposed) {
          void alarmL.unregister();
        } else {
          pluginListeners.push(alarmL);
        }
      } catch {
        // Desktop or plugin unavailable
      }
    })();

    return () => {
      disposed = true;
      window.removeEventListener("beforeunload", flush);
      window.removeEventListener("pagehide", flush);
      window.removeEventListener("online", onOnline);
      document.removeEventListener("visibilitychange", onVisibilityChange);
      for (const l of pluginListeners) {
        void l.unregister().catch(() => {});
      }
    };
  });

  $effect(() => {
    if (!isMobile) return;
    let startX = 0;
    let startY = 0;
    let lastX = 0;
    let lastY = 0;
    let tracking = false;
    let consumed = false;
    let atTop = false;
    let gestureAxis: "x" | "y" | null = null;
    let drawerSide: "left" | "right" | null = null;
    let drawerMode: "open" | "close" | null = null;
    let drawerStartOffset = 0;

    const NON_SCROLL_TOUCH_SELECTOR = [
      "input",
      "select",
      '[role="slider"]',
      '[data-slot="slider"]',
      '[data-slot="slider-control"]',
      '[data-slot="switch"]',
      '[data-slot="resizable-handle"]',
      '[data-slot="dialog-content"]',
      "canvas",
      "video",
      "audio",
      "iframe",
      ".rn-force-svg",
      ".cm-rn-table-grip",
      ".cm-rn-table-col-handle",
      ".cm-rn-table-row-handle",
      ".cm-rn-table-wrap.is-multi-cell-selecting",
      "[data-rn-no-drawer-swipe]",
    ].join(", ");

    const ownsTouchInteraction = (
      target: EventTarget | null,
      boundary: Element | null
    ): boolean => {
      if (!(target instanceof Element)) return false;
      if (target.closest(NON_SCROLL_TOUCH_SELECTOR)) return true;
      let el: Element | null = target;
      while (el && el !== boundary) {
        const ta = getComputedStyle(el).touchAction;
        if (
          ta === "none" ||
          ta === "pinch-zoom" ||
          (ta.includes("pan-y") && !ta.includes("pan-x"))
        ) {
          return true;
        }
        el = el.parentElement;
      }
      return false;
    };

    const scrollables = (target: EventTarget | null): HTMLElement[] => {
      const list: HTMLElement[] = [];
      let el = target instanceof HTMLElement ? target : null;
      while (el) {
        const style = getComputedStyle(el);
        const overflow = `${style.overflowX} ${style.overflowY}`;
        if (
          /(auto|scroll|overlay)/.test(overflow) &&
          (el.scrollHeight > el.clientHeight + 1 || el.scrollWidth > el.clientWidth + 1)
        ) {
          list.push(el);
        }
        el = el.parentElement;
      }
      const root = document.scrollingElement;
      if (root instanceof HTMLElement) list.push(root);
      return list;
    };

    const canScroll = (el: HTMLElement, dx: number, dy: number): boolean => {
      const style = getComputedStyle(el);
      if (Math.abs(dx) > Math.abs(dy)) {
        if (!/(auto|scroll|overlay)/.test(style.overflowX)) return false;
        return dx < 0
          ? el.scrollLeft + el.clientWidth < el.scrollWidth - 1
          : el.scrollLeft > 0;
      }
      if (!/(auto|scroll|overlay)/.test(style.overflowY)) return false;
      return dy < 0
        ? el.scrollTop + el.clientHeight < el.scrollHeight - 1
        : el.scrollTop > 0;
    };

    const innerCanScroll = (target: EventTarget | null, dx: number) => {
      for (const el of scrollables(target)) {
        if (canScroll(el, dx, 0)) return true;
      }
      return false;
    };

    const resetGesture = () => {
      tracking = false;
      gestureAxis = null;
      drawerSide = null;
      drawerMode = null;
      drawerDrag = null;
    };

    const onStart = (event: TouchEvent) => {
      if (
        event.defaultPrevented ||
        event.touches.length !== 1 ||
        document.body.dataset.rnTabDragging
      ) {
        resetGesture();
        return;
      }
      const drawerEl =
        event.target instanceof Element
          ? event.target.closest<HTMLElement>("[data-rn-drawer]")
          : null;
      const paneBodyEl =
        event.target instanceof Element
          ? event.target.closest<HTMLElement>(".rn-pane-body")
          : null;
      if (!drawerEl && !paneBodyEl) {
        resetGesture();
        return;
      }
      if (ownsTouchInteraction(event.target, drawerEl ?? paneBodyEl)) {
        resetGesture();
        return;
      }
      const touch = event.touches[0];
      startX = lastX = touch.clientX;
      startY = lastY = touch.clientY;
      tracking = true;
      consumed = false;
      gestureAxis = null;
      atTop = (document.scrollingElement?.scrollTop ?? 0) <= 0;
      quickMenuPull = 0;

      if (drawerEl) {
        drawerMode = "close";
        drawerSide = drawerEl.dataset.rnDrawer === "right" ? "right" : "left";
        drawerStartOffset = drawerWidth(drawerSide);
      } else {
        drawerMode = "open";
        drawerSide = null;
      }
    };

    const onMove = (event: TouchEvent) => {
      if (!tracking || event.touches.length !== 1) return;
      if (event.defaultPrevented) {
        resetGesture();
        return;
      }
      const touch = event.touches[0];
      lastX = touch.clientX;
      lastY = touch.clientY;
      const dx = lastX - startX;
      const dy = lastY - startY;
      if (Math.abs(dx) < 10 && Math.abs(dy) < 10) return;

      if (!gestureAxis) {
        gestureAxis = Math.abs(dx) > Math.abs(dy) * 1.35 ? "x" : "y";
      }

      if (gestureAxis === "y") {
        if (drawerDrag) {
          drawerDrag = null;
          drawerMode = null;
          drawerSide = null;
        }
        for (const el of scrollables(event.target)) {
          if (canScroll(el, 0, dy)) {
            consumed = true;
            break;
          }
        }
        if (
          !consumed &&
          atTop &&
          dy > 0 &&
          !(
            event.target instanceof Element &&
            event.target.closest("[data-rn-drawer]")
          )
        ) {
          const snap = Math.min(200, Math.max(100, window.innerHeight * 0.2));
          quickMenuPull = Math.min(dy, snap);
        }
        return;
      }

      if (drawerMode && !consumed) {
        if (!drawerSide && drawerMode === "open") {
          const side = dx > 0 ? "left" : "right";
          const open = side === "left" ? leftDrawerOpen : rightDrawerOpen;
          if (!open) drawerSide = side;
        }
        if (drawerSide) {
          if (innerCanScroll(event.target, dx)) {
            consumed = true;
            drawerDrag = null;
            drawerSide = null;
            drawerMode = null;
          } else {
            const width = drawerWidth(drawerSide);
            const delta = drawerSide === "left" ? dx : -dx;
            const offset =
              drawerMode === "open"
                ? Math.min(Math.max(delta, 0), width)
                : Math.min(Math.max(drawerStartOffset + delta, 0), width);
            drawerDrag = { side: drawerSide, offset };
          }
        }
      }
    };

    const onEnd = () => {
      if (!tracking) return;
      tracking = false;
      gestureAxis = null;
      if (drawerDrag && drawerSide) {
        const width = drawerWidth(drawerSide);
        const threshold = width * 0.4;
        const open =
          drawerMode === "close"
            ? drawerDrag.offset > width - threshold
            : drawerDrag.offset > threshold;
        if (drawerSide === "left") leftDrawerOpen = open;
        else rightDrawerOpen = open;
        drawerDrag = null;
        drawerSide = null;
        drawerMode = null;
        return;
      }
      const snap = Math.min(200, Math.max(100, window.innerHeight * 0.2));
      if (quickMenuPull > snap * 0.6) paletteOpen = true;
      quickMenuPull = 0;
      drawerSide = null;
      drawerMode = null;
      drawerDrag = null;
    };

    window.addEventListener("touchstart", onStart, { passive: true });
    window.addEventListener("touchmove", onMove, { passive: true });
    window.addEventListener("touchend", onEnd, { passive: true });
    window.addEventListener("touchcancel", onEnd, { passive: true });
    return () => {
      window.removeEventListener("touchstart", onStart);
      window.removeEventListener("touchmove", onMove);
      window.removeEventListener("touchend", onEnd);
      window.removeEventListener("touchcancel", onEnd);
      drawerDrag = null;
    };
  });

  $effect(() => {
    if (!isMobile) {
      mobileChromeHidden = false;
      return;
    }
    const lastTops = new WeakMap<EventTarget, number>();
    const accumDeltas = new WeakMap<EventTarget, number>();
    const onScroll = (event: Event) => {
      const el = event.target;
      if (!(el instanceof HTMLElement)) return;
      if (!el.matches(".rn-editor-scroll-shell, .rn-preview-pane, .rn-pane-body")) {
        return;
      }
      if (el.dataset.rnProgrammaticScroll === "1") {
        lastTops.set(el, el.scrollTop);
        accumDeltas.set(el, 0);
        return;
      }
      if (el.scrollHeight <= el.clientHeight + 24) {
        mobileChromeHidden = false;
        accumDeltas.set(el, 0);
        return;
      }
      const top = el.scrollTop;
      const last = lastTops.get(el) ?? top;
      lastTops.set(el, top);
      if (top <= 4) {
        mobileChromeHidden = false;
        accumDeltas.set(el, 0);
        return;
      }
      const delta = top - last;
      if (delta === 0) return;
      const prevAccum = accumDeltas.get(el) ?? 0;
      const nextAccum =
        prevAccum !== 0 && Math.sign(prevAccum) === Math.sign(delta)
          ? prevAccum + delta
          : delta;
      if (nextAccum > 28) {
        mobileChromeHidden = true;
        accumDeltas.set(el, 0);
      } else if (nextAccum < -28) {
        mobileChromeHidden = false;
        accumDeltas.set(el, 0);
      } else {
        accumDeltas.set(el, nextAccum);
      }
    };
    document.addEventListener("scroll", onScroll, {
      capture: true,
      passive: true,
    });
    return () => document.removeEventListener("scroll", onScroll, true);
  });

  onMount(async () => {
    try {
      backButtonListener = await onBackButtonPress(({ canGoBack }) => {
        // Modals/settings (stackDepth) outrank the drawers beneath them:
        // settings is opened from inside the drawer, which stays open
        // underneath — closing it first made the first back press a no-op.
        if (stackDepth > 0) {
          if (pushedDepth > 0 && canGoBack) {
            pushedDepth -= 1;
            ignorePopCount += 1;
            try {
              history.back();
            } catch {
              ignorePopCount = Math.max(0, ignorePopCount - 1);
            }
          }
          popTopModalLayer();
          return;
        }
        if (leftDrawerOpen || rightDrawerOpen || vaultMenuOpen) {
          leftDrawerOpen = false;
          rightDrawerOpen = false;
          vaultMenuOpen = false;
          multiSelectMode = false;
          selectedPaths = [];
          return;
        }
        if (navIndex > 0) {
          goBack();
          return;
        }
        if (activeNotePath) {
          const pane =
            (shellPaneId ? layout.pane(shellPaneId) : null) ??
            layout.pane(layout.focusedPaneId);
          if (pane?.activeTabId) {
            const tab = layout.tab(pane.activeTabId);
            if (tab) {
              closeTab(tab);
              navHistory = [];
              navIndex = -1;
              return;
            }
          }
          activeNotePath = null;
          navHistory = [];
          navIndex = -1;
          return;
        }
        if (canGoBack) {
          try {
            history.back();
          } catch {
            // Ignore opaque-origin history failures.
          }
          return;
        }
        exitDialogOpen = true;
      });
    } catch {
      // Back-button handling is Android-only.
    }

    unlistenVaultEvents = await listen<unknown>("vault-fs-changed", (event) => {
      const raw = event.payload;
      const paths = Array.isArray(raw)
        ? raw.map((p) => String(p).replace(/\\/g, "/"))
        : typeof raw === "string" && raw
          ? [raw.replace(/\\/g, "/")]
          : [];
      notifyPreviewFileChanged(paths);
      notifyDbFileChanged(paths);
      if (vaultPath) {
        const vpPrefix = vaultPath.replace(/\\/g, "/").replace(/\/+$/, "") + "/";
        for (const absPath of paths) {
          if (absPath.includes("/.riddlenote/") || absPath.endsWith("/.riddlenote")) continue;
          const rel = absPath.startsWith(vpPrefix) ? absPath.slice(vpPrefix.length) : absPath;
          if (/\.(md|markdown|txt)$/i.test(rel)) {
            void index.refreshFromDisk(rel);
          }
        }
      }
      if (paths.some((p) => p.includes("/.riddlenote/fonts"))) {
        void refreshVaultFonts();
      }
      if (
        paths.length > 0 &&
        paths.every((p) => p.includes("/.riddlenote/") || p.endsWith("/.riddlenote"))
      ) {
        return;
      }
      if (!isSelfOnlyFsChange(paths)) {
        scheduleTreeRefresh();
      }
      scheduleTabReload();
    });

    unlistenVaultRenames = await listen<{
      vaultPath?: string;
      renames?: { oldRel: string; newRel: string }[];
    }>("vault-fs-renamed", (event) => {
      const payload = event.payload;
      if (!payload || !Array.isArray(payload.renames)) return;
      const norm = (p: string) => p.replace(/\\/g, "/").replace(/\/+$/, "");
      if (
        payload.vaultPath &&
        vaultPath &&
        norm(payload.vaultPath) !== norm(vaultPath)
      ) {
        return;
      }
      const moved = payload.renames
        .filter(
          (m) =>
            m &&
            typeof m.oldRel === "string" &&
            typeof m.newRel === "string" &&
            m.oldRel &&
            m.newRel
        )
        .map((m) => ({
          oldRel: m.oldRel.replace(/\\/g, "/"),
          newRel: m.newRel.replace(/\\/g, "/"),
        }));
      if (moved.length === 0) return;
      applyPathRemapping(moved);
      scheduleTreeRefresh();
      scheduleTabReload();
    });

    unlistenAssetEvents = await listen<string[]>("vault-assets-changed", (event) => {
      const paths = (event.payload ?? []).map((p) => p.replace(/\\/g, "/"));
      if (paths.some((p) => p.includes("/.riddlenote/fonts"))) {
        scheduleAssetRefresh("fonts");
      }
      if (paths.some((p) => p.includes("/.riddlenote/themes") || p.includes("/.riddlenote/snippets"))) {
        scheduleAssetRefresh("styles");
      }
    });

    if (vaultPath) {
      try {
        const device = untrack(() => settingsDevice);
        const loaded = await loadLayeredSettings(vaultPath, device);
        baseSettings = loaded.base;
        devicePartials = loaded.partials;
        appliedSettingsDevice = device;
        layeredSettingsLoaded = true;
        settings = loaded.settings;
        viewMode = loaded.settings.defaultViewMode === "preview" ? "preview" : "edit";
        applyVaultSettings(loaded.settings);
      } catch (err) {
        console.error("[RN_WS] loadLayeredSettings failed", err);
        applyVaultSettings(settings);
      }
    }

    await refreshVaultFonts();
    await refreshVaultThemesAndSnippets();

    try {
      await refreshTree();
    } catch (err) {
      console.error("[RN_WS] refreshTree failed", err);
      statusMsg = String(err);
    }
    const collabReady = await refreshCollabState(
      vaultPath,
      config.sync.deviceName,
      config.sync.avatarId
    );
    if (collabReady && vaultPath && collabStore.shares.length > 0) {
      void (async () => {
        for (const share of collabStore.shares) {
          try {
            await syncCollabShare(vaultPath, share.id);
          } catch {
            // Error toast & status already surfaced by syncCollabShare.
          }
        }
        await refreshTree();
        await refreshCollabState(vaultPath, config.sync.deviceName, config.sync.avatarId);
      })();
    }
    if (!collabReady && vaultPath) {
      collabRetryTimer = setInterval(() => {
        if (collabStore.localNodeId || !vaultPath) {
          if (collabRetryTimer) {
            clearInterval(collabRetryTimer);
            collabRetryTimer = null;
          }
          return;
        }
        void refreshCollabState(
          vaultPath,
          config.sync.deviceName,
          config.sync.avatarId
        );
      }, 3000);
    }
    const handleInviteUrls = (urls: string[]) => {
      for (const url of urls) {
        if (url.startsWith("riddlenote://invite") && vaultPath) {
          void beginCollabScan(vaultPath, url, config.sync.deviceName).catch((err) => {
            statusMsg = `Pairing failed: ${String(err)}`;
          });
        }
      }
    };
    if (
      config.sync.pendingInvite &&
      config.sync.pendingInvite.startsWith("riddlenote://invite")
    ) {
      const pendingUrl = config.sync.pendingInvite;
      handleInviteUrls([pendingUrl]);
      void configureSyncOnboarding({
        enabled: true,
        deviceName: config.sync.deviceName,
        avatarId: config.sync.avatarId,
        inviteTicket: "",
      }).then((nextCfg) => {
        onConfigChange(nextCfg);
      });
    }
    try {
      const initialUrls = await getDeepLinkUrls();
      if (initialUrls?.length) handleInviteUrls(initialUrls);
      await onOpenUrl(handleInviteUrls);
    } catch {
      // Deep-link listener unavailable in plain browser dev mode.
    }
    unlistenCollabEvents = await listen<CollabStateResponse | null>(
      "collab-state-changed",
      (event) => {
        if (event.payload && event.payload.localNodeId) {
          applyCollabState(event.payload);
          return;
        }
        if (vaultPath) {
          void refreshCollabState(
            vaultPath,
            config.sync.deviceName,
            config.sync.avatarId
          );
        }
      }
    );
    const unlistenRevoked = await listen<{
      shareId: string;
      shareName: string;
      ownerName: string;
    }>("collab-share-revoked", (event) => {
      const { shareName, ownerName } = event.payload;
      statusMsg = `Removed from "${shareName || "shared folder"}" by ${ownerName || "owner"}`;
      if (vaultPath) {
        void refreshCollabState(
          vaultPath,
          config.sync.deviceName,
          config.sync.avatarId
        );
      }
    });
    unlistenCollabPresence = await listen<{
      shareId: string;
      relPath: string;
      senderId: string;
      senderName: string;
    }>("collab-presence", (event) => {
      upsertPresence(event.payload);
    });
    unlistenCollabJoin = await listen<{ shareId: string; pairingCode: string }>(
      "collab-join-request",
      (event) => {
        const code = event.payload.pairingCode;
        statusMsg = `Pairing request ${code.slice(0, 3)}-${code.slice(3)} - accept or reject below`;
        if (vaultPath) void refreshCollabState(vaultPath, config.sync.deviceName);
      }
    );
    unlistenCollabSync = await listen<{
      shareId?: string;
      shareName?: string;
      updatedFiles: string[];
      mergedFiles: string[];
      pushedFiles?: string[];
      conflictFiles: string[];
      peersContacted: number;
      errors: string[];
    }>("collab-sync-result", (event) => {
      const r = event.payload;
      const name =
        r.shareName ||
        collabStore.shares.find((s) => s.id === r.shareId)?.name ||
        "share";
      if (r.errors.length > 0 && r.peersContacted === 0) {
        statusMsg = `Sync ${name}: offline`;
      } else {
        statusMsg = `Sync ${name}: ${r.updatedFiles.length} down, ${r.pushedFiles?.length ?? 0} up, ${r.mergedFiles.length} merged`;
      }
    });
    unlistenCollabStatus = await listen<SyncStatusPayload>(
      "collab-sync-status",
      (event) => {
        if (event.payload) setSyncStatus(event.payload);
      }
    );
    unlistenSyncV2Window = await listen<{ vaultPath?: string; syncedPeers?: number }>(
      "sync-v2-window-complete",
      (event) => {
        const vp = event.payload?.vaultPath || vaultPath;
        if (vp) {
          void refreshSyncV2(vp);
          void refreshSyncV2Versions(vp);
        }
      }
    );
    unlistenDbSynced = await listen<{ vaultPath?: string; relPath?: string }>(
      "db-synced",
      (event) => {
        if (typeof window !== "undefined") {
          window.dispatchEvent(
            new CustomEvent("riddlenote:db-synced", { detail: event.payload })
          );
        }
      }
    );
    await index.load(vaultPath, entries);
    await restoreLayout();
    workspaceRestored = true;
  });

  function toggleColorScheme() {
    const nextScheme = colorScheme === "light" ? "dark" : "light";
    handleUpdateSettings({ ...settings, colorScheme: nextScheme });
  }

  function toggleDir(relPath: string) {
    expandedDirs = {
      ...expandedDirs,
      [relPath]: !expandedDirs[relPath],
    };
  }

  $effect(() => {
    if (syncPopoverOpen && vaultPath) {
      void refreshSyncV2(vaultPath);
      void refreshSyncV2Versions(vaultPath);
    }
  });

  $effect(() => {
    const path = activeNotePath ?? "";
    if (!vaultPath) return;
    void setOpenCollabFile(vaultPath, path);
  });

  async function refreshVaultFonts() {
    if (!vaultPath) {
      vaultFonts = [];
      vaultFontFamilies = [];
      clearVaultFonts();
      return;
    }
    try {
      const res = await loadVaultFonts(vaultPath);
      vaultFonts = res.entries;
      vaultFontFamilies = res.families;
    } catch {
      // Ignore font load errors so workspace startup continues.
    }
  }

  async function refreshVaultThemesAndSnippets() {
    if (!vaultPath) {
      vaultThemes = [];
      vaultSnippets = [];
      clearVaultThemesAndSnippets();
      return;
    }
    try {
      const [themes, snippets] = await Promise.all([
        loadVaultThemes(vaultPath),
        loadVaultSnippets(vaultPath),
      ]);
      vaultThemes = themes;
      vaultSnippets = snippets;
      applyVaultSettings(settings);
    } catch {
      // Ignore theme/snippet load errors so workspace startup continues.
    }
  }

  async function refreshTree(forceIndex = false) {
    if (!vaultPath) return;
    entries = await listVaultTree(vaultPath);
    if (workspaceRestored) {
      const existingPaths = new Set(
        entries.filter((e) => !e.isDir).map((e) => e.relPath)
      );
      const missingIds = layout.tabIdsMatching(
        (relPath) =>
          !existingPaths.has(relPath) &&
          !tabs.find((t) => t.relPath === relPath)?.dirty
      );
      if (missingIds.length > 0) {
        for (const tabId of missingIds) {
          const isShellPane = layout.findPaneByTab(tabId)?.id === shellPaneId;
          layout.removeTab(tabId, isShellPane, shellPaneId ?? undefined);
        }
        tabs = tabs.filter(
          (tab) => tab.dirty || existingPaths.has(tab.relPath)
        );
        syncActiveNote();
      }
    }
    void index.load(vaultPath, entries, forceIndex);
  }

  let treeRefreshTimer: ReturnType<typeof setTimeout> | null = null;
  let assetFontRefreshTimer: ReturnType<typeof setTimeout> | null = null;
  let assetStyleRefreshTimer: ReturnType<typeof setTimeout> | null = null;
  let collabRetryTimer: ReturnType<typeof setInterval> | null = null;

  function scheduleAssetRefresh(kind: "fonts" | "styles") {
    if (kind === "fonts") {
      if (assetFontRefreshTimer) clearTimeout(assetFontRefreshTimer);
      assetFontRefreshTimer = setTimeout(() => {
        assetFontRefreshTimer = null;
        void refreshVaultFonts();
      }, 250);
    } else {
      if (assetStyleRefreshTimer) clearTimeout(assetStyleRefreshTimer);
      assetStyleRefreshTimer = setTimeout(() => {
        assetStyleRefreshTimer = null;
        void refreshVaultThemesAndSnippets();
      }, 250);
    }
  }

  function scheduleTreeRefresh() {
    if (treeRefreshTimer) clearTimeout(treeRefreshTimer);
    treeRefreshTimer = setTimeout(() => {
      treeRefreshTimer = null;
      void refreshTree(true);
    }, 200);
  }

  let tabReloadTimer: ReturnType<typeof setTimeout> | null = null;
  let tabReloadRunning = false;
  let tabReloadQueued = false;

  function scheduleTabReload() {
    if (tabReloadTimer) clearTimeout(tabReloadTimer);
    tabReloadTimer = setTimeout(() => {
      tabReloadTimer = null;
      void reloadCleanTabs();
    }, 250);
  }

  function registerEditorFlush(relPath: string, flush: () => void): () => void {
    return tabSave.registerFlush(relPath, flush);
  }

  function setTabPendingEdit(relPath: string, pending: boolean) {
    if (pending) {
      tabSave.markPending(relPath);
      if (tabs.some((tab) => tab.relPath === relPath && !tab.edited)) {
        tabs = tabs.map((tab) =>
          tab.relPath === relPath ? { ...tab, edited: true } : tab
        );
      }
      statusMsg = "Saving…";
      if (!tabSave.hasTimer(relPath) && !tabSave.isInFlight(relPath)) {
        tabSave.schedule(relPath, 1000, (rel) => void persistTab(rel));
      }
    } else {
      tabSave.clearPending(relPath);
    }
  }

  function isSelfOnlyFsChange(paths: string[]): boolean {
    const existingFiles = new Set(
      entries.filter((e) => !e.isDir).map((e) => e.relPath)
    );
    return tabSave.isSelfOnlyFsChange(paths, vaultPath, existingFiles);
  }

  async function reloadCleanTabs() {
    if (!vaultPath) return;
    if (tabReloadRunning) {
      tabReloadQueued = true;
      return;
    }
    tabReloadRunning = true;
    try {
      const candidates = tabs.filter((tab) =>
        tabSave.canReloadTab(tab.relPath, tab.dirty, 3000)
      );
      for (const candidate of candidates) {
        const share = findShareForPath(candidate.relPath);
        if (share) {
          const activeInAnyPane =
            activeDocument?.relPath === candidate.relPath ||
            layout.panes().some((p) => {
              const t = p.tabs.find((entry) => entry.id === p.activeTabId);
              return t?.kind === "note" && t.relPath === candidate.relPath;
            });
          if (activeInAnyPane) continue;
        }
        try {
          const content = await readVaultFile(vaultPath, candidate.relPath);
          const current = tabs.find((t) => t.relPath === candidate.relPath);
          if (
            !current ||
            current.dirty ||
            tabSave.isPending(candidate.relPath) ||
            tabSave.isInFlight(candidate.relPath)
          ) {
            continue;
          }
          if (content !== current.content) {
            tabs = tabs.map((t) =>
              t.relPath === candidate.relPath &&
              !t.dirty &&
              !tabSave.isPending(candidate.relPath)
                ? {
                    ...t,
                    content,
                    savedContent: content,
                    externalVersion: (t.externalVersion ?? 0) + 1,
                  }
                : t
            );
            index.setContent(candidate.relPath, content);
          }
        } catch {
          // File was removed or renamed; leave the tab as it is.
        }
      }
    } finally {
      tabReloadRunning = false;
      if (tabReloadQueued) {
        tabReloadQueued = false;
        void reloadCleanTabs();
      }
    }
  }

  let unlistenVaultEvents: (() => void) | null = null;
  let unlistenVaultRenames: (() => void) | null = null;
  let unlistenAssetEvents: (() => void) | null = null;
  let unlistenCollabEvents: (() => void) | null = null;
  let unlistenCollabPresence: (() => void) | null = null;
  let unlistenCollabJoin: (() => void) | null = null;
  let unlistenCollabSync: (() => void) | null = null;
  let unlistenCollabStatus: (() => void) | null = null;
  let unlistenSyncV2Window: (() => void) | null = null;
  let unlistenDbSynced: (() => void) | null = null;
  let showV2Backups = $state(false);
  let backButtonListener: Awaited<ReturnType<typeof onBackButtonPress>> | null =
    null;

  $effect(() => {
    const scheme = settings.colorScheme;
    if (typeof window === "undefined" || !window.matchMedia) return;
    const mq = window.matchMedia("(prefers-color-scheme: dark)");
    const onSystemChange = () => {
      if (scheme === "system") applyVaultSettings(settings);
    };
    mq.addEventListener("change", onSystemChange);
    return () => mq.removeEventListener("change", onSystemChange);
  });

  $effect(() => {
    const mobileFlag = isMobile ? "true" : "false";
    if (typeof document !== "undefined") {
      document.documentElement.setAttribute("data-rn-mobile", mobileFlag);
    }
  });

  onDestroy(() => {
    if (getActiveVaultIndex() === index) setActiveVaultIndex(null);
    saveLayoutToBrowser();
    unlistenVaultEvents?.();
    unlistenVaultEvents = null;
    unlistenVaultRenames?.();
    unlistenVaultRenames = null;
    unlistenAssetEvents?.();
    unlistenAssetEvents = null;
    unlistenCollabEvents?.();
    unlistenCollabEvents = null;
    unlistenCollabPresence?.();
    unlistenCollabPresence = null;
    unlistenCollabJoin?.();
    unlistenCollabJoin = null;
    unlistenCollabSync?.();
    unlistenCollabSync = null;
    unlistenCollabStatus?.();
    unlistenCollabStatus = null;
    unlistenSyncV2Window?.();
    unlistenSyncV2Window = null;
    unlistenDbSynced?.();
    unlistenDbSynced = null;
    clearPresence();
    clearVaultFonts();
    clearVaultThemesAndSnippets();
    void backButtonListener?.unregister();
    backButtonListener = null;
    if (treeRefreshTimer) clearTimeout(treeRefreshTimer);
    if (tabReloadTimer) clearTimeout(tabReloadTimer);
    if (assetFontRefreshTimer) clearTimeout(assetFontRefreshTimer);
    if (assetStyleRefreshTimer) clearTimeout(assetStyleRefreshTimer);
    if (collabRetryTimer) clearInterval(collabRetryTimer);
    tabSave.clearAllTimers();
    for (const timer of indexTimers.values()) clearTimeout(timer);
  });

  function syncActiveNote() {
    const focused = layout.pane(layout.focusedPaneId);
    const tab = focused?.tabs.find((entry) => entry.id === focused.activeTabId);
    if (tab?.kind === "note" && tab.relPath) {
      activeNotePath = tab.relPath;
      return;
    }
    const stillOpen = layout
      .panes()
      .some((pane) =>
        pane.tabs.some(
          (entry) => entry.kind === "note" && entry.relPath === activeNotePath
        )
      );
    if (stillOpen) return;
    const anyNote = layout
      .panes()
      .flatMap((pane) => pane.tabs)
      .find((entry) => entry.kind === "note");
    activeNotePath = anyNote?.relPath ?? null;
  }

  function mainTargetPaneId(paneId: string): string {
    const pane = layout.pane(paneId);
    if (!pane || (!pane.sidebar && pane.id !== sidebarPane?.id)) {
      return paneId;
    }
    const main = layout.panes().find((p) => !p.sidebar && p.id !== sidebarPane?.id);
    return main?.id ?? paneId;
  }

  $effect(() => {
    const cleanup = installPluginRuntimeHost();
    const unregisterNav = registerPluginNavigator({
      openNote: (relPath) => void openFile(relPath),
      openPluginView: (pluginId, viewId) => openPluginView(pluginId, viewId),
      openSettings: (sectionId) => {
        requestedSettingsSection = sectionId ?? null;
        requestedPluginSettingsId = null;
        settingsOpen = true;
      },
      openPluginSettings: (pluginId) => {
        requestedPluginSettingsId = pluginId;
        requestedSettingsSection = "community-plugins";
        settingsOpen = true;
      },
    });
    if (vaultPath) {
      void pluginManager.initVault(vaultPath, settingsDevice);
    }
    hotkeyRegistry.setHostHandlers({
      openPluginView: (pluginId, viewId) => openPluginView(pluginId, viewId),
      getEnabledManifests: () => pluginManager.getEnabledManifests(),
      runPluginCommand: (pluginId, commandId) => runPluginCommand(pluginId, commandId),
    });
    const unregHotkeys = untrack(() =>
      hotkeyRegistry.registerSystem(
        buildSystemHotkeys({
          openPalette: () => {
            paletteOpen = true;
          },
          toggleViewMode: () => {
            const cur = getPaneViewMode(layout.focusedPaneId);
            setPaneViewMode(cur === "edit" ? "preview" : "edit", layout.focusedPaneId);
          },
          openSettings: () => {
            settingsOpen = !settingsOpen;
          },
          openHotkeysSettings: () => {
            requestedSettingsSection = "hotkeys";
            requestedPluginSettingsId = null;
            settingsOpen = true;
          },
          closeActiveTab: () => {
            const focusedPane = layout.pane(layout.focusedPaneId);
            const activeTab = focusedPane?.tabs.find(
              (entry) => entry.id === focusedPane.activeTabId
            );
            const isSidebarMain =
              activeTab?.kind === "view" &&
              sidebarPane !== null &&
              focusedPane?.id === sidebarPane.id;
            if (activeTab && !isSidebarMain) closeTab(activeTab);
          },
          nextTab: () => {
            const focusedPane = layout.pane(layout.focusedPaneId);
            if (!focusedPane || focusedPane.tabs.length < 2) return;
            const idx = focusedPane.tabs.findIndex(
              (entry) => entry.id === focusedPane.activeTabId
            );
            const next = focusedPane.tabs[(idx + 1) % focusedPane.tabs.length];
            if (next) activateTab(focusedPane.id, next.id);
          },
          prevTab: () => {
            const focusedPane = layout.pane(layout.focusedPaneId);
            if (!focusedPane || focusedPane.tabs.length < 2) return;
            const idx = focusedPane.tabs.findIndex(
              (entry) => entry.id === focusedPane.activeTabId
            );
            const prevIdx = (idx - 1 + focusedPane.tabs.length) % focusedPane.tabs.length;
            const prev = focusedPane.tabs[prevIdx];
            if (prev) activateTab(focusedPane.id, prev.id);
          },
          newNote: () => startCreateEntry("note"),
          newDatabase: () => void createDatabase(),
          openDailyNote: () => void openDailyNote(),
          toggleTheme: () => toggleColorScheme(),
          toggleFullscreen: () => void toggleFullscreen(),
          toggleLeftSidebar: () => {
            if (isMobile) {
              leftDrawerOpen = !leftDrawerOpen;
            } else {
              sidebarOpen = !sidebarOpen;
            }
          },
          toggleRightSidebar: () => toggleSidebarViews(),
          openView: (kind) => openView(kind),
          saveLayoutPreset: () => {
            presetName = "";
            presetDialogOpen = true;
          },
          resetLayout: () => resetLayout(),
          saveActiveNote: () => {
            const focusedPane = layout.pane(layout.focusedPaneId);
            const activeTab = focusedPane?.tabs.find(
              (entry) => entry.id === focusedPane.activeTabId
            );
            if (activeTab?.kind === "note" && activeTab.relPath) void persistTab(activeTab.relPath);
          },
        })
      )
    );
    return () => {
      unregHotkeys();
      unregisterNav();
      cleanup();
    };
  });

  async function openFile(relPath: string, paneId = layout.focusedPaneId) {
    void emitPluginEvent("note:opened", { vaultPath, relPath });
    paneId = mainTargetPaneId(paneId);
    const ext = relPath.split(".").pop()?.toLowerCase() ?? "";
    const support = classifyFileSupport(relPath);
    const isPdf = support.kind === "pdf";
    const isDb = support.kind === "database";
    const isMedia = support.kind === "media";
    const isBlocked = support.kind === "plugin-disabled" || support.kind === "unsupported";

    if (support.kind === "plugin-disabled") {
      statusMsg = `Plugin "${support.manifest.name}" is disabled. Enable it in Settings to open ${relPath}.`;
    } else if (support.kind === "unsupported") {
      statusMsg = `Unsupported file type: ${relPath}`;
    } else if (!tabs.some((tab) => tab.relPath === relPath)) {
      const content = isPdf || isDb || isMedia ? "" : await readVaultFile(vaultPath, relPath);
      if (!tabs.some((tab) => tab.relPath === relPath)) {
        const name = relPath.split("/").pop() ?? relPath;
        tabs = [
          ...tabs,
          { relPath, name, content, savedContent: content, dirty: false, edited: false },
        ];
        if (!isPdf && !isDb && !isMedia) {
          index.setContent(relPath, content);
        }
      }
    } else {
      const existingTab = tabs.find((t) => t.relPath === relPath);
      if (
        existingTab &&
        !isPdf &&
        !isDb &&
        !isMedia &&
        !existingTab.dirty &&
        !tabSave.isPending(relPath) &&
        !tabSave.isInFlight(relPath)
      ) {
        try {
          const freshContent = await readVaultFile(vaultPath, relPath);
          const current = tabs.find((t) => t.relPath === relPath);
          if (
            current &&
            !current.dirty &&
            !tabSave.isPending(relPath) &&
            !tabSave.isInFlight(relPath) &&
            freshContent !== current.content
          ) {
            tabs = tabs.map((t) =>
              t.relPath === relPath && !t.dirty && !tabSave.isPending(relPath)
                ? {
                    ...t,
                    content: freshContent,
                    savedContent: freshContent,
                    externalVersion: (t.externalVersion ?? 0) + 1,
                  }
                : t
            );
            index.setContent(relPath, freshContent);
          }
        } catch {
          // Keep existing content if disk read fails.
        }
      }
      const openInAnyPane = layout
        .panes()
        .some((p) => p.tabs.some((t) => t.kind === "note" && t.relPath === relPath));
      if (!openInAnyPane) {
        tabs = tabs.map((t) =>
          t.relPath === relPath && !t.dirty && t.edited ? { ...t, edited: false } : t
        );
      }
    }

    if (isBlocked) {
      // Drop any stale unloaded tab entry without reading or writing the file.
      let pane = layout.pane(paneId) ?? layout.panes()[0];
      if (!pane) return;
      const existing = pane.tabs.find(
        (tab) => tab.kind === "note" && tab.relPath === relPath
      );
      if (existing) layout.setActive(pane.id, existing.id);
      else layout.addTab(pane.id, makeNoteTab(relPath));
      activeNotePath = relPath;
      return;
    }

    let pane = layout.pane(paneId) ?? layout.panes()[0];
    if (!pane) return;
    if (pane.tabs.length > 0 && pane.tabs.every((tab) => tab.kind === "view")) {
      pane =
        layout.panes().find((entry) => entry.tabs.some((tab) => tab.kind === "note")) ??
        pane;
    }
    const existing = pane.tabs.find(
      (tab) => tab.kind === "note" && tab.relPath === relPath
    );
    if (existing) {
      layout.setActive(pane.id, existing.id);
    } else {
      const activeIdx = pane.activeTabId
        ? pane.tabs.findIndex((t) => t.id === pane.activeTabId)
        : -1;
      const activeTab = activeIdx >= 0 ? pane.tabs[activeIdx] : null;
      const activeNote =
        activeTab && activeTab.kind === "note"
          ? tabs.find((t) => t.relPath === activeTab.relPath)
          : null;
      if (
        activeTab &&
        activeTab.kind === "note" &&
        activeNote &&
        !activeNote.dirty &&
        !activeNote.edited &&
        !tabSave.isPending(activeNote.relPath)
      ) {
        const nextTab = makeNoteTab(relPath);
        layout.addTab(pane.id, nextTab, activeIdx);
        layout.removeTab(activeTab.id, true);
        layout.setActive(pane.id, nextTab.id);
      } else {
        layout.addTab(pane.id, makeNoteTab(relPath));
      }
    }
    activeNotePath = relPath;
    if (ext !== "md" && ext !== "typ") {
      setPaneViewMode("preview", pane.id);
    }
    if (isMobile) {
      leftDrawerOpen = false;
      rightDrawerOpen = false;
    }
    statusMsg = `Opened ${relPath}`;
  }

  // Safety net: if any pane displays a note tab whose document isn't loaded yet
  // (e.g. after drag-to-split or layout restore), load it automatically so it
  // never stays stuck on "Loading note…".
  const autoLoadingDocs = new Set<string>();
  $effect(() => {
    const vp = vaultPath;
    if (!vp) return;
    const loadedPaths = new Set(tabs.map((t) => t.relPath));
    for (const p of layout.panes()) {
      const active = p.tabs.find((t) => t.id === p.activeTabId);
      if (!active || active.kind !== "note" || !active.relPath) continue;
      const rel = active.relPath;
      if (loadedPaths.has(rel) || autoLoadingDocs.has(rel)) continue;
      const support = classifyFileSupport(rel);
      if (
        support.kind === "database" ||
        support.kind === "media" ||
        support.kind === "plugin-disabled" ||
        support.kind === "unsupported"
      ) {
        continue;
      }
      autoLoadingDocs.add(rel);
      const isPdf = support.kind === "pdf";
      void (isPdf ? Promise.resolve("") : readVaultFile(vp, rel))
        .then((content) => {
          if (vaultPath !== vp) return;
          if (!tabs.some((t) => t.relPath === rel)) {
            const name = rel.split("/").pop() ?? rel;
            tabs = [
              ...tabs,
              { relPath: rel, name, content, savedContent: content, dirty: false, edited: false },
            ];
            if (!isPdf) index.setContent(rel, content);
          }
        })
        .catch(() => {})
        .finally(() => {
          autoLoadingDocs.delete(rel);
        });
    }
  });

  // Mark open .rdb tabs as edited on local mutations so clicking another file
  // opens a new tab instead of replacing the database tab being edited.
  $effect(() => {
    const vp = vaultPath;
    if (!vp) return;
    return riddleEventBus.subscribe({ kind: "db" }, (ev) => {
      if (ev.kind !== "db" || ev.action === "sync") return;
      const evPath = ev.path.replace(/\\/g, "/").toLowerCase();
      if (
        tabs.some(
          (t) =>
            !t.edited &&
            dbAbsolutePath(vp, t.relPath).replace(/\\/g, "/").toLowerCase() === evPath
        )
      ) {
        tabs = tabs.map((t) =>
          dbAbsolutePath(vp, t.relPath).replace(/\\/g, "/").toLowerCase() === evPath
            ? { ...t, edited: true }
            : t
        );
      }
    });
  });

  let tagIndexStatus = $state<TagIndexStatus>({
    state: "idle",
    indexed: 0,
    total: 0,
    tagCount: 0,
  });

  $effect(() => {
    const vp = vaultPath;
    if (!vp) return;
    let cancelled = false;
    let unlisten: (() => void) | null = null;
    void listen<TagIndexStatus>("vault-index-status", (ev) => {
      if (!cancelled) tagIndexStatus = ev.payload;
    }).then((fn) => {
      if (cancelled) fn();
      else unlisten = fn;
    });
    void vaultIndexRebuild(vp).catch(() => {});
    const timer = setInterval(() => {
      void vaultIndexRebuild(vp).catch(() => {});
    }, 300_000);
    return () => {
      cancelled = true;
      unlisten?.();
      clearInterval(timer);
    };
  });

  const tabSaveAdapters = {
    getVaultPath: () => vaultPath,
    getTab: (relPath: string) => tabs.find((tab) => tab.relPath === relPath),
    writeFile: (vp: string, relPath: string, content: string) =>
      writeVaultFile(vp, relPath, content),
    ackCollabDiskSaved: (vp: string, relPath: string, content: string) => {
      const share = findShareForPath(relPath);
      if (!share) return;
      const shareRel = shareRelativePath(share, relPath);
      void collabAckDiskSaved(vp, share.id, shareRel, content).catch(() => {});
    },
    onSaved: (vp: string, relPath: string, contentToSave: string) => {
      void emitPluginEvent("file:modified", { vaultPath: vp, relPath });
      if (relPath.toLowerCase().endsWith(".md")) {
        void vaultIndexUpdateFile(vp, relPath, contentToSave).catch(() => {});
      }
      tabs = tabs.map((tab) => {
        if (tab.relPath !== relPath) return tab;
        const dirty = tab.content !== contentToSave || tabSave.isPending(relPath);
        return { ...tab, savedContent: contentToSave, dirty };
      });
    },
    onError: (_relPath: string, err: unknown) => {
      statusMsg = `Save failed: ${String(err)}`;
    },
    onStatus: (msg: string) => {
      statusMsg = msg;
    },
  };

  async function persistTab(relPath: string) {
    await tabSave.saveTab(relPath, tabSaveAdapters);
  }

  function updateContent(relPath: string, next: string) {
    tabSave.clearPending(relPath);
    let becameDirty = false;
    tabs = tabs.map((tab) => {
      if (tab.relPath !== relPath) return tab;
      const dirty = next !== tab.savedContent;
      becameDirty = dirty;
      const edited = Boolean(tab.edited || dirty || next !== tab.content);
      return { ...tab, content: next, dirty, edited };
    });
    const ext = relPath.split(".").pop()?.toLowerCase() ?? "";
    const isMarkdownFile = ext === "md" || ext === "markdown";
    if (becameDirty) {
      statusMsg = "Saving…";
      if (!tabSave.hasTimer(relPath) && !tabSave.isInFlight(relPath)) {
        tabSave.schedule(relPath, isMarkdownFile ? 1000 : 2500, (rel) => void persistTab(rel));
      }
    }
    if (isMarkdownFile) {
      const existingIndexTimer = indexTimers.get(relPath);
      if (existingIndexTimer) clearTimeout(existingIndexTimer);
      indexTimers.set(
        relPath,
        setTimeout(() => {
          index.setContent(relPath, next);
        }, 250)
      );
    }
  }

  function closeTab(tab: DockTab) {
    if (tab.kind === "note" && tab.relPath) {
      void persistTab(tab.relPath);
    }
    const isShellPane = layout.findPaneByTab(tab.id)?.id === shellPaneId;
    layout.removeTab(tab.id, isShellPane, shellPaneId ?? undefined);
    syncActiveNote();
  }

  function activateTab(paneId: string, tabId: string) {
    layout.setActive(paneId, tabId);
    const tab = layout.tab(tabId);
    if (tab?.kind === "note" && tab.relPath) activeNotePath = tab.relPath;
  }

  function showTabMenu(event: MouseEvent, paneId: string, tabId: string) {
    layout.setActive(paneId, tabId);
    const tab = layout.tab(tabId);
    if (tab?.kind === "note" && tab.relPath) activeNotePath = tab.relPath;
    tabCtxMenu = { x: event.clientX, y: event.clientY, paneId, tabId };
  }

  function ensureSidebarPane(): PaneNode {
    if (sidebarPane) return sidebarPane;
    if (stashedSidebar) {
      layout.attachRight(stashedSidebar);
      stashedSidebar = null;
      return sidebarPane ?? defaultSidebarPane();
    }
    const pane = defaultSidebarPane();
    layout.attachRight(pane);
    return pane;
  }

  function drawerWidth(side: "left" | "right"): number {
    if (typeof window === "undefined") return 0;
    return side === "left"
      ? Math.min(window.innerWidth * 0.88, 340)
      : Math.min(window.innerWidth * 0.92, 380);
  }

  function drawerStyle(side: "left" | "right"): string {
    const width = drawerWidth(side);
    const open = side === "left" ? leftDrawerOpen : rightDrawerOpen;
    const dragging = drawerDrag?.side === side;
    const offset = dragging ? drawerDrag!.offset : open ? width : 0;
    const transform =
      side === "left"
        ? `translateX(${offset - width}px)`
        : `translateX(${width - offset}px)`;
    return `transform: ${transform};${dragging ? " transition: none;" : ""}`;
  }

  function toggleSidebarViews() {
    if (isMobile) {
      if (!rightDrawerOpen && !sidebarPane) {
        ensureSidebarPane();
      }
      rightDrawerOpen = !rightDrawerOpen;
      return;
    }
    if (sidebarPane) {
      stashedSidebar = detachSidebar(layout);
    } else if (stashedSidebar) {
      layout.attachRight(stashedSidebar);
      stashedSidebar = null;
    } else {
      const pane = defaultSidebarPane();
      layout.attachRight(pane);
      layout.setFocused(pane.id);
    }
  }

  function openViewInMain(view: DockViewKind) {
    const sidebarId = sidebarPane?.id ?? null;
    const existing = layout
      .panes()
      .filter((pane) => pane.id !== sidebarId)
      .flatMap((pane) => pane.tabs)
      .find((tab) => tab.kind === "view" && tab.view === view);
    if (existing) {
      const pane = layout.findPaneByTab(existing.id);
      if (pane) {
        layout.setActive(pane.id, existing.id);
        return;
      }
    }
    const target =
      layout.focusedPaneId && layout.focusedPaneId !== sidebarId
        ? layout.focusedPaneId
        : shellPaneId;
    if (target) layout.addTab(target, makeViewTab(view));
  }

  function openPluginView(pluginId: string, viewId: string) {
    const view = findPluginView(pluginId, viewId);
    if (!view) return;
    const isSingleton = view.singleton !== false;
    if (isSingleton) {
      for (const pane of layout.panes()) {
        const existing = pane.tabs.find(
          (tab) =>
            tab.kind === "plugin-view" &&
            tab.pluginId === pluginId &&
            tab.pluginViewId === viewId
        );
        if (existing) {
          layout.setActive(pane.id, existing.id);
          if (isMobile) {
            leftDrawerOpen = false;
            rightDrawerOpen = false;
          }
          return;
        }
      }
    }
    const target = mainTargetPaneId(layout.focusedPaneId);
    layout.addTab(target, makePluginViewTab(pluginId, viewId, view.title));
    if (isMobile) {
      leftDrawerOpen = false;
      rightDrawerOpen = false;
    }
  }

  function openView(view: DockViewKind) {
    if (view === "global-graph") {
      openViewInMain(view);
      if (isMobile) {
        leftDrawerOpen = false;
        rightDrawerOpen = false;
      }
      return;
    }
    const sidebar = ensureSidebarPane();
    const existing = sidebar.tabs.find(
      (tab) => tab.kind === "view" && tab.view === view
    );
    if (existing) layout.setActive(sidebar.id, existing.id);
    else layout.addTab(sidebar.id, makeViewTab(view));
    if (isMobile) {
      rightDrawerOpen = true;
    }
  }

  function splitActive(side: "left" | "right" | "top" | "bottom") {
    const pane = layout.pane(layout.focusedPaneId);
    const tab = pane?.tabs.find((entry) => entry.id === pane.activeTabId);
    if (!pane || !tab) return;
    if (pane.tabs.length === 1) {
      const clone: DockTab | null =
        tab.kind === "note" && tab.relPath
          ? makeNoteTab(tab.relPath)
          : tab.kind === "view" && tab.view
            ? { ...tab, id: makeId("view") }
            : null;
      if (clone) {
        layout.splitPane(pane.id, side, clone);
        return;
      }
    }
    layout.moveTabToSide(tab.id, pane.id, side);
  }

  function runPaletteAction(value: string) {
    if (value.startsWith("note:")) {
      void openFile(value.slice(5));
      return;
    }
    if (value.startsWith("plugin-view:")) {
      const rest = value.slice("plugin-view:".length);
      const sep = rest.indexOf(":");
      if (sep > 0) {
        openPluginView(rest.slice(0, sep), rest.slice(sep + 1));
      }
      return;
    }
    if (value.startsWith("plugin:")) {
      const rest = value.slice("plugin:".length);
      const sep = rest.indexOf(":");
      if (sep > 0) {
        void runPluginCommand(rest.slice(0, sep), rest.slice(sep + 1));
      }
      return;
    }
    if (value.startsWith("preset:")) {
      const preset = layoutPresets.find(
        (entry) => entry.name === value.slice("preset:".length)
      );
      if (preset) void applyLayoutPreset(preset);
      return;
    }
    switch (value) {
      case "action:new-note":
        startCreateEntry("note");
        break;
      case "action:new-typst":
        startCreateEntry("typst");
        break;
      case "action:typst-init":
        typstInitError = "";
        typstInitBusy = false;
        typstInitOpen = true;
        break;
      case "action:new-database":
        void createDatabase();
        break;
      case "action:daily-note":
        void openDailyNote();
        break;
      case "action:settings":
        settingsOpen = true;
        break;
      case "action:hotkeys":
        requestedSettingsSection = "hotkeys";
        requestedPluginSettingsId = null;
        settingsOpen = true;
        break;
      case "action:toggle-theme":
        toggleColorScheme();
        break;
      case "action:toggle-fullscreen":
        void toggleFullscreen();
        break;
      case "action:toggle-devtools":
        void invoke("toggle_devtools").catch((err) => {
          statusMsg = `Failed to toggle developer tools: ${String(err)}`;
        });
        break;
      case "action:graph":
        openView("graph");
        break;
      case "action:global-graph":
        openView("global-graph");
        break;
      case "action:links":
        openView("links");
        break;
      case "action:tags":
        openView("tags");
        break;
      case "action:properties":
        openView("all-properties");
        break;
      case "action:save-layout-preset":
        presetName = "";
        presetDialogOpen = true;
        break;
      case "action:reset-layout":
        resetLayout();
        break;
    }
  }

  async function openDailyNote() {
    if (!vaultPath) return;
    const lease = await pluginManager.acquire("daily-notes");
    if (!lease) {
      statusMsg = "Daily notes plugin is disabled.";
      return;
    }
    try {
      await lease.module.onCommand?.("open-today", lease.ctx);
      await refreshTree();
    } finally {
      lease.release();
    }
  }

  function nextAvailableNotebookPath(): string {
    const existing = new Set(entries.map((e) => e.relPath.toLowerCase()));
    const base = "New Notebook";
    if (!existing.has(`${base.toLowerCase()}.md`)) {
      return `${base}.md`;
    }
    let idx = 0;
    while (existing.has(`${base.toLowerCase()} (${idx}).md`)) {
      idx += 1;
    }
    return `${base} (${idx}).md`;
  }

  async function runPluginExplorerMenu(
    pluginId: string,
    menuId: string,
    targetDir: string,
    entry?: VaultEntry
  ) {
    const lease = await pluginManager.acquire(pluginId);
    if (!lease) return;
    try {
      if (lease.module.onExplorerMenu) {
        await lease.module.onExplorerMenu(
          menuId,
          {
            vaultPath,
            entry,
            targetDir,
            openFile: (rel) => void openFile(rel, layout.focusedPaneId),
            refreshTree,
          },
          lease.ctx
        );
        return;
      }
      // Fallback for plugins that declare `explorerMenus` (`section: "new"`) and
      // `fileHandlers` (`createExtension`) + `createEmptyContent` (e.g. Excalidraw, Typst).
      const manifest = pluginManager.getManifest(pluginId);
      const menu = manifest?.explorerMenus?.find((m) => m.id === menuId);
      const handler = manifest?.fileHandlers?.find((h) => Boolean(h.createExtension));
      if (menu?.section === "new" && handler?.createExtension && vaultPath) {
        const ext = handler.createExtension.replace(/^\.+/, "");
        const baseName = handler.createDefaultName?.trim() || "Untitled";
        const prefix = targetDir ? `${targetDir}/` : "";
        const existing = new Set(entries.map((e) => e.relPath.toLowerCase()));
        let idx = 0;
        let rel = `${prefix}${baseName}.${ext}`;
        while (existing.has(rel.toLowerCase()) && idx < 500) {
          idx += 1;
          rel = `${prefix}${baseName} (${idx}).${ext}`;
        }
        const initial = lease.module.createEmptyContent?.(ext) ?? "";
        await writeVaultFile(vaultPath, rel, initial);
        if (targetDir) {
          expandedDirs = { ...expandedDirs, [targetDir]: true };
        }
        await refreshTree();
        await openFile(rel, layout.focusedPaneId);
        leftDrawerOpen = false;
      }
    } catch (e) {
      statusMsg = `Plugin action failed: ${String(e)}`;
    } finally {
      lease.release();
    }
  }

  async function createDatabase(parentDir = "") {
    if (!vaultPath) return;
    const prefix = parentDir ? `${parentDir}/` : "";
    const existing = new Set(entries.map((e) => e.relPath.toLowerCase()));
    let idx = 0;
    while (idx < 100) {
      const rel =
        idx === 0
          ? `${prefix}Untitled database.rdb`
          : `${prefix}Untitled database (${idx}).rdb`;
      if (existing.has(rel.toLowerCase())) {
        idx += 1;
        continue;
      }
      try {
        await dbCreate(dbAbsolutePath(vaultPath, rel));
        if (parentDir) {
          expandedDirs = { ...expandedDirs, [parentDir]: true };
        }
        await refreshTree();
        await openFile(rel, layout.focusedPaneId);
        leftDrawerOpen = false;
        return;
      } catch (e) {
        const msg = String(e).toLowerCase();
        if (msg.includes("already exists")) {
          idx += 1;
          continue;
        }
        statusMsg = `Create database failed: ${String(e)}`;
        return;
      }
    }
    statusMsg = "Create database failed: too many untitled databases";
  }

  async function createNote(paneId: string) {
    paneId = mainTargetPaneId(paneId);
    layout.setFocused(paneId);
    const rel = nextAvailableNotebookPath();
    try {
      await createVaultEntry(vaultPath, rel, false);
      await refreshTree();
      await openFile(rel, paneId);
    } catch (e) {
      statusMsg = `Create failed: ${String(e)}`;
    }
  }

  const dockContext: DockContext = {
    layout,
    index,
    get vaultPath() {
      return vaultPath;
    },
    get entries() {
      return entries;
    },
    get documents() {
      return tabs;
    },
    get viewMode() {
      return getPaneViewMode(layout.focusedPaneId);
    },
    getViewMode: (paneId) => getPaneViewMode(paneId),
    setViewMode: (mode, paneId) => {
      setPaneViewMode(mode, paneId);
    },
    get colorScheme() {
      return colorScheme;
    },
    get settings() {
      return settings;
    },
    get isMobile() {
      return isMobile;
    },
    get deviceName() {
      return config.sync.deviceName || "Device";
    },
    get canGoBack() {
      return navIndex > 0;
    },
    get canGoForward() {
      return navIndex < navHistory.length - 1;
    },
    goBack,
    goForward,
    get activeNotePath() {
      return activeNotePath;
    },
    get sidebarPaneId() {
      return sidebarPane?.id ?? null;
    },
    get headingTarget() {
      return headingTarget;
    },
    activateTab,
    openNote: openFile,
    openWikilink: handleOpenWikilink,
    updateContent,
    setTabPendingEdit,
    registerEditorFlush,
    saveTab: (relPath) => {
      void persistTab(relPath);
    },
    createNote,
    createDatabase,
    openCommandPalette: () => (paletteOpen = true),
    closeTab,
    showTabMenu,
    renameFile: requestRenameFile,
    renameNoteTitle,
    deleteFile: requestDeleteFile,
  };

  setDockContext(dockContext);

  let headingTarget = $state<{ relPath: string; heading: string; nonce: number } | null>(
    null
  );
  let headingNonce = 0;

  async function handleOpenWikilink(target: string, paneId: string) {
    const hashIdx = target.indexOf("#");
    const notePart = (hashIdx >= 0 ? target.slice(0, hashIdx) : target).trim();
    const headingPart = hashIdx >= 0 ? target.slice(hashIdx + 1).trim() : "";

    let targetRelPath = activeNotePath ?? "";
    if (notePart) {
      const normalized = notePart.endsWith(".md") ? notePart : `${notePart}.md`;
      const found = entries.find(
        (entry) =>
          !entry.isDir &&
          (entry.relPath.toLowerCase() === normalized.toLowerCase() ||
            entry.name.toLowerCase() === normalized.toLowerCase())
      );
      if (found) {
        await openFile(found.relPath, paneId);
        targetRelPath = found.relPath;
      } else {
        await createVaultEntry(vaultPath, normalized, false);
        await refreshTree();
        await openFile(normalized, paneId);
        targetRelPath = normalized;
      }
    }

    if (headingPart && targetRelPath) {
      headingTarget = {
        relPath: targetRelPath,
        heading: headingPart,
        nonce: ++headingNonce,
      };
      // Record the section jump as a history entry so back/forward
      // (appbar and Android system back) retrace it like browser history.
      pushNavEntry({ path: targetRelPath, heading: headingPart });
    }
  }

  function sanitizeLayout(
    node: unknown,
    validPaths: Set<string>,
    usedIds: Set<string> = new Set()
  ): LayoutNode | null {
    if (!node || typeof node !== "object") return null;
    const raw = node as Record<string, unknown>;
    if (raw.type === "pane") {
      const seen = new Set<string>();
      const nextTabs: DockTab[] = [];
      for (const item of Array.isArray(raw.tabs) ? raw.tabs : []) {
        if (!item || typeof item !== "object") continue;
        const tab = item as Record<string, unknown>;
        if (typeof tab.id !== "string") continue;
        if (
          tab.kind === "note" &&
          typeof tab.relPath === "string" &&
          validPaths.has(tab.relPath) &&
          !seen.has(tab.relPath)
        ) {
          seen.add(tab.relPath);
          const id = usedIds.has(tab.id) ? makeId("note") : tab.id;
          usedIds.add(id);
          nextTabs.push({ id, kind: "note", relPath: tab.relPath });
        } else if (
          tab.kind === "view" &&
          typeof tab.view === "string" &&
          DOCK_VIEWS.includes(tab.view as (typeof DOCK_VIEWS)[number]) &&
          !nextTabs.some((entry) => entry.kind === "view" && entry.view === tab.view)
        ) {
          const id = usedIds.has(tab.id) ? makeId("view") : tab.id;
          usedIds.add(id);
          nextTabs.push({
            id,
            kind: "view",
            view: tab.view as DockTab["view"],
          });
        }
      }
      return {
        type: "pane",
        id: typeof raw.id === "string" ? raw.id : makeId("pane"),
        tabs: nextTabs,
        activeTabId: nextTabs.some((tab) => tab.id === raw.activeTabId)
          ? (raw.activeTabId as string)
          : (nextTabs[0]?.id ?? null),
        ...(raw.sidebar === true ? { sidebar: true } : {}),
      };
    }
    if (raw.type === "split") {
      const children = (Array.isArray(raw.children) ? raw.children : [])
        .map((child) => sanitizeLayout(child, validPaths, usedIds))
        .filter((child): child is LayoutNode => child !== null);
      if (children.length === 0) return null;
      if (children.length === 1) return children[0];
      const sizes =
        Array.isArray(raw.sizes) && raw.sizes.length === children.length
          ? raw.sizes.map((size) => Number(size) || 0)
          : children.map(() => 100 / children.length);
      const total = sizes.reduce((sum, size) => sum + size, 0);
      if (total <= 0) {
        sizes.fill(100 / children.length);
      } else if (Math.abs(total - 100) > 0.01) {
        for (let i = 0; i < sizes.length; i++) sizes[i] = (sizes[i] / total) * 100;
      }
      return {
        type: "split",
        id: typeof raw.id === "string" ? raw.id : makeId("split"),
        orientation: raw.orientation === "vertical" ? "vertical" : "horizontal",
        sizes,
        children,
      };
    }
    return null;
  }

  async function restoreLayout() {
    const validPaths = new Set(
      entries.filter((entry) => !entry.isDir).map((entry) => entry.relPath)
    );
    let restored: LayoutNode | null = null;
    let focusedId = "";

    try {
      const raw = localStorage.getItem(`rn:panels:${vaultPath}`);
      if (raw) {
        const parsed = JSON.parse(raw) as Partial<SerializedLayout>;
        restored = sanitizeLayout(parsed.root, validPaths);
        if (restored && typeof parsed.focusedPaneId === "string") {
          focusedId = parsed.focusedPaneId;
        }
      }
    } catch {
      restored = null;
    }

    if (!restored) {
      try {
        const raw = localStorage.getItem(`rn:workspace-state:${vaultPath}`);
        if (raw) {
          const parsed = JSON.parse(raw) as {
            openTabs?: string[];
            activePath?: string | null;
          };
          const openPaths = (parsed.openTabs ?? []).filter((rel) =>
            validPaths.has(rel)
          );
          const mainTabs = openPaths.map((rel) => makeNoteTab(rel));
          const main = makePane(
            mainTabs,
            mainTabs.find((tab) => tab.relPath === parsed.activePath)?.id ??
              mainTabs[0]?.id
          );
          const sidebar = defaultSidebarPane();
          restored = {
            type: "split",
            id: makeId("split"),
            orientation: "horizontal",
            sizes: [75, 25],
            children: [main, sidebar],
          };
          focusedId = main.id;
        }
      } catch {
        restored = null;
      }
    }

    if (!restored) {
      const welcome = entries.find((entry) => !entry.isDir && entry.name === "Welcome.md");
      const firstMd = welcome ?? entries.find((entry) => !entry.isDir && entry.ext === "md");
      const mainTabs = firstMd ? [makeNoteTab(firstMd.relPath)] : [];
      const main = makePane(mainTabs, mainTabs[0]?.id);
      const sidebar = defaultSidebarPane();
      restored = {
        type: "split",
        id: makeId("split"),
        orientation: "horizontal",
        sizes: [75, 25],
        children: [main, sidebar],
      };
      focusedId = main.id;
    }

    if (!restored) return;
    try {
      const uiRaw = localStorage.getItem(`rn:ui:${vaultPath}`);
      if (uiRaw) {
        const ui = JSON.parse(uiRaw) as {
          sidebarOpen?: boolean;
          viewMode?: EditorViewMode;
          paneViewModes?: Record<string, EditorViewMode>;
          expandedDirs?: Record<string, boolean>;
          stashedSidebar?: LayoutNode | null;
        };
        if (typeof ui.sidebarOpen === "boolean") sidebarOpen = ui.sidebarOpen;
        if (ui.viewMode === "edit" || ui.viewMode === "preview") viewMode = ui.viewMode;
        if (ui.paneViewModes && typeof ui.paneViewModes === "object") {
          const nextModes: Record<string, EditorViewMode> = {};
          for (const [k, v] of Object.entries(ui.paneViewModes)) {
            if (v === "edit" || v === "preview") nextModes[k] = v;
          }
          paneViewModes = nextModes;
        }
        if (ui.expandedDirs && typeof ui.expandedDirs === "object" && !Array.isArray(ui.expandedDirs)) {
          expandedDirs = ui.expandedDirs;
        }
        if (ui.stashedSidebar) {
          stashedSidebar = sanitizeLayout(ui.stashedSidebar, validPaths);
        }
      }
    } catch {
      // ignore corrupted browser UI cache
    }
    await applyRestoredLayout(restored, focusedId);
  }

  /** Load the notes referenced by a layout, then swap it into the dock. */
  async function applyRestoredLayout(restored: LayoutNode, focusedId: string) {
    const rels = new Set<string>();
    const collect = (node: LayoutNode) => {
      if (node.type === "pane") {
        for (const tab of node.tabs) {
          if (tab.kind === "note" && tab.relPath) rels.add(tab.relPath);
        }
      } else {
        for (const child of node.children) collect(child);
      }
    };
    collect(restored);

    const loaded: OpenTab[] = [];
    await Promise.all(
      [...rels].map(async (relPath) => {
        if (tabs.some((tab) => tab.relPath === relPath)) return;
        try {
          const ext = relPath.split(".").pop()?.toLowerCase() ?? "";
          const content =
            ext === "rdb" || ext === "pdf" ? "" : await readVaultFile(vaultPath, relPath);
          loaded.push({
            relPath,
            name: relPath.split("/").pop() ?? relPath,
            content,
            savedContent: content,
            dirty: false,
          });
        } catch {
          // missing file: the tab sanitizer will keep it, but it renders empty
        }
      })
    );
    if (loaded.length > 0) tabs = [...tabs, ...loaded];

    layout.root = restored;
    const panes = layout.panes();
    layout.focusedPaneId = panes.some((pane) => pane.id === focusedId)
      ? focusedId
      : (panes[0]?.id ?? "");
    pruneGlobalGraphFromSidebar();
    syncActiveNote();
  }

  /** The global graph now opens centrally; drop old sidebar copies. */
  function pruneGlobalGraphFromSidebar() {
    for (let guard = 0; guard < 10; guard += 1) {
      const sidebar = sidebarPane;
      if (!sidebar) return;
      const tab = sidebar.tabs.find(
        (entry) => entry.kind === "view" && entry.view === "global-graph"
      );
      if (!tab) return;
      layout.removeTab(tab.id);
    }
  }

  async function persistLayoutPresets(next: LayoutPreset[]) {
    await handleUpdateSettings({ ...settings, layoutPresets: next });
  }

  async function saveLayoutPreset(name: string) {
    const trimmed = name.trim();
    if (!trimmed) return;
    const preset: LayoutPreset = {
      name: trimmed,
      layout: JSON.stringify(layout.serialize()),
      savedAt: Date.now(),
    };
    await persistLayoutPresets([
      ...layoutPresets.filter((entry) => entry.name !== trimmed),
      preset,
    ]);
    statusMsg = `Saved layout preset "${trimmed}"`;
  }

  async function applyLayoutPreset(preset: LayoutPreset) {
    let parsed: Partial<SerializedLayout> | null = null;
    try {
      parsed = JSON.parse(preset.layout) as Partial<SerializedLayout>;
    } catch {
      parsed = null;
    }
    const validPaths = new Set(
      entries.filter((entry) => !entry.isDir).map((entry) => entry.relPath)
    );
    const restored = sanitizeLayout(parsed?.root, validPaths);
    if (!restored) {
      statusMsg = `Preset "${preset.name}" could not be restored`;
      return;
    }
    await applyRestoredLayout(
      restored,
      typeof parsed?.focusedPaneId === "string" ? parsed.focusedPaneId : ""
    );
    statusMsg = `Applied layout preset "${preset.name}"`;
  }

  async function deleteLayoutPreset(name: string) {
    await persistLayoutPresets(
      layoutPresets.filter((entry) => entry.name !== name)
    );
    statusMsg = `Deleted layout preset "${name}"`;
  }

  function resetLayout() {
    if (vaultPath) {
      localStorage.removeItem(`rn:panels:${vaultPath}`);
      localStorage.removeItem(`rn:workspace-state:${vaultPath}`);
    }
    const main = makePane([], undefined);
    const sidebar = defaultSidebarPane();
    layout.root = {
      type: "split",
      id: makeId("split"),
      orientation: "horizontal",
      sizes: [75, 25],
      children: [main, sidebar],
    };
    layout.focusedPaneId = main.id;
    syncActiveNote();
    statusMsg = "Layout reset to default";
  }

  let newItemStartedAt = 0;

  function startCreateEntry(mode: "note" | "typst" | "folder", parentDir = "") {
    if (leftExplorerMode === "tags") {
      leftExplorerMode = "files";
    }
    if (isMobile) {
      leftDrawerOpen = true;
    } else {
      sidebarOpen = true;
    }
    if (parentDir) {
      expandedDirs = { ...expandedDirs, [parentDir]: true };
    }
    newItemStartedAt = Date.now();
    newItemMode = mode;
    newItemParent = parentDir;
    newItemName = "";
    fileCtxMenu = null;
    emptyExplorerCtxMenu = null;
  }

  function cancelCreateEntry() {
    newItemMode = null;
    newItemParent = "";
    newItemName = "";
  }

  async function handleCreateEntry() {
    if (!newItemMode || !newItemName.trim()) return;
    let rel = newItemName.trim().replace(/^\/+/, "");
    if (newItemParent) {
      rel = `${newItemParent}/${rel}`;
      expandedDirs = { ...expandedDirs, [newItemParent]: true };
    }
    if (newItemMode === "note" && !rel.includes(".")) {
      rel += ".md";
    } else if (newItemMode === "typst" && !rel.includes(".")) {
      rel += ".typ";
    }
    await createVaultEntry(vaultPath, rel, newItemMode === "folder");
    const createdIsDir = newItemMode === "folder";
    newItemMode = null;
    newItemParent = "";
    newItemName = "";
    await refreshTree();
    if (!createdIsDir) {
      await openFile(rel, layout.focusedPaneId);
    } else {
      expandedDirs = { ...expandedDirs, [rel]: true };
    }
  }

  function parentDirOf(relPath: string): string {
    const idx = relPath.lastIndexOf("/");
    return idx >= 0 ? relPath.slice(0, idx) : "";
  }

  function topLevelPaths(paths: string[]): string[] {
    const sorted = [...new Set(paths)].sort((a, b) => a.length - b.length);
    const out: string[] = [];
    for (const p of sorted) {
      if (!out.some((anc) => p.startsWith(`${anc}/`))) {
        out.push(p);
      }
    }
    return out;
  }

  function remapPath(path: string, moved: MovedEntry[]): string {
    for (const m of moved) {
      if (path === m.oldRel) return m.newRel;
      if (path.startsWith(`${m.oldRel}/`)) {
        return `${m.newRel}${path.slice(m.oldRel.length)}`;
      }
    }
    return path;
  }

  function applyPathRemapping(moved: MovedEntry[]) {
    if (moved.length === 0) return;
    // Carry pending save timers over to the new path so a rename never writes
    // the old path back to disk.
    const dirtyMoved: string[] = [];
    for (const tab of tabs) {
      const nextRel = remapPath(tab.relPath, moved);
      if (nextRel === tab.relPath) continue;
      const wasPending = tabSave.isPending(tab.relPath);
      if (wasPending) tabSave.clearPending(tab.relPath);
      tabSave.cancelTimer(tab.relPath);
      if (tab.dirty || wasPending) dirtyMoved.push(nextRel);
    }
    tabs = tabs.map((tab) => {
      const nextRel = remapPath(tab.relPath, moved);
      if (nextRel === tab.relPath) return tab;
      return {
        ...tab,
        relPath: nextRel,
        name: nextRel.split("/").pop() ?? nextRel,
      };
    });
    for (const rel of dirtyMoved) {
      setTabPendingEdit(rel, true);
    }
    layout.remapPaths((relPath) => remapPath(relPath, moved));
    if (activeNotePath) {
      activeNotePath = remapPath(activeNotePath, moved);
    }
    const nextExpanded: Record<string, boolean> = {};
    for (const [key, value] of Object.entries(expandedDirs)) {
      nextExpanded[remapPath(key, moved)] = value;
    }
    expandedDirs = nextExpanded;
    selectedPaths = selectedPaths.map((path) => remapPath(path, moved));
  }

  function handleTreeItemClick(e: MouseEvent, entry: VaultEntry) {
    e.stopPropagation();
    if (longPressHandled) {
      longPressHandled = false;
      return;
    }
    if (renamingEntry?.relPath === entry.relPath) return;
    fileCtxMenu = null;

    if (e.ctrlKey || e.metaKey || multiSelectMode) {
      if (selectedPaths.includes(entry.relPath)) {
        selectedPaths = selectedPaths.filter((p) => p !== entry.relPath);
        if (selectedPaths.length === 0) {
          multiSelectMode = false;
        }
      } else {
        selectedPaths = [...selectedPaths, entry.relPath];
      }
      selectionAnchor = entry.relPath;
      return;
    }

    if (e.shiftKey) {
      const anchor = selectionAnchor ?? activeNotePath ?? visibleEntries[0]?.relPath;
      const idxA = visibleEntries.findIndex((item) => item.relPath === anchor);
      const idxB = visibleEntries.findIndex((item) => item.relPath === entry.relPath);
      if (idxA >= 0 && idxB >= 0) {
        const start = Math.min(idxA, idxB);
        const end = Math.max(idxA, idxB);
        selectedPaths = visibleEntries.slice(start, end + 1).map((item) => item.relPath);
        return;
      }
    }

    selectedPaths = [entry.relPath];
    selectionAnchor = entry.relPath;
    if (entry.isDir) {
      toggleDir(entry.relPath);
    } else {
      openFile(entry.relPath);
    }
  }

  function canDropInto(sources: string[], targetDir: string): boolean {
    if (sources.length === 0) return false;
    for (const src of sources) {
      if (targetDir === src || targetDir.startsWith(`${src}/`)) {
        return false;
      }
    }
    return sources.some((src) => parentDirOf(src) !== targetDir);
  }

  async function moveSelectedEntries(sources: string[], destDir: string) {
    if (!vaultPath || !canDropInto(sources, destDir)) return;
    for (const tab of tabs) {
      if (tab.dirty || tabSave.isPending(tab.relPath)) await persistTab(tab.relPath);
    }
    try {
      const moved = await moveVaultEntries(vaultPath, sources, destDir);
      if (moved.length > 0) {
        applyPathRemapping(moved);
        if (destDir) {
          expandedDirs = { ...expandedDirs, [destDir]: true };
        }
        await refreshTree();
        selectedPaths = moved.map((m) => m.newRel);
        statusMsg =
          moved.length === 1
            ? `Moved to ${moved[0].newRel}`
            : `Moved ${moved.length} items`;
      }
    } catch (err) {
      statusMsg = `Move failed: ${String(err)}`;
    }
  }

  function handleTreeDragStart(e: DragEvent, entry: VaultEntry) {
    if (renamingEntry?.relPath === entry.relPath) {
      e.preventDefault();
      return;
    }
    const sources = selectedPaths.includes(entry.relPath)
      ? topLevelPaths(selectedPaths)
      : [entry.relPath];
    if (!selectedPaths.includes(entry.relPath)) {
      selectedPaths = [entry.relPath];
      selectionAnchor = entry.relPath;
    }
    draggedPaths = sources;
    // Single-file drags can be dropped onto editor panes to open/split.
    explorerDrag.current =
      sources.length === 1 && !entry.isDir ? { relPath: entry.relPath } : null;
    if (e.dataTransfer) {
      e.dataTransfer.effectAllowed = "move";
      e.dataTransfer.setData("text/plain", sources.join("\n"));
    }
  }

  function handleTreeDragOver(e: DragEvent, targetDir: string) {
    // External file drags are handled via Tauri's native drag-drop events
    // (below); still claim the gesture so the webview never navigates.
    if (e.dataTransfer?.types.includes("Files")) {
      e.preventDefault();
      e.stopPropagation();
      dropTarget = targetDir;
      return;
    }
    if (!canDropInto(draggedPaths, targetDir)) return;
    e.preventDefault();
    e.stopPropagation();
    dropTarget = targetDir;
    if (e.dataTransfer) {
      e.dataTransfer.dropEffect = "move";
    }
  }

  async function handleTreeDrop(e: DragEvent, targetDir: string) {
    if (e.dataTransfer?.types.includes("Files")) {
      // Native handler (onDragDropEvent) performs the copy; just stop the
      // webview's default drop navigation.
      e.preventDefault();
      e.stopPropagation();
      draggedPaths = [];
      dropTarget = null;
      return;
    }
    const sources = [...draggedPaths];
    draggedPaths = [];
    dropTarget = null;
    if (!canDropInto(sources, targetDir)) return;
    e.preventDefault();
    e.stopPropagation();
    await moveSelectedEntries(sources, targetDir);
  }

  function handleTreeDragEnd() {
    draggedPaths = [];
    dropTarget = null;
    clearExplorerDrag();
  }

  // External files dropped onto the window (native Tauri drag-drop; the
  // webview's HTML5 File objects carry no filesystem path). With
  // dragDropEnabled:false this used to fall through to the webview's
  // default drop navigation and blow away the app page.
  let dragDropScaleFactor = 1;

  function dropDirAtPosition(position: { x: number; y: number }): string | null {
    const x = position.x / dragDropScaleFactor;
    const y = position.y / dragDropScaleFactor;
    for (const el of document.elementsFromPoint(x, y)) {
      const host = el.closest<HTMLElement>("[data-rn-drop-dir]");
      if (host) return host.getAttribute("data-rn-drop-dir") ?? "";
    }
    return null;
  }

  async function finishImport(copied: string[], destDir: string) {
    if (copied.length === 0) return;
    if (destDir) expandedDirs = { ...expandedDirs, [destDir]: true };
    await refreshTree();
    selectedPaths = copied;
    statusMsg =
      copied.length === 1 ? `Imported ${copied[0]}` : `Imported ${copied.length} items`;
  }

  async function importFiles(destDir = "") {
    if (!vaultPath) return;
    importDestDir = destDir;
    fileCtxMenu = null;
    emptyExplorerCtxMenu = null;
    // Mobile pickers return File objects (no paths): go through the hidden
    // file input and write bytes. Desktop uses the native dialog + copy.
    if (isMobile) {
      importFileInput?.click();
      return;
    }
    try {
      const paths = await pickImportPaths();
      if (paths.length === 0) return;
      const copied = await copyExternalFilesToVault(vaultPath, paths, destDir);
      await finishImport(copied, destDir);
    } catch (err) {
      statusMsg = `Import failed: ${String(err)}`;
    }
  }

  async function handleImportInputChange(event: Event) {
    const input = event.currentTarget as HTMLInputElement;
    const files = [...(input.files ?? [])];
    input.value = "";
    if (!vaultPath || files.length === 0) return;
    const destDir = importDestDir;
    try {
      const copied: string[] = [];
      for (const file of files) {
        copied.push(
          await importFileBytes(vaultPath, destDir, file.name, await file.arrayBuffer())
        );
      }
      await finishImport(copied, destDir);
    } catch (err) {
      statusMsg = `Import failed: ${String(err)}`;
    }
  }

  async function handleExternalDragDrop(event: { payload: DragDropEvent }) {
    const payload = event.payload;
    if (payload.type === "leave") {
      dropTarget = null;
      return;
    }
    if (payload.type === "enter" && dragDropScaleFactor === 1) {
      try {
        dragDropScaleFactor = await getCurrentWindow().scaleFactor();
      } catch {
        // keep 1
      }
    }
    const dir = dropDirAtPosition(payload.position);
    if (payload.type === "drop") {
      dropTarget = null;
      // Only import when dropped onto the explorer; elsewhere (editor,
      // settings…) the drop is simply absorbed instead of navigating.
      if (dir === null || !vaultPath || payload.paths.length === 0) return;
      try {
        const copied = await copyExternalFilesToVault(vaultPath, payload.paths, dir);
        await finishImport(copied, dir);
      } catch (err) {
        statusMsg = `Import failed: ${String(err)}`;
      }
      return;
    }
    // enter/over: highlight the hovered explorer folder (if any).
    dropTarget = dir;
  }

  onMount(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;
    void (async () => {
      try {
        dragDropScaleFactor = await getCurrentWindow().scaleFactor();
      } catch {
        // keep 1
      }
      try {
        const fn = await getCurrentWebview().onDragDropEvent((event) => {
          void handleExternalDragDrop(event);
        });
        if (disposed) fn();
        else unlisten = fn;
      } catch {
        // Native drag-drop unavailable (e.g. browser dev without Tauri).
      }
    })();
    return () => {
      disposed = true;
      unlisten?.();
    };
  });

  function requestDeleteEntries(targets: VaultEntry[]) {
    fileCtxMenu = null;
    if (targets.length === 0) return;
    deleteTargets = targets;
    if (!settings.confirmDelete) {
      confirmDeleteEntry();
      return;
    }
    deleteDialogOpen = true;
  }

  function requestDeleteEntry(entry: VaultEntry) {
    if (selectedPaths.length > 1 && selectedPaths.includes(entry.relPath)) {
      const top = topLevelPaths(selectedPaths);
      const matched = top
        .map((rel) => entries.find((e) => e.relPath === rel))
        .filter((e): e is VaultEntry => !!e);
      requestDeleteEntries(matched.length > 0 ? matched : [entry]);
      return;
    }
    requestDeleteEntries([entry]);
  }

  async function confirmDeleteEntry() {
    if (deleteTargets.length === 0) return;
    const targets = [...deleteTargets];
    deleteDialogOpen = false;
    deleteTargets = [];
    const rels = targets.map((t) => t.relPath);
    const isDeleted = (path: string) =>
      targets.some(
        (t) => path === t.relPath || (t.isDir && path.startsWith(`${t.relPath}/`))
      );
    tabSave.cancelTimersWhere(isDeleted);
    tabSave.clearPendingWhere(isDeleted);
    for (const [rel, timer] of indexTimers.entries()) {
      if (isDeleted(rel)) {
        clearTimeout(timer);
        indexTimers.delete(rel);
      }
    }
    try {
      await deleteVaultEntries(vaultPath, rels);
      for (const rel of rels) {
        void emitPluginEvent("file:deleted", { vaultPath, relPath: rel });
      }
      for (const tab of tabs) {
        if (isDeleted(tab.relPath)) index.forget(tab.relPath);
      }
      tabs = tabs.filter((tab) => !isDeleted(tab.relPath));
      for (const tabId of layout.tabIdsMatching(isDeleted)) {
        const isShellPane = layout.findPaneByTab(tabId)?.id === shellPaneId;
        layout.removeTab(tabId, isShellPane, shellPaneId ?? undefined);
      }
      syncActiveNote();
      selectedPaths = selectedPaths.filter((p) => !isDeleted(p));
      if (selectedPaths.length === 0) {
        multiSelectMode = false;
      }
      await refreshTree();
      statusMsg =
        targets.length === 1
          ? `Deleted ${targets[0].relPath}`
          : `Deleted ${targets.length} items`;
    } catch (err) {
      statusMsg = `Delete failed: ${String(err)}`;
    }
  }

  function splitFileName(name: string, isDir: boolean): { stem: string; extSuffix: string } {
    if (isDir) return { stem: name, extSuffix: "" };
    const dot = name.lastIndexOf(".");
    if (dot <= 0) return { stem: name, extSuffix: "" };
    return { stem: name.slice(0, dot), extSuffix: name.slice(dot) };
  }

  function formatExplorerName(entry: VaultEntry): string {
    if ((settings.showFileExtensions ?? true) || entry.isDir) return entry.name;
    return splitFileName(entry.name, false).stem;
  }

  function resolveRenamedFileName(oldName: string, isDir: boolean, rawInput: string): string {
    const trimmed = rawInput.trim();
    if (!trimmed || isDir || (settings.showFileExtensions ?? true)) return trimmed;
    const { extSuffix } = splitFileName(oldName, false);
    if (!extSuffix) return trimmed;
    if (trimmed.toLowerCase().endsWith(extSuffix.toLowerCase())) return trimmed;
    return `${trimmed}${extSuffix}`;
  }

  function startRename(entry: VaultEntry) {
    fileCtxMenu = null;
    // On mobile the inline input's programmatic focus won't summon the
    // soft keyboard in the WebView; use the rename dialog there instead
    // (same flow as the editor's three-dot Rename, which works).
    if (isMobile) {
      requestRenameFile(entry.relPath);
      return;
    }
    renamingEntry = entry;
    renameValue = formatExplorerName(entry);
  }

  async function confirmRename() {
    const entry = renamingEntry;
    const nextName = entry
      ? resolveRenamedFileName(entry.name, entry.isDir, renameValue)
      : "";
    renamingEntry = null;
    if (!entry || !nextName) return;
    const oldRel = entry.relPath;
    const parts = oldRel.split("/");
    parts[parts.length - 1] = nextName;
    const newRel = parts.join("/");
    if (newRel !== oldRel) {
      await renameVaultEntry(vaultPath, oldRel, newRel);
      void emitPluginEvent("file:renamed", { vaultPath, oldRel, newRel });
      applyPathRemapping([{ oldRel, newRel }]);
      await refreshTree();
      statusMsg = `Renamed to ${newRel}`;
      void handlePostRenameLinks(oldRel, newRel);
    }
  }

  interface FileMetadataInfo {
    name: string;
    relPath: string;
    absPath: string;
    isDir: boolean;
    sizeBytes: number;
    modifiedMs: number | null;
    createdMs: number | null;
    readonly: boolean;
    childCount: number | null;
    shareId: string | null;
    ownerNodeId: string | null;
    peerCount: number | null;
    lastSyncedHash: string | null;
  }
  let filePropsOpen = $state(false);
  let filePropsLoading = $state(false);
  let filePropsSyncing = $state(false);
  let filePropsSyncStatus = $state<string | null>(null);
  let filePropsData = $state<FileMetadataInfo | null>(null);
  let filePropsError = $state<string | null>(null);

  async function openFileProperties(entry: VaultEntry) {
    if (!vaultPath) return;
    filePropsOpen = true;
    filePropsLoading = true;
    filePropsSyncing = false;
    filePropsSyncStatus = null;
    filePropsError = null;
    filePropsData = null;
    try {
      filePropsData = await invoke<FileMetadataInfo>("get_file_metadata", {
        vaultPath,
        relPath: entry.relPath,
      });
    } catch (e) {
      filePropsError = String(e);
    } finally {
      filePropsLoading = false;
    }
  }

  async function syncFileFromProperties() {
    if (!vaultPath || !filePropsData?.shareId || filePropsSyncing) return;
    const shareId = filePropsData.shareId;
    const relPath = filePropsData.relPath;
    filePropsSyncing = true;
    filePropsSyncStatus = "Syncing…";
    try {
      const res = await syncCollabShare(vaultPath, shareId);
      const up = res?.pushedFiles?.length ?? 0;
      const down = res?.updatedFiles?.length ?? 0;
      const merged = res?.mergedFiles?.length ?? 0;
      const conflicts = res?.conflictFiles?.length ?? 0;
      const errors = res?.errors ?? [];
      if (errors.length > 0) {
        filePropsSyncStatus = `Error: ${errors[0]}`;
      } else if (conflicts > 0) {
        filePropsSyncStatus = `${conflicts} conflict${conflicts === 1 ? "" : "s"} found`;
      } else if (up + down + merged > 0) {
        filePropsSyncStatus = `Synced (up: ${up}, down: ${down}, merged: ${merged})`;
      } else {
        filePropsSyncStatus = "Up to date";
      }
      filePropsData = await invoke<FileMetadataInfo>("get_file_metadata", {
        vaultPath,
        relPath,
      });
    } catch (e) {
      filePropsSyncStatus = `Sync failed: ${String(e)}`;
    } finally {
      filePropsSyncing = false;
    }
  }

  function formatBytes(bytes: number): string {
    if (bytes < 1024) return `${bytes} B`;
    if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
    if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
    return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
  }

  function formatTimeMs(ms: number | null): string {
    if (!ms) return "—";
    return new Date(ms).toLocaleString();
  }

  let renameLinksPrompt = $state<{ oldRel: string; newRel: string } | null>(null);
  let renameLinksDontAsk = $state(false);
  let renameLinksOpen = $state(false);

  async function rewriteLinksAcrossVault(oldRel: string, newRel: string): Promise<number> {
    if (!vaultPath) return 0;
    const oldBase = (oldRel.split("/").pop() ?? oldRel).replace(/\.md$/i, "");
    const newBase = (newRel.split("/").pop() ?? newRel).replace(/\.md$/i, "");
    const oldNoExt = oldRel.replace(/\.md$/i, "");
    const newNoExt = newRel.replace(/\.md$/i, "");
    if (!oldBase || oldBase === newBase && oldNoExt === newNoExt) return 0;

    const esc = (s: string) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    const wikiRe = new RegExp(
      `(\\[\\[)(${esc(oldNoExt)}|${esc(oldRel)}|${esc(oldBase)})((?:#[^\\]|]*)?(?:\\|[^\\]]*)?)(\\]\\])`,
      "gi"
    );
    const mdRe = new RegExp(
      `(\\]\\()(<)?(${esc(oldRel)}|${esc(oldNoExt)})(>)?(\\))`,
      "gi"
    );

    const replaceText = (text: string) =>
      text
        .replace(wikiRe, (_m, open, target: string, suffix, close) => {
          const replacement =
            target.toLowerCase() === oldRel.toLowerCase()
              ? newRel
              : target.toLowerCase() === oldNoExt.toLowerCase()
                ? newNoExt
                : newBase;
          return `${open}${replacement}${suffix}${close}`;
        })
        .replace(mdRe, (_m, open, lt = "", target: string, gt = "", close) => {
          const replacement =
            target.toLowerCase() === oldRel.toLowerCase() ? newRel : newNoExt;
          return `${open}${lt}${replacement}${gt}${close}`;
        });

    let updatedCount = 0;
    const mdFiles = entries.filter((e) => !e.isDir && /\.md$/i.test(e.relPath));
    for (const file of mdFiles) {
      try {
        const openTab = tabs.find((t) => t.relPath === file.relPath);
        const content = openTab ? openTab.content : await readVaultFile(vaultPath, file.relPath);
        const next = replaceText(content);
        if (next !== content) {
          await writeVaultFile(vaultPath, file.relPath, next);
          if (openTab) {
            tabs = tabs.map((t) =>
              t.relPath === file.relPath ? { ...t, content: next, savedContent: next, dirty: false } : t
            );
          }
          index.setContent(file.relPath, next);
          updatedCount += 1;
        }
      } catch {
        // Ignore unreadable note during bulk link rewrite
      }
    }
    return updatedCount;
  }

  async function handlePostRenameLinks(oldRel: string, newRel: string) {
    if (!/\.md$/i.test(oldRel) || !/\.md$/i.test(newRel)) return;
    const pref = settings.updateLinksOnRename ?? "ask";
    if (pref === "never") return;
    if (pref === "always") {
      const count = await rewriteLinksAcrossVault(oldRel, newRel);
      if (count > 0) statusMsg = `Updated links in ${count} note${count === 1 ? "" : "s"}`;
      return;
    }
    renameLinksDontAsk = false;
    renameLinksPrompt = { oldRel, newRel };
    renameLinksOpen = true;
  }

  async function resolveRenameLinksPrompt(shouldUpdate: boolean) {
    const prompt = renameLinksPrompt;
    const dontAsk = renameLinksDontAsk;
    renameLinksOpen = false;
    renameLinksPrompt = null;
    if (dontAsk) {
      void handleUpdateSettings({
        ...settings,
        updateLinksOnRename: shouldUpdate ? "always" : "never",
      });
    }
    if (shouldUpdate && prompt) {
      const count = await rewriteLinksAcrossVault(prompt.oldRel, prompt.newRel);
      if (count > 0) statusMsg = `Updated links in ${count} note${count === 1 ? "" : "s"}`;
    }
  }

  function requestRenameFile(relPath: string) {
    renameFileTarget = relPath;
    const baseName = relPath.split("/").pop() ?? relPath;
    const entry = entries.find((e) => e.relPath === relPath);
    const isDir = entry?.isDir ?? false;
    renameFileValue =
      (settings.showFileExtensions ?? true) || isDir
        ? baseName
        : splitFileName(baseName, false).stem;
    renameFileOpen = true;
  }

  async function confirmRenameFile() {
    const oldRel = renameFileTarget;
    const oldName = oldRel ? (oldRel.split("/").pop() ?? oldRel) : "";
    const entry = oldRel ? entries.find((e) => e.relPath === oldRel) : undefined;
    const trimmed = oldRel
      ? resolveRenamedFileName(oldName, entry?.isDir ?? false, renameFileValue)
      : "";
    renameFileOpen = false;
    renameFileTarget = null;
    if (!oldRel || !trimmed) return;
    const parts = oldRel.split("/");
    parts[parts.length - 1] = trimmed;
    const newRel = parts.join("/");
    if (newRel === oldRel) return;
    await renameVaultEntry(vaultPath, oldRel, newRel);
    void emitPluginEvent("file:renamed", { vaultPath, oldRel, newRel });
    applyPathRemapping([{ oldRel, newRel }]);
    await refreshTree();
    statusMsg = `Renamed to ${newRel}`;
    void handlePostRenameLinks(oldRel, newRel);
  }

  async function renameNoteTitle(oldRel: string, nextTitle: string) {
    const cleaned = nextTitle.trim().replace(/[/\\]/g, "");
    if (!cleaned) return;
    const isMd = /\.md$/i.test(oldRel);
    const fileName =
      isMd && !/\.md$/i.test(cleaned) ? `${cleaned}.md` : cleaned;
    const parts = oldRel.split("/");
    parts[parts.length - 1] = fileName;
    const newRel = parts.join("/");
    if (newRel === oldRel) return;
    try {
      await renameVaultEntry(vaultPath, oldRel, newRel);
      void emitPluginEvent("file:renamed", { vaultPath, oldRel, newRel });
      applyPathRemapping([{ oldRel, newRel }]);
      await refreshTree();
      statusMsg = `Renamed to ${newRel}`;
      void handlePostRenameLinks(oldRel, newRel);
    } catch (e) {
      statusMsg = `Rename failed: ${String(e)}`;
    }
  }

  function requestDeleteFile(relPath: string) {
    const entry = entries.find((item) => item.relPath === relPath);
    if (entry) requestDeleteEntry(entry);
  }

  async function copyEntryPath(entry: VaultEntry) {
    fileCtxMenu = null;
    statusMsg = (await writeClipboardText(entry.relPath))
      ? `Copied path: ${entry.relPath}`
      : "Copy failed: clipboard unavailable";
  }

  let copiedExplorerPaths = $state<string[]>([]);

  function copyExplorerItems(paths: string[]) {
    copiedExplorerPaths = topLevelPaths(paths);
    fileCtxMenu = null;
    statusMsg =
      copiedExplorerPaths.length === 1
        ? `Copied ${copiedExplorerPaths[0]}`
        : `Copied ${copiedExplorerPaths.length} items`;
  }

  async function pasteExplorerItems(destDir = "") {
    fileCtxMenu = null;
    emptyExplorerCtxMenu = null;
    if (!vaultPath || copiedExplorerPaths.length === 0) return;
    const sources = copiedExplorerPaths.map((rel) => `${vaultPath}/${rel}`);
    try {
      const copied = await copyExternalFilesToVault(vaultPath, sources, destDir);
      await finishImport(copied, destDir);
    } catch (err) {
      statusMsg = `Paste failed: ${String(err)}`;
    }
  }

  async function persistWorkspaceBeforeLeave() {
    for (const tab of tabs) {
      if (tab.dirty || tabSave.isPending(tab.relPath)) await persistTab(tab.relPath);
    }
    saveLayoutToBrowser();
  }

  async function handleSwitchVault() {
    await persistWorkspaceBeforeLeave();
    const next = await closeVault();
    onConfigChange(next);
  }

  async function switchVault(nextPath: string) {
    vaultMenuOpen = false;
    if (nextPath === vaultPath) return;
    await persistWorkspaceBeforeLeave();
    try {
      const next = await openVault(nextPath);
      onConfigChange(next);
    } catch (error) {
      statusMsg = String(error);
    }
  }

  async function openVaultManager() {
    vaultManagerOpen = true;
    if (!defaultVaultParent) {
      try {
        defaultVaultParent = await getDefaultVaultParent();
      } catch {
        defaultVaultParent = "";
      }
    }
  }

  function requestForgetVault(vault: { name: string; path: string }) {
    const isInternal = Boolean(
      defaultVaultParent &&
        (vault.path.startsWith(`${defaultVaultParent}/`) ||
          vault.path.startsWith(`${defaultVaultParent}\\`))
    );
    vaultDeleteTarget = { name: vault.name, path: vault.path, isInternal };
    vaultDeleteConfirmOpen = true;
  }

  async function confirmForgetVault() {
    const target = vaultDeleteTarget;
    vaultDeleteConfirmOpen = false;
    vaultDeleteTarget = null;
    if (!target) return;
    try {
      const next = await forgetVault(target.path, target.isInternal);
      onConfigChange(next);
    } catch (error) {
      statusMsg = String(error);
    }
  }

  $effect(() => {
    hotkeyRegistry.setOverrides(settings.hotkeys);
  });

  function handleGlobalKeydown(event: KeyboardEvent) {
    hotkeyRegistry.dispatchGlobal(event);
  }
  function focusOnMount(node: HTMLInputElement) {
    const focus = () => {
      node.focus();
      node.select();
    };
    queueMicrotask(focus);
    // Re-focus once after any closing context menu / drawer restores focus.
    requestAnimationFrame(() => setTimeout(focus, 40));
  }
</script>

{#snippet explorerFileIcon(ext: string)}
  {@const spec = resolveFileIcon(ext)}
  {#if spec.kind === "svg"}
    <span class="rn-tree-svg-icon" aria-hidden="true">{@html spec.svg}</span>
  {:else}
    {@const IconComp = spec.component}
    <IconComp size={15} />
  {/if}
{/snippet}

{#snippet inlineNewEntryRow()}
  {#if newItemMode}
    {@const depth = newItemParent ? newItemParent.split("/").length : 0}
    <div
      class="rn-tree-item rn-tree-draft"
      data-rn-depth={depth}
      style={`--rn-depth: ${depth}; padding-left: ${0.45 + depth * 0.85}rem`}
    >
      <span class="rn-tree-icon">
        {#if newItemMode === "folder"}
          <Folder size={15} />
        {:else}
          <FileText size={15} />
        {/if}
      </span>
      <input
        type="text"
        class="rn-inline-rename"
        style="flex: 1; min-width: 0;"
        use:focusOnMount
        bind:value={newItemName}
        placeholder={newItemMode === "note" ? "note-name.md" : newItemMode === "typst" ? "document.typ" : "folder-name"}
        aria-label="New entry name"
        onkeydown={(e) => {
          if (e.key === "Enter") {
            e.preventDefault();
            void handleCreateEntry();
          } else if (e.key === "Escape") {
            e.preventDefault();
            cancelCreateEntry();
          }
        }}
        onblur={() => {
          if (Date.now() - newItemStartedAt < 250) return;
          cancelCreateEntry();
        }}
      />
    </div>
  {/if}
{/snippet}

{#snippet collabEmptyState()}
  <div class="rn-collab-empty" style="padding: 1rem 0.75rem; display: flex; flex-direction: column; gap: 0.5rem;">
    <div class="rn-note-path">No explicitly shared folders or files yet.</div>
    <div class="rn-row" style="flex-wrap: wrap; gap: 0.35rem;">
      <Button
        onclick={() => {
          leftExplorerMode = "files";
          startCreateEntry("folder");
        }}
      >
        <FolderPlus size={14} />
        <span>New Folder</span>
      </Button>
      <Button
        onclick={() => {
          leftExplorerMode = "files";
          startCreateEntry("note");
        }}
      >
        <NotePencil size={14} />
        <span>New Note</span>
      </Button>
      <Button
        onclick={() => openShareDialog({ scope: "folder", targetPath: "" })}
      >
        <ShareNetwork size={14} />
        <span>Share</span>
      </Button>
    </div>
  </div>
{/snippet}

<svelte:window
  onkeydown={handleGlobalKeydown}
  onclick={() => {
    if (!isMobile) notificationsOpen = false;
  }}
  onblur={() => {
    for (const tab of tabs) {
      if (tab.dirty || tabSave.isPending(tab.relPath)) void persistTab(tab.relPath);
    }
  }}
/>

{#snippet shellHeaderLead(paneId: string)}
  {#if paneId === shellPaneId && isMobile}
    <button
      type="button"
      class="rn-icon-btn"
      data-rn-active={leftDrawerOpen}
      aria-label="Toggle files panel"
      aria-pressed={leftDrawerOpen}
      title="Toggle files panel"
      onclick={() => (leftDrawerOpen = !leftDrawerOpen)}
    >
      <SidebarSimple size="1em" />
    </button>
    <button
      type="button"
      class="rn-icon-btn"
      aria-label="Command palette"
      title="Command palette (Ctrl P)"
      onclick={() => (paletteOpen = true)}
    >
      <MagnifyingGlass size="1em" />
    </button>
  {/if}
{/snippet}

{#snippet shellHeaderTrail(paneId: string)}
  {#if paneId === trailPaneId}
    <button
      bind:this={notifBellEl}
      type="button"
      class="rn-icon-btn rn-notif-bell-btn"
      data-rn-active={notificationsOpen}
      aria-label="Notifications"
      title="Notifications"
      onclick={(event) => {
        event.stopPropagation();
        if (!isMobile && notifBellEl) {
          const rect = notifBellEl.getBoundingClientRect();
          const width = 320;
          notifAnchor = {
            left: Math.max(8, Math.min(rect.right - width, window.innerWidth - width - 8)),
            top: Math.min(rect.bottom + 6, window.innerHeight - 260),
          };
        }
        notificationsOpen = !notificationsOpen;
      }}
    >
      <Bell size="1em" />
      {#if notificationCount > 0}
        <span class="rn-notif-badge">{notificationCount > 9 ? "9+" : notificationCount}</span>
      {/if}
    </button>
    <button
      type="button"
      class="rn-icon-btn"
      data-rn-active={isFullscreen}
      aria-label={isFullscreen ? "Exit fullscreen" : "Enter fullscreen"}
      aria-pressed={isFullscreen}
      title={isFullscreen ? "Exit fullscreen (F11)" : "Enter fullscreen (F11)"}
      onclick={() => void toggleFullscreen()}
    >
      {#if isFullscreen}
        <CornersIn size="1em" />
      {:else}
        <CornersOut size="1em" />
      {/if}
    </button>
    <button
      type="button"
      class="rn-icon-btn"
      data-rn-active={rightSidebarOpen}
      data-rn-drawer-toggle="right"
      aria-label="Toggle sidebar views"
      aria-pressed={rightSidebarOpen}
      title="Toggle sidebar views"
      onclick={toggleSidebarViews}
    >
      <SidebarSimple class="rn-icon-flip-x" size="1em" />
    </button>
  {/if}
{/snippet}

{#snippet sidebarFooter()}
  <div class="rn-sidebar-footer">
    <div class="rn-vault-menu-wrap">
      <Menu bind:open={vaultMenuOpen}>
        <MenuTrigger class="rn-vault-switch" title={vaultPath}>
          <span class="rn-vault-title">{vaultName}</span>
          <CaretDown size={11} />
        </MenuTrigger>
        <MenuContent class="rn-vault-menu">
          {#each config.recentVaults as vault (vault.path)}
            <div class="rn-row" style="align-items: center; gap: 0.15rem;">
              <MenuItem
                class="rn-vault-menu-item"
                style="flex: 1; min-width: 0;"
                data-rn-active={vault.path === vaultPath}
                onSelect={() => void switchVault(vault.path)}
              >
                <span class="rn-vault-menu-name">{vault.name}</span>
                <span class="rn-vault-menu-path">{vault.path}</span>
              </MenuItem>
              <button
                type="button"
                class="rn-icon-btn"
                title="Open folder in file manager"
                aria-label={`Open ${vault.name} folder`}
                onclick={(e) => {
                  e.stopPropagation();
                  vaultMenuOpen = false;
                  void invoke("open_folder", { path: vault.path }).catch((err) => {
                    statusMsg = `Failed to open folder: ${String(err)}`;
                  });
                }}
              >
                <FolderOpen size={14} />
              </button>
            </div>
          {/each}
          <MenuSeparator class="rn-ctx-sep" />
          <MenuItem class="rn-ctx-item" onSelect={() => void openVaultManager()}>
            <FolderOpen size={14} />
            <span>Manage vaults</span>
          </MenuItem>
        </MenuContent>
      </Menu>
    </div>
    <button
      type="button"
      class="rn-icon-btn"
      title="Settings"
      aria-label="Settings"
      onclick={() => {
        settingsSection = null;
        settingsOpen = true;
      }}
    >
      <Gear size="1em" />
    </button>
  </div>
{/snippet}

{#snippet ribbonIcons()}
  <div class="rn-ribbon-group">
    <button
      type="button"
      class="rn-icon-btn"
      title="Open today's daily note"
      aria-label="Open today's daily note"
      onclick={() => void openDailyNote()}
    >
      <CalendarBlank size="1em" />
    </button>
    <button
      type="button"
      class="rn-icon-btn"
      title="Search (Ctrl P)"
      aria-label="Search"
      onclick={() => (paletteOpen = true)}
    >
      <MagnifyingGlass size="1em" />
    </button>
    <button
      type="button"
      class="rn-icon-btn"
      title="Global graph"
      aria-label="Global graph"
      onclick={() => openView("global-graph")}
    >
      <CirclesThreePlus size="1em" />
    </button>
  </div>
  <div class="rn-ribbon-group" style="margin-top: auto;">
    <button
      type="button"
      class="rn-icon-btn"
      title="Settings"
      aria-label="Settings"
      onclick={() => {
        settingsSection = null;
        settingsOpen = true;
      }}
    >
      <Gear size="1em" />
    </button>
  </div>
{/snippet}

<div
  id="rn-workspace"
  data-rn-chrome-hidden={mobileChromeHidden}
  data-rn-mobile={isMobile ? "true" : "false"}
>
  {#if !isMobile}
    <div
      class="rn-shell-left"
      data-open={sidebarOpen}
      data-dragging={leftResizing}
      style={`--rn-left-w: ${leftSidebarWidth}px;`}
    >
      <div class="rn-sidebar-topbar">
        <button
          type="button"
          class="rn-icon-btn"
          aria-label="Toggle left sidebar"
          aria-pressed={sidebarOpen}
          title="Toggle left sidebar"
          onclick={() => (sidebarOpen = !sidebarOpen)}
        >
          <SidebarSimple size="1em" />
        </button>
        <div class="rn-sidebar-topbar-modes">
          <button
            type="button"
            class="rn-icon-btn"
            data-rn-active={leftExplorerMode === "files"}
            title="Files"
            aria-label="Files"
            onclick={() => (leftExplorerMode = "files")}
          >
            <Folder size="1em" />
          </button>
          <button
            type="button"
            class="rn-icon-btn"
            data-rn-active={leftExplorerMode === "collab"}
            title="Collab"
            aria-label="Collab"
            onclick={() => (leftExplorerMode = "collab")}
          >
            <UsersThree size="1em" />
          </button>
          <button
            type="button"
            class="rn-icon-btn"
            data-rn-active={leftExplorerMode === "tags"}
            title="Tags"
            aria-label="Tags"
            onclick={() => (leftExplorerMode = "tags")}
          >
            <Tag size="1em" />
          </button>
        </div>
      </div>
      <div class="rn-sidebar-split">
        <aside id="rn-ribbon" data-rn-region="ribbon" aria-label="Tools">
          {@render ribbonIcons()}
        </aside>
        <div class="rn-sidebar-content">
          <div class="rn-sidebar-header">
          <div class="rn-row">
            {#if leftExplorerMode === "files"}
              <button
                type="button"
                class="rn-icon-btn"
                title="New Note"
                aria-label="New Note"
                onclick={() => startCreateEntry("note")}
              >
                <NotePencil size="1em" />
              </button>
              <button
                type="button"
                class="rn-icon-btn"
                title="New Folder"
                aria-label="New Folder"
                onclick={() => startCreateEntry("folder")}
              >
                <FolderPlus size="1em" />
              </button>
              <button
                type="button"
                class="rn-icon-btn"
                title="Import files"
                aria-label="Import files"
                onclick={() => void importFiles()}
              >
                <UploadSimple size="1em" />
              </button>
              <button
                type="button"
                class="rn-icon-btn"
                title="Share / Collaborate"
                aria-label="Share / Collaborate"
                onclick={() => openShareDialog({ scope: "vault", targetPath: "" })}
              >
                <ShareNetwork size="1em" />
              </button>
            {:else if leftExplorerMode === "collab"}
              <span class="rn-sidebar-title">Collab</span>
              <button
                type="button"
                class="rn-icon-btn"
                title="Share / Collaborate"
                aria-label="Share / Collaborate"
                onclick={() => openShareDialog({ scope: "vault", targetPath: "" })}
              >
                <ShareNetwork size="1em" />
              </button>
            {:else if leftExplorerMode === "tags"}
              <span class="rn-sidebar-title">Tags</span>
              <button
                type="button"
                class="rn-icon-btn"
                title="Reindex tags"
                aria-label="Reindex tags"
                onclick={() => {
                  if (vaultPath) void vaultIndexRebuild(vaultPath).catch(() => {});
                }}
              >
                <ArrowsClockwise size="1em" />
              </button>
            {/if}
          </div>
        </div>

        {#if selectedPaths.length > 1 || multiSelectMode}
          {@const selectedTop = topLevelPaths(selectedPaths)}
          {@const canMoveToRoot = selectedTop.some((p) => p.includes("/"))}
          <div class="rn-selection-bar" data-rn-selection-count={selectedPaths.length}>
            <span>{selectedPaths.length} selected</span>
            <div class="rn-row">
              {#if canMoveToRoot}
                <button
                  type="button"
                  class="rn-sel-btn"
                  title="Move selected items to vault root"
                  onclick={() => moveSelectedEntries(selectedTop, "")}
                >
                  Move to root
                </button>
              {/if}
              <button
                type="button"
                class="rn-sel-btn rn-sel-danger"
                onclick={() => {
                  const targets = selectedTop
                    .map((rel) => entries.find((e) => e.relPath === rel))
                    .filter((e): e is VaultEntry => !!e);
                  requestDeleteEntries(targets);
                }}
              >
                Delete
              </button>
              <button
                type="button"
                class="rn-sel-btn"
                aria-label="Clear selection"
                onclick={() => {
                  multiSelectMode = false;
                  selectedPaths = [];
                }}
              >
                <X size={12} />
              </button>
            </div>
          </div>
        {/if}

        <div
          class="rn-file-tree"
          role="tree"
          tabindex="-1"
          aria-label="Vault files"
          aria-multiselectable="true"
          data-rn-drop-root={dropTarget === "" ? "true" : "false"}
          data-rn-drop-dir=""
          onclick={() => {
            multiSelectMode = false;
            selectedPaths = [];
          }}
          onkeydown={(e) => {
            if (e.key === "Escape") {
              multiSelectMode = false;
              selectedPaths = [];
            }
          }}
          ondragover={(e) => handleTreeDragOver(e, "")}
          ondragleave={(e) => {
            if (e.currentTarget === e.target && dropTarget === "") {
              dropTarget = null;
            }
          }}
          ondrop={(e) => handleTreeDrop(e, "")}
          oncontextmenu={(e) => {
            if (e.target !== e.currentTarget) return;
            e.preventDefault();
            fileCtxMenu = null;
            emptyExplorerCtxMenu = { x: e.clientX, y: e.clientY };
          }}
        >
          {#if leftExplorerMode === "tags"}
            <TagsPanel scope="vault" />
          {:else}
            {#if newItemMode && !newItemParent}
              {@render inlineNewEntryRow()}
            {/if}
            {#if leftExplorerMode === "collab" && visibleEntries.length === 0 && !newItemMode}
              {@render collabEmptyState()}
            {/if}
          {#each visibleEntries as entry (entry.relPath)}
            {@const depth = entry.relPath.split("/").length - 1}
            {@const isExpanded = !!expandedDirs[entry.relPath]}
            {@const isSelected = selectedPaths.includes(entry.relPath)}
            {@const itemDropDir = entry.isDir ? entry.relPath : parentDirOf(entry.relPath)}
            <div
              class="rn-tree-item"
              data-rn-dir={entry.isDir}
              data-rn-active={activeNotePath === entry.relPath}
              data-rn-selected={isSelected}
              data-rn-drop-target={entry.isDir && dropTarget === entry.relPath}
              data-rn-drop-dir={itemDropDir}
              data-rn-depth={depth}
              style={`--rn-depth: ${depth}; padding-left: ${0.45 + depth * 0.85}rem`}
              role="treeitem"
              aria-selected={isSelected || activeNotePath === entry.relPath}
              aria-expanded={entry.isDir ? isExpanded : undefined}
              tabindex="0"
              draggable={renamingEntry?.relPath !== entry.relPath}
              onclick={(e) => handleTreeItemClick(e, entry)}
              onpointerdown={(e) => {
                if (renamingEntry?.relPath === entry.relPath) return;
                if (e.pointerType !== "touch" && !isMobile) return;
                if (longPressTimer) clearTimeout(longPressTimer);
                longPressHandled = false;
                longPressTimer = setTimeout(() => {
                  longPressTimer = null;
                  longPressHandled = true;
                  if (selectedPaths.includes(entry.relPath)) {
                    if (multiSelectMode) {
                      selectedPaths = selectedPaths.filter((p) => p !== entry.relPath);
                      if (selectedPaths.length === 0) multiSelectMode = false;
                    } else {
                      multiSelectMode = true;
                    }
                  } else {
                    selectedPaths = multiSelectMode
                      ? [...selectedPaths, entry.relPath]
                      : [entry.relPath];
                    multiSelectMode = true;
                  }
                  selectionAnchor = entry.relPath;
                }, 480);
              }}
              onpointerup={() => {
                if (longPressTimer) {
                  clearTimeout(longPressTimer);
                  longPressTimer = null;
                }
              }}
              onpointercancel={() => {
                if (longPressTimer) {
                  clearTimeout(longPressTimer);
                  longPressTimer = null;
                }
              }}
              ondragstart={(e) => handleTreeDragStart(e, entry)}
              ondragover={(e) => handleTreeDragOver(e, itemDropDir)}
              ondragleave={() => {
                if (entry.isDir && dropTarget === entry.relPath) {
                  dropTarget = null;
                }
              }}
              ondrop={(e) => handleTreeDrop(e, itemDropDir)}
              ondragend={handleTreeDragEnd}
              oncontextmenu={(e) => {
                e.preventDefault();
                e.stopPropagation();
                if (isMobile || longPressHandled) return;
                if (!selectedPaths.includes(entry.relPath)) {
                  selectedPaths = [entry.relPath];
                  selectionAnchor = entry.relPath;
                }
                fileCtxMenu = { x: e.clientX, y: e.clientY, entry };
              }}
              onkeydown={(e) => {
                if (renamingEntry?.relPath === entry.relPath) return;
                if (e.key === "Enter") {
                  if (entry.isDir) toggleDir(entry.relPath);
                  else openFile(entry.relPath);
                } else if (e.key === "Delete") {
                  e.preventDefault();
                  requestDeleteEntry(entry);
                }
              }}
            >
              <span class="rn-tree-icon">
                {#if entry.isDir}
                  {#if isExpanded}
                    <CaretDown size={12} />
                    <FolderOpen size={15} />
                  {:else}
                    <CaretRight size={12} />
                    <Folder size={15} />
                  {/if}
                {:else}
                  {@render explorerFileIcon(entry.ext)}
                {/if}
              </span>

              {#if renamingEntry?.relPath === entry.relPath}
                <form
                  style="flex: 1; min-width: 0;"
                  onsubmit={(e) => {
                    e.preventDefault();
                    confirmRename();
                  }}
                  onpointerdown={(e) => e.stopPropagation()}
                >
                  <input
                    class="rn-inline-input"
                    use:focusOnMount
                    bind:value={renameValue}
                    onclick={(e) => e.stopPropagation()}
                    onpointerdown={(e) => e.currentTarget.focus()}
                    onblur={confirmRename}
                    onkeydown={(e) => {
                      e.stopPropagation();
                      if (e.key === "Escape") renamingEntry = null;
                    }}
                  />
                </form>
              {:else}
                <span class="rn-tree-label">{formatExplorerName(entry)}</span>
              {/if}

              <button
                type="button"
                class="rn-tree-overflow"
                aria-label={`More actions for ${entry.name}`}
                onpointerdown={(e) => e.stopPropagation()}
                onclick={(e) => {
                  e.stopPropagation();
                  if (!selectedPaths.includes(entry.relPath)) {
                    selectedPaths = [entry.relPath];
                    selectionAnchor = entry.relPath;
                  }
                  fileCtxMenu = { x: e.clientX, y: e.clientY, entry };
                }}
              >
                <DotsThreeVertical size={15} />
              </button>
            </div>
            {#if newItemMode && newItemParent === entry.relPath}
              {@render inlineNewEntryRow()}
            {/if}
          {/each}
          {/if}
        </div>
        {@render sidebarFooter()}
        </div>
      </div>
    </div>
    {#if sidebarOpen}
      <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
      <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
      <div
        class="rn-shell-resizer"
        role="separator"
        tabindex="-1"
        aria-orientation="vertical"
        aria-label="Resize vault sidebar"
        data-dragging={leftResizing}
        onpointerdown={startLeftResize}
      ></div>
    {/if}
  {/if}

  <main class="rn-shell-main" id="rn-main-pane">
    <div class="rn-dock">
      <DockNode
        node={mobileRoot}
        headerLead={shellHeaderLead}
        headerTrail={shellHeaderTrail}
      />
    </div>
  </main>

  {#if !isMobile}
    {#if rightSidebarOpen}
      <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
      <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
      <div
        class="rn-shell-resizer"
        role="separator"
        tabindex="-1"
        aria-orientation="vertical"
        aria-label="Resize right sidebar"
        data-dragging={rightResizing}
        onpointerdown={startRightResize}
      ></div>
    {/if}
    <aside
      class="rn-shell-right"
      data-open={rightSidebarOpen}
      data-dragging={rightResizing}
      style={`--rn-right-w: ${rightSidebarWidth}px;`}
      aria-label="Right sidebar"
      aria-hidden={!rightSidebarOpen}
      inert={!rightSidebarOpen}
    >
      <div class="rn-shell-right-inner">
        {#if desktopSidebarRoot}
          <DockNode node={desktopSidebarRoot} />
        {/if}
      </div>
    </aside>
  {/if}
</div>

{#if isMobile && quickMenuPull > 0}
  <div
    class="rn-quick-pull"
    style={`transform: translateY(${quickMenuPull}px);`}
    aria-hidden="true"
  >
    <div class="rn-quick-search">
      <MagnifyingGlass size={14} />
      <span>Search notes and commands…</span>
    </div>
    <div class="rn-quick-hint">Release to open</div>
  </div>
{/if}

{#if isMobile}
  <button
    type="button"
    class="rn-drawer-backdrop"
    data-open={leftDrawerOpen || rightDrawerOpen || drawerDrag !== null}
    aria-label="Close drawers"
    onclick={() => {
      leftDrawerOpen = false;
      rightDrawerOpen = false;
    }}
  ></button>

  <aside
    class="rn-drawer rn-drawer-left"
    data-rn-drawer="left"
    data-open={leftDrawerOpen}
    aria-label="Files drawer"
    aria-hidden={!leftDrawerOpen}
    inert={!leftDrawerOpen}
    style={drawerStyle("left")}
  >
    <div class="rn-sidebar-header">
      <div class="rn-row">
        {#if leftExplorerMode === "files"}
          <button
            type="button"
            class="rn-icon-btn"
            title="New Note"
            aria-label="New Note"
            onclick={() => startCreateEntry("note")}
          >
            <NotePencil size={15} />
          </button>
          <button
            type="button"
            class="rn-icon-btn"
            title="New Folder"
            aria-label="New Folder"
            onclick={() => startCreateEntry("folder")}
          >
            <FolderPlus size={15} />
          </button>
          <button
            type="button"
            class="rn-icon-btn"
            title="New Database"
            aria-label="New Database"
            onclick={() => void createDatabase()}
          >
            <Database size={15} />
          </button>
          <button
            type="button"
            class="rn-icon-btn"
            title="Import files"
            aria-label="Import files"
            onclick={() => void importFiles()}
          >
            <UploadSimple size={15} />
          </button>
        {:else if leftExplorerMode === "collab"}
          <span class="rn-sidebar-title">Collab</span>
          <button
            type="button"
            class="rn-icon-btn"
            title="Share / Collaborate"
            aria-label="Share / Collaborate"
            onclick={() => openShareDialog({ scope: "vault", targetPath: "" })}
          >
            <ShareNetwork size={15} />
          </button>
        {:else if leftExplorerMode === "tags"}
          <span class="rn-sidebar-title">Tags</span>
          <button
            type="button"
            class="rn-icon-btn"
            title="Reindex tags"
            aria-label="Reindex tags"
            onclick={() => {
              if (vaultPath) void vaultIndexRebuild(vaultPath).catch(() => {});
            }}
          >
            <ArrowsClockwise size={15} />
          </button>
        {/if}
      </div>
      <button
        type="button"
        class="rn-icon-btn"
        title="Collapse drawer"
        aria-label="Collapse drawer"
        onclick={() => {
          leftDrawerOpen = false;
          multiSelectMode = false;
          selectedPaths = [];
        }}
      >
        <SidebarSimple size={15} />
      </button>
    </div>

    {#if selectedPaths.length > 1 || multiSelectMode}
      {@const selectedTop = topLevelPaths(selectedPaths)}
      {@const canMoveToRoot = selectedTop.some((p) => p.includes("/"))}
      <div class="rn-selection-bar" data-rn-selection-count={selectedPaths.length}>
        <span>{selectedPaths.length} selected</span>
        <div class="rn-row">
          {#if canMoveToRoot}
            <button
              type="button"
              class="rn-sel-btn"
              onclick={() => moveSelectedEntries(selectedTop, "")}
            >
              Move to root
            </button>
          {/if}
          {#if selectedPaths.length > 0}
            <button
              type="button"
              class="rn-sel-btn"
              onclick={() => copyExplorerItems(selectedTop)}
            >
              Copy
            </button>
            <button
              type="button"
              class="rn-sel-btn rn-sel-danger"
              onclick={() => {
                const targets = selectedTop
                  .map((rel) => entries.find((e) => e.relPath === rel))
                  .filter((e): e is VaultEntry => !!e);
                requestDeleteEntries(targets);
              }}
            >
              Delete
            </button>
          {/if}
          <button
            type="button"
            class="rn-icon-btn"
            aria-label="Exit multi-select"
            onclick={() => {
              multiSelectMode = false;
              selectedPaths = [];
            }}
          >
            <X size={12} />
          </button>
        </div>
      </div>
    {/if}

    <div
      class="rn-file-tree"
      role="tree"
      tabindex="-1"
      aria-label="Vault files"
      oncontextmenu={(e) => {
        if (e.target !== e.currentTarget) return;
        e.preventDefault();
        emptyExplorerCtxMenu = { x: e.clientX, y: e.clientY };
      }}
    >
      {#if leftExplorerMode === "tags"}
        <TagsPanel scope="vault" />
      {:else}
        {#if newItemMode && !newItemParent}
          {@render inlineNewEntryRow()}
        {/if}
        {#if leftExplorerMode === "collab" && visibleEntries.length === 0 && !newItemMode}
          {@render collabEmptyState()}
        {/if}
        {#each visibleEntries as entry (entry.relPath)}
        {@const depth = entry.relPath.split("/").length - 1}
        {@const isSelected = selectedPaths.includes(entry.relPath)}
        <div
          class="rn-tree-item"
          role="treeitem"
          tabindex="0"
          aria-selected={isSelected || activeNotePath === entry.relPath}
          aria-expanded={entry.isDir ? !!expandedDirs[entry.relPath] : undefined}
          data-rn-active={activeNotePath === entry.relPath}
          data-rn-selected={isSelected}
          data-rn-depth={depth}
          style={`--rn-depth: ${depth}; padding-left: ${0.45 + depth * 0.85}rem`}
          onclick={(e) => {
            if (multiSelectMode) {
              handleTreeItemClick(e, entry);
              return;
            }
            if (entry.isDir) {
              toggleDir(entry.relPath);
            } else {
              openFile(entry.relPath);
              leftDrawerOpen = false;
            }
          }}
          onpointerdown={(e) => {
            if (longPressTimer) clearTimeout(longPressTimer);
            const cx = e.clientX;
            const cy = e.clientY;
            longPressTimer = setTimeout(() => {
              longPressTimer = null;
              if (!selectedPaths.includes(entry.relPath)) {
                selectedPaths = [entry.relPath];
                selectionAnchor = entry.relPath;
              }
              fileCtxMenu = { x: cx, y: cy, entry };
            }, 480);
          }}
          onpointerup={() => {
            if (longPressTimer) {
              clearTimeout(longPressTimer);
              longPressTimer = null;
            }
          }}
          onpointercancel={() => {
            if (longPressTimer) {
              clearTimeout(longPressTimer);
              longPressTimer = null;
            }
          }}
          oncontextmenu={(e) => {
            e.preventDefault();
            e.stopPropagation();
            if (!selectedPaths.includes(entry.relPath)) {
              selectedPaths = [entry.relPath];
              selectionAnchor = entry.relPath;
            }
            fileCtxMenu = { x: e.clientX, y: e.clientY, entry };
          }}
          onkeydown={(event) => {
            if (event.key !== "Enter") return;
            if (entry.isDir) toggleDir(entry.relPath);
            else {
              openFile(entry.relPath);
              leftDrawerOpen = false;
            }
          }}
        >
          <span class="rn-tree-icon">
            {#if entry.isDir}
              {#if expandedDirs[entry.relPath]}
                <CaretDown size={12} />
                <FolderOpen size={15} />
              {:else}
                <CaretRight size={12} />
                <Folder size={15} />
              {/if}
            {:else}
              {@render explorerFileIcon(entry.ext)}
            {/if}
          </span>
          <span class="rn-tree-label">{formatExplorerName(entry)}</span>
          <button
            type="button"
            class="rn-tree-overflow"
            aria-label={`More actions for ${entry.name}`}
            onpointerdown={(e) => e.stopPropagation()}
            onclick={(e) => {
              e.stopPropagation();
              if (!selectedPaths.includes(entry.relPath)) {
                selectedPaths = [entry.relPath];
                selectionAnchor = entry.relPath;
              }
              fileCtxMenu = { x: e.clientX, y: e.clientY, entry };
            }}
          >
            <DotsThreeVertical size={16} />
          </button>
        </div>
        {#if newItemMode && newItemParent === entry.relPath}
          {@render inlineNewEntryRow()}
        {/if}
      {/each}
      {/if}
    </div>
    <nav class="rn-drawer-bottom-tabs" aria-label="Sidebar views">
      <button
        type="button"
        class="rn-drawer-tab"
        data-rn-active={leftExplorerMode === "files"}
        aria-pressed={leftExplorerMode === "files"}
        onclick={() => (leftExplorerMode = "files")}
      >
        <Folder size={17} />
        <span>Files</span>
      </button>
      <button
        type="button"
        class="rn-drawer-tab"
        data-rn-active={leftExplorerMode === "collab"}
        aria-pressed={leftExplorerMode === "collab"}
        onclick={() => (leftExplorerMode = "collab")}
      >
        <UsersThree size={17} />
        <span>Collab</span>
      </button>
      <button
        type="button"
        class="rn-drawer-tab"
        data-rn-active={leftExplorerMode === "tags"}
        aria-pressed={leftExplorerMode === "tags"}
        onclick={() => (leftExplorerMode = "tags")}
      >
        <Tag size={17} />
        <span>Tags</span>
      </button>
      <Menu bind:open={mobileToolsOpen}>
        <MenuTrigger class="rn-drawer-tab" aria-label="More tools">
          <SquaresFour size={17} />
          <span>Tools</span>
        </MenuTrigger>
        <MenuContent presentation="auto" class="rn-mobile-tools-menu">
          <MenuItem
            class="rn-ctx-item"
            onSelect={() => {
              leftDrawerOpen = false;
              void openDailyNote();
            }}
          >
            <CalendarBlank size={15} />
            <span>Daily note</span>
          </MenuItem>
          <MenuItem
            class="rn-ctx-item"
            onSelect={() => {
              leftDrawerOpen = false;
              paletteOpen = true;
            }}
          >
            <MagnifyingGlass size={15} />
            <span>Command palette</span>
          </MenuItem>
          <MenuItem
            class="rn-ctx-item"
            onSelect={() => {
              leftDrawerOpen = false;
              openView("global-graph");
            }}
          >
            <CirclesThreePlus size={15} />
            <span>Global graph</span>
          </MenuItem>
          <MenuItem
            class="rn-ctx-item"
            onSelect={() => {
              leftDrawerOpen = false;
              openShareDialog({ scope: "vault", targetPath: "" });
            }}
          >
            <ShareNetwork size={15} />
            <span>Share / Join Iroh</span>
          </MenuItem>
        </MenuContent>
      </Menu>
    </nav>
        {@render sidebarFooter()}
  </aside>

  <aside
    class="rn-drawer rn-drawer-right"
    data-rn-drawer="right"
    data-open={rightDrawerOpen}
    aria-label="Sidebar views drawer"
    aria-hidden={!rightDrawerOpen}
    inert={!rightDrawerOpen}
    style={drawerStyle("right")}
  >
    <div class="rn-drawer-view-body">
      {#if mobileSidebarRoot}
        <div class="rn-dock">
          <DockNode node={mobileSidebarRoot} />
        </div>
      {/if}
    </div>
  </aside>
{/if}

<CommandPalette
  bind:open={paletteOpen}
  notes={paletteNotes}
  presets={layoutPresets}
  showDevTools={Boolean(settings.showDevToolsInQuickMenu)}
  onAction={runPaletteAction}
/>

<footer id="rn-statusbar" data-rn-region="statusbar" data-rn-chrome-hidden={mobileChromeHidden}>
  <span class="rn-status-msg" title={statusMsg}>{statusMsg}</span>
  <div class="rn-row rn-status-meta">
    {#if tagIndexStatus.state === "indexing"}
      <span class="rn-status-indexing" title="Indexing vault tags into local index.db">
        Indexing {tagIndexStatus.indexed}/{tagIndexStatus.total}…
      </span>
      <span>•</span>
    {/if}
    <span>{wordCount} words</span>
    <span>•</span>
    {#if collabStore.localNodeId}
      {@const online = onlinePeerCount()}
      {@const total = totalKnownPeers()}
      {@const s = collabStore.syncStatus}
      {@const effectiveState =
        s.state === "indexing" || s.state === "syncing" || s.state === "error" || s.state === "conflict"
          ? s.state
          : total > 0 && online === 0
            ? "offline"
            : s.state}
      <button
        bind:this={syncBtnEl}
        type="button"
        class="rn-status-sync rn-status-sync-btn"
        data-sync-state={effectiveState}
        aria-expanded={syncPopoverOpen}
        aria-label={`Sync status: ${effectiveState}`}
        title={effectiveState === "syncing"
          ? `Syncing ${formatSyncRate(s.bytesPerSec)} (${s.completedFiles}/${s.totalFiles})`
          : effectiveState === "indexing"
            ? "Indexing files…"
            : effectiveState === "error"
              ? `Sync error: ${s.message}`
              : effectiveState === "conflict"
                ? `Sync conflicts: ${s.message}`
                : total > 0
                  ? `${effectiveState} • ${online}/${total} online`
                  : "Synced"}
        onclick={(e) => {
          e.stopPropagation();
          syncPopoverOpen = !syncPopoverOpen;
        }}
      >
        {#if effectiveState === "indexing" || effectiveState === "syncing"}
          <ArrowsClockwise size={13} class="rn-spin" />
          {#if s.totalFiles > 0}
            <span>{s.completedFiles}/{s.totalFiles}</span>
          {/if}
        {:else if effectiveState === "offline" || effectiveState === "error"}
          <CloudSlash size={13} class="rn-sync-icon-offline" />
        {:else if effectiveState === "pending" || effectiveState === "conflict"}
          <Clock size={13} class="rn-sync-icon-pending" />
        {:else}
          <CloudCheck size={13} class="rn-sync-icon-synced" />
        {/if}
        {#if total > 0 && effectiveState !== "indexing" && effectiveState !== "syncing"}
          <span>{online}/{total}</span>
        {/if}
      </button>
    {:else}
      <span
        class="rn-status-sync"
        title={collabStore.status || "Iroh: Connecting…"}
        aria-label={collabStore.status || "Iroh: Connecting…"}
      >
        <ArrowsClockwise size={13} class="rn-spin" />
      </span>
    {/if}
  </div>
</footer>

<Popover bind:open={syncPopoverOpen}>
  {@const online = onlinePeerCount()}
  {@const total = totalKnownPeers()}
  {@const s = collabStore.syncStatus}
  {@const last = collabStore.lastSyncResult}
  {@const effectiveState =
    s.state === "indexing" || s.state === "syncing" || s.state === "error" || s.state === "conflict"
      ? s.state
      : total > 0 && online === 0
        ? "offline"
        : s.state}
  <PopoverContent
    anchor={syncBtnEl}
    side="top"
    align="end"
    sideOffset={8}
    class="rn-sync-popover"
    aria-label="Sync status"
  >
    <div class="rn-sync-popover-row">
      {#if effectiveState === "indexing"}
        <ArrowsClockwise size={15} class="rn-spin" />
        <span class="rn-sync-popover-label">
          scanning files
          {#if s.totalFiles > 0}
            ({s.totalFiles} files)
          {/if}
        </span>
      {:else if effectiveState === "syncing"}
        <ArrowsClockwise size={15} class="rn-spin" />
        <span class="rn-sync-popover-label">
          syncing · {formatSyncRate(s.bytesPerSec)}
          {#if s.totalFiles > 0}
            · {s.completedFiles}/{s.totalFiles} files
          {/if}
        </span>
      {:else if effectiveState === "error"}
        <CloudSlash size={15} class="rn-sync-icon-offline" />
        <span class="rn-sync-popover-label">sync error</span>
      {:else if effectiveState === "conflict"}
        <Clock size={15} class="rn-sync-icon-pending" />
        <span class="rn-sync-popover-label">conflicts detected</span>
      {:else if effectiveState === "offline"}
        <CloudSlash size={15} class="rn-sync-icon-offline" />
        <span class="rn-sync-popover-label">offline</span>
      {:else if effectiveState === "pending"}
        <Clock size={15} class="rn-sync-icon-pending" />
        <span class="rn-sync-popover-label">pending</span>
      {:else if collabStore.syncV2 && collabStore.syncV2.pendingItems.length > 0}
        <Clock size={15} class="rn-sync-icon-pending" />
        <span class="rn-sync-popover-label">approval needed</span>
      {:else}
        <Check size={15} class="rn-sync-icon-synced" />
        <span class="rn-sync-popover-label">synced</span>
      {/if}
    </div>
    {#if s.message}
      <div class="rn-note-path" style="word-break: break-word;">{s.message}</div>
    {/if}
    {#if last && (last.updatedFiles.length > 0 || last.pushedFiles.length > 0 || last.mergedFiles.length > 0)}
      <div class="rn-note-path">
        Last sync: {last.pushedFiles.length} up · {last.updatedFiles.length} down · {last.mergedFiles.length} merged
      </div>
    {/if}
    {#if last && last.conflictFiles.length > 0}
      <div class="rn-note-path" style="color: var(--rn-amber, #d97706); word-break: break-word;">
        Conflicts ({last.conflictFiles.length}): {last.conflictFiles.slice(0, 4).join(", ")}
      </div>
    {/if}
    {#if last && last.errors.length > 0}
      <div class="rn-note-path" style="color: var(--rn-red, #dc2626); word-break: break-word;">
        {#each last.errors.slice(0, 3) as err}
          <div>{err}</div>
        {/each}
      </div>
    {/if}
    {#if collabStore.syncV2}
      <div class="rn-note-path">
        {collabStore.syncV2.liveFiles} files indexed · sync v2
      </div>
    {/if}
    {#if total > 0}
      <div class="rn-note-path">{online}/{total} peers online</div>
    {/if}
    {#if collabStore.syncV2Errors.length > 0 && (!last || last.errors.length === 0)}
      <div class="rn-note-path" style="color: var(--rn-red, #dc2626); word-break: break-word;">
        {#each collabStore.syncV2Errors.slice(0, 3) as err}
          <div>{err}</div>
        {/each}
      </div>
    {/if}
    {#if collabStore.syncV2 && collabStore.syncV2.pendingItems.length > 0}
      {@const grouped = groupPendingApprovals(collabStore.syncV2.pendingItems)}
      {#each grouped.massDeletes as md (md.id)}
        <div
          style="flex-shrink: 0; display: flex; flex-direction: column; gap: 0.35rem; margin-top: 0.35rem; padding: 0.6rem; border-radius: 6px; border: 1px solid var(--rn-red, #dc2626); background: rgba(220, 38, 38, 0.08); font-size: 0.78rem; line-height: 1.35; white-space: normal; overflow: visible;"
        >
          <div style="font-weight: 600; color: var(--rn-red, #dc2626);">
            Mass delete paused ({md.deleted}/{md.total} files)
          </div>
          {#if md.folders.length > 0}
            <div style="opacity: 0.9; word-break: break-word;">
              {md.folders.slice(0, 3).map((f) => `${f.folder} (${f.count})`).join(", ")}{md.folders.length > 3 ? ` +${md.folders.length - 3} more` : ""}
            </div>
          {/if}
          <div class="rn-row" style="gap: 0.35rem; flex-wrap: wrap; margin-top: 0.15rem;">
            <Button
              size="sm"
              class="rn-btn-neutral"
              onclick={async () => {
                await decideMassDeleteV2(vaultPath, true);
                await refreshTree();
              }}
            >Confirm Delete</Button>
            <Button
              size="sm"
              class="rn-btn-neutral"
              onclick={async () => {
                await decideMassDeleteV2(vaultPath, false);
                await refreshTree();
              }}
            >Restore from Peers</Button>
          </div>
        </div>
      {/each}
      {#if grouped.folderDeletes.length > 0 || grouped.fileDeletes.length > 0}
        <div class="rn-note-path" style="margin-top: 0.25rem; font-weight: 600;">
          Pending delete approvals ({grouped.folderDeletes.reduce((s, g) => s + g.count, 0) + grouped.fileDeletes.length})
        </div>
        {#each grouped.folderDeletes.slice(0, 4) as grp (grp.folder)}
          <div class="rn-row" style="justify-content: space-between; gap: 0.35rem; align-items: center;">
            <span class="rn-note-path" style="overflow: hidden; text-overflow: ellipsis; white-space: nowrap;" title={grp.folder}>
              {grp.folder === "(root)" ? "(root)" : `${grp.folder}/`} ({grp.count} files)
            </span>
            <div class="rn-row" style="gap: 0.25rem;">
              <Button
                size="sm"
                class="rn-btn-neutral"
                onclick={async () => {
                  await decidePendingDeleteFolderV2(vaultPath, grp.folder, true);
                  await refreshTree();
                }}
              >Delete Folder</Button>
              <Button
                size="sm"
                class="rn-btn-neutral"
                onclick={async () => {
                  await decidePendingDeleteFolderV2(vaultPath, grp.folder, false);
                  await refreshTree();
                }}
              >Keep</Button>
            </div>
          </div>
        {/each}
        {#each grouped.fileDeletes.slice(0, 4) as item (item.id)}
          <div class="rn-row" style="justify-content: space-between; gap: 0.35rem; align-items: center;">
            <span class="rn-note-path" style="overflow: hidden; text-overflow: ellipsis; white-space: nowrap;" title={item.relPath}>
              {item.relPath}
            </span>
            <div class="rn-row" style="gap: 0.25rem;">
              <Button
                size="sm"
                class="rn-btn-neutral"
                onclick={async () => {
                  await decidePendingDeleteV2(vaultPath, item.fileId, true);
                  await refreshTree();
                }}
              >Delete</Button>
              <Button
                size="sm"
                class="rn-btn-neutral"
                onclick={async () => {
                  await decidePendingDeleteV2(vaultPath, item.fileId, false);
                  await refreshTree();
                }}
              >Keep</Button>
            </div>
          </div>
        {/each}
      {/if}
    {/if}
    {#if collabStore.syncV2Versions.length > 0}
      <button
        type="button"
        class="rn-note-path"
        style="text-align: left; background: none; border: none; padding: 0; cursor: pointer; text-decoration: underline;"
        onclick={() => { showV2Backups = !showV2Backups; }}
      >
        {showV2Backups ? "Hide" : "Show"} recent backups ({collabStore.syncV2Versions.length})
      </button>
      {#if showV2Backups}
        {#each collabStore.syncV2Versions.slice(0, 5) as ver (ver.version_id)}
          <div class="rn-row" style="justify-content: space-between; gap: 0.35rem; align-items: center;">
            <span class="rn-note-path" style="overflow: hidden; text-overflow: ellipsis; white-space: nowrap;" title={ver.orig_path}>
              {ver.orig_path}
            </span>
            <Button
              size="sm"
              class="rn-btn-neutral"
              onclick={async () => {
                await restoreVersionV2(vaultPath, ver.version_id);
                await refreshTree();
              }}
            >Restore</Button>
          </div>
        {/each}
      {/if}
    {/if}
    <Button
      class="rn-btn-neutral"
      data-rn-variant="neutral"
      disabled={collabStore.syncing}
      onclick={async () => {
        try {
          await syncNowV2(vaultPath);
        } catch {
          // Error toast & status already surfaced by syncNowV2.
        }
        await refreshTree();
        await refreshCollabState(vaultPath, config.sync.deviceName, config.sync.avatarId);
      }}
    >
      <ArrowsClockwise size={13} class={collabStore.syncing ? "rn-spin" : ""} />
      <span>
        {effectiveState === "indexing"
          ? "Indexing…"
          : collabStore.syncing
            ? "Syncing…"
            : "Sync now"}
      </span>
    </Button>
  </PopoverContent>
</Popover>

{#if pluginNotifications.length > 0}
  <div class="rn-pairing-toast" role="status" aria-live="polite" style="bottom: 1rem;">
    {#each pluginNotifications as n (n.id)}
      <div class="rn-pairing-toast-row">
        <div class="rn-collab-request-info">
          {#if n.title}<strong>{n.title}</strong>{/if}
          <span class="rn-note-path">{n.message}</span>
        </div>
        <div class="rn-row" style="gap: 0.35rem;">
          {#if n.actionLabel && n.onAction}
            <Button
              size="sm"
              class="rn-button-accent"
              onclick={() => {
                n.onAction?.();
                dismissPluginNotification(n.id);
              }}
            >
              {n.actionLabel}
            </Button>
          {/if}
          <Button
            size="sm"
            variant="ghost"
            onclick={() => dismissPluginNotification(n.id)}
            aria-label="Dismiss notification"
          >
            <X size={14} />
          </Button>
        </div>
      </div>
    {/each}
  </div>
{/if}

{#if collabStore.pendingRequests.some((r) => r.status === "pending")}
  <div class="rn-pairing-toast" role="alert">
    {#each collabStore.pendingRequests.filter((r) => r.status === "pending") as req (req.id)}
      {@const code = req.pairingCode.toUpperCase()}
      <div class="rn-pairing-toast-row">
        <span class="rn-pair-code is-small">
          {code.length > 3 ? `${code.slice(0, 3)}-${code.slice(3)}` : code}
        </span>
        <div class="rn-collab-request-info">
          <strong>{getPeerDisplayName(req.requesterNodeId, req.requesterName)}</strong>
          <span class="rn-note-path">wants to join {req.shareName}</span>
        </div>
        <div class="rn-row">
          <Button
            class="rn-button-accent"
            onclick={() => void respondCollabJoin(vaultPath, req.id, true)}
          >
            Accept
          </Button>
          <Button
            class="rn-ctx-danger"
            onclick={() => void respondCollabJoin(vaultPath, req.id, false)}
          >
            Reject
          </Button>
        </div>
      </div>
    {/each}
  </div>
{/if}

<input
  bind:this={importFileInput}
  type="file"
  multiple
  style="display: none;"
  aria-hidden="true"
  tabindex="-1"
  onchange={handleImportInputChange}
/>

{#if isMobile}
  <Drawer
    open={!!fileCtxMenu}
    onOpenChange={(open) => {
      if (!open) {
        fileCtxMenu = null;
        mobileNewOpen = false;
      }
    }}
  >
    <DrawerBackdrop />
    <DrawerContent class="rn-ui-drawer-sheet">
      {#if fileCtxMenu}
        {@const item = fileCtxMenu.entry}
        {@const targetDir = item.isDir ? item.relPath : parentDirOf(item.relPath)}
        {@const multiSelected = selectedPaths.length > 1 && selectedPaths.includes(item.relPath)}
        {@const topSelected = multiSelected ? topLevelPaths(selectedPaths) : [item.relPath]}
        {@const canMoveRoot = topSelected.some((p) => p.includes("/"))}
        <div data-slot="grip" aria-hidden="true"></div>
        <DrawerTitle class="rn-ui-drawer-title">{item.name}</DrawerTitle>
        <div class="rn-ui-drawer-body">
          {#if !multiSelected}
            <button
              type="button"
              class="rn-ctx-item"
              onclick={() => {
                multiSelectMode = true;
                if (!selectedPaths.includes(item.relPath)) {
                  selectedPaths = [...selectedPaths, item.relPath];
                }
                fileCtxMenu = null;
                mobileNewOpen = false;
              }}
            >
              <span>Select multiple</span>
            </button>
          {/if}
          {#if multiSelected}
            {#if canMoveRoot}
              <button
                type="button"
                class="rn-ctx-item"
                onclick={() => {
                  moveSelectedEntries(topSelected, "");
                  fileCtxMenu = null;
                }}
              >
                <Folder size={15} />
                <span>Move {topSelected.length} items to root</span>
              </button>
            {/if}
            <button
              type="button"
              class="rn-ctx-item"
              onclick={() => {
                copyExplorerItems(topSelected);
                fileCtxMenu = null;
              }}
            >
              <Copy size={15} />
              <span>Copy {topSelected.length} items</span>
            </button>
            <button
              type="button"
              class="rn-ctx-item rn-ctx-danger"
              onclick={() => {
                requestDeleteEntry(item);
                fileCtxMenu = null;
              }}
            >
              <Trash size={15} />
              <span>Delete {topSelected.length} items</span>
            </button>
          {:else}
            {#if !item.isDir}
              <button
                type="button"
                class="rn-ctx-item"
                onclick={() => {
                  openFile(item.relPath);
                  fileCtxMenu = null;
                }}
              >
                <FileText size={15} />
                <span>Open file</span>
              </button>
            {/if}
            <button
              type="button"
              class="rn-ctx-item"
              style="justify-content: space-between;"
              onclick={() => (mobileNewOpen = !mobileNewOpen)}
            >
              <span class="rn-row" style="gap: 0.5rem;">
                <NotePencil size={15} />
                <span>New</span>
              </span>
              {#if mobileNewOpen}
                <CaretDown size={13} />
              {:else}
                <CaretRight size={13} />
              {/if}
            </button>
            {#if mobileNewOpen}
              <button
                type="button"
                class="rn-ctx-item"
                style="padding-left: 2rem;"
                onclick={() => {
                  startCreateEntry("note", targetDir);
                  fileCtxMenu = null;
                  mobileNewOpen = false;
                }}
              >
                <NotePencil size={15} />
                <span>Note</span>
              </button>
              <button
                type="button"
                class="rn-ctx-item"
                style="padding-left: 2rem;"
                onclick={() => {
                  void createDatabase(targetDir);
                  fileCtxMenu = null;
                  mobileNewOpen = false;
                }}
              >
                <Database size={15} />
                <span>Database</span>
              </button>
              <button
                type="button"
                class="rn-ctx-item"
                style="padding-left: 2rem;"
                onclick={() => {
                  startCreateEntry("typst", targetDir);
                  fileCtxMenu = null;
                  mobileNewOpen = false;
                }}
              >
                <FileCode size={15} />
                <span>Typst file</span>
              </button>
              {#each getPluginExplorerMenus(item.isDir ? "folder" : "file", item.ext).filter((m) => m.section === "new") as pm (`${pm.pluginId}:${pm.id}`)}
                <button
                  type="button"
                  class="rn-ctx-item"
                  style="padding-left: 2rem;"
                  onclick={() => {
                    void runPluginExplorerMenu(pm.pluginId, pm.id, targetDir, item);
                    fileCtxMenu = null;
                    mobileNewOpen = false;
                  }}
                >
                  <FileCode size={15} />
                  <span>{pm.label}</span>
                </button>
              {/each}
            {/if}
            <button
              type="button"
              class="rn-ctx-item"
              onclick={() => {
                startCreateEntry("folder", targetDir);
                fileCtxMenu = null;
                mobileNewOpen = false;
              }}
            >
              <FolderPlus size={15} />
              <span>New folder</span>
            </button>
            {#if item.isDir}
              {#if copiedExplorerPaths.length > 0}
                <button
                  type="button"
                  class="rn-ctx-item"
                  onclick={() => {
                    void pasteExplorerItems(item.relPath);
                    fileCtxMenu = null;
                  }}
                >
                  <Copy size={15} />
                  <span>Paste ({copiedExplorerPaths.length})</span>
                </button>
              {/if}
              {#if selectedPaths.length > 0 && canDropInto(topLevelPaths(selectedPaths), item.relPath)}
                <button
                  type="button"
                  class="rn-ctx-item"
                  onclick={() => {
                    void moveSelectedEntries(topLevelPaths(selectedPaths), item.relPath);
                    fileCtxMenu = null;
                  }}
                >
                  <Folder size={15} />
                  <span>Move selected here</span>
                </button>
              {/if}
            {/if}
            <div class="rn-ctx-sep"></div>
            <button
              type="button"
              class="rn-ctx-item"
              onclick={() => {
                openShareDialog({
                  scope: item.isDir ? "folder" : "file",
                  targetPath: item.relPath,
                });
                fileCtxMenu = null;
              }}
            >
              <ShareNetwork size={15} />
              <span>{item.isDir ? "Share / Manage devices…" : "Share file…"}</span>
            </button>
            <div class="rn-ctx-sep"></div>
            <button
              type="button"
              class="rn-ctx-item"
              onclick={() => {
                copyExplorerItems([item.relPath]);
                fileCtxMenu = null;
              }}
            >
              <Copy size={15} />
              <span>Copy</span>
            </button>
            <button
              type="button"
              class="rn-ctx-item"
              onclick={() => {
                copyEntryPath(item);
                fileCtxMenu = null;
              }}
            >
              <Copy size={15} />
              <span>Copy path</span>
            </button>
            <button
              type="button"
              class="rn-ctx-item"
              onclick={() => {
                startRename(item);
                fileCtxMenu = null;
              }}
            >
              <PencilSimple size={15} />
              <span>Rename…</span>
            </button>
            {#if canMoveRoot}
              <button
                type="button"
                class="rn-ctx-item"
                onclick={() => {
                  moveSelectedEntries([item.relPath], "");
                  fileCtxMenu = null;
                }}
              >
                <Folder size={15} />
                <span>Move to root</span>
              </button>
            {/if}
            <div class="rn-ctx-sep"></div>
            <button
              type="button"
              class="rn-ctx-item rn-ctx-danger"
              onclick={() => {
                requestDeleteEntry(item);
                fileCtxMenu = null;
              }}
            >
              <Trash size={15} />
              <span>Delete</span>
            </button>
          {/if}
        </div>
      {/if}
    </DrawerContent>
  </Drawer>
{:else if fileCtxMenu}
  {@const item = fileCtxMenu.entry}
  {@const targetDir = item.isDir ? item.relPath : parentDirOf(item.relPath)}
  {@const multiSelected = selectedPaths.length > 1 && selectedPaths.includes(item.relPath)}
  {@const topSelected = multiSelected ? topLevelPaths(selectedPaths) : [item.relPath]}
  {@const canMoveRoot = topSelected.some((p) => p.includes("/"))}
  <Menu
    open={true}
    onOpenChange={(open) => {
      if (!open) fileCtxMenu = null;
    }}
  >
    <MenuContent anchor={{ x: fileCtxMenu.x, y: fileCtxMenu.y }} class="rn-context-menu">
      {#if !multiSelected}
        <MenuItem
          class="rn-ctx-item"
          onSelect={() => {
            multiSelectMode = true;
            if (!selectedPaths.includes(item.relPath)) {
              selectedPaths = [...selectedPaths, item.relPath];
            }
          }}
        >
          <span>Select multiple</span>
        </MenuItem>
      {/if}
      {#if multiSelected}
        {#if canMoveRoot}
          <MenuItem class="rn-ctx-item" onSelect={() => moveSelectedEntries(topSelected, "")}>
            <Folder size={15} />
            <span>Move {topSelected.length} items to root</span>
          </MenuItem>
        {/if}
        <MenuItem class="rn-ctx-item" onSelect={() => copyExplorerItems(topSelected)}>
          <Copy size={15} />
          <span>Copy {topSelected.length} items</span>
        </MenuItem>
        <MenuItem class="rn-ctx-item rn-ctx-danger" onSelect={() => requestDeleteEntry(item)}>
          <Trash size={15} />
          <span>Delete {topSelected.length} items</span>
        </MenuItem>
      {:else}
        {#if !item.isDir}
          <MenuItem class="rn-ctx-item" onSelect={() => openFile(item.relPath)}>
            <FileText size={15} />
            <span>Open file</span>
          </MenuItem>
        {/if}
        <MenuSub>
          <MenuSubTrigger class="rn-ctx-item">
            <NotePencil size={15} />
            <span>New</span>
            <CaretRight size={13} style="margin-left: auto;" />
          </MenuSubTrigger>
          <MenuSubContent class="rn-context-menu">
            <MenuItem class="rn-ctx-item" onSelect={() => startCreateEntry("note", targetDir)}>
              <NotePencil size={15} />
              <span>Note</span>
            </MenuItem>
            <MenuItem class="rn-ctx-item" onSelect={() => void createDatabase(targetDir)}>
              <Database size={15} />
              <span>Database</span>
            </MenuItem>
            <MenuItem class="rn-ctx-item" onSelect={() => startCreateEntry("typst", targetDir)}>
              <FileCode size={15} />
              <span>Typst file</span>
            </MenuItem>
            {#each getPluginExplorerMenus(item.isDir ? "folder" : "file", item.ext).filter((m) => m.section === "new") as pm (`${pm.pluginId}:${pm.id}`)}
              <MenuItem
                class="rn-ctx-item"
                onSelect={() => void runPluginExplorerMenu(pm.pluginId, pm.id, targetDir, item)}
              >
                <FileCode size={15} />
                <span>{pm.label}</span>
              </MenuItem>
            {/each}
          </MenuSubContent>
        </MenuSub>
        <MenuItem class="rn-ctx-item" onSelect={() => startCreateEntry("folder", targetDir)}>
          <FolderPlus size={15} />
          <span>New folder</span>
        </MenuItem>
        <MenuItem class="rn-ctx-item" onSelect={() => void importFiles(targetDir)}>
          <UploadSimple size={15} />
          <span>Import files here…</span>
        </MenuItem>
        {#if item.isDir}
          {#if copiedExplorerPaths.length > 0}
            <MenuItem class="rn-ctx-item" onSelect={() => void pasteExplorerItems(item.relPath)}>
              <Copy size={15} />
              <span>Paste ({copiedExplorerPaths.length})</span>
            </MenuItem>
          {/if}
          {#if selectedPaths.length > 0 && canDropInto(topLevelPaths(selectedPaths), item.relPath)}
            <MenuItem
              class="rn-ctx-item"
              onSelect={() => void moveSelectedEntries(topLevelPaths(selectedPaths), item.relPath)}
            >
              <Folder size={15} />
              <span>Move selected here</span>
            </MenuItem>
          {/if}
        {/if}
        <MenuSeparator class="rn-ctx-sep" />
        <MenuItem
          class="rn-ctx-item"
          onSelect={() => {
            openShareDialog({
              scope: item.isDir ? "folder" : "file",
              targetPath: item.relPath,
            });
          }}
        >
          <ShareNetwork size={15} />
          <span>{item.isDir ? "Share / Manage devices…" : "Share file…"}</span>
        </MenuItem>
        <MenuSeparator class="rn-ctx-sep" />
        <MenuItem class="rn-ctx-item" onSelect={() => copyExplorerItems([item.relPath])}>
          <Copy size={15} />
          <span>Copy</span>
        </MenuItem>
        <MenuItem class="rn-ctx-item" onSelect={() => copyEntryPath(item)}>
          <Copy size={15} />
          <span>Copy path</span>
        </MenuItem>
        <MenuItem class="rn-ctx-item" onSelect={() => startRename(item)}>
          <PencilSimple size={15} />
          <span>Rename…</span>
        </MenuItem>
        <MenuItem class="rn-ctx-item" onSelect={() => void openFileProperties(item)}>
          <span>Properties</span>
        </MenuItem>
        {#if canMoveRoot}
          <MenuItem class="rn-ctx-item" onSelect={() => moveSelectedEntries([item.relPath], "")}>
            <Folder size={15} />
            <span>Move to root</span>
          </MenuItem>
        {/if}
        <MenuSeparator class="rn-ctx-sep" />
        <MenuItem class="rn-ctx-item rn-ctx-danger" onSelect={() => requestDeleteEntry(item)}>
          <Trash size={15} />
          <span>Delete</span>
        </MenuItem>
      {/if}
    </MenuContent>
  </Menu>
{/if}

{#if tabCtxMenu}
  {@const tm = tabCtxMenu}
  <Menu
    open={true}
    onOpenChange={(open) => {
      if (!open) tabCtxMenu = null;
    }}
  >
    <MenuContent presentation="auto" anchor={{ x: tm.x, y: tm.y }} class="rn-context-menu">
      <MenuItem
        class="rn-ctx-item"
        onSelect={() => {
          layout.moveTabToSide(tm.tabId, tm.paneId, "right");
        }}
      >
        <ArrowsLeftRight size={15} />
        <span>Split right</span>
      </MenuItem>
      <MenuItem
        class="rn-ctx-item"
        onSelect={() => {
          layout.moveTabToSide(tm.tabId, tm.paneId, "bottom");
        }}
      >
        <ArrowsLeftRight size={15} style="transform: rotate(90deg);" />
        <span>Split down</span>
      </MenuItem>
      <MenuItem
        class="rn-ctx-item"
        onSelect={() => {
          const sidebar = ensureSidebarPane();
          layout.moveTab(tm.tabId, sidebar.id);
        }}
      >
        <LinkSimple size={15} />
        <span>Move to sidebar</span>
      </MenuItem>
      {#if layout.pane(tm.paneId)?.sidebar}
        {@const sidebarPluginItems = getPluginSidebarMenus("right-sidebar")}
        {#if sidebarPluginItems.length > 0}
          <MenuSeparator class="rn-ctx-sep" />
          {#each sidebarPluginItems as item (`rs:${item.pluginId}:${item.id}`)}
            <MenuItem
              class="rn-ctx-item"
              onSelect={() => {
                const tab = layout.tab(tm.tabId);
                void runPluginSidebarMenu(item.pluginId, item.id, {
                  placement: "right-sidebar",
                  target: tab?.view ?? tab?.pluginViewId ?? tab?.relPath,
                });
              }}
            >
              <span>{item.label}</span>
            </MenuItem>
          {/each}
        {/if}
      {/if}
      <MenuSeparator class="rn-ctx-sep" />
      <MenuItem
        class="rn-ctx-item rn-ctx-danger"
        onSelect={() => {
          const tab = layout.tab(tm.tabId);
          if (tab) closeTab(tab);
        }}
      >
        <X size={15} />
        <span>Close</span>
      </MenuItem>
    </MenuContent>
  </Menu>
{/if}

{#if emptyExplorerCtxMenu}
  {@const em = emptyExplorerCtxMenu}
  <Menu
    open={true}
    onOpenChange={(open) => {
      if (!open) emptyExplorerCtxMenu = null;
    }}
  >
    <MenuContent presentation="auto" anchor={{ x: em.x, y: em.y }} class="rn-context-menu">
      <MenuSub>
        <MenuSubTrigger class="rn-ctx-item">
          <NotePencil size={15} />
          <span>New</span>
          <CaretRight size={13} style="margin-left: auto;" />
        </MenuSubTrigger>
        <MenuSubContent class="rn-context-menu">
          <MenuItem class="rn-ctx-item" onSelect={() => startCreateEntry("note")}>
            <NotePencil size={15} />
            <span>Note</span>
          </MenuItem>
          <MenuItem class="rn-ctx-item" onSelect={() => void createDatabase("")}>
            <Database size={15} />
            <span>Database</span>
          </MenuItem>
          <MenuItem class="rn-ctx-item" onSelect={() => startCreateEntry("typst")}>
            <FileCode size={15} />
            <span>Typst file</span>
          </MenuItem>
          {#each getPluginExplorerMenus("empty").filter((m) => m.section === "new") as pm (`${pm.pluginId}:${pm.id}`)}
            <MenuItem
              class="rn-ctx-item"
              onSelect={() => void runPluginExplorerMenu(pm.pluginId, pm.id, "")}
            >
              <FileCode size={15} />
              <span>{pm.label}</span>
            </MenuItem>
          {/each}
        </MenuSubContent>
      </MenuSub>
      <MenuItem class="rn-ctx-item" onSelect={() => startCreateEntry("folder")}>
        <FolderPlus size={15} />
        <span>New folder</span>
      </MenuItem>
      {#if copiedExplorerPaths.length > 0}
        <MenuItem class="rn-ctx-item" onSelect={() => void pasteExplorerItems("")}>
          <Copy size={15} />
          <span>Paste ({copiedExplorerPaths.length})</span>
        </MenuItem>
      {/if}
      <MenuItem class="rn-ctx-item" onSelect={() => void importFiles()}>
        <UploadSimple size={15} />
        <span>Import files…</span>
      </MenuItem>
      <MenuSeparator class="rn-ctx-sep" />
      <MenuItem
        class="rn-ctx-item"
        onSelect={() => openShareDialog({ scope: "vault", targetPath: "" })}
      >
        <ShareNetwork size={15} />
        <span>Share whole vault…</span>
      </MenuItem>
      <MenuItem
        class="rn-ctx-item"
        onSelect={() => openShareDialog({ scope: "vault", targetPath: "", initialTab: "join" })}
      >
        <UsersThree size={15} />
        <span>Join / Scan invite…</span>
      </MenuItem>
    </MenuContent>
  </Menu>
{/if}

<AlertDialog bind:open={deleteDialogOpen}>
  <AlertDialogBackdrop />
  <AlertDialogContent>
    <div data-slot="stack">
      <AlertDialogTitle>
        {#if deleteTargets.length > 1}
          Delete {deleteTargets.length} selected items?
        {:else}
          Delete {deleteTargets[0]?.isDir ? "folder" : "file"}?
        {/if}
      </AlertDialogTitle>
      <AlertDialogDescription>
        {#if deleteTargets.length > 1}
          This will permanently delete <strong>{deleteTargets.length}</strong> selected items (and any nested files) from disk.
        {:else}
          This will permanently delete <code>{deleteTargets[0]?.relPath}</code>
          {deleteTargets[0]?.isDir ? " and all files inside it" : ""} from disk.
        {/if}
      </AlertDialogDescription>
    </div>
    <div data-slot="row" style="justify-content: flex-end; margin-top: 1rem;">
      <AlertDialogClose class="rn-btn-neutral">Cancel</AlertDialogClose>
      <AlertDialogClose data-rn-variant="destructive" class="rn-btn-danger" value="confirm" onclick={confirmDeleteEntry}>
        Delete
      </AlertDialogClose>
    </div>
  </AlertDialogContent>
</AlertDialog>

<Dialog bind:open={presetDialogOpen}>
  <DialogBackdrop />
  <DialogContent class="rn-command-dialog" data-rn-modal="preset" aria-label="Save layout preset">
    <form
      class="rn-preset-dialog"
      onsubmit={(event) => {
        event.preventDefault();
        if (!presetName.trim()) return;
        void saveLayoutPreset(presetName);
        presetDialogOpen = false;
      }}
    >
      <DialogTitle>Save layout preset</DialogTitle>
      <Input
        bind:value={presetName}
        placeholder="Preset name"
        aria-label="Preset name"
      />
      <div class="rn-row" style="justify-content: flex-end; gap: 0.4rem;">
        <Button type="button" class="rn-btn-cancel" data-rn-variant="cancel" onclick={() => (presetDialogOpen = false)}>
          Cancel
        </Button>
        <Button type="submit" class="rn-btn-done" data-rn-variant="neutral">Save</Button>
      </div>
    </form>
  </DialogContent>
</Dialog>

<Dialog bind:open={typstInitOpen}>
  <DialogBackdrop />
  <DialogContent class="rn-command-dialog rn-typst-init-dialog" data-rn-modal="typst-init" aria-label="Initialize Typst template">
    <form
      class="rn-preset-dialog"
      onsubmit={(event) => {
        event.preventDefault();
        void confirmTypstInit();
      }}
    >
      <DialogTitle>Initialize Typst template</DialogTitle>
      <div class="rn-typst-init-chips" role="group" aria-label="Popular templates">
        {#each TYPST_POPULAR_TEMPLATES as tpl (tpl)}
          <button
            type="button"
            class="rn-typst-init-chip"
            class:is-active={typstInitSpec.trim() === tpl}
            onclick={() => {
              typstInitSpec = tpl;
              typstInitError = "";
            }}
          >
            {tpl.replace("@preview/", "")}
          </button>
        {/each}
      </div>
      <Input
        bind:value={typstInitSpec}
        placeholder="@preview/charged-ieee or @preview/pkg:0.1.0"
        aria-label="Typst package spec"
        disabled={typstInitBusy}
      />
      <Input
        bind:value={typstInitDir}
        placeholder="Folder name (optional)"
        aria-label="Target folder name"
        disabled={typstInitBusy}
      />
      {#if typstInitError}
        <div class="rn-typst-init-error" role="alert">{typstInitError}</div>
      {/if}
      <div class="rn-row" style="justify-content: flex-end; gap: 0.45rem;">
        <Button
          type="button"
          class="rn-btn-cancel"
          data-rn-variant="cancel"
          disabled={typstInitBusy}
          onclick={() => (typstInitOpen = false)}
        >
          Cancel
        </Button>
        <Button
          type="submit"
          class="rn-btn-done"
          data-rn-variant="neutral"
          disabled={typstInitBusy || !typstInitSpec.trim()}
        >
          {typstInitBusy ? "Initializing…" : "Initialize"}
        </Button>
      </div>
    </form>
  </DialogContent>
</Dialog>

<Dialog bind:open={filePropsOpen}>
  <DialogBackdrop />
  <DialogContent class="rn-command-dialog" data-rn-modal="file-properties" aria-label="File properties">
    <div style="padding: 16px; display: flex; flex-direction: column; gap: 10px; max-width: 460px;">
      <div style="font-size: 14px; font-weight: 600;">
        {filePropsData ? filePropsData.name : "Properties"}
      </div>
      {#if filePropsLoading}
        <div style="font-size: 12px; color: var(--rn-text-muted, var(--ui-muted-foreground));">Loading metadata…</div>
      {:else if filePropsError}
        <div style="font-size: 12px; color: var(--rn-red, #ef4444);">{filePropsError}</div>
      {:else if filePropsData}
        <div style="display: grid; grid-template-columns: 120px 1fr; gap: 6px 12px; font-size: 12px; word-break: break-all;">
          <span style="color: var(--rn-text-muted, var(--ui-muted-foreground));">Type</span>
          <span>{filePropsData.isDir ? "Folder" : "File"}</span>
          <span style="color: var(--rn-text-muted, var(--ui-muted-foreground));">Path</span>
          <code>{filePropsData.relPath}</code>
          <span style="color: var(--rn-text-muted, var(--ui-muted-foreground));">Size</span>
          <span>{formatBytes(filePropsData.sizeBytes)} ({filePropsData.sizeBytes.toLocaleString()} bytes)</span>
          {#if filePropsData.childCount !== null}
            <span style="color: var(--rn-text-muted, var(--ui-muted-foreground));">Items</span>
            <span>{filePropsData.childCount}</span>
          {/if}
          <span style="color: var(--rn-text-muted, var(--ui-muted-foreground));">Modified</span>
          <span>{formatTimeMs(filePropsData.modifiedMs)}</span>
          <span style="color: var(--rn-text-muted, var(--ui-muted-foreground));">Created</span>
          <span>{formatTimeMs(filePropsData.createdMs)}</span>
          <span style="color: var(--rn-text-muted, var(--ui-muted-foreground));">Read-only</span>
          <span>{filePropsData.readonly ? "Yes" : "No"}</span>
          <span style="color: var(--rn-text-muted, var(--ui-muted-foreground));">Share ID</span>
          <code>{filePropsData.shareId ?? "Local only"}</code>
          {#if filePropsData.ownerNodeId}
            <span style="color: var(--rn-text-muted, var(--ui-muted-foreground));">Owner</span>
            <code>{filePropsData.ownerNodeId}</code>
          {/if}
          {#if filePropsData.peerCount !== null}
            <span style="color: var(--rn-text-muted, var(--ui-muted-foreground));">Peers</span>
            <span>{filePropsData.peerCount}</span>
          {/if}
          {#if filePropsData.lastSyncedHash}
            <span style="color: var(--rn-text-muted, var(--ui-muted-foreground));">Sync hash</span>
            <code>{filePropsData.lastSyncedHash.slice(0, 16)}…</code>
          {/if}
        </div>
      {/if}
      {#if filePropsSyncStatus}
        <div style="font-size: 12px; color: var(--rn-text-muted, var(--ui-muted-foreground));">
          {filePropsSyncStatus}
        </div>
      {/if}
      <div style="display: flex; justify-content: flex-end; gap: 8px; margin-top: 4px;">
        {#if filePropsData?.shareId}
          <button
            type="button"
            class="rn-sel-btn"
            disabled={filePropsSyncing}
            onclick={() => void syncFileFromProperties()}
          >
            {filePropsSyncing ? "Syncing…" : "Sync now"}
          </button>
        {/if}
        <button type="button" class="rn-sel-btn" onclick={() => (filePropsOpen = false)}>Close</button>
      </div>
    </div>
  </DialogContent>
</Dialog>

<Dialog bind:open={renameLinksOpen}>
  <DialogBackdrop />
  <DialogContent class="rn-command-dialog" data-rn-modal="rename-links" aria-label="Update links on rename">
    <div style="padding: 16px; display: flex; flex-direction: column; gap: 12px;">
      <div style="font-size: 14px; font-weight: 600;">Update links to renamed note?</div>
      <div style="font-size: 13px; color: var(--rn-text-muted, var(--ui-fg-muted));">
        Rewrite wikilinks and markdown links pointing to
        <code>{renameLinksPrompt?.oldRel}</code> to use
        <code>{renameLinksPrompt?.newRel}</code>?
      </div>
      <label style="display: flex; align-items: center; gap: 8px; font-size: 12px; cursor: pointer;">
        <input type="checkbox" bind:checked={renameLinksDontAsk} />
        Don't ask again (saved in Settings → Files)
      </label>
      <div style="display: flex; justify-content: flex-end; gap: 8px;">
        <button type="button" class="rn-sel-btn" onclick={() => void resolveRenameLinksPrompt(false)}>
          Skip
        </button>
        <button type="button" class="rn-sel-btn" onclick={() => void resolveRenameLinksPrompt(true)}>
          Update links
        </button>
      </div>
    </div>
  </DialogContent>
</Dialog>

<Dialog bind:open={renameFileOpen}>
  <DialogBackdrop />
  <DialogContent class="rn-command-dialog" data-rn-modal="rename" aria-label="Rename file">
    <form
      class="rn-preset-dialog"
      onsubmit={(event) => {
        event.preventDefault();
        void confirmRenameFile();
      }}
    >
      <DialogTitle>Rename file</DialogTitle>
      <Input
        bind:value={renameFileValue}
        placeholder="File name"
        aria-label="File name"
      />
      <div class="rn-row" style="justify-content: flex-end; gap: 0.4rem;">
        <Button type="button" class="rn-btn-cancel" data-rn-variant="cancel" onclick={() => (renameFileOpen = false)}>
          Cancel
        </Button>
        <Button type="submit" class="rn-btn-done" data-rn-variant="neutral">Rename</Button>
      </div>
    </form>
  </DialogContent>
</Dialog>

<SettingsModal
  bind:open={settingsOpen}
  {vaultPath}
  {entries}
  {vaultFonts}
  {vaultFontFamilies}
  {vaultThemes}
  {vaultSnippets}
  {settings}
  {config}
  onUpdateSettings={handleUpdateSettings}
  onUpdateConfig={onConfigChange}
  onReloadFonts={() => refreshVaultFonts()}
  onReloadThemesAndSnippets={() => refreshVaultThemesAndSnippets()}
  onSaveLayoutPreset={(name: string) => void saveLayoutPreset(name)}
  onApplyLayoutPreset={(preset: LayoutPreset) => void applyLayoutPreset(preset)}
  onDeleteLayoutPreset={(name: string) => void deleteLayoutPreset(name)}
  onOpenVaultManager={() => void openVaultManager()}
  mobile={isMobile}
  settingsDevice={settingsDevice}
  mobileSection={settingsSection}
  onMobileSectionChange={(section) => (settingsSection = section)}
  requestedSection={requestedSettingsSection}
  requestedPluginId={requestedPluginSettingsId}
  onClearNavRequest={() => {
    requestedSettingsSection = null;
    requestedPluginSettingsId = null;
  }}
/>

<Dialog bind:open={vaultManagerOpen}>
  <DialogBackdrop />
  <DialogContent class="rn-vaults-dialog" aria-label="Manage vaults">
    <div class="rn-vaults-shell">
      <header class="rn-settings-header">
        <div>
          <DialogTitle>Vaults</DialogTitle>
          <span class="rn-note-path">Switch, forget, or add a vault.</span>
        </div>
        <DialogClose class="rn-icon-btn" aria-label="Close vaults">
          <X size={16} />
        </DialogClose>
      </header>
      <div class="rn-vaults-list">
        {#each config.recentVaults as vault (vault.path)}
          <div class="rn-vault-row" data-rn-active={vault.path === vaultPath}>
            <button
              type="button"
              class="rn-vault-row-main"
              onclick={() => {
                vaultManagerOpen = false;
                void switchVault(vault.path);
              }}
            >
              <span class="rn-setting-title">{vault.name}</span>
              <span class="rn-note-path">{vault.path}</span>
            </button>
            <button
              type="button"
              class="rn-icon-btn"
              title="Open folder in file manager"
              aria-label={`Open ${vault.name} folder`}
              onclick={() => {
                void invoke("open_folder", { path: vault.path }).catch((err) => {
                  statusMsg = `Failed to open folder: ${String(err)}`;
                });
              }}
            >
              <FolderOpen size={14} />
            </button>
            {#if vault.path === vaultPath}
              <span class="rn-vault-current">Current</span>
            {:else}
              <button
                type="button"
                class="rn-icon-btn"
                title="Remove from recent vaults"
                aria-label={`Remove ${vault.name}`}
                onclick={() => requestForgetVault(vault)}
              >
                <Trash size={14} />
              </button>
            {/if}
          </div>
        {/each}
      </div>
      <footer class="rn-vaults-footer">
        <Button
          class="rn-btn-done"
          data-rn-variant="neutral"
          onclick={() => {
            vaultManagerOpen = false;
            void handleSwitchVault();
          }}
        >
          Add or open a vault…
        </Button>
      </footer>
    </div>
  </DialogContent>
</Dialog>

<AlertDialog bind:open={vaultDeleteConfirmOpen}>
  <AlertDialogBackdrop />
  <AlertDialogContent>
    <AlertDialogTitle>
      {vaultDeleteTarget?.isInternal ? "Delete Permanently?" : "Remove Vault?"}
    </AlertDialogTitle>
    <AlertDialogDescription>
      {#if vaultDeleteTarget?.isInternal}
        The vault "{vaultDeleteTarget.name}" and all its files will be permanently deleted.
      {:else if vaultDeleteTarget}
        "{vaultDeleteTarget.name}" will be removed from your recent vaults list. The folder will still stay on your system.
      {/if}
    </AlertDialogDescription>
    <div class="rn-dialog-actions">
      <AlertDialogClose>
        {#snippet render({ props })}
          <Button {...props} class="rn-btn-cancel" data-rn-variant="cancel">
            Cancel
          </Button>
        {/snippet}
      </AlertDialogClose>
      <Button
        class={vaultDeleteTarget?.isInternal ? "rn-btn-cancel" : "rn-btn-done"}
        data-rn-variant={vaultDeleteTarget?.isInternal ? "cancel" : "neutral"}
        onclick={() => void confirmForgetVault()}
      >
        {vaultDeleteTarget?.isInternal ? "Delete Permanently" : "Remove"}
      </Button>
    </div>
  </AlertDialogContent>
</AlertDialog>

<ShareModal
  {vaultPath}
  {entries}
  deviceName={config.sync.deviceName}
  onClose={closeShareDialog}
  onSwitchVault={(nextCfg) => onConfigChange(nextCfg)}
/>

<Dialog
  open={acceptOfferOpen}
  onOpenChange={(open) => {
    acceptOfferOpen = open;
    if (!open) acceptOfferTarget = null;
  }}
>
  <DialogBackdrop />
  <DialogContent class="rn-vault-accept-dialog" aria-label="Accept shared vault">
    {#if acceptOfferTarget}
      {@const senderName = getPeerDisplayName(
        acceptOfferTarget.ownerNodeId,
        acceptOfferTarget.ownerName
      )}
      <div class="rn-modal-head">
        <DialogTitle>Accept "{acceptOfferTarget.shareName}"</DialogTitle>
        <DialogClose class="rn-icon-btn" aria-label="Close accept vault dialog">
          <X size={16} />
        </DialogClose>
      </div>
      <div class="rn-stack" style="gap: 0.75rem;">
        <p class="rn-note-path">
          Shared by <strong>{senderName}</strong>. Choose how to sync this vault on this device:
        </p>

        <SegmentedControl
          aria-label="Vault accept mode"
          value={acceptOfferMode}
          onValueChange={(val) => {
            if (val === "new-vault" || val === "merge" || val === "subfolder") {
              acceptOfferMode = val;
              acceptOfferError = "";
            }
          }}
        >
          <SegmentedControlIndicator />
          <SegmentedControlItem value="new-vault">New vault</SegmentedControlItem>
          <SegmentedControlItem value="merge">Merge here</SegmentedControlItem>
          <SegmentedControlItem value="subfolder">Subfolder</SegmentedControlItem>
        </SegmentedControl>

        {#if acceptOfferMode === "new-vault"}
          <label class="rn-field">
            <span class="rn-field-label">Vault name</span>
            <Input
              bind:value={acceptVaultName}
              placeholder={acceptOfferTarget.shareName || "Shared Vault"}
            />
          </label>
          <label class="rn-field">
            <span class="rn-field-label">Location</span>
            <div class="rn-row" style="gap: 0.45rem;">
              <Input
                value={acceptParentDir}
                placeholder={acceptDefaultParent || "Default app directory"}
                readonly
                style="flex: 1; min-width: 0;"
              />
              {#if folderPickerAvailable}
                <Button type="button" onclick={pickAcceptParentDir}>
                  Browse…
                </Button>
              {/if}
              {#if acceptParentDir}
                <Button
                  type="button"
                  onclick={() => (acceptParentDir = "")}
                >
                  Reset
                </Button>
              {/if}
            </div>
            <span class="rn-note-path">
              Leave default to store inside Riddlenote's vault directory. No merge conflicts.
            </span>
          </label>
        {:else if acceptOfferMode === "merge"}
          <div class="rn-collab-alert is-warn">
            Files from <strong>{acceptOfferTarget.shareName}</strong> will sync directly into your current vault. Markdown files merge; non-Markdown conflicts save as <code>conflict-&lt;peer&gt;-filename.ext</code>.
          </div>
        {:else}
          <label class="rn-field">
            <span class="rn-field-label">Subfolder inside current vault</span>
            <Input
              bind:value={acceptSubfolder}
              placeholder={`Shared/${acceptOfferTarget.shareName || "Vault"}`}
            />
            <span class="rn-note-path">
              Creates this folder in your current vault and syncs the shared vault inside it.
            </span>
          </label>
        {/if}

        {#if acceptOfferOverlaps.length > 0}
          <div class="rn-collab-alert is-warn">
            <strong>
              {acceptOfferOverlaps.some((o) => o.circular)
                ? "Circular sync dependency detected:"
                : "Overlapping share detected:"}
            </strong>
            <span>
              This path overlaps {acceptOfferOverlaps
                .map((o) => `"${o.share.name}" (${o.existingPath || "vault root"})`)
                .join(", ")}. Confirming will override the conflicting sync state without moving folders on disk.
            </span>
          </div>
        {/if}

        {#if acceptOfferError}
          <div class="rn-collab-alert is-warn">{acceptOfferError}</div>
        {/if}

        <div class="rn-row" style="justify-content: flex-end; gap: 0.45rem;">
          <Button
            type="button"
            class="rn-btn-cancel"
            data-rn-variant="cancel"
            onclick={() => {
              acceptOfferOpen = false;
              acceptOfferTarget = null;
            }}
          >
            Cancel
          </Button>
          <Button
            type="button"
            class="rn-button-accent"
            disabled={acceptOfferBusy}
            onclick={() => void confirmAcceptVaultModal()}
          >
            {#if acceptOfferBusy}
              Setting up…
            {:else if acceptOfferOverlaps.length > 0}
              Override &amp; Sync
            {:else if acceptOfferMode === "new-vault"}
              Create &amp; Sync
            {:else if acceptOfferMode === "merge"}
              Merge &amp; Sync
            {:else}
              Mount &amp; Sync
            {/if}
          </Button>
        </div>
      </div>
    {/if}
  </DialogContent>
</Dialog>

{#snippet notificationsBody()}
  <div class="rn-notif-list">
    {#if notificationCount === 0}
      <div class="rn-side-empty" style="padding: 1rem;">
        <p class="rn-note-path">No pending folder shares or requests.</p>
      </div>
    {/if}

    {#each pendingDeleteNotices as notice (notice.id)}
      {@const senderName = getPeerDisplayName(notice.senderNodeId, notice.senderName)}
      <div class="rn-notif-card">
        <div class="rn-row" style="gap: 0.5rem; align-items: flex-start;">
          <span class="rn-avatar-item is-menu">
            <img
              class="rn-avatar-img"
              src={avatarDataUrl(notice.senderAvatarId, notice.senderNodeId)}
              alt={senderName}
            />
            <span class="rn-avatar-status is-active"></span>
          </span>
          <div style="min-width: 0; flex: 1;">
            <div class="rn-sync-member-name">
              <strong>{senderName}</strong> deleted {notice.isDir ? "folder" : "file"} "{notice.relPath}"
            </div>
            <div class="rn-note-path">
              In {notice.shareName} • Reverse sync paused until you decide
            </div>
            <div class="rn-row" style="margin-top: 0.4rem; gap: 0.35rem;">
              <Button
                class="rn-btn-cancel"
                data-rn-variant="cancel"
                onclick={() => void respondDeleteNotice(vaultPath, notice.id, true)}
              >
                Delete
              </Button>
              <Button
                class="rn-btn-done"
                data-rn-variant="neutral"
                onclick={() => void respondDeleteNotice(vaultPath, notice.id, false)}
              >
                Cancel
              </Button>
            </div>
          </div>
        </div>
      </div>
    {/each}

    {#each pendingRejectedDeletes as rej (`${rej.shareId}:${rej.relPath}`)}
      {@const rejectors = rej.rejectedBy.map((id) => getPeerDisplayName(id, "")).join(", ")}
      <div class="rn-notif-card">
        <div class="rn-row" style="gap: 0.5rem; align-items: flex-start;">
          <div style="min-width: 0; flex: 1;">
            <div class="rn-sync-member-name">
              Delete rejected for {rej.isDir ? "folder" : "file"} "{rej.relPath}"
            </div>
            <div class="rn-note-path">
              In {rej.shareName || "shared space"}{rejectors ? ` • Kept by ${rejectors}` : ""}
            </div>
            <div class="rn-row" style="margin-top: 0.4rem; gap: 0.35rem;">
              <Button
                class="rn-btn-done"
                data-rn-variant="neutral"
                onclick={() => void restoreRejectedDelete(vaultPath, rej.shareId, rej.relPath)}
              >
                Restore {rej.isDir ? "folder" : "file"}
              </Button>
              <Button
                class="rn-btn-cancel"
                data-rn-variant="cancel"
                onclick={() => void dismissRejectedDelete(vaultPath, rej.shareId, rej.relPath)}
              >
                Cancel
              </Button>
            </div>
          </div>
        </div>
      </div>
    {/each}

    {#each pendingShareOffers as offer (offer.id)}
      {@const senderName = getPeerDisplayName(offer.ownerNodeId, offer.ownerName)}
      <div class="rn-notif-card">
        <div class="rn-row" style="gap: 0.5rem; align-items: flex-start;">
          <span class="rn-avatar-item is-menu">
            <img
              class="rn-avatar-img"
              src={avatarDataUrl(offer.ownerAvatarId, offer.ownerNodeId)}
              alt={senderName}
            />
            <span class="rn-avatar-status is-active"></span>
          </span>
          <div style="min-width: 0; flex: 1;">
            <div class="rn-sync-member-name">
              <strong>{senderName}</strong> shared "{offer.shareName}"
            </div>
            <div class="rn-note-path">
              {offer.scope === "folder" ? "Folder" : offer.scope} • {offer.targetPath || offer.shareName}
            </div>
            {#if offer.scope === "folder"}
              <input
                type="text"
                class="rn-inline-input"
                style="margin-top: 0.35rem; width: 100%;"
                placeholder={offer.targetPath || offer.shareName}
                value={offerLocalPaths[offer.id] ?? (offer.targetPath || offer.shareName)}
                oninput={(e) => {
                  offerLocalPaths = {
                    ...offerLocalPaths,
                    [offer.id]: (e.currentTarget as HTMLInputElement).value,
                  };
                }}
              />
            {/if}
            {#if offer.scope !== "vault"}
              {@const itemRoot = offer.scope === "folder" ? (offerLocalPaths[offer.id] ?? (offer.targetPath || offer.shareName)) : ""}
              {@const itemOverlaps = findOverlappingShares({
                shareId: offer.shareId,
                scope: offer.scope,
                localRoot: itemRoot,
                targetPath: offer.targetPath,
                peerNodeIds: [offer.ownerNodeId],
              })}
              {#if itemOverlaps.length > 0}
                <div class="rn-collab-alert is-warn" style="margin-top: 0.35rem; font-size: 0.72rem;">
                  Overlaps {itemOverlaps.map((o) => o.share.name).join(", ")}. Accepting will override the conflicting sync state.
                </div>
              {/if}
              <div class="rn-row" style="margin-top: 0.4rem; gap: 0.35rem;">
                <Button
                  class="rn-button-accent"
                  onclick={() => {
                    const chosen =
                      offerLocalPaths[offer.id] ?? (offer.targetPath || offer.shareName);
                    const supersedeIds = itemOverlaps.map((o) => o.share.id);
                    void respondShareOffer(vaultPath, offer.id, true, chosen, supersedeIds);
                  }}
                >
                  Accept
                </Button>
                <Button
                  class="rn-icon-btn"
                  aria-label="Dismiss"
                  title="Dismiss"
                  onclick={() => void respondShareOffer(vaultPath, offer.id, false)}
                >
                  <Trash size={14} />
                </Button>
              </div>
            {:else}
              <div class="rn-row" style="margin-top: 0.4rem; gap: 0.35rem;">
                <Button
                  class="rn-button-accent"
                  onclick={() => void openAcceptVaultModal(offer)}
                >
                  Accept vault
                </Button>
                <Button
                  class="rn-icon-btn"
                  aria-label="Dismiss"
                  title="Dismiss"
                  onclick={() => void respondShareOffer(vaultPath, offer.id, false)}
                >
                  <Trash size={14} />
                </Button>
              </div>
            {/if}
          </div>
        </div>
      </div>
    {/each}

    {#each pendingPairRequests as req (req.id)}
      {@const senderName = getPeerDisplayName(req.requesterNodeId, req.requesterName)}
      <div class="rn-notif-card">
        <div class="rn-row" style="gap: 0.5rem; align-items: flex-start;">
          <span class="rn-avatar-item is-menu">
            <img
              class="rn-avatar-img"
              src={avatarDataUrl(undefined, req.requesterNodeId)}
              alt={senderName}
            />
          </span>
          <div style="min-width: 0; flex: 1;">
            <div class="rn-sync-member-name">
              <strong>{senderName}</strong> wants to join "{req.shareName}"
            </div>
            <div class="rn-note-path">Code {req.pairingCode}</div>
            <div class="rn-row" style="margin-top: 0.4rem; gap: 0.35rem;">
              <Button
                class="rn-button-accent"
                onclick={() => void respondCollabJoin(vaultPath, req.id, true)}
              >
                Approve
              </Button>
              <Button
                class="rn-btn-cancel"
                data-rn-variant="cancel"
                onclick={() => void respondCollabJoin(vaultPath, req.id, false)}
              >
                Reject
              </Button>
            </div>
          </div>
        </div>
      </div>
    {/each}
  </div>
{/snippet}

<AlertDialog bind:open={exitDialogOpen}>
  <AlertDialogBackdrop />
  <AlertDialogContent>
    <div data-slot="stack">
      <AlertDialogTitle>Exit RiddleNote?</AlertDialogTitle>
      <AlertDialogDescription>
        Press Exit to close the app.
      </AlertDialogDescription>
    </div>
    <div data-slot="row" style="justify-content: flex-end; margin-top: 1rem;">
      <AlertDialogClose class="rn-btn-neutral">Cancel</AlertDialogClose>
      <AlertDialogClose
        data-rn-variant="destructive"
        class="rn-btn-danger"
        value="confirm"
        onclick={() => void exit(0)}
      >
        Exit
      </AlertDialogClose>
    </div>
  </AlertDialogContent>
</AlertDialog>

{#if notificationsOpen}
  {#if isMobile}
    <div
      class="rn-prop-sheet-backdrop"
      role="presentation"
      onclick={() => (notificationsOpen = false)}
      onkeydown={(e) => {
        if (e.key === "Escape") notificationsOpen = false;
      }}
    >
      <div
        class="rn-prop-sheet"
        role="dialog"
        tabindex="-1"
        aria-label="Notifications"
        onclick={(e) => e.stopPropagation()}
        onkeydown={(e) => {
          if (e.key === "Escape") notificationsOpen = false;
        }}
      >
        <div class="rn-prop-sheet-handle" aria-hidden="true"></div>
        <div class="rn-prop-sheet-header">
          <span class="rn-prop-sheet-title">Notifications</span>
        </div>
        <div class="rn-prop-sheet-list">
          {@render notificationsBody()}
        </div>
      </div>
    </div>
  {:else}
    <div
      class="rn-context-menu rn-notif-popover"
      style={`left: ${notifAnchor.left}px; top: ${notifAnchor.top}px; width: 320px; max-height: 400px; overflow-y: auto;`}
      role="dialog"
      tabindex="-1"
      aria-label="Notifications"
      onclick={(e) => e.stopPropagation()}
      onkeydown={(e) => {
        if (e.key === "Escape") notificationsOpen = false;
      }}
    >
      <div class="rn-collab-section-title" style="padding: 0.25rem 0.4rem;">
        Notifications
      </div>
      {@render notificationsBody()}
    </div>
  {/if}
{/if}
