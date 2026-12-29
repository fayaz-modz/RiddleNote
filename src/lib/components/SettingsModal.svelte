<script lang="ts">
  import { onMount } from "svelte";
  import QRCode from "qrcode";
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
    Select,
    SelectContent,
    SelectItem,
    SelectTrigger,
    SelectValue,
  } from "@ui-sdk/svelte/select";
  import { TimeInput } from "@ui-sdk/svelte/time-input";
  import {
    NumberInput,
    NumberInputControl,
    NumberInputDecrement,
    NumberInputGroup,
    NumberInputIncrement,
  } from "@ui-sdk/svelte/number-input";
  import {
    ColorPicker,
    ColorPickerArea,
    ColorPickerAreaThumb,
    ColorPickerInput,
    ColorPickerSlider,
    ColorPickerSliderThumb,
    ColorPickerSwatch,
  } from "@ui-sdk/svelte/color-picker";
  import { Popover, PopoverContent, PopoverTrigger } from "@ui-sdk/svelte/popover";
  import {
    SegmentedControl,
    SegmentedControlIndicator,
    SegmentedControlItem,
  } from "@ui-sdk/svelte/segmented-control";
  import { Switch, SwitchThumb } from "@ui-sdk/svelte/switch";
  import {
    ArrowLeft,
    ArrowsClockwise,
    CaretLeft,
    CaretRight,
    Check,
    Copy,
    Folder,
    FolderPlus,
    Keyboard,
    MagnifyingGlass,
    Minus,
    Palette,
    PencilSimple,
    Plus,
    PuzzlePiece,
    ShieldCheck,
    SquaresFour,
    Trash,
    UploadSimple,
    X,
  } from "phosphor-svelte";
  import { configureSyncOnboarding, getBackgroundSync, getDeveloperStatus, openBgNotificationSettings, requestBgNotificationPermission, setBackgroundSync, setDeveloperApi, type BackgroundSyncStatus, type DeveloperStatus } from "$lib/api/vault";
  import { AVATARS, avatarDataUrl, resolveAvatar } from "$lib/collab/avatars";
  import { collabStore, refreshCollabState } from "$lib/collab/collab.svelte";
  import { deleteVaultFontFile, uploadVaultFontFiles } from "$lib/styles/vaultFonts";
  import {
    deleteVaultSnippetFile,
    deleteVaultThemeFile,
    saveVaultSnippetText,
    THEME_TEMPLATE_CSS,
    uploadVaultSnippetFiles,
    uploadVaultThemeFiles,
    type VaultSnippet,
    type VaultTheme,
  } from "$lib/styles/vaultThemes";
  import SharePanel from "./SharePanel.svelte";
  import HotkeysSettings from "./HotkeysSettings.svelte";
  import PluginSettingsHost from "./PluginSettingsHost.svelte";
  import { open as openDialog } from "@tauri-apps/plugin-dialog";
  import { loadPluginSettings, savePluginSettings, getPluginSettingsRegistrations, type PluginSettingsRegistration } from "$lib/settings/pluginSettings";
  import { pluginManager } from "$lib/plugins/manager.svelte";
  import { importPluginFolder, removePluginFolder } from "$lib/plugins/diskLoader";
  import type { SettingsDeviceId } from "$lib/settings/layeredSettings";
  import type {
    AppConfig,
    LayoutPreset,
    VaultEntry,
    VaultFontEntry,
    VaultSettings,
  } from "$lib/types";

  interface Props {
    open: boolean;
    vaultPath: string;
    entries: VaultEntry[];
    vaultFonts?: VaultFontEntry[];
    vaultFontFamilies?: string[];
    vaultThemes?: VaultTheme[];
    vaultSnippets?: VaultSnippet[];
    settings: VaultSettings;
    config: AppConfig;
    onUpdateSettings: (next: VaultSettings) => void;
    onUpdateConfig: (next: AppConfig) => void;
    onReloadFonts?: () => Promise<void>;
    onReloadThemesAndSnippets?: () => Promise<void>;
    onSaveLayoutPreset: (name: string) => void;
    onApplyLayoutPreset: (preset: LayoutPreset) => void;
    onDeleteLayoutPreset: (name: string) => void;
    onOpenVaultManager?: () => void;
    mobile?: boolean;
    settingsDevice?: SettingsDeviceId;
    mobileSection?: string | null;
    onMobileSectionChange?: (section: string | null) => void;
    requestedSection?: string | null;
    requestedPluginId?: string | null;
    onClearNavRequest?: () => void;
  }

  let {
    open = $bindable(),
    vaultPath,
    entries,
    vaultFonts = [],
    vaultFontFamilies = [],
    vaultThemes = [],
    vaultSnippets = [],
    settings,
    config,
    onUpdateSettings,
    onUpdateConfig,
    onReloadFonts,
    onReloadThemesAndSnippets,
    onSaveLayoutPreset,
    onApplyLayoutPreset,
    onDeleteLayoutPreset,
    onOpenVaultManager,
    mobile = false,
    settingsDevice = "desktop",
    mobileSection = null,
    onMobileSectionChange,
    requestedSection = null,
    requestedPluginId = null,
    onClearNavRequest,
  }: Props = $props();

  let nodeIdCopied = $state(false);

  type SectionId =
    | "appearance"
    | "editor"
    | "hotkeys"
    | "files"
    | "layout"
    | "security"
    | "developer"
    | "sync"
    | "core-plugins"
    | "community-plugins";
  let vimGuardOpen = $state(false);
  let activeSection = $state<SectionId>("appearance");
  let searchQuery = $state("");
  /** Drill-in subpage within the current section (fonts/themes/snippets). */
  let activePage = $state<string | null>(null);
  let pendingPage = $state<string | null>(null);
  let fontFilter = $state("");
  let searchOpen = $state(false);
  let searchIndex = $state(0);
  /** Snapshot of registered plugin settings UIs (see pluginSettings.ts);
   *  the Community plugins section only exists when this is non-empty. */
  let pluginRegistrations = $state<PluginSettingsRegistration[]>([]);
  $effect(() => {
    if (open) pluginRegistrations = getPluginSettingsRegistrations();
  });
  // Always reopen at the section level (no stale subpage from last visit),
  // which previously made the first mobile back tap look like a no-op.
  $effect(() => {
    if (open) {
      if (requestedPluginId) {
        const isCore = pluginManager.getManifest(requestedPluginId)?.tier === "core";
        const targetSec = isCore ? "core-plugins" : "community-plugins";
        activeSection = targetSec;
        activePage = `plugin:${requestedPluginId}`;
        pendingPage = null;
        if (mobile && onMobileSectionChange) onMobileSectionChange(targetSec);
        onClearNavRequest?.();
        return;
      }
      if (requestedSection) {
        activeSection = requestedSection as SectionId;
        activePage = null;
        pendingPage = null;
        if (mobile && onMobileSectionChange) onMobileSectionChange(requestedSection);
        onClearNavRequest?.();
        return;
      }
      activePage = null;
      pendingPage = null;
    }
  });
  let accentPickerValue = $state("#2563eb");
  $effect(() => {
    accentPickerValue = settings.accentColor || "#2563eb";
  });
  let presetName = $state("");
  let pluginImportError = $state<string | null>(null);
  const corePlugins = $derived(pluginManager.manifests.filter((m) => m.tier === "core"));
  const communityPlugins = $derived(pluginManager.manifests.filter((m) => m.tier !== "core"));
  const corePluginIds = $derived(new Set(corePlugins.map((m) => m.id)));
  const corePluginRegistrations = $derived(
    pluginRegistrations.filter((reg) => corePluginIds.has(reg.id))
  );
  const communityPluginRegistrations = $derived(
    pluginRegistrations.filter((reg) => !corePluginIds.has(reg.id))
  );

  async function handleImportPlugin() {
    pluginImportError = null;
    try {
      const selected = await openDialog({ directory: true, multiple: false, title: "Select plugin folder (containing manifest.json)" });
      if (!selected || typeof selected !== "string") return;
      const manifest = await importPluginFolder(vaultPath, selected);
      pluginManager.registerManifest(manifest);
      await pluginManager.setEnabled(manifest.id, true);
    } catch (err) {
      pluginImportError = err instanceof Error ? err.message : String(err);
    }
  }

  async function handleRemovePlugin(pluginId: string) {
    pluginImportError = null;
    try {
      await pluginManager.unregisterPlugin(pluginId);
      await removePluginFolder(vaultPath, pluginId);
    } catch (err) {
      pluginImportError = err instanceof Error ? err.message : String(err);
    }
  }

  const layoutPresets = $derived(settings.layoutPresets ?? []);

  let deviceName = $state("");
  let avatarId = $state("");
  let inviteTicket = $state("");
  let qrDataUrl = $state("");
  let fontFileInputEl = $state<HTMLInputElement | null>(null);
  let fontUploading = $state(false);
  let fontStatus = $state("");
  let fontError = $state("");

  let themeFileInputEl = $state<HTMLInputElement | null>(null);
  let themeDragOver = $state(false);
  let themeStatus = $state("");
  let themeError = $state("");
  let templateCopied = $state(false);

  // Developer options: embedded daemon API server (Settings > Developer).
  let devStatus = $state<DeveloperStatus | null>(null);
  let devBind = $state("0.0.0.0:7432");
  let devBusy = $state(false);

  async function refreshDevStatus() {
    try {
      devStatus = await getDeveloperStatus();
      devBind = devStatus.bind;
    } catch {
      // Keep previous state; the section still renders defaults.
    }
    if (isAndroid) await refreshBgStatus();
  }

  async function toggleDevApi(checked: boolean) {
    if (devBusy) return;
    devBusy = true;
    try {
      devStatus = await setDeveloperApi(checked, devBind.trim() || null);
      devBind = devStatus.bind;
    } catch {
      await refreshDevStatus();
    } finally {
      devBusy = false;
    }
  }

  function devDashboardUrl(): string {
    const actual = devStatus?.actualBind ?? devStatus?.bind ?? "";
    return "http://" + actual.replace(/^0\.0\.0\.0/, "127.0.0.1") + "/dashboard";
  }

  // Android background sync (foreground service + schedule).
  const isAndroid =
    typeof navigator !== "undefined" && /Android/i.test(navigator.userAgent);
  let bgStatus = $state<BackgroundSyncStatus | null>(null);
  let bgMode = $state("always");
  let bgTimeLocal = $state<string | null>("22:00");
  let bgWindowDur = $state<number | null>(6);
  let bgPeriodMins = $state<number | null>(60);
  let bgPeriodWindow = $state<number | null>(1);
  let bgServiceEnabled = $state(false);
  let bgBusy = $state(false);
  let bgNotifPromptOpen = $state(false);
  let bgNotifDeniedOpen = $state(false);
  let bgPendingEnable = $state(false);
  const BG_MODES = [
    { value: "always", label: "Always" },
    { value: "scheduled", label: "Daily window" },
    { value: "periodic", label: "Periodic" },
  ];

  $effect(() => {
    if (!open || !isAndroid) return;
    const onFocus = () => void refreshBgStatus();
    const onVisibility = () => {
      if (document.visibilityState === "visible") void refreshBgStatus();
    };
    window.addEventListener("focus", onFocus);
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      window.removeEventListener("focus", onFocus);
      document.removeEventListener("visibilitychange", onVisibility);
    };
  });

  async function handleToggleBgService(checked: boolean) {
    if (!checked) {
      bgServiceEnabled = false;
      return;
    }
    await refreshBgStatus();
    if (!bgStatus || bgStatus.notificationPermission) {
      bgServiceEnabled = true;
      return;
    }
    bgPendingEnable = true;
    if (bgStatus.notificationPermissionStatus === "denied") {
      bgNotifDeniedOpen = true;
    } else {
      bgNotifPromptOpen = true;
    }
  }

  function openBgNotificationPrompt(forEnable = false) {
    bgPendingEnable = forEnable;
    if (bgStatus?.notificationPermissionStatus === "denied") {
      bgNotifDeniedOpen = true;
    } else {
      bgNotifPromptOpen = true;
    }
  }

  async function confirmBgNotificationPrompt() {
    bgNotifPromptOpen = false;
    const shouldEnable = bgPendingEnable;
    bgPendingEnable = false;
    try {
      const res = await requestBgNotificationPermission();
      await refreshBgStatus();
      if (res.granted) {
        if (shouldEnable) bgServiceEnabled = true;
      } else if (res.status === "denied") {
        bgNotifDeniedOpen = true;
      }
    } catch {
      await refreshBgStatus();
    }
  }

  async function handleOpenBgNotificationSettings() {
    bgNotifDeniedOpen = false;
    bgPendingEnable = false;
    await openBgNotificationSettings();
  }

  function utcMinsToLocalTime(utcMins: number): string {
    const offset = new Date().getTimezoneOffset();
    const local = ((utcMins - offset) % 1440 + 1440) % 1440;
    const hh = String(Math.floor(local / 60)).padStart(2, "0");
    const mm = String(local % 60).padStart(2, "0");
    return `${hh}:${mm}`;
  }

  async function refreshBgStatus() {
    try {
      bgStatus = await getBackgroundSync();
      bgMode = bgStatus.mode;
      bgTimeLocal = utcMinsToLocalTime(bgStatus.windowStartUtcMins);
      bgWindowDur = bgStatus.windowDurationMins;
      bgPeriodMins = bgStatus.periodicIntervalMins;
      bgPeriodWindow = bgStatus.periodicWindowMins;
      bgServiceEnabled = bgStatus.serviceEnabled;
    } catch {
      // Keep previous values.
    }
  }

  async function saveBgSync() {
    if (bgBusy) return;
    bgBusy = true;
    try {
      const [h, m] = (bgTimeLocal ?? "22:00").split(":").map(Number);
      const localMins = (h || 0) * 60 + (m || 0);
      const utcMins =
        ((localMins + new Date().getTimezoneOffset()) % 1440 + 1440) % 1440;
      bgStatus = await setBackgroundSync({
        mode: bgMode,
        windowStartUtcMins: utcMins,
        windowDurationMins: Math.max(1, bgWindowDur ?? 1),
        periodicIntervalMins: Math.max(1, bgPeriodMins ?? 60),
        periodicWindowMins: Math.max(1, bgPeriodWindow ?? 1),
        serviceEnabled: bgServiceEnabled,
      });
    } catch {
      await refreshBgStatus();
    } finally {
      bgBusy = false;
    }
  }

  let snippetFileInputEl = $state<HTMLInputElement | null>(null);
  let snippetDragOver = $state(false);
  let snippetStatus = $state("");
  let snippetError = $state("");
  let editingSnippet = $state<{ fileName: string; css: string; isNew: boolean } | null>(null);

  $effect(() => {
    deviceName = config.sync.deviceName;
    avatarId =
      config.sync.avatarId ||
      resolveAvatar(undefined, collabStore.localNodeId || config.sync.localNodeId).id;
  });

  $effect(() => {
    const nodeId = collabStore.localNodeId || config.sync.localNodeId;
    const device = config.sync.deviceName;
    if (!nodeId) {
      qrDataUrl = "";
      return;
    }
    const payload = JSON.stringify({
      nodeId,
      device,
      protocol: "riddlenote-iroh-v1",
    });
    void QRCode.toDataURL(payload, { width: 220, margin: 1 })
      .then((url) => (qrDataUrl = url))
      .catch(() => (qrDataUrl = ""));
  });

  interface SettingsSectionDef {
    id: SectionId;
    label: string;
    keywords: string;
  }

  const BASE_SECTIONS: SettingsSectionDef[] = [
    {
      id: "appearance",
      label: "Appearance",
      keywords: "theme color scheme dark light accent font size custom css",
    },
    {
      id: "editor",
      label: "Editor",
      keywords: "edit preview mode tab size properties frontmatter vim",
    },
    {
      id: "hotkeys",
      label: "Hotkeys",
      keywords: "hotkeys shortcuts keybindings keyboard format bold italic plugins",
    },
    {
      id: "files",
      label: "Files & Links",
      keywords: "attachments folder delete confirm",
    },
    {
      id: "layout",
      label: "Layout presets",
      keywords: "layout panels dock tabs preset workspace save restore split",
    },
    {
      id: "security",
      label: "Security",
      keywords: "javascript js html script iframe sandbox security inline",
    },
    {
      id: "developer",
      label: "Developer options",
      keywords: "developer devtools console inspect debug quick menu api mcp daemon server dashboard token bind",
    },
    {
      id: "sync",
      label: "Sync & Devices",
      keywords: "iroh qr code pair device peer ticket",
    },
  ];

  const sections = $derived<SettingsSectionDef[]>([
    ...BASE_SECTIONS,
    {
      id: "core-plugins" as SectionId,
      label: "Core plugins",
      keywords: "core main built-in plugins typst",
    },
    {
      id: "community-plugins" as SectionId,
      label: "Community plugins",
      keywords: "plugins community extensions third-party import",
    },
  ]);

  const displaySection = $derived<SectionId>(
    mobile && mobileSection
      ? ((sections.some((section) => section.id === mobileSection)
          ? mobileSection
          : "appearance") as SectionId)
      : activeSection
  );

  const displaySectionLabel = $derived(
    sections.find((s) => s.id === displaySection)?.label ?? "Settings"
  );

  const PAGE_LABELS: Record<string, string> = {
    "fonts-ui": "Interface font",
    "fonts-text": "Text font",
    "fonts-mono": "Monospace font",
    "fonts-manage": "Custom fonts",
    themes: "Themes",
    snippets: "CSS snippets",
  };

  // Changing section resets the subpage — unless a search jump just
  // requested one (pendingPage), applied when the section flips.
  $effect(() => {
    if (open && displaySection === "developer") {
      void refreshDevStatus();
    }
  });

  let lastDisplaySection: SectionId | null = null;
  $effect(() => {
    const sec = displaySection;
    if (lastDisplaySection !== null && sec !== lastDisplaySection) {
      activePage = pendingPage;
      pendingPage = null;
    }
    lastDisplaySection = sec;
  });

  $effect(() => {
    void activePage;
    fontFilter = "";
  });

  let lastSettingsBackAt = 0;
  function handleSettingsBack(source: "pointer" | "click" = "click") {
    // The button listens on both pointerdown and click; ignore the click
    // that belongs to a tap already handled on pointerdown.
    const now = Date.now();
    if (source === "click" && now - lastSettingsBackAt < 600) return;
    lastSettingsBackAt = now;
    if (activePage) {
      activePage = null;
      pendingPage = null;
    } else if (mobile) {
      onMobileSectionChange?.(null);
    }
  }

  interface SettingSearchItem {
    id: string;
    label: string;
    section: SectionId;
    page?: string | null;
    anchor?: string;
    keywords: string;
    isSection?: boolean;
  }


  const STATIC_SETTING_SEARCH_ITEMS: SettingSearchItem[] = [
    { id: "color-scheme", label: "Base color scheme", section: "appearance", anchor: "color-scheme", keywords: "dark light system palette mode" },
    { id: "accent-color", label: "Accent color override", section: "appearance", anchor: "accent-color", keywords: "primary color picker accent" },
    { id: "font-ui", label: "Interface font", section: "appearance", page: "fonts-ui", keywords: "font ui sans chrome sidebar monospace" },
    { id: "font-text", label: "Text font", section: "appearance", page: "fonts-text", keywords: "font text serif reading editing prose" },
    { id: "font-mono", label: "Monospace font", section: "appearance", page: "fonts-mono", keywords: "font mono monospace code editor" },
    { id: "font-ui-size", label: "Interface font size", section: "appearance", anchor: "ui-font-size", keywords: "font size ui scale chrome zoom" },
    { id: "font-size", label: "Note font size", section: "appearance", anchor: "font-size", keywords: "font size editor reading zoom text" },
    { id: "custom-fonts", label: "Custom fonts", section: "appearance", page: "fonts-manage", keywords: "upload vault fonts ttf otf woff css files" },
    { id: "themes", label: "Themes", section: "appearance", page: "themes", anchor: "themes", keywords: "theme css import upload manage default" },
    { id: "snippets", label: "CSS snippets", section: "appearance", page: "snippets", keywords: "custom css snippets overrides tweaks user" },
    { id: "custom-css", label: "Inline CSS", section: "appearance", page: "snippets", anchor: "custom-css", keywords: "custom css inline overrides rn-user" },
    { id: "default-view-mode", label: "Default view mode", section: "editor", anchor: "default-view-mode", keywords: "edit preview live mode opening notes" },
    { id: "show-properties", label: "Show document properties", section: "editor", anchor: "show-properties", keywords: "properties frontmatter header yaml tags" },
    { id: "tab-size", label: "Tab size", section: "editor", anchor: "tab-size", keywords: "indent spaces tab editor" },
    { id: "vim-mode", label: "Vim mode", section: "editor", anchor: "vim-mode", keywords: "vim modal keybindings normal insert esc :q :wq" },
    { id: "hotkeys-manage", label: "Manage hotkeys", section: "hotkeys", keywords: "hotkeys shortcuts keybindings keyboard plugins format" },
    { id: "confirm-delete", label: "Confirm file deletion", section: "files", anchor: "confirm-delete", keywords: "delete confirm prompt remove files" },
    { id: "attachments-folder", label: "Attachments folder", section: "files", anchor: "attachments-folder", keywords: "attachments folder embedded html media pdf" },
    { id: "image-paste-location", label: "Pasted image location", section: "files", anchor: "image-paste-location", keywords: "paste image attachments folder clipboard" },
    { id: "layout-presets", label: "Layout presets", section: "layout", anchor: "layout-presets", keywords: "layout panels dock tabs preset workspace save restore split" },
    { id: "allow-js", label: "Enable JavaScript in notes", section: "security", anchor: "allow-js", keywords: "javascript js html script iframe sandbox security inline" },
    { id: "node-id", label: "Persistent Iroh Node ID", section: "sync", anchor: "node-id", keywords: "iroh node id qr code pair device ticket" },
    { id: "device-name", label: "Device name", section: "sync", anchor: "node-id", keywords: "device name avatar profile" },
    { id: "vault-sync", label: "Vault Sync", section: "sync", anchor: "vault-sync", keywords: "sync share devices peers vault folder" },
    { id: "paired-devices", label: "Paired devices", section: "sync", anchor: "paired-devices", keywords: "paired devices peers trusted" },
  ];

  const settingSearchItems = $derived<SettingSearchItem[]>([
    ...sections.map((s) => ({
      id: `section-${s.id}`,
      label: s.label,
      section: s.id,
      keywords: s.keywords,
      isSection: true,
    })),
    ...STATIC_SETTING_SEARCH_ITEMS,
    ...pluginRegistrations.flatMap((reg) =>
      (reg.searchItems ?? []).map((si) => ({
        id: `plugin-search-${reg.id}-${si.label}`,
        label: si.label,
        section: (corePluginIds.has(reg.id) ? "core-plugins" : "community-plugins") as SectionId,
        page: `plugin:${reg.id}`,
        keywords: si.keywords,
      }))
    ),
  ]);

  const activePageLabel = $derived.by(() => {
    if (!activePage) return displaySectionLabel;
    if (activePage.startsWith("plugin:")) {
      return (
        pluginRegistrations.find((r) => r.id === activePage!.slice("plugin:".length))?.name ??
        "Community plugins"
      );
    }
    return PAGE_LABELS[activePage] ?? displaySectionLabel;
  });

  const searchResults = $derived.by(() => {
    const q = searchQuery.trim().toLowerCase();
    if (!q) return [] as SettingSearchItem[];
    const tokens = q.split(/\s+/);
    return settingSearchItems
      .map((item) => {
        const hay = `${item.label} ${item.keywords}`.toLowerCase();
        if (!tokens.every((t) => hay.includes(t))) return null;
        const labelL = item.label.toLowerCase();
        let score = tokens.every((t) => labelL.includes(t)) ? 2 : 0;
        if (labelL.startsWith(q)) score += 2;
        return { item, score };
      })
      .filter((r): r is { item: SettingSearchItem; score: number } => r !== null)
      .sort((a, b) => b.score - a.score || a.item.label.localeCompare(b.item.label))
      .slice(0, 8)
      .map((r) => r.item);
  });

  $effect(() => {
    void searchQuery;
    searchIndex = 0;
  });

  function jumpToSetting(item: SettingSearchItem) {
    searchOpen = false;
    searchQuery = "";
    pendingPage = item.page ?? null;
    activePage = item.page ?? null;
    if (mobile) {
      onMobileSectionChange?.(item.section);
    } else {
      activeSection = item.section;
    }
    if (item.anchor) {
      const anchor = item.anchor;
      setTimeout(() => {
        const el = document.querySelector<HTMLElement>(`[data-setting-id="${anchor}"]`);
        if (!el) return;
        el.scrollIntoView({ behavior: "smooth", block: "center" });
        el.classList.add("rn-setting-flash");
        setTimeout(() => el.classList.remove("rn-setting-flash"), 1800);
      }, 90);
    }
  }

  function onSearchKeydown(e: KeyboardEvent) {
    if (e.key === "Escape") {
      searchOpen = false;
      (e.currentTarget as HTMLInputElement).blur();
    } else if (e.key === "ArrowDown") {
      e.preventDefault();
      searchOpen = true;
      searchIndex = Math.min(searchIndex + 1, Math.max(0, searchResults.length - 1));
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      searchIndex = Math.max(0, searchIndex - 1);
    } else if (e.key === "Enter") {
      const item = searchResults[searchIndex];
      if (item) jumpToSetting(item);
    }
  }

  function patchSettings(partial: Partial<VaultSettings>) {
    onUpdateSettings({ ...settings, ...partial });
  }

  async function saveSyncConfig() {
    const next = await configureSyncOnboarding({
      enabled: true,
      deviceName,
      avatarId,
      inviteTicket: inviteTicket.trim() || undefined,
    });
    inviteTicket = "";
    onUpdateConfig(next);
    if (vaultPath) {
      await refreshCollabState(vaultPath, next.sync.deviceName, next.sync.avatarId);
    }
  }

  function formatFontBytes(bytes: number): string {
    if (bytes < 1024) return `${bytes} B`;
    if (bytes < 1024 * 1024) return `${Math.round(bytes / 1024)} KB`;
    return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  }

  const fontPresetOptions = $derived.by(() => {
    const list = new Set<string>(["JetBrains Mono"]);
    for (const fam of vaultFontFamilies) list.add(fam);
    return Array.from(list);
  });

  type FontSlot = "ui" | "text" | "mono";
  const FONT_SLOT_DEFS: Record<
    FontSlot,
    { key: "uiFontFamily" | "textFontFamily" | "monoFontFamily"; label: string }
  > = {
    ui: { key: "uiFontFamily", label: "Interface font" },
    text: { key: "textFontFamily", label: "Text font" },
    mono: { key: "monoFontFamily", label: "Monospace font" },
  };

  function fontSlotSpecific(slot: FontSlot): string {
    return settings[FONT_SLOT_DEFS[slot].key]?.trim() || "";
  }

  function fontSlotEffective(slot: FontSlot): string {
    return fontSlotSpecific(slot) || settings.fontFamily || "";
  }

  function fontSlotDisplay(slot: FontSlot): string {
    const eff = fontSlotEffective(slot);
    if (!eff) return "JetBrains Mono";
    return eff.split(",")[0].trim().replace(/^["']|["']$/g, "") || "JetBrains Mono";
  }

  function applyFontSlot(slot: FontSlot, family: string | null) {
    const key = FONT_SLOT_DEFS[slot].key;
    if (family === null) {
      patchSettings({ [key]: "" } as Partial<VaultSettings>);
      return;
    }
    const quoted = /\s/.test(family) ? `"${family}"` : family;
    patchSettings({
      [key]: `${quoted}, "JetBrains Mono", ui-monospace, monospace`,
    } as Partial<VaultSettings>);
  }

  function currentThemeLabel(): string {
    if (!settings.activeTheme) return "RiddleNote Default";
    const found = vaultThemes.find(
      (t) => t.fileName === settings.activeTheme || t.meta.id === settings.activeTheme
    );
    return found ? found.meta.name : settings.activeTheme;
  }

  async function handleThemeFilesSelected(files: FileList | File[] | null) {
    if (!files || files.length === 0 || !vaultPath) return;
    themeStatus = "";
    themeError = "";
    try {
      const { uploaded, rejected } = await uploadVaultThemeFiles(vaultPath, files);
      await onReloadThemesAndSnippets?.();
      if (uploaded.length > 0) {
        if (uploaded.length === 1) {
          patchSettings({ activeTheme: uploaded[0].fileName });
        }
        themeStatus = `Installed theme: ${uploaded.map((u) => u.name).join(", ")}`;
      }
      if (rejected.length > 0) {
        themeError = rejected.map((r) => `${r.fileName}: ${r.reason}`).join(" • ");
      }
    } catch (e) {
      themeError = `Theme import failed: ${String(e)}`;
    } finally {
      if (themeFileInputEl) themeFileInputEl.value = "";
    }
  }

  async function removeVaultTheme(theme: VaultTheme) {
    if (!vaultPath) return;
    themeStatus = "";
    themeError = "";
    try {
      await deleteVaultThemeFile(vaultPath, theme.relPath);
      if (
        settings.activeTheme === theme.fileName ||
        settings.activeTheme === theme.meta.id
      ) {
        patchSettings({ activeTheme: "" });
      }
      await onReloadThemesAndSnippets?.();
      themeStatus = `Removed ${theme.meta.name}`;
    } catch (e) {
      themeError = `Could not remove ${theme.fileName}: ${String(e)}`;
    }
  }

  async function copyThemeTemplate() {
    try {
      await navigator.clipboard.writeText(THEME_TEMPLATE_CSS);
      templateCopied = true;
      setTimeout(() => (templateCopied = false), 1800);
    } catch {
      // Ignore clipboard failure.
    }
  }

  async function handleSnippetFilesSelected(files: FileList | File[] | null) {
    if (!files || files.length === 0 || !vaultPath) return;
    snippetStatus = "";
    snippetError = "";
    try {
      const { uploaded, rejected } = await uploadVaultSnippetFiles(vaultPath, files);
      await onReloadThemesAndSnippets?.();
      if (uploaded.length > 0) {
        const current = new Set(settings.enabledSnippets ?? []);
        for (const name of uploaded) current.add(name);
        patchSettings({ enabledSnippets: Array.from(current) });
        snippetStatus = `Added snippet(s): ${uploaded.join(", ")}`;
      }
      if (rejected.length > 0) {
        snippetError = rejected.map((r) => `${r.fileName}: ${r.reason}`).join(" • ");
      }
    } catch (e) {
      snippetError = `Snippet import failed: ${String(e)}`;
    } finally {
      if (snippetFileInputEl) snippetFileInputEl.value = "";
    }
  }

  function toggleSnippetEnabled(fileName: string, enabled: boolean) {
    const next = new Set(settings.enabledSnippets ?? []);
    if (enabled) next.add(fileName);
    else next.delete(fileName);
    patchSettings({ enabledSnippets: Array.from(next) });
  }

  async function saveEditedSnippet() {
    if (!vaultPath || !editingSnippet) return;
    snippetStatus = "";
    snippetError = "";
    try {
      const savedName = await saveVaultSnippetText(
        vaultPath,
        editingSnippet.fileName,
        editingSnippet.css
      );
      await onReloadThemesAndSnippets?.();
      if (editingSnippet.isNew) {
        const next = new Set(settings.enabledSnippets ?? []);
        next.add(savedName);
        patchSettings({ enabledSnippets: Array.from(next) });
      }
      snippetStatus = `Saved ${savedName}`;
      editingSnippet = null;
    } catch (e) {
      snippetError = String(e);
    }
  }

  async function removeVaultSnippet(snippet: VaultSnippet) {
    if (!vaultPath) return;
    snippetStatus = "";
    snippetError = "";
    try {
      await deleteVaultSnippetFile(vaultPath, snippet.relPath);
      const next = (settings.enabledSnippets ?? []).filter(
        (name) => name !== snippet.fileName
      );
      if (next.length !== (settings.enabledSnippets ?? []).length) {
        patchSettings({ enabledSnippets: next });
      }
      await onReloadThemesAndSnippets?.();
      snippetStatus = `Removed ${snippet.fileName}`;
    } catch (e) {
      snippetError = `Could not remove ${snippet.fileName}: ${String(e)}`;
    }
  }

  async function handleFontFilesSelected(files: FileList | null) {
    if (!files || files.length === 0 || !vaultPath) return;
    fontUploading = true;
    fontStatus = "";
    fontError = "";
    try {
      const { uploaded, skipped } = await uploadVaultFontFiles(vaultPath, files);
      await onReloadFonts?.();
      if (uploaded.length > 0) {
        fontStatus = `Uploaded ${uploaded.join(", ")} to .riddlenote/fonts/`;
      }
      if (skipped.length > 0) {
        fontError = `Unsupported file(s): ${skipped.join(", ")} (use .ttf, .otf, .woff, .woff2, or .css)`;
      }
    } catch (e) {
      fontError = `Upload failed: ${String(e)}`;
    } finally {
      fontUploading = false;
      if (fontFileInputEl) fontFileInputEl.value = "";
    }
  }

  async function removeVaultFont(entry: VaultFontEntry) {
    if (!vaultPath) return;
    fontStatus = "";
    fontError = "";
    try {
      await deleteVaultFontFile(vaultPath, entry.relPath);
      await onReloadFonts?.();
      fontStatus = `Removed ${entry.name}`;
    } catch (e) {
      fontError = `Could not remove ${entry.name}: ${String(e)}`;
    }
  }
</script>

{#snippet pluginSettingsPage(pid: string)}
  {@const reg = pluginRegistrations.find((r) => r.id === pid)}
  {@const manifest = pluginManager.getManifest(pid)}
  <div class="rn-settings-group">
    <div class="rn-setting-row rn-setting-col">
      {#if reg?.component}
        {@const PluginSettingsComponent = reg.component}
        <PluginSettingsComponent
          vaultPath={vaultPath}
          device={settingsDevice}
          pluginId={reg.id}
          storage={{
            load: () => loadPluginSettings(vaultPath, reg.id, settingsDevice),
            save: (partial: Record<string, unknown>) =>
              savePluginSettings(vaultPath, reg.id, settingsDevice, partial),
          }}
        />
      {:else if manifest?.hasSettings}
        <PluginSettingsHost pluginId={manifest.id} />
      {:else}
        <p class="rn-setting-desc">No extra settings available.</p>
      {/if}
    </div>
  </div>
{/snippet}

{#snippet pluginManifestRow(manifest: (typeof pluginManager.manifests)[number], removable: boolean)}
  {@const enabled = pluginManager.isEnabled(manifest.id)}
  {@const hasSettings = manifest.hasSettings || pluginRegistrations.some((r) => r.id === manifest.id)}
  <div class="rn-setting-row rn-plugin-row" data-rn-enabled={enabled}>
    <div class="rn-setting-info rn-plugin-info">
      <div class="rn-plugin-title-line">
        <span class="rn-setting-label rn-plugin-name">{manifest.name}</span>
        <span class="rn-plugin-version">v{manifest.version}</span>
      </div>
      {#if manifest.description}
        <div class="rn-setting-desc rn-plugin-desc">{manifest.description}</div>
      {/if}
    </div>
    <div class="rn-plugin-actions">
      {#if hasSettings && enabled}
        <Button size="sm" variant="outline" onclick={() => { activePage = `plugin:${manifest.id}`; }}>
          Settings
        </Button>
      {/if}
      {#if removable}
        <Button
          size="sm"
          variant="ghost"
          class="rn-plugin-remove-btn"
          title={`Remove ${manifest.name}`}
          aria-label={`Remove ${manifest.name}`}
          onclick={() => void handleRemovePlugin(manifest.id)}
        >
          <Trash size={14} weight="regular" />
        </Button>
      {/if}
      <Switch
        checked={enabled}
        onCheckedChange={(checked) => {
          void pluginManager.setEnabled(manifest.id, checked);
        }}
      >
        <SwitchThumb />
      </Switch>
    </div>
  </div>
{/snippet}

{#snippet sectionIcon(id: SectionId)}
  {#if id === "appearance"}
    <Palette size={15} />
  {:else if id === "editor"}
    <PencilSimple size={15} />
  {:else if id === "hotkeys"}
    <Keyboard size={15} />
  {:else if id === "files"}
    <Folder size={15} />
  {:else if id === "layout"}
    <SquaresFour size={15} />
  {:else if id === "security"}
    <ShieldCheck size={15} />
  {:else if id === "core-plugins"}
    <SquaresFour size={15} />
  {:else if id === "community-plugins"}
    <PuzzlePiece size={15} />
  {:else}
    <ArrowsClockwise size={15} />
  {/if}
{/snippet}

{#snippet settingsNavRow(title: string, desc: string, value: string, page: string)}
  <button
    type="button"
    class="rn-setting-row rn-setting-navrow"
    onclick={() => (activePage = page)}
  >
    <span class="rn-setting-navrow-text">
      <span class="rn-setting-title">{title}</span>
      <span class="rn-setting-desc">{desc}</span>
    </span>
    <span class="rn-setting-navrow-value">
      <span class="rn-note-path">{value}</span>
    </span>
    <CaretRight size={14} class="rn-setting-navrow-icon" />
  </button>
{/snippet}

{#snippet fontPickerPage(slot: FontSlot)}
  {@const def = FONT_SLOT_DEFS[slot]}
  {@const specific = fontSlotSpecific(slot)}
  {@const display = fontSlotDisplay(slot)}
  <div class="rn-settings-group">
    <p class="rn-setting-desc rn-font-picker-status">
      {#if specific}
        Custom font applied: <strong style={`font-family: ${fontSlotEffective(slot)}`}>{display}</strong>
      {:else}
        No custom font is applied right now. Add one below.
      {/if}
    </p>
    <div class="rn-font-picker">
      <div class="rn-font-picker-search">
        <MagnifyingGlass size={14} />
        <input
          class="rn-font-picker-input"
          placeholder="Enter font name..."
          aria-label={`Filter ${def.label} fonts`}
          bind:value={fontFilter}
        />
      </div>
      {#if fontFilter.trim() && !fontPresetOptions.some((f) => f.toLowerCase() === fontFilter.trim().toLowerCase())}
        <button
          type="button"
          class="rn-font-picker-item"
          style={`font-family: "${fontFilter.trim().replace(/"/g, "")}"`}
          onclick={() => applyFontSlot(slot, fontFilter.trim())}
        >
          <span>Use “{fontFilter.trim()}”</span>
        </button>
      {/if}
      {#each fontPresetOptions.filter((f) => !fontFilter.trim() || f.toLowerCase().includes(fontFilter.trim().toLowerCase())) as family (family)}
        <button
          type="button"
          class="rn-font-picker-item"
          class:is-active={display === family}
          style={`font-family: "${family}"`}
          onclick={() => applyFontSlot(slot, family)}
        >
          <span>{family}</span>
          {#if display === family}<Check size={14} />{/if}
        </button>
      {/each}
      {#if specific}
        <button
          type="button"
          class="rn-font-picker-item rn-font-picker-reset"
          onclick={() => applyFontSlot(slot, null)}
        >
          <span>Reset to default (JetBrains Mono)</span>
        </button>
      {/if}
    </div>
  </div>
{/snippet}

{#snippet searchResultsList(inline: boolean)}
  {#if searchOpen && searchQuery.trim()}
    <div
      class="rn-settings-search-results"
      class:is-inline={inline}
      role="listbox"
      aria-label="Setting search results"
    >
      {#if searchResults.length === 0}
        <div class="rn-settings-search-empty">No settings match “{searchQuery.trim()}”</div>
      {:else}
        {#each searchResults as item, idx (item.id)}
          <button
            type="button"
            class="rn-settings-search-result"
            class:is-active={idx === searchIndex}
            role="option"
            aria-selected={idx === searchIndex}
            onmouseenter={() => (searchIndex = idx)}
            onclick={() => jumpToSetting(item)}
          >
            <span class="rn-settings-search-result-icon">{@render sectionIcon(item.section)}</span>
            <span class="rn-settings-search-result-text">
              <span class="rn-settings-search-result-label">{item.label}</span>
              {#if !item.isSection}
                <span class="rn-settings-search-result-section">
                  {sections.find((s) => s.id === item.section)?.label}
                </span>
              {/if}
            </span>
          </button>
        {/each}
      {/if}
    </div>
  {/if}
{/snippet}

<Dialog bind:open>
  <DialogBackdrop />
  <DialogContent class="rn-settings-dialog" data-rn-modal="settings" aria-label="Vault Settings">
    {#if mobile && !mobileSection}
      <div class="rn-settings-mobile-index">
        <header class="rn-settings-header">
          <DialogTitle>Settings</DialogTitle>
          <DialogClose class="rn-icon-btn" aria-label="Close settings">
            <X size={16} />
          </DialogClose>
        </header>
        <div class="rn-settings-mobile-search">
          <div class="rn-settings-search">
            <MagnifyingGlass size={14} />
            <input
              class="rn-settings-search-input"
              placeholder="Search settings…"
              bind:value={searchQuery}
              aria-label="Search settings"
              onfocus={() => (searchOpen = true)}
              oninput={() => (searchOpen = true)}
              onkeydown={onSearchKeydown}
            />
          </div>
        </div>
        <div class="rn-settings-scroll">
          {#if searchQuery.trim()}
            {@render searchResultsList(true)}
          {:else}
            {#each sections as sec (sec.id)}
              {#if sec.id === "core-plugins"}
                <div class="rn-settings-nav-group">Plugins</div>
              {/if}
              <button
                type="button"
                class="rn-settings-index-item"
                onclick={() => {
                  activePage = null;
                  pendingPage = null;
                  onMobileSectionChange?.(sec.id);
                }}
              >
                <span class="rn-row">
                  {@render sectionIcon(sec.id)}
                  <span>{sec.label}</span>
                </span>
                <CaretRight size={14} />
              </button>
            {/each}
          {/if}
        </div>
      </div>
    {:else}
    <div class="rn-settings-shell">
      {#if !mobile}
      <aside class="rn-settings-nav">
        <div class="rn-settings-search">
          <MagnifyingGlass size={14} />
          <input
            class="rn-settings-search-input"
            placeholder="Search settings…"
            bind:value={searchQuery}
            aria-label="Search settings"
            onfocus={() => (searchOpen = true)}
            oninput={() => (searchOpen = true)}
            onkeydown={onSearchKeydown}
          />
          {@render searchResultsList(false)}
        </div>

        <div class="rn-settings-nav-group">Options</div>
        {#each sections as sec (sec.id)}
          {#if sec.id === "core-plugins"}
            <div class="rn-settings-nav-group">Plugins</div>
          {/if}
          <button
            type="button"
            class="rn-settings-nav-item"
            data-rn-active={activeSection === sec.id}
            onclick={() => {
              activeSection = sec.id;
              activePage = null;
              pendingPage = null;
            }}
          >
            {@render sectionIcon(sec.id)}
            <span>{sec.label}</span>
          </button>
        {/each}
      </aside>
      {/if}

      <div class="rn-settings-body">
        <header class="rn-settings-header">
          <div class="rn-row">
            {#if activePage || mobile}
              <button
                type="button"
                class="rn-icon-btn"
                aria-label={activePage ? `Back to ${displaySectionLabel}` : "Back to settings"}
                title="Back"
                onpointerdown={() => handleSettingsBack("pointer")}
                onclick={() => handleSettingsBack("click")}
              >
                {#if activePage}
                  <CaretLeft size={16} />
                {:else}
                  <ArrowLeft size={16} />
                {/if}
              </button>
            {/if}
            <div>
              <DialogTitle>{activePageLabel}</DialogTitle>
              {#if !activePage}
                <span class="rn-note-path">Synced via .riddlenote/settings.json</span>
              {/if}
            </div>
          </div>
          <DialogClose class="rn-icon-btn" aria-label="Close settings">
            <X size={16} />
          </DialogClose>
        </header>

        <div class="rn-settings-scroll">
{#if displaySection === "appearance"}
          {#if activePage === "fonts-ui"}
            {@render fontPickerPage("ui")}
          {:else if activePage === "fonts-text"}
            {@render fontPickerPage("text")}
          {:else if activePage === "fonts-mono"}
            {@render fontPickerPage("mono")}
          {:else if activePage === "fonts-manage"}
            <div class="rn-settings-group">
              <div class="rn-setting-row rn-setting-col">
                <div class="rn-row-between" style="flex-wrap: wrap; gap: 0.75rem;">
                  <div style="min-width: 0; flex: 1 1 180px;">
                    <div class="rn-setting-title">Vault fonts (.riddlenote/fonts/)</div>
                    <div class="rn-setting-desc">
                      Upload .ttf, .otf, .woff, .woff2 font files and .css stylesheets to load them across devices.
                    </div>
                  </div>
                  <input
                    bind:this={fontFileInputEl}
                    type="file"
                    multiple
                    accept=".ttf,.otf,.woff,.woff2,.css"
                    hidden
                    onchange={(e) =>
                      void handleFontFilesSelected((e.currentTarget as HTMLInputElement).files)
                    }
                  />
                  <Button
                    disabled={fontUploading}
                    onclick={() => fontFileInputEl?.click()}
                  >
                    <UploadSimple size={14} />
                    <span>{fontUploading ? "Uploading…" : "Upload fonts / CSS"}</span>
                  </Button>
                </div>

                {#if fontError}
                  <div class="rn-collab-alert is-error" style="margin-bottom: 0;">{fontError}</div>
                {/if}
                {#if fontStatus}
                  <div class="rn-collab-alert is-ok" style="margin-bottom: 0;">{fontStatus}</div>
                {/if}

                {#if vaultFonts.length > 0}
                  <div class="rn-font-files-list">
                    {#each vaultFonts as font (font.relPath)}
                      <div class="rn-font-file-row">
                        <span class="rn-font-file-name">{font.name}</span>
                        <span class="rn-font-file-meta">
                          {font.ext.toUpperCase()} • {formatFontBytes(font.size)}
                        </span>
                        <button
                          type="button"
                          class="rn-icon-btn"
                          title={`Delete ${font.name}`}
                          aria-label={`Delete ${font.name}`}
                          onclick={() => void removeVaultFont(font)}
                        >
                          <Trash size={13} />
                        </button>
                      </div>
                    {/each}
                  </div>
                {/if}
              </div>
            </div>
          {:else if activePage === "themes"}
            <div class="rn-settings-group">
              <div class="rn-setting-row rn-setting-col">
                <div
                  class="rn-theme-dropzone"
                  class:is-dragover={themeDragOver}
                  role="region"
                  aria-label="Themes (.riddlenote/themes/)"
                  ondragover={(e) => {
                    e.preventDefault();
                    themeDragOver = true;
                  }}
                  ondragleave={() => (themeDragOver = false)}
                  ondrop={(e) => {
                    e.preventDefault();
                    themeDragOver = false;
                    void handleThemeFilesSelected(e.dataTransfer?.files ?? null);
                  }}
                >
                  <div class="rn-theme-dropzone-head">
                    <div style="min-width: 0; flex: 1 1 200px;">
                      <div class="rn-setting-title">Themes (.riddlenote/themes/)</div>
                      <div class="rn-setting-desc">
                        Drag &amp; drop a single .css theme file with a top multiline YAML comment (/* name: ... */).
                      </div>
                    </div>
                    <div class="rn-row" style="flex-wrap: wrap; gap: 0.35rem;">
                      <input
                        bind:this={themeFileInputEl}
                        type="file"
                        multiple
                        accept=".css"
                        hidden
                        onchange={(e) =>
                          void handleThemeFilesSelected((e.currentTarget as HTMLInputElement).files)
                        }
                      />
                      <Button
                        class="rn-btn-neutral"
                        data-rn-variant="neutral"
                        onclick={() => themeFileInputEl?.click()}
                      >
                        <UploadSimple size={14} />
                        <span>Import theme</span>
                      </Button>
                      <Button onclick={() => void copyThemeTemplate()}>
                        {#if templateCopied}
                          <Check size={14} />
                          <span>Copied template</span>
                        {:else}
                          <Copy size={14} />
                          <span>Template</span>
                        {/if}
                      </Button>
                      <button
                        type="button"
                        class="rn-icon-btn"
                        title="Reload themes"
                        aria-label="Reload themes"
                        onclick={() => void onReloadThemesAndSnippets?.()}
                      >
                        <ArrowsClockwise size={14} />
                      </button>
                    </div>
                  </div>

                  {#if themeError}
                    <div class="rn-collab-alert is-error" style="margin-bottom: 0;">{themeError}</div>
                  {/if}
                  {#if themeStatus}
                    <div class="rn-collab-alert is-ok" style="margin-bottom: 0;">{themeStatus}</div>
                  {/if}

                  <div class="rn-theme-list">
                    <div class="rn-theme-card" class:is-active={!settings.activeTheme}>
                      <div class="rn-theme-card-top">
                        <span class="rn-theme-card-title">RiddleNote Default</span>
                        {#if !settings.activeTheme}
                          <span class="rn-theme-badge is-active">Active</span>
                        {:else}
                          <span class="rn-theme-badge">Built-in</span>
                        {/if}
                      </div>
                      <div class="rn-theme-meta">
                        Neutral whites, grays, and blacks with semantic element colors.
                      </div>
                      <div class="rn-theme-card-actions">
                        <span class="rn-note-path">Light &amp; Dark</span>
                        {#if settings.activeTheme}
                          <Button
                            class="rn-btn-neutral"
                            data-rn-variant="neutral"
                            onclick={() => patchSettings({ activeTheme: "" })}
                          >
                            Apply
                          </Button>
                        {/if}
                      </div>
                    </div>

                    {#each vaultThemes as theme (theme.relPath)}
                      {@const isActive =
                        theme.valid &&
                        (settings.activeTheme === theme.fileName ||
                          settings.activeTheme === theme.meta.id)}
                      <div
                        class="rn-theme-card"
                        class:is-active={isActive}
                        class:is-invalid={!theme.valid}
                      >
                        <div class="rn-theme-card-top">
                          <span class="rn-theme-card-title" title={theme.meta.name}>
                            {theme.meta.name}
                          </span>
                          {#if isActive}
                            <span class="rn-theme-badge is-active">Active</span>
                          {:else if theme.meta.version}
                            <span class="rn-theme-badge">v{theme.meta.version}</span>
                          {/if}
                        </div>
                        {#if theme.valid}
                          <div class="rn-theme-meta">
                            {#if theme.meta.description}
                              {theme.meta.description}
                            {:else}
                              {theme.fileName}
                            {/if}
                          </div>
                        {:else}
                          <div class="rn-theme-meta" style="color: var(--rn-red);">
                            {theme.error}
                          </div>
                        {/if}
                        <div class="rn-theme-card-actions">
                          <span class="rn-note-path">
                            {theme.meta.author ? `${theme.meta.author} • ` : ""}{theme.meta.mode === "light" ? "Light" : theme.meta.mode === "dark" ? "Dark" : "Light & Dark"}
                          </span>
                          <div class="rn-row" style="gap: 0.25rem;">
                            {#if theme.valid && !isActive}
                              <Button
                                class="rn-btn-neutral"
                                data-rn-variant="neutral"
                                onclick={() => patchSettings({ activeTheme: theme.fileName })}
                              >
                                Apply
                              </Button>
                            {/if}
                            <button
                              type="button"
                              class="rn-icon-btn"
                              title={`Delete ${theme.fileName}`}
                              aria-label={`Delete ${theme.fileName}`}
                              onclick={() => void removeVaultTheme(theme)}
                            >
                              <Trash size={13} />
                            </button>
                          </div>
                        </div>
                      </div>
                    {/each}
                  </div>
                </div>
              </div>            </div>
          {:else if activePage === "snippets"}
            <div class="rn-settings-group">
              <div class="rn-setting-row rn-setting-col">
                <div
                  class="rn-theme-dropzone"
                  class:is-dragover={snippetDragOver}
                  role="region"
                  aria-label="Custom CSS snippets (.riddlenote/snippets/)"
                  ondragover={(e) => {
                    e.preventDefault();
                    snippetDragOver = true;
                  }}
                  ondragleave={() => (snippetDragOver = false)}
                  ondrop={(e) => {
                    e.preventDefault();
                    snippetDragOver = false;
                    void handleSnippetFilesSelected(e.dataTransfer?.files ?? null);
                  }}
                >
                  <div class="rn-theme-dropzone-head">
                    <div style="min-width: 0; flex: 1 1 200px;">
                      <div class="rn-setting-title">Custom CSS snippets (.riddlenote/snippets/)</div>
                      <div class="rn-setting-desc">
                        Add or drop .css snippet files to toggle individual overrides above themes and plugins (@layer rn-user).
                      </div>
                    </div>
                    <div class="rn-row" style="flex-wrap: wrap; gap: 0.35rem;">
                      <input
                        bind:this={snippetFileInputEl}
                        type="file"
                        multiple
                        accept=".css"
                        hidden
                        onchange={(e) =>
                          void handleSnippetFilesSelected((e.currentTarget as HTMLInputElement).files)
                        }
                      />
                      <Button
                        class="rn-btn-neutral"
                        data-rn-variant="neutral"
                        onclick={() => snippetFileInputEl?.click()}
                      >
                        <UploadSimple size={14} />
                        <span>Add CSS file</span>
                      </Button>
                      <Button
                        onclick={() =>
                          (editingSnippet = {
                            fileName: `snippet-${vaultSnippets.length + 1}.css`,
                            css: "/* Custom CSS snippet */\n",
                            isNew: true,
                          })
                        }
                      >
                        <Plus size={14} />
                        <span>New snippet</span>
                      </Button>
                      <button
                        type="button"
                        class="rn-icon-btn"
                        title="Reload snippets"
                        aria-label="Reload snippets"
                        onclick={() => void onReloadThemesAndSnippets?.()}
                      >
                        <ArrowsClockwise size={14} />
                      </button>
                    </div>
                  </div>

                  {#if snippetError}
                    <div class="rn-collab-alert is-error" style="margin-bottom: 0;">{snippetError}</div>
                  {/if}
                  {#if snippetStatus}
                    <div class="rn-collab-alert is-ok" style="margin-bottom: 0;">{snippetStatus}</div>
                  {/if}

                  {#if editingSnippet}
                    <div class="rn-theme-card" style="gap: 0.5rem;">
                      <div class="rn-row-between" style="flex-wrap: wrap; gap: 0.4rem;">
                        <Input
                          class="rn-setting-control"
                          value={editingSnippet.fileName}
                          readonly={!editingSnippet.isNew}
                          aria-label="Snippet filename"
                          onchange={(e) => {
                            if (editingSnippet) {
                              editingSnippet = {
                                ...editingSnippet,
                                fileName: (e.currentTarget as HTMLInputElement).value,
                              };
                            }
                          }}
                        />
                        <div class="rn-row" style="gap: 0.35rem;">
                          <Button
                            class="rn-btn-cancel"
                            data-rn-variant="cancel"
                            onclick={() => (editingSnippet = null)}
                          >
                            Cancel
                          </Button>
                          <Button
                            class="rn-btn-done"
                            data-rn-variant="neutral"
                            onclick={() => void saveEditedSnippet()}
                          >
                            Save
                          </Button>
                        </div>
                      </div>
                      <textarea
                        class="rn-settings-css-box"
                        rows="5"
                        aria-label="Snippet CSS editor"
                        bind:value={editingSnippet.css}
                      ></textarea>
                    </div>
                  {/if}

                  {#if vaultSnippets.length > 0}
                    <div class="rn-snippet-list">
                      {#each vaultSnippets as snippet (snippet.relPath)}
                        {@const enabled = (settings.enabledSnippets ?? []).includes(snippet.fileName)}
                        <div class="rn-snippet-row">
                          <div class="rn-snippet-info">
                            <span class="rn-snippet-name">{snippet.name}</span>
                            <span class="rn-snippet-file">
                              {snippet.fileName} • {formatFontBytes(snippet.size)}
                              {snippet.description ? ` — ${snippet.description}` : ""}
                            </span>
                          </div>
                          <div class="rn-snippet-actions">
                            <button
                              type="button"
                              class="rn-icon-btn"
                              title={`Edit ${snippet.fileName}`}
                              aria-label={`Edit ${snippet.fileName}`}
                              onclick={() =>
                                (editingSnippet = {
                                  fileName: snippet.fileName,
                                  css: snippet.css,
                                  isNew: false,
                                })
                              }
                            >
                              <PencilSimple size={13} />
                            </button>
                            <button
                              type="button"
                              class="rn-icon-btn"
                              title={`Delete ${snippet.fileName}`}
                              aria-label={`Delete ${snippet.fileName}`}
                              onclick={() => void removeVaultSnippet(snippet)}
                            >
                              <Trash size={13} />
                            </button>
                            <Switch
                              aria-label={`Toggle ${snippet.fileName}`}
                              checked={enabled}
                              onCheckedChange={(checked) =>
                                toggleSnippetEnabled(snippet.fileName, checked)
                              }
                            >
                              <SwitchThumb />
                            </Switch>
                          </div>
                        </div>
                      {/each}
                    </div>
                  {:else if !editingSnippet}
                    <span class="rn-note-path">No CSS snippets in .riddlenote/snippets/ yet.</span>
                  {/if}
                </div>
              </div>

              <div class="rn-setting-row rn-setting-col">
                <div>
                  <div class="rn-setting-title">Inline CSS (@layer rn-user)</div>
                  <div class="rn-setting-desc">
                    Quick inline overrides applied after themes and snippet files. Syncs with your vault.
                  </div>
                </div>
                <textarea
                  class="rn-settings-css-box"
                  rows="4"
                  placeholder="/* e.g. .cm-rn-h1 &#123; color: var(--rn-blue); &#125; */"
                  value={settings.customCss}
                  onchange={(e) =>
                    patchSettings({
                      customCss: (e.currentTarget as HTMLTextAreaElement).value,
                    })
                  }
                ></textarea>
              </div>            </div>
          {:else}
            <div class="rn-settings-group">
              <div data-setting-id="color-scheme" class="rn-setting-row">
                <div>
                  <div class="rn-setting-title">Base color scheme</div>
                  <div class="rn-setting-desc">
                    Choose RiddleNote's default light or dark palette.
                  </div>
                </div>
                <SegmentedControl
                  aria-label="Color scheme"
                  value={settings.colorScheme}
                  onValueChange={(val) => {
                    if (val === "system" || val === "light" || val === "dark") {
                      patchSettings({ colorScheme: val });
                    }
                  }}
                >
                  <SegmentedControlIndicator />
                  <SegmentedControlItem value="system">System</SegmentedControlItem>
                  <SegmentedControlItem value="light">Light</SegmentedControlItem>
                  <SegmentedControlItem value="dark">Dark</SegmentedControlItem>
                </SegmentedControl>
              </div>

              <div data-setting-id="accent-color" class="rn-setting-row">
                <div>
                  <div class="rn-setting-title">Accent color override</div>
                  <div class="rn-setting-desc">
                    Optional primary accent override (used rarely for primary CTAs and focus rings).
                  </div>
                </div>
                <div class="rn-row rn-accent-control">
                  <ColorPicker
                    class="rn-accent-color-picker"
                    aria-label="Accent color"
                    space="hsv"
                    format="hex"
                    bind:value={accentPickerValue}
                    onValueCommit={(value) => patchSettings({ accentColor: value })}
                  >
                    <Popover>
                      <PopoverTrigger aria-label="Open accent color picker" class="rn-accent-swatch-trigger">
                        <ColorPickerSwatch />
                      </PopoverTrigger>
                      <PopoverContent class="rn-accent-picker-popover">
                        <ColorPickerArea class="rn-accent-picker-area">
                          <ColorPickerAreaThumb class="rn-accent-picker-thumb" />
                        </ColorPickerArea>
                        <ColorPickerSlider channel="hue" class="rn-accent-picker-slider">
                          <ColorPickerSliderThumb class="rn-accent-picker-thumb" />
                        </ColorPickerSlider>
                        <ColorPickerInput aria-label="Accent color hex" class="rn-accent-picker-input" />
                      </PopoverContent>
                    </Popover>
                  </ColorPicker>
                  {#if settings.accentColor}
                    <code class="rn-mono">{settings.accentColor}</code>
                    <Button
                      class="rn-btn-cancel"
                      data-rn-variant="cancel"
                      onclick={() => patchSettings({ accentColor: "" })}
                    >
                      Reset
                    </Button>
                  {:else}
                    <span class="rn-note-path">Theme default</span>
                  {/if}
                </div>
              </div>


              <button
                type="button"
                class="rn-setting-row rn-setting-navrow"
                data-setting-id="themes-nav"
                onclick={() => (activePage = "themes")}
              >
                <span class="rn-setting-navrow-text">
                  <span class="rn-setting-title">Themes</span>
                  <span class="rn-setting-desc">Manage installed themes and browse community themes.</span>
                </span>
                <span class="rn-setting-navrow-value">
                  <span class="rn-note-path">{currentThemeLabel()}</span>
                  <CaretRight size={14} />
                </span>
              </button>
              <button
                type="button"
                class="rn-setting-row rn-setting-navrow"
                onclick={() => (activePage = "snippets")}
              >
                <span class="rn-setting-navrow-text">
                  <span class="rn-setting-title">CSS snippets</span>
                  <span class="rn-setting-desc">Manage your collection of CSS files for tweaking the app's appearance.</span>
                </span>
                <span class="rn-setting-navrow-value">
                  <span class="rn-note-path">{(settings.enabledSnippets ?? []).length} enabled</span>
                  <CaretRight size={14} />
                </span>
              </button>
            </div>

            <div class="rn-settings-group-title">Font</div>
            <div class="rn-settings-group">
              {@render settingsNavRow("Interface font", "Set base font for all of RiddleNote.", fontSlotDisplay("ui"), "fonts-ui")}
              {@render settingsNavRow("Text font", "Set font for editing and reading views.", fontSlotDisplay("text"), "fonts-text")}
              {@render settingsNavRow("Monospace font", "Set font for places like code blocks and frontmatter.", fontSlotDisplay("mono"), "fonts-mono")}
              <div data-setting-id="ui-font-size" class="rn-setting-row">
                <div>
                  <div class="rn-setting-title">
                    Interface font size ({settings.uiFontSize}px)
                  </div>
                  <div class="rn-setting-desc">
                    Scales the app chrome, menus and sidebars.
                  </div>
                </div>
                <input
                  type="range"
                  min="12"
                  max="20"
                  step="1"
                  aria-label="Interface font size"
                  value={settings.uiFontSize}
                  oninput={(e) =>
                    patchSettings({
                      uiFontSize: Number((e.currentTarget as HTMLInputElement).value),
                    })
                  }
                />
              </div>

              <div data-setting-id="font-size" class="rn-setting-row">
                <div>
                  <div class="rn-setting-title">Note font size ({settings.fontSize}px)</div>
                  <div class="rn-setting-desc">
                    Controls editing and reading view font size.
                  </div>
                </div>
                <input
                  type="range"
                  min="12"
                  max="22"
                  step="1"
                  aria-label="Note font size"
                  value={settings.fontSize}
                  oninput={(e) =>
                    patchSettings({
                      fontSize: Number((e.currentTarget as HTMLInputElement).value),
                    })
                  }
                />
              </div>

              {@render settingsNavRow("Custom fonts", "Upload font files and CSS to load across devices.", `${vaultFonts.length} installed`, "fonts-manage")}
            </div>
          {/if}

          {:else if displaySection === "editor"}
            <div class="rn-settings-group">
              <div data-setting-id="default-view-mode" class="rn-setting-row">
                <div>
                  <div class="rn-setting-title">Default view mode</div>
                  <div class="rn-setting-desc">
                    Initial mode when opening notes (toggle anytime with Ctrl+E).
                  </div>
                </div>
                <SegmentedControl
                  aria-label="Default view mode"
                  value={settings.defaultViewMode}
                  onValueChange={(val) => {
                    if (val === "edit" || val === "preview") {
                      patchSettings({ defaultViewMode: val });
                    }
                  }}
                >
                  <SegmentedControlIndicator />
                  <SegmentedControlItem value="edit">Live Edit</SegmentedControlItem>
                  <SegmentedControlItem value="preview">Preview</SegmentedControlItem>
                </SegmentedControl>
              </div>

              <div data-setting-id="show-properties" class="rn-setting-row">
                <div>
                  <div class="rn-setting-title">Show document properties</div>
                  <div class="rn-setting-desc">
                    Display title and YAML frontmatter tags header above notes.
                  </div>
                </div>
                <Switch
                  checked={settings.showProperties}
                  onCheckedChange={(checked) =>
                    patchSettings({ showProperties: checked })
                  }
                  aria-label="Show document properties"
                >
                  <SwitchThumb />
                </Switch>
              </div>

              <div data-setting-id="tab-size" class="rn-setting-row">
                <div>
                  <div class="rn-setting-title">Tab size</div>
                  <div class="rn-setting-desc">Spaces inserted on Tab key.</div>
                </div>
                <SegmentedControl
                  aria-label="Tab size"
                  value={String(settings.tabSize)}
                  onValueChange={(val) => {
                    if (val === "2" || val === "4") {
                      patchSettings({ tabSize: Number(val) });
                    }
                  }}
                >
                  <SegmentedControlIndicator />
                  <SegmentedControlItem value="2">2 spaces</SegmentedControlItem>
                  <SegmentedControlItem value="4">4 spaces</SegmentedControlItem>
                </SegmentedControl>
              </div>

              <div data-setting-id="vim-mode" class="rn-setting-row">
                <div>
                  <div class="rn-setting-title">Vim mode</div>
                  <div class="rn-setting-desc">
                    Use Vim modal editing keybindings in the note editor.
                  </div>
                </div>
                <Switch
                  checked={Boolean(settings.vimMode)}
                  onCheckedChange={(checked) => {
                    if (checked) {
                      vimGuardOpen = true;
                    } else {
                      patchSettings({ vimMode: false });
                    }
                  }}
                  aria-label="Vim mode"
                >
                  <SwitchThumb />
                </Switch>
              </div>
            </div>
          {:else if displaySection === "hotkeys"}
            <HotkeysSettings
              hotkeys={settings.hotkeys ?? {}}
              onChange={(next) => patchSettings({ hotkeys: next })}
            />
          {:else if displaySection === "files"}
            <div class="rn-settings-group">
              <div data-setting-id="show-file-extensions" class="rn-setting-row">
                <div>
                  <div class="rn-setting-title">Show file extensions</div>
                  <div class="rn-setting-desc">
                    Display file extensions in the file explorer and when naming or renaming files.
                  </div>
                </div>
                <Switch
                  checked={settings.showFileExtensions ?? true}
                  onCheckedChange={(checked) =>
                    patchSettings({ showFileExtensions: checked })
                  }
                  aria-label="Show file extensions"
                >
                  <SwitchThumb />
                </Switch>
              </div>

              <div data-setting-id="confirm-delete" class="rn-setting-row">
                <div>
                  <div class="rn-setting-title">Confirm file deletion</div>
                  <div class="rn-setting-desc">
                    Prompt before permanently removing files or folders.
                  </div>
                </div>
                <Switch
                  checked={settings.confirmDelete}
                  onCheckedChange={(checked) =>
                    patchSettings({ confirmDelete: checked })
                  }
                  aria-label="Confirm file deletion"
                >
                  <SwitchThumb />
                </Switch>
              </div>

              <div data-setting-id="update-links-on-rename" class="rn-setting-row">
                <div>
                  <div class="rn-setting-title">Update links on rename</div>
                  <div class="rn-setting-desc">
                    Automatically rewrite wikilinks and markdown links when a note is renamed.
                  </div>
                </div>
                <select
                  class="rn-setting-control"
                  aria-label="Update links on rename"
                  value={settings.updateLinksOnRename ?? "ask"}
                  onchange={(e) =>
                    patchSettings({
                      updateLinksOnRename: (e.currentTarget as HTMLSelectElement)
                        .value as "ask" | "always" | "never",
                    })
                  }
                >
                  <option value="ask">Always ask</option>
                  <option value="always">Always update</option>
                  <option value="never">Never update</option>
                </select>
              </div>

              <div data-setting-id="attachments-folder" class="rn-setting-row">
                <div>
                  <div class="rn-setting-title">Attachments folder</div>
                  <div class="rn-setting-desc">
                    Vault-relative folder for embedded HTML, SVG, media, and PDFs.
                  </div>
                </div>
                <Input
                  class="rn-setting-control"
                  value={settings.attachmentsFolder}
                  onchange={(e) =>
                    patchSettings({
                      attachmentsFolder: (e.currentTarget as HTMLInputElement).value,
                    })
                  }
                  aria-label="Attachments folder"
                />
              </div>

              <div data-setting-id="image-paste-location" class="rn-setting-row">
                <div>
                  <div class="rn-setting-title">Pasted image location</div>
                  <div class="rn-setting-desc">
                    Save images pasted into a note next to the note or in the
                    attachments folder.
                  </div>
                </div>
                <SegmentedControl
                  value={settings.imagePasteLocation}
                  onValueChange={(val) => {
                    if (val === "attachments" || val === "same-folder") {
                      patchSettings({ imagePasteLocation: val });
                    }
                  }}
                >
                  <SegmentedControlIndicator />
                  <SegmentedControlItem value="same-folder">Note folder</SegmentedControlItem>
                  <SegmentedControlItem value="attachments">Attachments</SegmentedControlItem>
                </SegmentedControl>
              </div>
            </div>
          {:else if displaySection === "layout"}
            <div class="rn-settings-group">
              <div data-setting-id="layout-presets" class="rn-setting-row rn-setting-col">
                <div>
                  <div class="rn-setting-title">Current layout</div>
                  <div class="rn-setting-desc">
                    Your working layout stays in browser storage for this vault, so
                    clearing the app cache resets it. Presets below are saved in the
                    vault (.riddlenote/settings.json) and sync with it.
                  </div>
                </div>
                <div class="rn-row" style="width: 100%;">
                  <Input
                    bind:value={presetName}
                    placeholder="Preset name"
                    aria-label="Layout preset name"
                  />
                  <Button
                    class="rn-btn-done"
                    data-rn-variant="neutral"
                    onclick={() => {
                      if (!presetName.trim()) return;
                      onSaveLayoutPreset(presetName);
                      presetName = "";
                    }}
                  >
                    Save current layout
                  </Button>
                </div>
              </div>

              {#each layoutPresets as preset (preset.name)}
                <div class="rn-setting-row">
                  <div>
                    <div class="rn-setting-title">{preset.name}</div>
                    <div class="rn-setting-desc">
                      {preset.savedAt
                        ? new Date(preset.savedAt).toLocaleString()
                        : "Saved layout preset"}
                    </div>
                  </div>
                  <div class="rn-row">
                    <Button onclick={() => onApplyLayoutPreset(preset)}>Apply</Button>
                    <Button
                      class="rn-btn-cancel"
                      data-rn-variant="cancel"
                      onclick={() => onDeleteLayoutPreset(preset.name)}
                    >
                      Delete
                    </Button>
                  </div>
                </div>
              {/each}
            </div>
          {:else if displaySection === "security"}
            <div class="rn-settings-group">
              <div data-setting-id="allow-js" class="rn-setting-row">
                <div>
                  <div class="rn-setting-title">Enable JavaScript in notes</div>
                  <div class="rn-setting-desc">
                    Allow &lt;script&gt; tags, inline event handlers, and scripts inside embedded HTML attachments (![[file.html]]). Blocks with &lt;script&gt; or &lt;style&gt; run inside an isolated sandboxed iframe. Only enable for vaults you trust.
                  </div>
                </div>
                <Switch
                  aria-label="Enable JavaScript in notes"
                  checked={settings.allowInlineJs}
                  onCheckedChange={(checked) =>
                    patchSettings({ allowInlineJs: checked })
                  }
                >
                  <SwitchThumb />
                </Switch>
              </div>
            </div>
          {:else if displaySection === "developer"}
            <div class="rn-settings-group">
              <div data-setting-id="devtools-quick-menu" class="rn-setting-row">
                <div>
                  <div class="rn-setting-title">Dev tools in quick menu</div>
                  <div class="rn-setting-desc">
                    Show "Toggle developer tools" in the command palette (Ctrl/Cmd+P) on desktop.
                  </div>
                </div>
                <Switch
                  aria-label="Dev tools in quick menu"
                  checked={Boolean(settings.showDevToolsInQuickMenu)}
                  onCheckedChange={(checked) =>
                    patchSettings({ showDevToolsInQuickMenu: checked })
                  }
                >
                  <SwitchThumb />
                </Switch>
              </div>
            </div>
              <div data-setting-id="daemon-api" class="rn-setting-row">
                <div>
                  <div class="rn-setting-title">Daemon API server</div>
                  <div class="rn-setting-desc">
                    Serve the HTTP API, MCP endpoint and monitoring dashboard from this app
                    (same engine as <span>riddlenote serve</span>). Works on any vault —
                    each request names its vault. Auth uses the same password/tokens as the CLI.
                  </div>
                  {#if devStatus?.running}
                    <div class="rn-setting-desc">
                      Running at {devStatus.actualBind ?? devStatus.bind}
                      <Button
                        size="sm"
                        variant="outline"
                        onclick={() => window.open(devDashboardUrl(), "_blank")}
                      >
                        Open dashboard
                      </Button>
                    </div>
                  {/if}
                  {#if devStatus?.error}
                    <div class="rn-setting-desc rn-plugin-error" role="alert">
                      {devStatus.error}
                    </div>
                  {/if}
                  {#if devStatus && !devStatus.hasPassword}
                    <div class="rn-setting-desc">
                      No login password set yet — set one with
                      <span>riddlenote password set</span> or create tokens with
                      <span>riddlenote token create</span> (same data directory).
                    </div>
                  {/if}
                </div>
                <Switch
                  aria-label="Daemon API server"
                  checked={devStatus?.enabled ?? false}
                  onCheckedChange={(checked) => void toggleDevApi(checked)}
                >
                  <SwitchThumb />
                </Switch>
              </div>
              <div data-setting-id="daemon-api-bind" class="rn-setting-row">
                <div>
                  <div class="rn-setting-title">Bind address</div>
                  <div class="rn-setting-desc">
                    Applies when the server is toggled on. Use 127.0.0.1:7432 to keep it local-only.
                  </div>
                </div>
                <Input bind:value={devBind} aria-label="API server bind address" />
              </div>
              {#if isAndroid}
                <div data-setting-id="android-bg-sync" class="rn-setting-row">
                  <div>
                    <div class="rn-setting-title">Background sync service</div>
                    <div class="rn-setting-desc">
                      Keeps RiddleNote alive in the background with a persistent notification.
                      Outside sync windows nothing is polled and nothing network-related
                      runs: the event-driven file watcher just queues changed shares,
                      and at the next window the engine bursts (one peer ping + syncing
                      queued shares) then suspends gossip until the following window.
                      Very light on battery.
                    </div>
                    <div class="rn-setting-desc">
                      {bgStatus?.serviceRunning
                        ? "Service running in background."
                        : bgStatus?.serviceEnabled
                          ? "Enabled — starts when the app moves to the background (no notification while open)."
                          : "Service stopped."}
                    </div>
                  </div>
                  <Switch
                    aria-label="Background sync service"
                    checked={bgServiceEnabled}
                    onCheckedChange={(checked) => void handleToggleBgService(checked)}
                  >
                    <SwitchThumb />
                  </Switch>
                </div>
                {#if bgStatus && !bgStatus.notificationPermission}
                  <div data-setting-id="android-bg-notification-permission" class="rn-setting-row">
                    <div>
                      <div class="rn-setting-title">Notification permission</div>
                      <div class="rn-setting-desc">
                        {#if bgStatus.notificationPermissionStatus === "denied"}
                          Notifications are disabled for RiddleNote in Android Settings. Open Settings to enable them for background sync.
                        {:else}
                          Android requires notification permission to keep background sync alive when the app is closed.
                        {/if}
                      </div>
                    </div>
                    <div class="rn-row" style="display:flex;gap:8px">
                      {#if bgStatus.notificationPermissionStatus !== "denied"}
                        <Button size="sm" variant="outline" onclick={() => openBgNotificationPrompt(false)}>
                          Allow
                        </Button>
                      {/if}
                      <Button
                        size="sm"
                        variant="outline"
                        onclick={() => void handleOpenBgNotificationSettings()}
                      >
                        Open Settings
                      </Button>
                    </div>
                  </div>
                {/if}
                <div data-setting-id="android-bg-mode" class="rn-setting-row">
                  <div>
                    <div class="rn-setting-title">Sync schedule</div>
                    <div class="rn-setting-desc">
                      Always: continuous sync while the service runs. Daily window:
                      one burst window per day (e.g. 22:00 for 6 minutes). Periodic:
                      wake briefly at an interval (e.g. every 60 min for 1 min) and
                      wait for the other device.
                    </div>
                  </div>
                  <Select bind:value={bgMode} items={BG_MODES}>
                    <SelectTrigger aria-label="Background sync schedule">
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      {#each BG_MODES as m (m.value)}
                        <SelectItem value={m.value}>{m.label}</SelectItem>
                      {/each}
                    </SelectContent>
                  </Select>
                </div>
                {#if bgMode === "scheduled"}
                  <div data-setting-id="android-bg-window-start" class="rn-setting-row">
                    <div>
                      <div class="rn-setting-title">Window start</div>
                      <div class="rn-setting-desc">Local time the daily sync window begins.</div>
                    </div>
                    <TimeInput
                      value={bgTimeLocal}
                      onValueChange={(v) => (bgTimeLocal = v)}
                      aria-label="Daily window start"
                    />
                  </div>
                  <div data-setting-id="android-bg-window-duration" class="rn-setting-row">
                    <div>
                      <div class="rn-setting-title">Window length (minutes)</div>
                      <div class="rn-setting-desc">How long to stay awake syncing in the daily window.</div>
                    </div>
                    <NumberInput bind:value={bgWindowDur} min={1} aria-label="Window length in minutes">
                      <NumberInputGroup>
                        <NumberInputDecrement aria-label="Decrease">
                          <Minus size={14} weight="regular" />
                        </NumberInputDecrement>
                        <NumberInputControl />
                        <NumberInputIncrement aria-label="Increase">
                          <Plus size={14} weight="regular" />
                        </NumberInputIncrement>
                      </NumberInputGroup>
                    </NumberInput>
                  </div>
                {/if}
                {#if bgMode === "periodic"}
                  <div data-setting-id="android-bg-period-interval" class="rn-setting-row">
                    <div>
                      <div class="rn-setting-title">Check every (minutes)</div>
                      <div class="rn-setting-desc">
                        Counted from 00:00 UTC each day so all devices wake at the same time regardless of when it was enabled.
                      </div>
                    </div>
                    <NumberInput bind:value={bgPeriodMins} min={1} aria-label="Periodic interval in minutes">
                      <NumberInputGroup>
                        <NumberInputDecrement aria-label="Decrease">
                          <Minus size={14} weight="regular" />
                        </NumberInputDecrement>
                        <NumberInputControl />
                        <NumberInputIncrement aria-label="Increase">
                          <Plus size={14} weight="regular" />
                        </NumberInputIncrement>
                      </NumberInputGroup>
                    </NumberInput>
                  </div>
                  <div data-setting-id="android-bg-period-window" class="rn-setting-row">
                    <div>
                      <div class="rn-setting-title">Wait window (minutes)</div>
                      <div class="rn-setting-desc">How long to stay awake per check waiting for the other device.</div>
                    </div>
                    <NumberInput bind:value={bgPeriodWindow} min={1} aria-label="Periodic window in minutes">
                      <NumberInputGroup>
                        <NumberInputDecrement aria-label="Decrease">
                          <Minus size={14} weight="regular" />
                        </NumberInputDecrement>
                        <NumberInputControl />
                        <NumberInputIncrement aria-label="Increase">
                          <Plus size={14} weight="regular" />
                        </NumberInputIncrement>
                      </NumberInputGroup>
                    </NumberInput>
                  </div>
                {/if}
                <div data-setting-id="android-bg-save" class="rn-setting-row">
                  <div>
                    <div class="rn-setting-title">Apply background sync</div>
                    <div class="rn-setting-desc">
                      Saves the schedule and starts/stops the foreground service immediately.
                    </div>
                  </div>
                  <Button size="sm" variant="outline" onclick={() => void saveBgSync()}>
                    {bgBusy ? "Applying…" : "Apply"}
                  </Button>
                </div>
              {/if}
          {:else if displaySection === "core-plugins"}
            {#if activePage?.startsWith("plugin:")}
              {@render pluginSettingsPage(activePage!.slice("plugin:".length))}
            {:else}
              <div class="rn-settings-group">
                {#each corePlugins as manifest (manifest.id)}
                  {@render pluginManifestRow(manifest, false)}
                {/each}
              </div>
            {/if}
          {:else if displaySection === "community-plugins"}
            {#if activePage?.startsWith("plugin:")}
              {@render pluginSettingsPage(activePage!.slice("plugin:".length))}
            {:else}
              <div class="rn-settings-group">
                <div class="rn-setting-row rn-plugin-row">
                  <div class="rn-setting-info rn-plugin-info">
                    <div class="rn-setting-label">Install from folder</div>
                    <div class="rn-setting-desc">Import a plugin folder containing manifest.json into .riddlenote/plugins/.</div>
                    {#if pluginImportError}
                      <div class="rn-setting-desc rn-plugin-error" role="alert">{pluginImportError}</div>
                    {/if}
                  </div>
                  <div class="rn-plugin-actions">
                    <Button size="sm" variant="outline" class="rn-plugin-import-btn" onclick={() => void handleImportPlugin()}>
                      <UploadSimple size={14} weight="regular" />
                      <span>Import plugin</span>
                    </Button>
                  </div>
                </div>
              </div>
              {#if communityPlugins.length > 0}
                <div class="rn-settings-group">
                  <div class="rn-plugin-group-label">Installed</div>
                  {#each communityPlugins as manifest (manifest.id)}
                    {@render pluginManifestRow(manifest, true)}
                  {/each}
                </div>
              {:else if communityPluginRegistrations.length === 0}
                <div class="rn-settings-group">
                  <div class="rn-setting-row">
                    <div class="rn-setting-info rn-plugin-info">
                      <div class="rn-setting-desc">No community plugins installed yet. Import a folder above to get started.</div>
                    </div>
                  </div>
                </div>
              {/if}
              {#if communityPluginRegistrations.length > 0}
                <div class="rn-settings-group">
                  {#each communityPluginRegistrations as reg (reg.id)}
                    {@render settingsNavRow(reg.name, reg.description ?? "Plugin settings", "", `plugin:${reg.id}`)}
                  {/each}
                </div>
              {/if}
            {/if}
          {:else}
            <div class="rn-settings-group">
              <div class="rn-setting-row rn-setting-col">
                <div class="rn-qr-panel" style="width: 100%;">
                  <div class="rn-qr-box">
                    {#if qrDataUrl}
                      <img src={qrDataUrl} alt="Local Iroh Node QR Code" />
                    {:else}
                      <span class="rn-note-path">QR</span>
                    {/if}
                  </div>
                  <div style="display: flex; flex-direction: column; gap: 0.5rem; min-width: 0;">
                    <div class="rn-setting-title" data-setting-id="node-id">Persistent Iroh Node ID</div>
                    <div class="rn-row" style="gap: 0.35rem; align-items: center;">
                      <code class="rn-mono" style="font-size: 0.74rem; word-break: break-all; flex: 1; min-width: 0;">
                        {collabStore.localNodeId || config.sync.localNodeId}
                      </code>
                      <button
                        type="button"
                        class="rn-icon-btn"
                        aria-label={nodeIdCopied ? "Copied Node ID" : "Copy Node ID"}
                        title={nodeIdCopied ? "Copied!" : "Copy Node ID"}
                        onclick={async () => {
                          const id = collabStore.localNodeId || config.sync.localNodeId;
                          if (!id) return;
                          try {
                            await navigator.clipboard.writeText(id);
                            nodeIdCopied = true;
                            setTimeout(() => (nodeIdCopied = false), 1500);
                          } catch {
                            // Ignore clipboard failure.
                          }
                        }}
                      >
                        {#if nodeIdCopied}
                          <Check size={14} />
                        {:else}
                          <Copy size={14} />
                        {/if}
                      </button>
                    </div>
                    <div class="rn-row">
                      <Input bind:value={deviceName} aria-label="Device name" />
                      <Button class="rn-btn-done" data-rn-variant="neutral" onclick={saveSyncConfig}>
                        Save
                      </Button>
                    </div>
                  </div>
                </div>
                <div class="rn-avatar-picker-block" style="width: 100%; margin-top: 0.4rem;">
                  <div class="rn-row-between">
                    <span class="rn-note-path">Your Avatar</span>
                    <img
                      class="rn-avatar-preview"
                      src={avatarDataUrl(avatarId, collabStore.localNodeId || config.sync.localNodeId)}
                      alt="Selected avatar"
                    />
                  </div>
                  <div class="rn-avatar-grid" role="radiogroup" aria-label="Choose avatar">
                    {#each AVATARS as av (av.id)}
                      <button
                        type="button"
                        class="rn-avatar-choice"
                        class:is-selected={avatarId === av.id}
                        title={av.label}
                        aria-label={av.label}
                        aria-checked={avatarId === av.id}
                        role="radio"
                        onclick={() => {
                          avatarId = av.id;
                          void saveSyncConfig();
                        }}
                      >
                        <img src={avatarDataUrl(av.id)} alt={av.label} />
                      </button>
                    {/each}
                  </div>
                </div>
              </div>

              <div class="rn-setting-row rn-setting-col">
                <div class="rn-setting-title" data-setting-id="vault-sync">Vault Sync</div>
                <div class="rn-share-embedded">
                  <SharePanel
                    {vaultPath}
                    {entries}
                    deviceName={config.sync.deviceName || "Peer"}
                    req={{ scope: "vault", targetPath: "" }}
                    onSwitchVault={(nextCfg) => {
                      onUpdateConfig?.(nextCfg);
                      open = false;
                    }}
                  />
                </div>
                {#if onOpenVaultManager}
                  <div class="rn-row" style="width: 100%; justify-content: flex-start;">
                    <Button onclick={() => onOpenVaultManager()}>
                      <FolderPlus size={14} />
                      <span>Other Vault / New Folder</span>
                    </Button>
                  </div>
                {/if}
              </div>

              {#if config.sync.pairedDevices.length > 0}
                <div class="rn-setting-row rn-setting-col">
                  <div class="rn-setting-title" data-setting-id="paired-devices">
                    Paired devices ({config.sync.pairedDevices.length})
                  </div>
                  {#each config.sync.pairedDevices as dev (dev.id)}
                    <div class="rn-recent-item" style="width: 100%; cursor: default;">
                      <strong>{dev.name}</strong>
                      <span class="rn-recent-path">{dev.nodeId}</span>
                    </div>
                  {/each}
                </div>
              {/if}
            </div>
          {/if}
        </div>
      </div>
    </div>
    {/if}
  </DialogContent>
</Dialog>

<Dialog bind:open={bgNotifPromptOpen}>
  <DialogBackdrop />
  <DialogContent class="rn-vim-guard">
    <DialogTitle>Allow notification permission?</DialogTitle>
    <p class="rn-setting-desc">
      Android requires a notification permission to run background sync when RiddleNote is in the background. You will see a system permission prompt next.
    </p>
    <p class="rn-setting-desc">
      The sync notification is only shown while the app is closed or in the background — never while you are actively using RiddleNote.
    </p>
    <div class="rn-vim-guard-actions">
      <Button
        variant="outline"
        onclick={() => {
          bgNotifPromptOpen = false;
          bgPendingEnable = false;
        }}
      >
        Cancel
      </Button>
      <Button onclick={() => void confirmBgNotificationPrompt()}>
        Continue
      </Button>
    </div>
  </DialogContent>
</Dialog>

<Dialog bind:open={bgNotifDeniedOpen}>
  <DialogBackdrop />
  <DialogContent class="rn-vim-guard">
    <DialogTitle>Notifications are disabled</DialogTitle>
    <p class="rn-setting-desc">
      Notification permission is currently turned off for RiddleNote in Android Settings, so Android will not show the permission prompt again.
    </p>
    <p class="rn-setting-desc">
      Open Settings to enable notifications, then return here to turn on background sync.
    </p>
    <div class="rn-vim-guard-actions">
      <Button
        variant="outline"
        onclick={() => {
          bgNotifDeniedOpen = false;
          bgPendingEnable = false;
        }}
      >
        Cancel
      </Button>
      <Button onclick={() => void handleOpenBgNotificationSettings()}>
        Open notification settings
      </Button>
    </div>
  </DialogContent>
</Dialog>

<Dialog bind:open={vimGuardOpen}>
  <DialogBackdrop />
  <DialogContent class="rn-vim-guard">
    <DialogTitle>Enable Vim mode?</DialogTitle>
    <p class="rn-setting-desc">
      Vim mode switches the editor to modal navigation (Normal, Insert, Visual). Before turning it on, here is how to get back out:
    </p>
    <div class="rn-settings-group">
      <div class="rn-setting-row">
        <span class="rn-setting-title">Leave Insert mode</span>
        <kbd class="rn-kbd">Esc</kbd>
      </div>
      <div class="rn-setting-row">
        <span class="rn-setting-title">Save current note</span>
        <kbd class="rn-kbd">:w</kbd>
      </div>
      <div class="rn-setting-row">
        <span class="rn-setting-title">Exit / turn off Vim mode</span>
        <kbd class="rn-kbd">Ctrl+,</kbd>
      </div>
    </div>
    <p class="rn-setting-desc">
      Typing <kbd class="rn-kbd">:q</kbd> or <kbd class="rn-kbd">:wq</kbd> saves (for <kbd class="rn-kbd">:wq</kbd>) and reminds you where to turn Vim mode off in <strong>Settings → Editor</strong>.
    </p>
    <div class="rn-vim-guard-actions">
      <Button variant="outline" onclick={() => (vimGuardOpen = false)}>Cancel</Button>
      <Button
        onclick={() => {
          patchSettings({ vimMode: true });
          vimGuardOpen = false;
        }}
      >
        Enable Vim mode
      </Button>
    </div>
  </DialogContent>
</Dialog>

<style>
  :global(.rn-vim-guard) {
    max-width: 26rem;
    display: flex;
    flex-direction: column;
    gap: 0.75rem;
  }

  .rn-kbd {
    display: inline-block;
    padding: 0.14rem 0.42rem;
    font-family: var(--rn-font-mono, ui-monospace, monospace);
    font-size: 0.75rem;
    border: 1px solid var(--ui-border);
    border-radius: var(--rn-radius-sm, 6px);
    background: var(--ui-muted);
    color: var(--ui-foreground);
  }

  .rn-vim-guard-actions {
    display: flex;
    justify-content: flex-end;
    gap: 0.5rem;
  }
</style>
