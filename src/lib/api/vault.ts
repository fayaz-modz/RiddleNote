import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import type {
  AppConfig,
  MovedEntry,
  VaultCssEntry,
  VaultEntry,
  VaultFontEntry,
} from "$lib/types";

export async function getAppConfig(): Promise<AppConfig> {
  return invoke<AppConfig>("get_app_config");
}

export async function getDefaultVaultParent(): Promise<string> {
  return invoke<string>("get_default_vault_parent");
}

export async function pickDirectory(title = "Select Vault Folder"): Promise<string | null> {
  if (typeof navigator !== "undefined" && /Android/i.test(navigator.userAgent)) {
    return invoke<string | null>("pick_android_directory");
  }
  const selected = await open({
    directory: true,
    multiple: false,
    title,
  });
  return typeof selected === "string" ? selected : null;
}

export async function createVault(
  name: string,
  parentDir?: string | null,
  seedDefaults = true
): Promise<AppConfig> {
  return invoke<AppConfig>("create_vault", {
    name,
    parentDir: parentDir || null,
    seedDefaults,
  });
}

export async function openVault(path: string): Promise<AppConfig> {
  return invoke<AppConfig>("open_vault", { path });
}

export async function closeVault(): Promise<AppConfig> {
  return invoke<AppConfig>("close_vault");
}

export async function forgetVault(
  path: string,
  deleteFiles = false
): Promise<AppConfig> {
  return invoke<AppConfig>("forget_vault", { path, deleteFiles });
}

export async function configureSyncOnboarding(params: {
  enabled: boolean;
  deviceName?: string;
  avatarId?: string;
  inviteTicket?: string;
}): Promise<AppConfig> {
  return invoke<AppConfig>("configure_sync_onboarding", {
    enabled: params.enabled,
    deviceName: params.deviceName ?? null,
    avatarId: params.avatarId ?? null,
    inviteTicket: params.inviteTicket ?? null,
  });
}

export async function listVaultTree(vaultPath: string): Promise<VaultEntry[]> {
  return invoke<VaultEntry[]>("list_vault_tree", { vaultPath });
}

export async function listVaultFonts(vaultPath: string): Promise<VaultFontEntry[]> {
  return invoke<VaultFontEntry[]>("list_vault_fonts", { vaultPath });
}

export async function listVaultThemes(vaultPath: string): Promise<VaultCssEntry[]> {
  return invoke<VaultCssEntry[]>("list_vault_themes", { vaultPath });
}

export async function listVaultSnippets(vaultPath: string): Promise<VaultCssEntry[]> {
  return invoke<VaultCssEntry[]>("list_vault_snippets", { vaultPath });
}

export async function readVaultFile(vaultPath: string, relPath: string): Promise<string> {
  return invoke<string>("read_vault_file", { vaultPath, relPath });
}

export async function readVaultBinaryDataUrl(
  vaultPath: string,
  relPath: string
): Promise<string> {
  return invoke<string>("read_vault_binary_data_url", { vaultPath, relPath });
}

export async function writeVaultFile(
  vaultPath: string,
  relPath: string,
  content: string
): Promise<void> {
  return invoke<void>("write_vault_file", { vaultPath, relPath, content });
}

export async function writeVaultBinaryFile(
  vaultPath: string,
  relPath: string,
  data: number[]
): Promise<void> {
  return invoke<void>("write_vault_binary_file", { vaultPath, relPath, data });
}

export async function createVaultEntry(
  vaultPath: string,
  relPath: string,
  isDir: boolean
): Promise<void> {
  return invoke<void>("create_vault_entry", { vaultPath, relPath, isDir });
}

export async function deleteVaultEntry(vaultPath: string, relPath: string): Promise<void> {
  return invoke<void>("delete_vault_entry", { vaultPath, relPath });
}

export async function deleteVaultEntries(vaultPath: string, relPaths: string[]): Promise<void> {
  return invoke<void>("delete_vault_entries", { vaultPath, relPaths });
}

export async function renameVaultEntry(
  vaultPath: string,
  oldRel: string,
  newRel: string
): Promise<void> {
  return invoke<void>("rename_vault_entry", { vaultPath, oldRel, newRel });
}

/* PDF commands (hayro rendering/search, lopdf annotations — see pdf.rs). */

export interface PdfInfo {
  pageCount: number;
  title: string | null;
}

export interface PdfPageImage {
  widthPts: number;
  heightPts: number;
  pngBase64: string;
}

export interface PdfTextMatch {
  page: number;
  text: string;
  rects: [number, number, number, number][];
}

export interface PdfAnnotation {
  id: string;
  page: number;
  rects: [number, number, number, number][];
  color: [number, number, number];
  contents: string | null;
}

export async function pdfInfo(vaultPath: string, relPath: string): Promise<PdfInfo> {
  return invoke<PdfInfo>("pdf_info", { vaultPath, relPath });
}

export async function pdfRenderPage(
  vaultPath: string,
  relPath: string,
  page: number,
  scale: number
): Promise<PdfPageImage> {
  return invoke<PdfPageImage>("pdf_render_page", { vaultPath, relPath, page, scale });
}

export async function pdfSearch(
  vaultPath: string,
  relPath: string,
  query: string
): Promise<PdfTextMatch[]> {
  return invoke<PdfTextMatch[]>("pdf_search", { vaultPath, relPath, query });
}

