<script lang="ts">
  import { onDestroy, onMount } from "svelte";
  import { MediaQuery } from "svelte/reactivity";
  import { exit, onBackButtonPress } from "@tauri-apps/api/app";
  import { listen } from "@tauri-apps/api/event";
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
  import { Input } from "@ui-sdk/svelte/input";
  import {
    Resizable,
    ResizableHandle,
    ResizablePanel,
  } from "@ui-sdk/svelte/resizable";
  import {
    SegmentedControl,
    SegmentedControlIndicator,
    SegmentedControlItem,
  } from "@ui-sdk/svelte/segmented-control";
  import {
    ArrowsClockwise,
    ArrowsLeftRight,
    Bell,
    CalendarBlank,
    CaretDown,
    CaretRight,
    CirclesThreePlus,
    CloudCheck,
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
    UsersThree,
    X,
  } from "phosphor-svelte";
  import { getCurrent as getDeepLinkUrls, onOpenUrl } from "@tauri-apps/plugin-deep-link";
  import { collabSaveShare } from "$lib/api/collab";
  import type { DirectShareOffer } from "$lib/types";
  import { avatarDataUrl } from "$lib/collab/avatars";
  import {
    beginCollabScan,
    clearPresence,
    closeShareDialog,
    collabStore,
    findOverlappingShares,
    findShareForPath,
    getPeerDisplayName,
    onlinePeerCount,
    openShareDialog,
    refreshCollabState,
    respondCollabJoin,
    respondShareOffer,
    setOpenCollabFile,
    shareLocalRoot,
    shareRelativePath,
    totalKnownPeers,
    upsertPresence,
  } from "$lib/collab/collab.svelte";
  import ShareModal from "./ShareModal.svelte";
  import { clampFixedMenu } from "$lib/utils/clampMenu";
  import {
    closeVault,
    configureSyncOnboarding,
    createVault,
    createVaultEntry,
    deleteVaultEntries,
    forgetVault,
    getDefaultVaultParent,
    listVaultTree,
    moveVaultEntries,
    openVault,
    pickDirectory,
    readVaultFile,
    readVaultSettings,
    renameVaultEntry,
    writeVaultFile,
    writeVaultSettings,
  } from "$lib/api/vault";
  import { VaultIndex } from "$lib/markdown/vaultIndex.svelte";
  import { setDockContext, type DockContext } from "$lib/panels/context";
  import { clearTabDrag } from "$lib/panels/drag.svelte";
  import {
    collectPanes,
    defaultSidebarPane,
    DockLayout,
    makeId,
    makeNoteTab,
    makePane,
    makeViewTab,
    type SerializedLayout,
  } from "$lib/panels/layout.svelte";
  import {
    DOCK_VIEWS,
    DOCK_VIEW_LABELS,
    SIDEBAR_VIEWS,
    type DockTab,
    type DockViewKind,
    type LayoutNode,
    type PaneNode,
  } from "$lib/panels/types";
  import CommandPalette from "./CommandPalette.svelte";
  import DockNode from "./panels/DockNode.svelte";
  import SidebarView from "./panels/views/SidebarView.svelte";
  import SettingsModal from "./SettingsModal.svelte";
  import { clearVaultFonts, loadVaultFonts } from "$lib/styles/vaultFonts";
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
  let expandedDirs = $state<Record<string, boolean>>({ attachments: true });
  let tabs = $state<OpenTab[]>([]);
  let activeNotePath = $state<string | null>(null);
  let viewMode = $state<EditorViewMode>("edit");
  let sidebarOpen = $state(true);
  let colorScheme = $state<"light" | "dark">("dark");

  let newItemMode = $state<"note" | "folder" | null>(null);
  let newItemParent = $state<string>("");
  let newItemName = $state("");

  let renamingEntry = $state<VaultEntry | null>(null);
  let renameValue = $state("");
  let renameFileOpen = $state(false);
  let renameFileTarget = $state<string | null>(null);
  let renameFileValue = $state("");

  let selectedPaths = $state<string[]>([]);
  let leftExplorerMode = $state<"files" | "collab">("files");
  let multiSelectMode = $state(false);
  let longPressTimer: ReturnType<typeof setTimeout> | null = null;
  let selectionAnchor = $state<string | null>(null);
  let draggedPaths = $state<string[]>([]);
  let dropTarget = $state<string | null>(null);

  let deleteTargets = $state<VaultEntry[]>([]);
  let deleteDialogOpen = $state(false);
  let settingsOpen = $state(false);
  let settingsSection = $state<string | null>(null);
  let vaultMenuOpen = $state(false);
  let vaultManagerOpen = $state(false);
  let presetDialogOpen = $state(false);
  let presetName = $state("");
  let settings = $state<VaultSettings>({
    colorScheme: "system",
    accentColor: "#b45309",
    fontSize: 15,
    uiFontSize: 16,
    fontFamily: "JetBrains Mono, IBM Plex Mono, ui-monospace, SFMono-Regular, monospace",
    defaultViewMode: "edit",
    tabSize: 2,
    showProperties: true,
    confirmDelete: true,
    attachmentsFolder: "attachments",
    imagePasteLocation: "same-folder",
    customCss: "",
    layoutPresets: [],
    allowInlineJs: false,
  });

  let fileCtxMenu = $state<{ x: number; y: number; entry: VaultEntry } | null>(null);
  let emptyExplorerCtxMenu = $state<{ x: number; y: number } | null>(null);
  let mobileToolsOpen = $state(false);
  let tabCtxMenu = $state<{ x: number; y: number; paneId: string; tabId: string } | null>(
    null
  );
  let statusMsg = $state("Ready");
  const saveTimers = new Map<string, ReturnType<typeof setTimeout>>();
  const indexTimers = new Map<string, ReturnType<typeof setTimeout>>();

  const layout = new DockLayout();
  const index = new VaultIndex();
  const mobileQuery = new MediaQuery("max-width: 768px");
  const isMobile = $derived(mobileQuery.current);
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
  let mobileView = $state<DockViewKind>("links");
  let navHistory = $state<string[]>([]);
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
        const nextCfg = await createVault(vName, acceptParentDir || null);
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
  let notificationCount = $derived(
    pendingShareOffers.length + pendingPairRequests.length
  );

  let pushedDepth = 0;
  let ignorePopCount = 0;

  let stackDepth = $derived.by(() => {
    let depth = 0;
    if (settingsOpen) depth += 1;
    if (settingsOpen && isMobile && settingsSection) depth += 1;
    if (vaultManagerOpen) depth += 1;
    if (paletteOpen) depth += 1;
    if (presetDialogOpen) depth += 1;
    if (acceptOfferOpen) depth += 1;
    if (collabStore.dialogRequest) depth += 1;
    return depth;
  });

  function popTopModalLayer(): boolean {
    if (leftDrawerOpen || rightDrawerOpen || vaultMenuOpen) {
      leftDrawerOpen = false;
      rightDrawerOpen = false;
      vaultMenuOpen = false;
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
        history.pushState({ rnStack: pushedDepth }, "");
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

  $effect(() => {
    const path = activeNotePath;
    if (!path) return;
    if (navExpected === path) {
      navExpected = null;
      return;
    }
    if (navHistory[navIndex] === path) return;
    const next = navHistory.slice(0, navIndex + 1);
    next.push(path);
    navHistory = next;
    navIndex = next.length - 1;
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

  function goBack() {
    if (navIndex <= 0) return;
    navIndex -= 1;
    navExpected = navHistory[navIndex];
    navigateToNote(navExpected);
  }

  function goForward() {
    if (navIndex >= navHistory.length - 1) return;
    navIndex += 1;
    navExpected = navHistory[navIndex];
    navigateToNote(navExpected);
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

  // The sidebar is the last view pane; never mistake a view opened in the
  // central pane (e.g. the global graph) for the sidebar.
  const sidebarPane = $derived.by(() => {
    for (let index = rawPanes.length - 1; index >= 0; index -= 1) {
      const pane = rawPanes[index];
      if (pane.id === primaryPaneId) continue;
      if (pane.tabs.some((tab) => tab.kind === "view" && tab.view !== "global-graph")) {
        return pane;
      }
    }
    return null;
  });

  function withoutSidebarPane(
    node: LayoutNode,
    sidebarId: string | null
  ): LayoutNode | null {
    if (!sidebarId) return node;
    if (node.type === "pane") {
      return node.id === sidebarId ? null : node;
    }
    const mapped = node.children
      .map((child, index) => ({
        child: withoutSidebarPane(child, sidebarId),
        size: node.sizes[index] ?? 100 / node.children.length,
      }))
      .filter(
        (entry): entry is { child: LayoutNode; size: number } => entry.child !== null
      );
    if (mapped.length === 0) return null;
    if (mapped.length === 1) return mapped[0].child;
    const total = mapped.reduce((sum, entry) => sum + entry.size, 0) || 1;
    return {
      ...node,
      children: mapped.map((entry) => entry.child),
      sizes: mapped.map((entry) => (entry.size / total) * 100),
    };
  }

  let mobileRoot = $derived(
    isMobile
      ? (withoutSidebarPane(layout.root, sidebarPane?.id ?? null) ?? emptyMobilePane)
      : layout.root
  );

  let paletteNotes = $derived(
    entries
      .filter((entry) => !entry.isDir && ["md", "markdown"].includes(entry.ext))
      .map((entry) => entry.relPath)
  );

  const shellPaneId = $derived(
    collectPanes(isMobile ? mobileRoot : layout.root)[0]?.id ?? null
  );
  const rightSidebarOpen = $derived(
    isMobile ? rightDrawerOpen : sidebarPane !== null
  );
  const layoutPresets = $derived<LayoutPreset[]>(settings.layoutPresets ?? []);

  function parseHexRgb(hex: string): [number, number, number] {
    const clean = hex.trim().replace(/^#/, "");
    const full =
      clean.length === 3
        ? clean
            .split("")
            .map((c) => c + c)
            .join("")
        : clean;
    if (!/^[0-9a-fA-F]{6}$/.test(full)) return [180, 83, 9];
    return [
      parseInt(full.slice(0, 2), 16),
      parseInt(full.slice(2, 4), 16),
      parseInt(full.slice(4, 6), 16),
    ];
  }

  function mixRgb(
    base: [number, number, number],
    tint: [number, number, number],
    weight: number
  ): string {
    const r = Math.round(base[0] * (1 - weight) + tint[0] * weight);
    const g = Math.round(base[1] * (1 - weight) + tint[1] * weight);
    const b = Math.round(base[2] * (1 - weight) + tint[2] * weight);
    return `rgb(${r}, ${g}, ${b})`;
  }

  function applyVaultSettings(s: VaultSettings) {
    const root = document.documentElement;
    let resolvedScheme: "light" | "dark";
    if (s.colorScheme === "system") {
      root.removeAttribute("data-color-scheme");
      const prefersDark = window.matchMedia?.("(prefers-color-scheme: dark)").matches;
      resolvedScheme = prefersDark ? "dark" : "light";
    } else {
      root.setAttribute("data-color-scheme", s.colorScheme);
      resolvedScheme = s.colorScheme;
    }
    colorScheme = resolvedScheme;

    const accent = parseHexRgb(s.accentColor);
    const isDark = resolvedScheme === "dark";
    const bg = isDark
      ? mixRgb([20, 19, 17], accent, 0.04)
      : mixRgb([250, 248, 245], accent, 0.03);
    const fg = isDark
      ? mixRgb([237, 233, 226], accent, 0.03)
      : mixRgb([28, 25, 23], accent, 0.04);

    root.style.setProperty("--rn-accent", s.accentColor);
    root.style.setProperty(
      "--rn-accent-soft",
      `rgba(${accent[0]}, ${accent[1]}, ${accent[2]}, ${isDark ? 0.16 : 0.12})`
    );
    root.style.setProperty("--ui-ring", s.accentColor);
    root.style.setProperty("--ui-ring-border", s.accentColor);
    root.style.setProperty("--ui-background", bg);
    root.style.setProperty("--ui-foreground", fg);
    root.style.setProperty("--ui-primary", fg);
    root.style.setProperty("--ui-primary-foreground", bg);
    root.style.setProperty(
      "--rn-surface-elevated",
      isDark
        ? mixRgb([27, 25, 22], accent, 0.05)
        : mixRgb([255, 255, 255], accent, 0.02)
    );
    root.style.setProperty(
      "--rn-surface-sunken",
      isDark
        ? mixRgb([15, 14, 13], accent, 0.04)
        : mixRgb([241, 238, 232], accent, 0.05)
    );
    root.style.setProperty(
      "--ui-muted",
      isDark
        ? mixRgb([34, 31, 28], accent, 0.06)
        : mixRgb([236, 232, 224], accent, 0.06)
    );
    root.style.setProperty(
      "--ui-muted-foreground",
      isDark
        ? mixRgb([156, 149, 139], accent, 0.06)
        : mixRgb([107, 101, 94], accent, 0.06)
    );
    root.style.setProperty(
      "--ui-border",
      isDark
        ? mixRgb([46, 42, 37], accent, 0.08)
        : mixRgb([222, 217, 208], accent, 0.09)
    );
    root.style.setProperty(
      "--ui-input",
      isDark
        ? mixRgb([58, 53, 47], accent, 0.1)
        : mixRgb([210, 204, 194], accent, 0.1)
    );

    root.style.setProperty("--rn-font-sans", s.fontFamily);
    root.style.setProperty("--rn-font-serif", s.fontFamily);
    root.style.setProperty("--rn-font-mono", s.fontFamily);
    root.style.fontSize = `${s.uiFontSize}px`;
    root.style.setProperty("--rn-editor-font-size", `${s.fontSize}px`);

    let styleEl = document.getElementById("rn-user-css") as HTMLStyleElement | null;
    if (!styleEl) {
      styleEl = document.createElement("style");
      styleEl.id = "rn-user-css";
      document.head.appendChild(styleEl);
    }
    styleEl.textContent = s.customCss.trim()
      ? `@layer rn-user {\n${s.customCss}\n}`
      : "";
  }

  async function handleUpdateSettings(next: VaultSettings) {
    settings = next;
    applyVaultSettings(next);
    if (vaultPath) {
      await writeVaultSettings(vaultPath, next);
    }
  }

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
    // Flush the debounced layout save when the window goes away.
    const flush = () => saveLayoutToBrowser();
    const onVisibilityChange = () => {
      if (document.visibilityState === "hidden") {
        flush();
      } else if (document.visibilityState === "visible" && vaultPath) {
        scheduleTreeRefresh();
        scheduleTabReload();
      }
    };
    window.addEventListener("beforeunload", flush);
    window.addEventListener("pagehide", flush);
    document.addEventListener("visibilitychange", onVisibilityChange);
    return () => {
      window.removeEventListener("beforeunload", flush);
      window.removeEventListener("pagehide", flush);
      document.removeEventListener("visibilitychange", onVisibilityChange);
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
      if (event.defaultPrevented || event.touches.length !== 1) {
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
        if (leftDrawerOpen || rightDrawerOpen || vaultMenuOpen) {
          leftDrawerOpen = false;
          rightDrawerOpen = false;
          vaultMenuOpen = false;
          return;
        }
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
        if (canGoBack) {
          try {
            history.back();
          } catch {
            // Ignore opaque-origin history failures.
          }
          return;
        }
        void exit(0);
      });
    } catch {
      // Back-button handling is Android-only.
    }

    unlistenVaultEvents = await listen<string[]>("vault-fs-changed", (event) => {
      const paths = event.payload ?? [];
      if (paths.some((p) => p.includes("/.riddlenote/fonts"))) {
        void refreshVaultFonts();
      }
      if (
        paths.length > 0 &&
        paths.every((p) => p.includes("/.riddlenote/") || p.endsWith("/.riddlenote"))
      ) {
        return;
      }
      scheduleTreeRefresh();
      scheduleTabReload();
    });

    await refreshVaultFonts();

    try {
      if (vaultPath) {
        const loaded = await readVaultSettings(vaultPath);
        settings = loaded;
        viewMode = loaded.defaultViewMode === "preview" ? "preview" : "edit";
        applyVaultSettings(loaded);
      }
    } catch {
      applyVaultSettings(settings);
    }

    await refreshTree();
    await refreshCollabState(
      vaultPath,
      config.sync.deviceName,
      config.sync.avatarId
    );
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
    unlistenCollabEvents = await listen("collab-state-changed", () => {
      if (vaultPath) {
        void refreshCollabState(
          vaultPath,
          config.sync.deviceName,
          config.sync.avatarId
        );
      }
    });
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
      shareName: string;
      updatedFiles: string[];
      mergedFiles: string[];
      pushedFiles?: string[];
      conflictFiles: string[];
      peersContacted: number;
      errors: string[];
    }>("collab-sync-result", (event) => {
      const r = event.payload;
      if (r.errors.length > 0 && r.peersContacted === 0) {
        statusMsg = `Sync ${r.shareName}: offline`;
      } else {
        statusMsg = `Sync ${r.shareName}: ${r.updatedFiles.length} down, ${r.pushedFiles?.length ?? 0} up, ${r.mergedFiles.length} merged`;
      }
    });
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

  async function refreshTree(forceIndex = false) {
    if (!vaultPath) return;
    entries = await listVaultTree(vaultPath);
    void index.load(vaultPath, entries, forceIndex);
  }

  let treeRefreshTimer: ReturnType<typeof setTimeout> | null = null;

  function scheduleTreeRefresh() {
    if (treeRefreshTimer) clearTimeout(treeRefreshTimer);
    treeRefreshTimer = setTimeout(() => {
      treeRefreshTimer = null;
      void refreshTree(true);
    }, 200);
  }

  let tabReloadTimer: ReturnType<typeof setTimeout> | null = null;

  function scheduleTabReload() {
    if (tabReloadTimer) clearTimeout(tabReloadTimer);
    tabReloadTimer = setTimeout(() => {
      tabReloadTimer = null;
      void reloadCleanTabs();
    }, 350);
  }

  const recentLocalWrites = new Map<string, number>();

  async function reloadCleanTabs() {
    if (!vaultPath) return;
    const now = Date.now();
    const next = [...tabs];
    let changed = false;
    for (let i = 0; i < next.length; i++) {
      const tab = next[i];
      if (tab.dirty) continue;
      const lastWrite = recentLocalWrites.get(tab.relPath) ?? 0;
      if (now - lastWrite < 2000) continue;
      const share = findShareForPath(tab.relPath);
      if (share) {
        const shareRel = shareRelativePath(share, tab.relPath);
        const liveWithPeer = collabStore.peerStatuses.some(
          (p) => p.online && p.openFiles?.[share.id] === shareRel
        );
        if (liveWithPeer) continue;
      }
      if (tab.relPath.toLowerCase().endsWith(".pdf")) continue;
      try {
        const content = await readVaultFile(vaultPath, tab.relPath);
        if (content !== tab.content) {
          next[i] = { ...tab, content, savedContent: content };
          index.setContent(tab.relPath, content);
          changed = true;
        }
      } catch {
        // File was removed or renamed; leave the tab as it is.
      }
    }
    if (changed) tabs = next;
  }

  let unlistenVaultEvents: (() => void) | null = null;
  let unlistenCollabEvents: (() => void) | null = null;
  let unlistenCollabPresence: (() => void) | null = null;
  let unlistenCollabJoin: (() => void) | null = null;
  let unlistenCollabSync: (() => void) | null = null;
  let backButtonListener: Awaited<ReturnType<typeof onBackButtonPress>> | null =
    null;

  onDestroy(() => {
    saveLayoutToBrowser();
    unlistenVaultEvents?.();
    unlistenVaultEvents = null;
    unlistenCollabEvents?.();
    unlistenCollabEvents = null;
    unlistenCollabPresence?.();
    unlistenCollabPresence = null;
    unlistenCollabJoin?.();
    unlistenCollabJoin = null;
    unlistenCollabSync?.();
    unlistenCollabSync = null;
    clearPresence();
    clearVaultFonts();
    void backButtonListener?.unregister();
    backButtonListener = null;
    if (treeRefreshTimer) clearTimeout(treeRefreshTimer);
    if (tabReloadTimer) clearTimeout(tabReloadTimer);
    for (const timer of saveTimers.values()) clearTimeout(timer);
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

  async function openFile(relPath: string, paneId = layout.focusedPaneId) {
    const ext = relPath.split(".").pop()?.toLowerCase() ?? "";
    const textExts = ["md", "txt", "html", "htm", "svg", "css", "js", "json", "csv"];
    const isPdf = ext === "pdf";
    if (!textExts.includes(ext) && !isPdf) {
      statusMsg = `Binary asset: ${relPath} (embed via ![[${relPath}]])`;
      return;
    }

    if (!tabs.some((tab) => tab.relPath === relPath)) {
      const content = isPdf ? "" : await readVaultFile(vaultPath, relPath);
      const name = relPath.split("/").pop() ?? relPath;
      tabs = [
        ...tabs,
        { relPath, name, content, savedContent: content, dirty: false },
      ];
      if (!isPdf) {
        index.setContent(relPath, content);
      }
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
      layout.addTab(pane.id, makeNoteTab(relPath));
    }
    activeNotePath = relPath;
    if (ext !== "md") {
      viewMode = "preview";
    }
    if (isMobile) {
      leftDrawerOpen = false;
      rightDrawerOpen = false;
    }
    statusMsg = `Opened ${relPath}`;
  }

  async function persistTab(relPath: string) {
    if (relPath.toLowerCase().endsWith(".pdf")) return;
    const timer = saveTimers.get(relPath);
    if (timer) {
      clearTimeout(timer);
      saveTimers.delete(relPath);
    }
    const target = tabs.find((tab) => tab.relPath === relPath);
    if (!target || !vaultPath || !target.dirty) return;
    const contentToSave = target.content;
    recentLocalWrites.set(relPath, Date.now());
    await writeVaultFile(vaultPath, relPath, contentToSave);
    tabs = tabs.map((tab) =>
      tab.relPath === relPath && tab.content === contentToSave
        ? { ...tab, savedContent: contentToSave, dirty: false }
        : tab
    );
    statusMsg = `Saved ${relPath}`;
  }

  function updateContent(relPath: string, next: string) {
    tabs = tabs.map((tab) =>
      tab.relPath === relPath
        ? { ...tab, content: next, dirty: next !== tab.savedContent }
        : tab
    );
    statusMsg = "Saving…";
    if (!saveTimers.has(relPath)) {
      saveTimers.set(
        relPath,
        setTimeout(() => {
          saveTimers.delete(relPath);
          void persistTab(relPath);
        }, 1200)
      );
    }
    const existingIndexTimer = indexTimers.get(relPath);
    if (existingIndexTimer) clearTimeout(existingIndexTimer);
    indexTimers.set(
      relPath,
      setTimeout(() => {
        index.setContent(relPath, next);
      }, 250)
    );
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
      rightDrawerOpen = !rightDrawerOpen;
      return;
    }
    if (sidebarPane) {
      stashedSidebar = layout.detachPane(sidebarPane.id);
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

  function openView(view: DockViewKind) {
    if (view === "global-graph") {
      openViewInMain(view);
      if (isMobile) {
        leftDrawerOpen = false;
        rightDrawerOpen = false;
      }
      return;
    }
    if (isMobile) {
      mobileView = view;
      rightDrawerOpen = true;
      return;
    }
    const sidebar = ensureSidebarPane();
    const existing = sidebar.tabs.find(
      (tab) => tab.kind === "view" && tab.view === view
    );
    if (existing) layout.setActive(sidebar.id, existing.id);
    else layout.addTab(sidebar.id, makeViewTab(view));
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
      case "action:settings":
        settingsOpen = true;
        break;
      case "action:toggle-theme":
        toggleColorScheme();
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

  function dailyNotePath(date = new Date()): string {
    const stamp = [
      date.getFullYear(),
      String(date.getMonth() + 1).padStart(2, "0"),
      String(date.getDate()).padStart(2, "0"),
    ].join("-");
    return `Daily/${stamp}.md`;
  }

  async function openDailyNote() {
    if (!vaultPath) return;
    const rel = dailyNotePath();
    if (!entries.some((entry) => !entry.isDir && entry.relPath === rel)) {
      try {
        await createVaultEntry(vaultPath, rel, false);
      } catch (error) {
        statusMsg = String(error);
        return;
      }
      await refreshTree();
    }
    await openFile(rel, layout.focusedPaneId);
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

  async function createNote(paneId: string) {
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
      return viewMode;
    },
    setViewMode: (mode) => {
      viewMode = mode;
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
    saveTab: (relPath) => {
      void persistTab(relPath);
    },
    createNote,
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
          const content = await readVaultFile(vaultPath, relPath);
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

  function startCreateEntry(mode: "note" | "folder", parentDir = "") {
    sidebarOpen = true;
    if (parentDir) {
      expandedDirs = { ...expandedDirs, [parentDir]: true };
    }
    newItemMode = mode;
    newItemParent = parentDir;
    newItemName = "";
    fileCtxMenu = null;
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
    tabs = tabs.map((tab) => {
      const nextRel = remapPath(tab.relPath, moved);
      if (nextRel === tab.relPath) return tab;
      return {
        ...tab,
        relPath: nextRel,
        name: nextRel.split("/").pop() ?? nextRel,
      };
    });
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
    fileCtxMenu = null;

    if (e.ctrlKey || e.metaKey || multiSelectMode) {
      if (selectedPaths.includes(entry.relPath)) {
        selectedPaths = selectedPaths.filter((p) => p !== entry.relPath);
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
      if (tab.dirty) await persistTab(tab.relPath);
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
    if (e.dataTransfer) {
      e.dataTransfer.effectAllowed = "move";
      e.dataTransfer.setData("text/plain", sources.join("\n"));
    }
  }

  function handleTreeDragOver(e: DragEvent, targetDir: string) {
    if (!canDropInto(draggedPaths, targetDir)) return;
    e.preventDefault();
    e.stopPropagation();
    dropTarget = targetDir;
    if (e.dataTransfer) {
      e.dataTransfer.dropEffect = "move";
    }
  }

  async function handleTreeDrop(e: DragEvent, targetDir: string) {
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
  }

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
    await deleteVaultEntries(vaultPath, rels);
    for (const tabId of layout.tabIdsMatching(isDeleted)) {
      const isShellPane = layout.findPaneByTab(tabId)?.id === shellPaneId;
      layout.removeTab(tabId, isShellPane, shellPaneId ?? undefined);
    }
    tabs = tabs.filter((tab) => !isDeleted(tab.relPath));
    syncActiveNote();
    selectedPaths = selectedPaths.filter((p) => !isDeleted(p));
    await refreshTree();
    statusMsg =
      targets.length === 1
        ? `Deleted ${targets[0].relPath}`
        : `Deleted ${targets.length} items`;
  }

  function startRename(entry: VaultEntry) {
    fileCtxMenu = null;
    renamingEntry = entry;
    renameValue = entry.name;
  }

  async function confirmRename() {
    if (!renamingEntry || !renameValue.trim()) {
      renamingEntry = null;
      return;
    }
    const oldRel = renamingEntry.relPath;
    const parts = oldRel.split("/");
    parts[parts.length - 1] = renameValue.trim();
    const newRel = parts.join("/");
    if (newRel !== oldRel) {
      await renameVaultEntry(vaultPath, oldRel, newRel);
      applyPathRemapping([{ oldRel, newRel }]);
      await refreshTree();
      statusMsg = `Renamed to ${newRel}`;
    }
    renamingEntry = null;
  }

  function requestRenameFile(relPath: string) {
    renameFileTarget = relPath;
    renameFileValue = relPath.split("/").pop() ?? relPath;
    renameFileOpen = true;
  }

  async function confirmRenameFile() {
    const oldRel = renameFileTarget;
    const trimmed = renameFileValue.trim();
    renameFileOpen = false;
    renameFileTarget = null;
    if (!oldRel || !trimmed) return;
    const parts = oldRel.split("/");
    parts[parts.length - 1] = trimmed;
    const newRel = parts.join("/");
    if (newRel === oldRel) return;
    await renameVaultEntry(vaultPath, oldRel, newRel);
    applyPathRemapping([{ oldRel, newRel }]);
    await refreshTree();
    statusMsg = `Renamed to ${newRel}`;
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
      applyPathRemapping([{ oldRel, newRel }]);
      await refreshTree();
      statusMsg = `Renamed to ${newRel}`;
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
    await navigator.clipboard.writeText(entry.relPath);
    statusMsg = `Copied path: ${entry.relPath}`;
  }

  async function persistWorkspaceBeforeLeave() {
    for (const tab of tabs) {
      if (tab.dirty) await persistTab(tab.relPath);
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

  async function forgetVaultFromList(path: string) {
    try {
      const next = await forgetVault(path);
      onConfigChange(next);
    } catch (error) {
      statusMsg = String(error);
    }
  }

  function handleGlobalKeydown(event: KeyboardEvent) {
    if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "p") {
      event.preventDefault();
      paletteOpen = true;
    } else if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "e") {
      event.preventDefault();
      viewMode = viewMode === "edit" ? "preview" : "edit";
    } else if ((event.ctrlKey || event.metaKey) && event.key === ",") {
      event.preventDefault();
      settingsOpen = !settingsOpen;
    }
  }
  function focusOnMount(node: HTMLInputElement) {
    queueMicrotask(() => node.focus());
  }
</script>

{#snippet inlineNewEntryRow()}
  {#if newItemMode}
    {@const depth = newItemParent ? newItemParent.split("/").length : 0}
    <div
      class="rn-tree-item rn-tree-draft"
      style={`padding-left: ${0.45 + depth * 0.85}rem`}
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
        placeholder={newItemMode === "note" ? "note-name.md" : "folder-name"}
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
        onblur={() => cancelCreateEntry()}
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
        class="rn-button-accent"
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
    fileCtxMenu = null;
    emptyExplorerCtxMenu = null;
    tabCtxMenu = null;
    if (!isMobile) notificationsOpen = false;
    vaultMenuOpen = false;
  }}
  onblur={() => {
    for (const tab of tabs) {
      if (tab.dirty) persistTab(tab.relPath);
    }
  }}
/>

{#snippet shellHeaderLead(paneId: string)}
  {#if paneId === shellPaneId}
    {#if isMobile}
      <button
        type="button"
        class="rn-icon-btn"
        data-rn-active={leftDrawerOpen}
        aria-label="Toggle files panel"
        aria-pressed={leftDrawerOpen}
        title="Toggle files panel"
        onclick={() => (leftDrawerOpen = !leftDrawerOpen)}
      >
        <SidebarSimple size={15} />
      </button>
    {/if}
    <button
      type="button"
      class="rn-icon-btn"
      aria-label="Command palette"
      title="Command palette (Ctrl P)"
      onclick={() => (paletteOpen = true)}
    >
      <MagnifyingGlass size={15} />
    </button>
  {/if}
{/snippet}

{#snippet shellHeaderTrail(paneId: string)}
  {#if paneId === shellPaneId}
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
      <Bell size={15} />
      {#if notificationCount > 0}
        <span class="rn-notif-badge">{notificationCount > 9 ? "9+" : notificationCount}</span>
      {/if}
    </button>
    <button
      type="button"
      class="rn-icon-btn"
      data-rn-active={rightSidebarOpen}
      aria-label="Toggle sidebar views"
      aria-pressed={rightSidebarOpen}
      title="Toggle sidebar views"
      onclick={toggleSidebarViews}
    >
      <SquaresFour size={15} />
    </button>
  {/if}
{/snippet}

{#snippet sidebarFooter()}
  <div class="rn-sidebar-footer">
    <div class="rn-vault-menu-wrap">
      <button
        type="button"
        class="rn-vault-switch"
        aria-haspopup="menu"
        aria-expanded={vaultMenuOpen}
        title={vaultPath}
        onclick={(event) => {
          event.stopPropagation();
          vaultMenuOpen = !vaultMenuOpen;
        }}
      >
        <span class="rn-vault-title">{vaultName}</span>
        <CaretDown size={11} />
      </button>
      {#if vaultMenuOpen}
        <div class="rn-vault-menu" role="menu">
          {#each config.recentVaults as vault (vault.path)}
            <button
              type="button"
              class="rn-vault-menu-item"
              role="menuitem"
              data-rn-active={vault.path === vaultPath}
              onclick={() => void switchVault(vault.path)}
            >
              <span class="rn-vault-menu-name">{vault.name}</span>
              <span class="rn-vault-menu-path">{vault.path}</span>
            </button>
          {/each}
          <div class="rn-ctx-sep"></div>
          <button
            type="button"
            class="rn-ctx-item"
            role="menuitem"
            onclick={() => {
              vaultMenuOpen = false;
              vaultManagerOpen = true;
            }}
          >
            <FolderOpen size={14} />
            <span>Manage vaults</span>
          </button>
        </div>
      {/if}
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
      <Gear size={15} />
    </button>
  </div>
{/snippet}

<div id="rn-workspace" data-rn-chrome-hidden={mobileChromeHidden}>

  <aside id="rn-ribbon" aria-label="Tools">
    <div class="rn-ribbon-group">
      <button
        type="button"
        class="rn-icon-btn"
        data-rn-active={sidebarOpen}
        aria-label="Toggle left sidebar"
        aria-pressed={sidebarOpen}
        title="Toggle left sidebar"
        onclick={() => (sidebarOpen = !sidebarOpen)}
      >
        <SidebarSimple size={15} />
      </button>
      <button
        type="button"
        class="rn-icon-btn"
        data-rn-active={sidebarOpen && leftExplorerMode === "files"}
        title="File Explorer"
        aria-label="File Explorer"
        onclick={() => {
          if (sidebarOpen && leftExplorerMode === "files") {
            sidebarOpen = false;
          } else {
            leftExplorerMode = "files";
            sidebarOpen = true;
          }
        }}
      >
        <Folder size={15} />
      </button>
      <button
        type="button"
        class="rn-icon-btn"
        title="Open today's daily note"
        aria-label="Open today's daily note"
        onclick={() => void openDailyNote()}
      >
        <CalendarBlank size={15} />
      </button>
      <button
        type="button"
        class="rn-icon-btn"
        title="Search (Ctrl P)"
        aria-label="Search"
        onclick={() => (paletteOpen = true)}
      >
        <MagnifyingGlass size={15} />
      </button>
      <button
        type="button"
        class="rn-icon-btn"
        title="Global graph"
        aria-label="Global graph"
        onclick={() => openView("global-graph")}
      >
        <CirclesThreePlus size={15} />
      </button>
      <button
        type="button"
        class="rn-icon-btn"
        data-rn-active={leftExplorerMode === "collab"}
        title="Collab (Shared folders)"
        aria-label="Collab"
        onclick={() => {
          leftExplorerMode = leftExplorerMode === "collab" ? "files" : "collab";
          sidebarOpen = true;
        }}
      >
        <UsersThree size={15} />
      </button>
    </div>
  </aside>

  <Resizable class="rn-resizable-root">
    {#if sidebarOpen && !isMobile}
      <ResizablePanel defaultSize={22} minSize={15} maxSize={45} id="rn-sidebar-left">
        <div class="rn-sidebar-header">
          <div class="rn-row">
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
              title="Share / Collaborate"
              aria-label="Share / Collaborate"
              onclick={() => openShareDialog({ scope: "vault", targetPath: "" })}
            >
              <ShareNetwork size={15} />
            </button>
          </div>
          <button
            type="button"
            class="rn-icon-btn"
            title="Collapse sidebar"
            aria-label="Collapse sidebar"
            onclick={() => (sidebarOpen = false)}
          >
            <SidebarSimple size={15} />
          </button>
        </div>

        {#if selectedPaths.length > 1}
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
                onclick={() => (selectedPaths = [])}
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
          onclick={() => (selectedPaths = [])}
          onkeydown={(e) => {
            if (e.key === "Escape") selectedPaths = [];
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
              style={`padding-left: ${0.45 + depth * 0.85}rem`}
              role="treeitem"
              aria-selected={isSelected || activeNotePath === entry.relPath}
              aria-expanded={entry.isDir ? isExpanded : undefined}
              tabindex="0"
              draggable={renamingEntry?.relPath !== entry.relPath}
              onclick={(e) => handleTreeItemClick(e, entry)}
              onpointerdown={(e) => {
                if (e.pointerType !== "touch" && !isMobile) return;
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
                if (!selectedPaths.includes(entry.relPath)) {
                  selectedPaths = [entry.relPath];
                  selectionAnchor = entry.relPath;
                }
                fileCtxMenu = { x: e.clientX, y: e.clientY, entry };
              }}
              onkeydown={(e) => {
                if (e.key === "Enter") {
                  if (entry.isDir) toggleDir(entry.relPath);
                  else openFile(entry.relPath);
                } else if (e.key === "Delete" && renamingEntry?.relPath !== entry.relPath) {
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
                {:else if entry.ext === "html" || entry.ext === "htm"}
                  <FileHtml size={15} />
                {:else if ["png", "jpg", "jpeg", "gif", "webp", "svg"].includes(entry.ext)}
                  <Image size={15} />
                {:else if ["css", "js", "json", "csv"].includes(entry.ext)}
                  <FileCode size={15} />
                {:else}
                  <FileText size={15} />
                {/if}
              </span>

              {#if renamingEntry?.relPath === entry.relPath}
                <form
                  style="flex: 1; min-width: 0;"
                  onsubmit={(e) => {
                    e.preventDefault();
                    confirmRename();
                  }}
                >
                  <!-- svelte-ignore a11y_autofocus -->
                  <input
                    class="rn-inline-input"
                    bind:value={renameValue}
                    autofocus
                    onclick={(e) => e.stopPropagation()}
                    onblur={confirmRename}
                    onkeydown={(e) => {
                      if (e.key === "Escape") renamingEntry = null;
                    }}
                  />
                </form>
              {:else}
                <span class="rn-tree-label">{entry.name}</span>
              {/if}

              {#if !entry.isDir && entry.ext && entry.ext !== "md"}
                <span class="rn-tree-ext">{entry.ext.toUpperCase()}</span>
              {/if}
            </div>
            {#if newItemMode && newItemParent === entry.relPath}
              {@render inlineNewEntryRow()}
            {/if}
          {/each}
        </div>
        {@render sidebarFooter()}
      </ResizablePanel>

      <ResizableHandle aria-label="Resize vault sidebar" />
    {/if}

    <ResizablePanel defaultSize={sidebarOpen && !isMobile ? 78 : 100} minSize={40} id="rn-main-pane">
      <div class="rn-dock">
        <DockNode
          node={mobileRoot}
          headerLead={shellHeaderLead}
          headerTrail={shellHeaderTrail}
        />
      </div>
    </ResizablePanel>
  </Resizable>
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
        <button
          type="button"
          class="rn-icon-btn"
          data-rn-active={leftExplorerMode === "files"}
          title="File Explorer"
          aria-label="File Explorer"
          onclick={() => (leftExplorerMode = "files")}
        >
          <Folder size={15} />
        </button>
        <button
          type="button"
          class="rn-icon-btn"
          data-rn-active={leftExplorerMode === "collab"}
          title="Collab (Shared folders)"
          aria-label="Collab (Shared folders)"
          onclick={() => (leftExplorerMode = leftExplorerMode === "collab" ? "files" : "collab")}
        >
          <UsersThree size={15} />
        </button>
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
          title="Share / Collaborate"
          aria-label="Share / Collaborate"
          onclick={() => openShareDialog({ scope: "vault", targetPath: "" })}
        >
          <ShareNetwork size={15} />
        </button>
      </div>
      <button
        type="button"
        class="rn-icon-btn"
        title="Collapse drawer"
        aria-label="Collapse drawer"
        onclick={() => (leftDrawerOpen = false)}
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

    <div class="rn-file-tree" role="tree" aria-label="Vault files">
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
          style={`padding-left: ${0.45 + depth * 0.85}rem`}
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
              <FileText size={15} />
            {/if}
          </span>
          <span class="rn-tree-label">{entry.name}</span>
        </div>
        {#if newItemMode && newItemParent === entry.relPath}
          {@render inlineNewEntryRow()}
        {/if}
      {/each}
    </div>
    <div class="rn-mobile-tools-wrap">
      <button
        type="button"
        class="rn-mobile-tools-trigger"
        aria-expanded={mobileToolsOpen}
        onclick={() => (mobileToolsOpen = !mobileToolsOpen)}
      >
        <span class="rn-row">
          <UsersThree size={15} />
          <span>Tools & Collab</span>
        </span>
        <CaretDown size={13} />
      </button>
      {#if mobileToolsOpen}
        <div class="rn-mobile-tools-menu" role="menu">
          <button
            type="button"
            class="rn-ctx-item"
            onclick={() => {
              mobileToolsOpen = false;
              leftDrawerOpen = false;
              void openDailyNote();
            }}
          >
            <CalendarBlank size={15} />
            <span>Daily note</span>
          </button>
          <button
            type="button"
            class="rn-ctx-item"
            onclick={() => {
              mobileToolsOpen = false;
              leftDrawerOpen = false;
              paletteOpen = true;
            }}
          >
            <MagnifyingGlass size={15} />
            <span>Command palette</span>
          </button>
          <button
            type="button"
            class="rn-ctx-item"
            onclick={() => {
              mobileToolsOpen = false;
              leftDrawerOpen = false;
              openView("global-graph");
            }}
          >
            <CirclesThreePlus size={15} />
            <span>Global graph</span>
          </button>
          <button
            type="button"
            class="rn-ctx-item"
            onclick={() => {
              mobileToolsOpen = false;
              leftExplorerMode = leftExplorerMode === "collab" ? "files" : "collab";
              leftDrawerOpen = true;
            }}
          >
            <UsersThree size={15} />
            <span>Collab (Shared folders)</span>
          </button>
          <button
            type="button"
            class="rn-ctx-item"
            onclick={() => {
              mobileToolsOpen = false;
              leftDrawerOpen = false;
              openShareDialog({ scope: "vault", targetPath: "" });
            }}
          >
            <ShareNetwork size={15} />
            <span>Share / Join Iroh</span>
          </button>
        </div>
      {/if}
    </div>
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
      <SidebarView view={mobileView} />
    </div>
    <div class="rn-mobile-right-tabs" role="tablist" aria-label="Sidebar views">
      {#each SIDEBAR_VIEWS as view (view)}
        <button
          type="button"
          role="tab"
          class="rn-mobile-right-tab"
          aria-selected={mobileView === view}
          data-rn-active={mobileView === view}
          onclick={() => (mobileView = view as DockViewKind)}
        >
          {DOCK_VIEW_LABELS[view as DockViewKind]}
        </button>
      {/each}
    </div>
      </aside>
{/if}

<CommandPalette
  bind:open={paletteOpen}
  notes={paletteNotes}
  presets={layoutPresets}
  onAction={runPaletteAction}
/>

<footer id="rn-statusbar" data-rn-chrome-hidden={mobileChromeHidden}>
  <span class="rn-status-msg" title={statusMsg}>{statusMsg}</span>
  <div class="rn-row rn-status-meta">
    <span>{wordCount} words</span>
    <span>•</span>
    {#if totalKnownPeers() > 0}
      {@const online = onlinePeerCount()}
      {@const total = totalKnownPeers()}
      <span
        class="rn-status-sync"
        title={`Iroh: ${online}/${total} online`}
        aria-label={`Iroh: ${online}/${total} online`}
      >
        <UsersThree size={12} />
        <span>{online}/{total}</span>
      </span>
    {:else if collabStore.localNodeId}
      <span
        class="rn-status-sync"
        title="Iroh: Ready (0 peers)"
        aria-label="Iroh: Ready (0 peers)"
      >
        <CloudCheck size={12} />
      </span>
    {:else}
      <span
        class="rn-status-sync"
        title="Iroh: Connecting…"
        aria-label="Iroh: Connecting…"
      >
        <ArrowsClockwise size={12} class="rn-spin" />
      </span>
    {/if}
  </div>
</footer>

{#if collabStore.pendingRequests.some((r) => r.status === "pending")}
  <div class="rn-pairing-toast" role="alert">
    {#each collabStore.pendingRequests.filter((r) => r.status === "pending") as req (req.id)}
      {@const code = req.pairingCode.toUpperCase()}
      <div class="rn-pairing-toast-row">
        <span class="rn-pair-code is-small">
          {code.length > 3 ? `${code.slice(0, 3)}-${code.slice(3)}` : code}
        </span>
        <div class="rn-collab-request-info">
          <strong>{req.requesterName || req.requesterNodeId.slice(0, 8)}</strong>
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

{#if fileCtxMenu}
  {@const item = fileCtxMenu.entry}
  {@const multiSelected = selectedPaths.length > 1 && selectedPaths.includes(item.relPath)}
  {@const topSelected = multiSelected ? topLevelPaths(selectedPaths) : [item.relPath]}
  {@const canMoveRoot = topSelected.some((p) => p.includes("/"))}
  {#if isMobile}
    <button
      type="button"
      class="rn-ctx-backdrop"
      aria-label="Close menu"
      onclick={() => (fileCtxMenu = null)}
    ></button>
  {/if}
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div
    class={isMobile ? "rn-context-menu rn-ctx-bottom-sheet" : "rn-context-menu"}
    style={isMobile ? "" : `left: ${fileCtxMenu.x}px; top: ${fileCtxMenu.y}px;`}
    use:clampFixedMenu={fileCtxMenu}
    role="menu"
    tabindex="-1"
    onclick={(e) => e.stopPropagation()}
    onkeydown={(e) => {
      if (e.key === "Escape") fileCtxMenu = null;
    }}
  >
    {#if !multiSelected}
      <button
        type="button"
        class="rn-ctx-item"
        onclick={() => {
          multiSelectMode = !multiSelectMode;
          if (multiSelectMode && !selectedPaths.includes(item.relPath)) {
            selectedPaths = [...selectedPaths, item.relPath];
          }
          fileCtxMenu = null;
        }}
      >
        <span>{multiSelectMode ? "Exit multi-select" : "Select multiple"}</span>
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
        class="rn-ctx-item rn-ctx-danger"
        onclick={() => requestDeleteEntry(item)}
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
          <span>Open note</span>
        </button>
      {:else}
        <button
          type="button"
          class="rn-ctx-item"
          onclick={() => startCreateEntry("note", item.relPath)}
        >
          <NotePencil size={15} />
          <span>New note here</span>
        </button>
        <button
          type="button"
          class="rn-ctx-item"
          onclick={() => startCreateEntry("folder", item.relPath)}
        >
          <FolderPlus size={15} />
          <span>New folder here</span>
        </button>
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
      <button type="button" class="rn-ctx-item" onclick={() => copyEntryPath(item)}>
        <Copy size={15} />
        <span>Copy path</span>
      </button>
      <button type="button" class="rn-ctx-item" onclick={() => startRename(item)}>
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
        onclick={() => requestDeleteEntry(item)}
      >
        <Trash size={15} />
        <span>Delete</span>
      </button>
    {/if}
  </div>
{/if}

{#if tabCtxMenu}
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div
    class="rn-context-menu"
    style={`left: ${tabCtxMenu.x}px; top: ${tabCtxMenu.y}px;`}
    use:clampFixedMenu={tabCtxMenu}
    role="menu"
    tabindex="-1"
    onclick={(e) => e.stopPropagation()}
    onkeydown={(e) => {
      if (e.key === "Escape") tabCtxMenu = null;
    }}
  >
    <button
      type="button"
      class="rn-ctx-item"
      onclick={() => {
        layout.moveTabToSide(tabCtxMenu!.tabId, tabCtxMenu!.paneId, "right");
        tabCtxMenu = null;
      }}
    >
      <ArrowsLeftRight size={15} />
      <span>Split right</span>
    </button>
    <button
      type="button"
      class="rn-ctx-item"
      onclick={() => {
        layout.moveTabToSide(tabCtxMenu!.tabId, tabCtxMenu!.paneId, "bottom");
        tabCtxMenu = null;
      }}
    >
      <ArrowsLeftRight size={15} style="transform: rotate(90deg);" />
      <span>Split down</span>
    </button>
    <button
      type="button"
      class="rn-ctx-item"
      onclick={() => {
        const sidebar = ensureSidebarPane();
        layout.moveTab(tabCtxMenu!.tabId, sidebar.id);
        tabCtxMenu = null;
      }}
    >
      <LinkSimple size={15} />
      <span>Move to sidebar</span>
    </button>
    <div class="rn-ctx-sep"></div>
    <button
      type="button"
      class="rn-ctx-item rn-ctx-danger"
      onclick={() => {
        const tab = layout.tab(tabCtxMenu!.tabId);
        if (tab) closeTab(tab);
        tabCtxMenu = null;
      }}
    >
      <X size={15} />
      <span>Close</span>
    </button>
  </div>
{/if}

{#if emptyExplorerCtxMenu}
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div
    class="rn-context-menu"
    style={`left: ${emptyExplorerCtxMenu.x}px; top: ${emptyExplorerCtxMenu.y}px;`}
    use:clampFixedMenu={emptyExplorerCtxMenu}
    role="menu"
    tabindex="-1"
    onclick={(e) => e.stopPropagation()}
    onkeydown={(e) => {
      if (e.key === "Escape") emptyExplorerCtxMenu = null;
    }}
  >
    <button
      type="button"
      class="rn-ctx-item"
      onclick={() => {
        emptyExplorerCtxMenu = null;
        startCreateEntry("note");
      }}
    >
      <NotePencil size={15} />
      <span>New note</span>
    </button>
    <button
      type="button"
      class="rn-ctx-item"
      onclick={() => {
        emptyExplorerCtxMenu = null;
        startCreateEntry("folder");
      }}
    >
      <FolderPlus size={15} />
      <span>New folder</span>
    </button>
    <div class="rn-ctx-sep"></div>
    <button
      type="button"
      class="rn-ctx-item"
      onclick={() => {
        emptyExplorerCtxMenu = null;
        openShareDialog({ scope: "vault", targetPath: "" });
      }}
    >
      <ShareNetwork size={15} />
      <span>Share whole vault…</span>
    </button>
    <button
      type="button"
      class="rn-ctx-item"
      onclick={() => {
        emptyExplorerCtxMenu = null;
        openShareDialog({ scope: "vault", targetPath: "", initialTab: "join" });
      }}
    >
      <UsersThree size={15} />
      <span>Join / Scan invite…</span>
    </button>
  </div>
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
      <AlertDialogClose>Cancel</AlertDialogClose>
      <AlertDialogClose data-variant="solid" value="confirm" onclick={confirmDeleteEntry}>
        Delete
      </AlertDialogClose>
    </div>
  </AlertDialogContent>
</AlertDialog>

<Dialog bind:open={presetDialogOpen}>
  <DialogBackdrop />
  <DialogContent class="rn-command-dialog" aria-label="Save layout preset">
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
        <Button type="button" onclick={() => (presetDialogOpen = false)}>
          Cancel
        </Button>
        <Button type="submit" class="rn-button-accent">Save</Button>
      </div>
    </form>
  </DialogContent>
</Dialog>

<Dialog bind:open={renameFileOpen}>
  <DialogBackdrop />
  <DialogContent class="rn-command-dialog" aria-label="Rename file">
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
        <Button type="button" onclick={() => (renameFileOpen = false)}>
          Cancel
        </Button>
        <Button type="submit" class="rn-button-accent">Rename</Button>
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
  {settings}
  {config}
  onUpdateSettings={handleUpdateSettings}
  onUpdateConfig={onConfigChange}
  onReloadFonts={() => refreshVaultFonts()}
  onSaveLayoutPreset={(name: string) => void saveLayoutPreset(name)}
  onApplyLayoutPreset={(preset: LayoutPreset) => void applyLayoutPreset(preset)}
  onDeleteLayoutPreset={(name: string) => void deleteLayoutPreset(name)}
  onOpenVaultManager={() => (vaultManagerOpen = true)}
  mobile={isMobile}
  mobileSection={settingsSection}
  onMobileSectionChange={(section) => (settingsSection = section)}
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
            {#if vault.path === vaultPath}
              <span class="rn-vault-current">Current</span>
            {:else}
              <button
                type="button"
                class="rn-icon-btn"
                title="Remove from recent vaults"
                aria-label={`Remove ${vault.name}`}
                onclick={() => void forgetVaultFromList(vault.path)}
              >
                <Trash size={14} />
              </button>
            {/if}
          </div>
        {/each}
      </div>
      <footer class="rn-vaults-footer">
        <Button
          class="rn-button-accent"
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
  <DialogContent class="rn-command-dialog" aria-label="Accept shared vault">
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
