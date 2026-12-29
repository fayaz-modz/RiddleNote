import { readVaultFile, readVaultSettings, writeVaultFile, writeVaultSettings } from "$lib/api/vault";
import type { VaultSettings } from "$lib/types";

/**
 * Layered vault settings.
 *
 * Files (inside `<vault>/.riddlenote/`):
 * - `settings.json` — shared base settings (synced with the vault). Holds all
 *   non-device keys, plus device keys when set on desktop.
 * - `mobile.settings.json` — sparse per-device overrides for phones.
 * - `tab.settings.json` — sparse per-device overrides for tablets.
 *
 * Precedence (lowest → highest):
 *   defaults (baked into the base read) < settings.json < other device file
 *   < current device file
 *
 * So a key missing from the current device's file falls back to the other
 * device's file, then to the shared base. Only DEVICE_SETTINGS_KEYS may
 * appear in device files; everything else lives in the base file. Plugin
 * settings use the same scheme inside each plugin's folder
 * (see pluginSettings.ts).
 */
export type SettingsDeviceId = "desktop" | "mobile" | "tablet";
export type SettingsDeviceOverride = Exclude<SettingsDeviceId, "desktop">;

export const DEVICE_SETTINGS_KEYS = [
  "colorScheme",
  "accentColor",
  "activeTheme",
  "enabledSnippets",
  "fontSize",
  "uiFontSize",
  "fontFamily",
  "uiFontFamily",
  "textFontFamily",
  "monoFontFamily",
  "defaultViewMode",
  "tabSize",
  "vimMode",
  "showProperties",
  "showFileExtensions",
  "showDevToolsInQuickMenu",
] as const satisfies readonly (keyof VaultSettings)[];

export const ALL_SETTINGS_KEYS = [
  "colorScheme",
  "accentColor",
  "activeTheme",
  "enabledSnippets",
  "fontSize",
  "uiFontSize",
  "fontFamily",
  "uiFontFamily",
  "textFontFamily",
  "monoFontFamily",
  "defaultViewMode",
  "tabSize",
  "vimMode",
  "hotkeys",
  "showProperties",
  "showFileExtensions",
  "confirmDelete",
  "updateLinksOnRename",
  "attachmentsFolder",
  "imagePasteLocation",
  "customCss",
  "layoutPresets",
  "allowInlineJs",
  "showDevToolsInQuickMenu",
] as const satisfies readonly (keyof VaultSettings)[];

export const DEVICE_SETTINGS_FILES: Record<SettingsDeviceOverride, string> = {
  mobile: ".riddlenote/mobile.settings.json",
  tablet: ".riddlenote/tab.settings.json",
};

export function isDeviceSettingsKey(key: string): boolean {
  return (DEVICE_SETTINGS_KEYS as readonly string[]).includes(key);
}

/** Device files in ascending precedence order (only applied on their respective devices). */
export function deviceFallbackOrder(device: SettingsDeviceId): SettingsDeviceOverride[] {
  if (device === "desktop") return [];
  if (device === "mobile") return ["mobile"];
  return ["mobile", "tablet"];
}

function valuesEqual(a: unknown, b: unknown): boolean {
  if (Object.is(a, b)) return true;
  try {
    return JSON.stringify(a) === JSON.stringify(b);
  } catch {
    return false;
  }
}

function pickDeviceKeys(partial: Record<string, unknown>): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const key of DEVICE_SETTINGS_KEYS) {
    if (key in partial && partial[key] !== undefined) out[key] = partial[key];
  }
  return out;
}

export type DeviceSettingsPartials = Record<SettingsDeviceOverride, Partial<VaultSettings>>;

export function resolveLayeredSettings(opts: {
  base: VaultSettings;
  partials: DeviceSettingsPartials;
  device: SettingsDeviceId;
}): VaultSettings {
  const out = { ...opts.base } as Record<string, unknown>;
  for (const device of deviceFallbackOrder(opts.device)) {
    Object.assign(out, pickDeviceKeys(opts.partials[device] as Record<string, unknown>));
  }
  return out as unknown as VaultSettings;
}

async function readJsonObject(vaultPath: string, relPath: string): Promise<Record<string, unknown>> {
  try {
    const raw = await readVaultFile(vaultPath, relPath);
    const parsed: unknown = JSON.parse(raw);
    if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
      return parsed as Record<string, unknown>;
    }
  } catch {
    // Missing/unreadable file: treated as no overrides.
  }
  return {};
}

export async function readDeviceSettingsPartial(
  vaultPath: string,
  device: SettingsDeviceOverride
): Promise<Partial<VaultSettings>> {
  return pickDeviceKeys(await readJsonObject(vaultPath, DEVICE_SETTINGS_FILES[device])) as Partial<VaultSettings>;
}

export async function writeDeviceSettingsPartial(
  vaultPath: string,
  device: SettingsDeviceOverride,
  partial: Partial<VaultSettings>
): Promise<void> {
  const picked = pickDeviceKeys(partial as Record<string, unknown>);
  await writeVaultFile(vaultPath, DEVICE_SETTINGS_FILES[device], JSON.stringify(picked, null, 2));
}

export interface LoadedLayeredSettings {
  settings: VaultSettings;
  base: VaultSettings;
  partials: DeviceSettingsPartials;
}

export async function loadLayeredSettings(
  vaultPath: string,
  device: SettingsDeviceId
): Promise<LoadedLayeredSettings> {
  const base = await readVaultSettings(vaultPath);
  const partials: DeviceSettingsPartials = {
    mobile: await readDeviceSettingsPartial(vaultPath, "mobile"),
    tablet: await readDeviceSettingsPartial(vaultPath, "tablet"),
  };
  return { base, partials, settings: resolveLayeredSettings({ base, partials, device }) };
}

/**
 * Persist an effective-settings change with correct layering: changed device
 * keys go to the current device file (desktop writes them to the base),
 * everything else goes to the shared base. Returns the updated base +
 * partials so callers can keep their in-memory layers in sync.
 */
export async function persistLayeredSettings(opts: {
  vaultPath: string;
  device: SettingsDeviceId;
  prev: VaultSettings;
  next: VaultSettings;
  base: VaultSettings;
  partials: DeviceSettingsPartials;
}): Promise<{ base: VaultSettings; partials: DeviceSettingsPartials }> {
  const { vaultPath, device, prev, next } = opts;
  let { base, partials } = opts;

  if (device !== "desktop") {
    const merged: Record<string, unknown> = { ...(partials[device] as Record<string, unknown>) };
    let deltaChanged = false;
    for (const key of DEVICE_SETTINGS_KEYS) {
      if (!Object.is(prev[key], next[key])) {
        if (valuesEqual(next[key], base[key])) {
          if (key in merged) {
            delete merged[key];
            deltaChanged = true;
          }
        } else {
          merged[key] = next[key];
          deltaChanged = true;
        }
      }
    }
    if (deltaChanged) {
      partials = { ...partials, [device]: merged as Partial<VaultSettings> };
      await writeDeviceSettingsPartial(vaultPath, device, merged as Partial<VaultSettings>);
    }
  }

  const baseNext = { ...base } as Record<string, unknown>;
  for (const key of ALL_SETTINGS_KEYS) {
    if (device === "desktop" || !isDeviceSettingsKey(key)) {
      baseNext[key] = next[key];
    }
  }
  base = baseNext as unknown as VaultSettings;
  await writeVaultSettings(vaultPath, base);
  return { base, partials };
}
