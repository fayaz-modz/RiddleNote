import type { Component } from "svelte";
import { readVaultFile, writeVaultFile } from "$lib/api/vault";
import {
  DEVICE_SETTINGS_FILES,
  deviceFallbackOrder,
  type SettingsDeviceId,
  type SettingsDeviceOverride,
} from "$lib/settings/layeredSettings";

/**
 * Plugin settings extension point (scaffolding for the future plugin system;
 * no plugins ship yet, so the Community plugins settings section only
 * appears once something registers here).
 *
 * A plugin registers a settings UI component and/or search items:
 *   registerPluginSettings({ id: "my-plugin", name: "My Plugin", component: MySettings })
 * The component receives `{ vaultPath, device, pluginId, storage }` props.
 *
 * Plugin settings are strictly separated from the vault's main
 * settings.json. They live in the plugin's own folder with the same layered
 * scheme as vault settings:
 *   .riddlenote/plugins/<id>/settings.json            (shared base)
 *   .riddlenote/plugins/<id>/mobile.settings.json     (phone overrides)
 *   .riddlenote/plugins/<id>/tab.settings.json        (tablet overrides)
 * Precedence: base < other device < current device (see layeredSettings.ts).
 */
export interface PluginSettingsStorage {
  /** Effective settings for the current device (layers merged). */
  load: () => Promise<Record<string, unknown>>;
  /** Merge a partial into the current device's layer (desktop → base file). */
  save: (partial: Record<string, unknown>) => Promise<Record<string, unknown>>;
}

export interface PluginSettingsComponentProps {
  vaultPath: string;
  device: SettingsDeviceId;
  pluginId: string;
  storage: PluginSettingsStorage;
}

export interface PluginSettingsRegistration {
  id: string;
  name: string;
  description?: string;
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  component?: Component<any>;
  searchItems?: Array<{ label: string; keywords: string }>;
}

const registry = new Map<string, PluginSettingsRegistration>();

export function registerPluginSettings(reg: PluginSettingsRegistration): void {
  if (registry.has(reg.id)) {
    console.warn(`[rn] duplicate plugin settings registration: ${reg.id}`);
  }
  registry.set(reg.id, reg);
}

export function unregisterPluginSettings(id: string): void {
  registry.delete(id);
}

export function getPluginSettingsRegistrations(): PluginSettingsRegistration[] {
  return [...registry.values()];
}

export function hasPluginSettingsRegistrations(): boolean {
  return registry.size > 0;
}

function assertValidPluginId(id: string): string {
  if (!/^[A-Za-z0-9][A-Za-z0-9._-]*$/.test(id) || id.includes("..")) {
    throw new Error(`Invalid plugin id: ${id}`);
  }
  return id;
}

export function pluginSettingsFolder(pluginId: string): string {
  return `.riddlenote/plugins/${assertValidPluginId(pluginId)}`;
}

async function readJsonObject(vaultPath: string, relPath: string): Promise<Record<string, unknown>> {
  try {
    const raw = await readVaultFile(vaultPath, relPath);
    const parsed: unknown = JSON.parse(raw);
    if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
      return parsed as Record<string, unknown>;
    }
  } catch {
    // Missing/unreadable: treated as empty.
  }
  return {};
}

async function writeJsonObject(
  vaultPath: string,
  relPath: string,
  obj: Record<string, unknown>
): Promise<void> {
  await writeVaultFile(vaultPath, relPath, JSON.stringify(obj, null, 2));
}

function deviceFileFor(pluginId: string, device: SettingsDeviceOverride): string {
  const name = DEVICE_SETTINGS_FILES[device].split("/").pop() ?? "";
  return `${pluginSettingsFolder(pluginId)}/${name}`;
}

/** Effective plugin settings: base < other device < current device. */
export async function loadPluginSettings(
  vaultPath: string,
  pluginId: string,
  device: SettingsDeviceId
): Promise<Record<string, unknown>> {
  const base = await readJsonObject(vaultPath, `${pluginSettingsFolder(pluginId)}/settings.json`);
  let out = { ...base };
  for (const dev of deviceFallbackOrder(device)) {
    out = { ...out, ...(await readJsonObject(vaultPath, deviceFileFor(pluginId, dev))) };
  }
  return out;
}

/**
 * Merge `partial` into the current device's layer (desktop writes the base
 * file) and return the new effective settings.
 */
export async function savePluginSettings(
  vaultPath: string,
  pluginId: string,
  device: SettingsDeviceId,
  partial: Record<string, unknown>
): Promise<Record<string, unknown>> {
  if (device === "desktop") {
    const rel = `${pluginSettingsFolder(pluginId)}/settings.json`;
    const merged = { ...(await readJsonObject(vaultPath, rel)), ...partial };
    await writeJsonObject(vaultPath, rel, merged);
  } else {
    const rel = deviceFileFor(pluginId, device);
    const merged = { ...(await readJsonObject(vaultPath, rel)), ...partial };
    await writeJsonObject(vaultPath, rel, merged);
  }
  return loadPluginSettings(vaultPath, pluginId, device);
}
