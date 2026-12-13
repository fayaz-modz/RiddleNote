import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import type { AppConfig, MovedEntry, VaultEntry, VaultFontEntry } from "$lib/types";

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

export async function createVault(name: string, parentDir?: string | null): Promise<AppConfig> {
  return invoke<AppConfig>("create_vault", {
    name,
    parentDir: parentDir || null,
  });
}

export async function openVault(path: string): Promise<AppConfig> {
  return invoke<AppConfig>("open_vault", { path });
}

export async function closeVault(): Promise<AppConfig> {
  return invoke<AppConfig>("close_vault");
}

export async function forgetVault(path: string): Promise<AppConfig> {
  return invoke<AppConfig>("forget_vault", { path });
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

export async function moveVaultEntries(
  vaultPath: string,
  sources: string[],
  destDir: string
): Promise<MovedEntry[]> {
  return invoke<MovedEntry[]>("move_vault_entries", { vaultPath, sources, destDir });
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