export async function pdfListAnnotations(
  vaultPath: string,
  relPath: string
): Promise<PdfAnnotation[]> {
  return invoke<PdfAnnotation[]>("pdf_list_annotations", { vaultPath, relPath });
}

export async function pdfAddHighlight(
  vaultPath: string,
  relPath: string,
  page: number,
  rects: [number, number, number, number][],
  color: [number, number, number]
): Promise<PdfAnnotation> {
  return invoke<PdfAnnotation>("pdf_add_highlight", { vaultPath, relPath, page, rects, color });
}

export async function pdfDeleteAnnotation(
  vaultPath: string,
  relPath: string,
  annotationId: string
): Promise<void> {
  return invoke<void>("pdf_delete_annotation", { vaultPath, relPath, annotationId });
}

/** Open the native file picker for importing files into the vault. */
export async function pickImportPaths(): Promise<string[]> {
  const selected = await open({
    directory: false,
    multiple: true,
    title: "Import files into vault",
  });
  if (!selected) return [];
  return Array.isArray(selected) ? selected : [selected];
}

/** Write one picked file's bytes into a vault folder (mobile picker path).
 *  Returns the new vault-relative path. */
export async function importFileBytes(
  vaultPath: string,
  destDir: string,
  name: string,
  bytes: ArrayBuffer
): Promise<string> {
  return invoke<string>("import_file_bytes", {
    vaultPath,
    destDir,
    name,
    bytes: Array.from(new Uint8Array(bytes)),
  });
}

/** Copy externally dropped files/folders into a vault folder. Returns new vault-relative paths. */
export async function copyExternalFilesToVault(
  vaultPath: string,
  sources: string[],
  destDir: string
): Promise<string[]> {
  return invoke<string[]>("copy_external_files", { vaultPath, sources, destDir });
}

export async function moveVaultEntries(
  vaultPath: string,
  sources: string[],
  destDir: string
): Promise<MovedEntry[]> {
  return invoke<MovedEntry[]>("move_vault_entries", { vaultPath, sources, destDir });
}

/** Sync Android status/navigation bar icon appearance with the resolved
 *  color scheme (no-op on desktop). Fire-and-forget from theme applies. */
export async function setStatusBarAppearance(dark: boolean): Promise<void> {
  try {
    await invoke("set_status_bar_appearance", { dark });
  } catch {
    // Android-only command; ignore elsewhere / if plugin unavailable.
  }
}

export async function setSystemBarsHidden(hidden: boolean): Promise<void> {
  try {
    await invoke("set_system_bars_hidden", { hidden });
  } catch {
    // Android-only command; ignore elsewhere / if plugin unavailable.
  }
}

export async function readVaultSettings(vaultPath: string) {
  return invoke<import("$lib/types").VaultSettings>("read_vault_settings", {
    vaultPath,
  });
}

export async function writeVaultSettings(
  vaultPath: string,
  settings: import("$lib/types").VaultSettings
) {
  return invoke<void>("write_vault_settings", {
    vaultPath,
    settings,
  });
}

export interface DeveloperStatus {
  enabled: boolean;
  running: boolean;
  bind: string;
  actualBind: string | null;
  error: string | null;
  hasPassword: boolean;
}

export async function getDeveloperStatus(): Promise<DeveloperStatus> {
  return invoke<DeveloperStatus>("developer_get_status");
}

export async function setDeveloperApi(
  enabled: boolean,
  bind: string | null,
): Promise<DeveloperStatus> {
  return invoke<DeveloperStatus>("developer_set_enabled", {
    enabled,
    bind: bind ?? null,
  });
}

export type NotificationPermissionState = "granted" | "prompt" | "denied";

export interface NotificationPermissionInfo {
  granted: boolean;
  status: NotificationPermissionState;
}

export interface BackgroundSyncStatus {
  mode: string;
  windowStartUtcMins: number;
  windowDurationMins: number;
  periodicIntervalMins: number;
  periodicWindowMins: number;
  serviceEnabled: boolean;
  serviceRunning: boolean;
  notificationPermission: boolean;
  notificationPermissionStatus: NotificationPermissionState;
}

export async function getBackgroundSync(): Promise<BackgroundSyncStatus> {
  return invoke<BackgroundSyncStatus>("developer_get_background_sync");
}

export async function setBackgroundSync(input: {
  mode: string;
  windowStartUtcMins: number;
  windowDurationMins: number;
  periodicIntervalMins: number;
  periodicWindowMins: number;
  serviceEnabled: boolean;
}): Promise<BackgroundSyncStatus> {
  return invoke<BackgroundSyncStatus>("developer_set_background_sync", {
    mode: input.mode,
    windowStartUtcMins: input.windowStartUtcMins,
    windowDurationMins: input.windowDurationMins,
    periodicIntervalMins: input.periodicIntervalMins,
    periodicWindowMins: input.periodicWindowMins,
    serviceEnabled: input.serviceEnabled,
  });
}

export async function requestBgNotificationPermission(): Promise<NotificationPermissionInfo> {
  return invoke<NotificationPermissionInfo>("android_bg_request_notification_permission");
}

export async function openBgNotificationSettings(): Promise<void> {
  return invoke<void>("android_bg_open_notification_settings");
}
