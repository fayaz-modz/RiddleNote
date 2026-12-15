import {
  deleteVaultEntry,
  listVaultSnippets,
  listVaultThemes,
  readVaultFile,
  writeVaultFile,
} from "$lib/api/vault";

export interface ThemeMetadata {
  name: string;
  id: string;
  author?: string;
  version?: string;
  description?: string;
  mode?: "light" | "dark" | "both";
  [key: string]: string | undefined;
}

export interface VaultTheme {
  fileName: string;
  relPath: string;
  size: number;
  meta: ThemeMetadata;
  css: string;
  valid: boolean;
  error?: string;
}

export interface VaultSnippet {
  fileName: string;
  relPath: string;
  size: number;
  name: string;
  description?: string;
  css: string;
}

export const THEME_TEMPLATE_CSS = `/*
name: My Custom Theme
id: my-custom-theme
author: Your Name
version: 1.0.0
description: Clean neutral theme with custom accents and callouts.
mode: both
*/

:root {
  /* Primary accent (used rarely: primary CTAs, focus rings, caret) */
  --rn-accent: light-dark(#2563eb, #60a5fa);

  /* Named semantic colors */
  --rn-blue: light-dark(#2563eb, #60a5fa);
  --rn-green: light-dark(#16a34a, #4ade80);
  --rn-red: light-dark(#dc2626, #f87171);
  --rn-yellow: light-dark(#ca8a04, #facc15);

  /* Element tokens */
  --rn-link-color: var(--rn-blue);
  --rn-callout-note: var(--rn-blue);
}

[data-color-scheme="dark"] {
  --ui-background: #0d1117;
  --rn-surface-elevated: #161b22;
  --rn-surface-sunken: #090c10;
  --ui-muted: #1f242c;
  --ui-border: #2a303a;
}
`;

function slugify(value: string): string {
  return value
    .toLowerCase()
    .replace(/\.css$/i, "")
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "");
}

function unquoteYaml(val: string): string {
  const trimmed = val.trim();
  if (
    (trimmed.startsWith('"') && trimmed.endsWith('"')) ||
    (trimmed.startsWith("'") && trimmed.endsWith("'"))
  ) {
    return trimmed.slice(1, -1).trim();
  }
  return trimmed;
}

function normalizeThemeMode(raw?: string): "light" | "dark" | "both" {
  const v = (raw ?? "").trim().toLowerCase();
  if (v === "light") return "light";
  if (v === "dark") return "dark";
  return "both";
}

export function parseThemeMetadata(
  cssText: string,
  fileName: string
): { meta: ThemeMetadata; valid: boolean; error?: string } {
  const stem = fileName.replace(/\.css$/i, "");
  const match = cssText.match(/^\uFEFF?\s*\/\*([\s\S]*?)\*\//);
  if (!match) {
    return {
      meta: { name: stem, id: slugify(stem) || "theme", mode: "both" },
      valid: false,
      error: "Theme CSS must start with a multiline YAML comment block (/* ... */).",
    };
  }

  const rawLines = match[1].split(/\r?\n/);
  const parsed: Record<string, string> = {};

  for (const rawLine of rawLines) {
    const cleaned = rawLine.replace(/^\s*\*?\s?/, "").trim();
    if (!cleaned || cleaned === "---" || cleaned.startsWith("#")) continue;
    const colonIdx = cleaned.indexOf(":");
    if (colonIdx <= 0) continue;
    const key = cleaned.slice(0, colonIdx).trim();
    const val = unquoteYaml(cleaned.slice(colonIdx + 1));
    if (!/^[a-zA-Z0-9_-]+$/.test(key) || !val) continue;
    parsed[key] = val;
  }

  const name = parsed.name?.trim() ?? "";
  if (!name) {
    return {
      meta: { name: stem, id: slugify(stem) || "theme", mode: "both" },
      valid: false,
      error: "Theme YAML comment must include a 'name:' field.",
    };
  }

  const id = slugify(parsed.id || name || stem) || "theme";
  const mode = normalizeThemeMode(parsed.mode ?? parsed.modes ?? parsed.scheme);

  return {
    meta: {
      ...parsed,
      name,
      id,
      mode,
    },
    valid: true,
  };
}

export function parseSnippetMetadata(
  cssText: string,
  fileName: string
): { name: string; description?: string } {
  const stem = fileName.replace(/\.css$/i, "");
  const parsed = parseThemeMetadata(cssText, fileName);
  if (parsed.valid) {
    return {
      name: parsed.meta.name || stem,
      description: parsed.meta.description,
    };
  }
  return { name: stem };
}

export function wrapCssInLayer(cssText: string, layerName: string): string {
  const trimmed = cssText.replace(/^\uFEFF/, "").trim();
  if (!trimmed) return "";

  const imports: string[] = [];
  const body = trimmed
    .replace(/@charset\s+[^;]+;/gi, "")
    .replace(/@import\s+([^;]+);/gi, (_full, expr: string) => {
      const cleanExpr = expr.trim();
      if (/\blayer\s*(?:\(|;|$)/i.test(cleanExpr)) {
        imports.push(`@import ${cleanExpr};`);
      } else {
        imports.push(`@import ${cleanExpr} layer(${layerName});`);
      }
      return "";
    })
    .trim();

  const parts: string[] = [];
  if (imports.length > 0) parts.push(imports.join("\n"));
  if (body) parts.push(`@layer ${layerName} {\n${body}\n}`);
  return parts.join("\n\n");
}

const STYLE_ORDER = [
  "rn-vault-fonts",
  "rn-plugin-css",
  "rn-theme-css",
  "rn-settings-vars",
  "rn-user-snippets",
  "rn-user-css",
] as const;

function ensureStyleElement(id: (typeof STYLE_ORDER)[number]): HTMLStyleElement {
  let el = document.getElementById(id) as HTMLStyleElement | null;
  if (el) return el;

  el = document.createElement("style");
  el.id = id;

  const idx = STYLE_ORDER.indexOf(id);
  for (let i = idx + 1; i < STYLE_ORDER.length; i++) {
    const nextEl = document.getElementById(STYLE_ORDER[i]);
    if (nextEl?.parentNode) {
      nextEl.parentNode.insertBefore(el, nextEl);
      return el;
    }
  }
  document.head.appendChild(el);
  return el;
}

export function applyThemeCss(cssText: string) {
  if (typeof document === "undefined") return;
  const el = ensureStyleElement("rn-theme-css");
  el.textContent = wrapCssInLayer(cssText, "rn-theme");
}

function parseHexToRgb(color: string): [number, number, number] | null {
  const clean = color.trim().replace(/^#/, "");
  if (!/^[0-9a-fA-F]{3}$|^[0-9a-fA-F]{6}$/.test(clean)) return null;
  const full =
    clean.length === 3
      ? clean
          .split("")
          .map((c) => c + c)
          .join("")
      : clean;
  return [
    parseInt(full.slice(0, 2), 16),
    parseInt(full.slice(2, 4), 16),
    parseInt(full.slice(4, 6), 16),
  ];
}

export function applySettingsVars(opts: {
  uiFontSize: number;
  fontSize: number;
  fontFamily: string;
  uiFontFamily?: string;
  textFontFamily?: string;
  monoFontFamily?: string;
  accentColor: string;
  resolvedScheme: "light" | "dark";
}) {
  if (typeof document === "undefined") return;
  const el = ensureStyleElement("rn-settings-vars");
  const lines: string[] = [];
  lines.push(`html { font-size: ${opts.uiFontSize}px; }`);

  const rootProps: string[] = [`  --rn-editor-font-size: ${opts.fontSize}px;`];

  const fam = opts.fontFamily.trim();
  const slot = (specific?: string) => {
    const v = (specific ?? "").trim();
    return v || fam;
  };
  const sans = slot(opts.uiFontFamily);
  if (sans) rootProps.push(`  --rn-font-sans: ${sans};`);
  const serif = slot(opts.textFontFamily);
  if (serif) rootProps.push(`  --rn-font-serif: ${serif};`);
  const mono = slot(opts.monoFontFamily);
  if (mono) rootProps.push(`  --rn-font-mono: ${mono};`);

  const accent = opts.accentColor.trim();
  if (accent) {
    rootProps.push(`  --rn-accent: ${accent};`);
    // Drive ui-sdk filled controls (progress/meter indicators, switch,
    // slider, segmented thumb, primary buttons) from the accent too:
    // they key off --ui-primary, not --rn-accent.
    rootProps.push(`  --ui-primary: ${accent};`);
    rootProps.push(`  --ui-primary-foreground: #ffffff;`);
    rootProps.push(`  --rn-selection-bg: color-mix(in srgb, ${accent} 22%, transparent);`);
    rootProps.push(`  --ui-ring: ${accent};`);
    rootProps.push(`  --ui-ring-border: ${accent};`);
    const rgb = parseHexToRgb(accent);
    if (rgb) {
      const alpha = opts.resolvedScheme === "dark" ? 0.16 : 0.12;
      rootProps.push(
        `  --rn-accent-soft: rgba(${rgb[0]}, ${rgb[1]}, ${rgb[2]}, ${alpha});`
      );
    } else {
      rootProps.push(
        `  --rn-accent-soft: color-mix(in srgb, ${accent} 14%, transparent);`
      );
    }
  }

  lines.push(`:root {\n${rootProps.join("\n")}\n}`);
  el.textContent = `@layer rn-settings {\n${lines.join("\n")}\n}`;
}

export function applyUserSnippetsCss(
  snippets: VaultSnippet[],
  enabledFileNames: string[]
) {
  if (typeof document === "undefined") return;
  const el = ensureStyleElement("rn-user-snippets");
  const enabledSet = new Set(enabledFileNames);
  const blocks: string[] = [];
  for (const snippet of snippets) {
    if (!enabledSet.has(snippet.fileName)) continue;
    const wrapped = wrapCssInLayer(snippet.css, "rn-user");
    if (wrapped) blocks.push(wrapped);
  }
  el.textContent = blocks.join("\n\n");
}

export function applyInlineUserCss(customCss: string) {
  if (typeof document === "undefined") return;
  const el = ensureStyleElement("rn-user-css");
  el.textContent = wrapCssInLayer(customCss, "rn-user");
}

export function clearVaultThemesAndSnippets() {
  if (typeof document === "undefined") return;
  for (const id of [
    "rn-theme-css",
    "rn-settings-vars",
    "rn-user-snippets",
    "rn-user-css",
  ]) {
    const el = document.getElementById(id);
    if (el) el.textContent = "";
  }
}

export async function loadVaultThemes(vaultPath: string): Promise<VaultTheme[]> {
  const entries = await listVaultThemes(vaultPath);
  const loaded = await Promise.all(
    entries.map(async (entry): Promise<VaultTheme | null> => {
      try {
        const css = await readVaultFile(vaultPath, entry.relPath);
        const parsed = parseThemeMetadata(css, entry.name);
        return {
          fileName: entry.name,
          relPath: entry.relPath,
          size: entry.size,
          meta: parsed.meta,
          css,
          valid: parsed.valid,
          error: parsed.error,
        };
      } catch {
        return null;
      }
    })
  );
  return loaded.filter((t): t is VaultTheme => t !== null);
}

export async function loadVaultSnippets(
  vaultPath: string
): Promise<VaultSnippet[]> {
  const entries = await listVaultSnippets(vaultPath);
  const loaded = await Promise.all(
    entries.map(async (entry): Promise<VaultSnippet | null> => {
      try {
        const css = await readVaultFile(vaultPath, entry.relPath);
        const meta = parseSnippetMetadata(css, entry.name);
        return {
          fileName: entry.name,
          relPath: entry.relPath,
          size: entry.size,
          name: meta.name,
          description: meta.description,
          css,
        };
      } catch {
        return null;
      }
    })
  );
  return loaded.filter((s): s is VaultSnippet => s !== null);
}

export function sanitizeCssFileName(rawName: string): string {
  const base = rawName.replace(/[\\/]/g, "_").trim();
  if (!base) return "";
  return base.toLowerCase().endsWith(".css") ? base : `${base}.css`;
}

export async function uploadVaultThemeFiles(
  vaultPath: string,
  files: FileList | File[]
): Promise<{
  uploaded: Array<{ fileName: string; name: string }>;
  rejected: Array<{ fileName: string; reason: string }>;
}> {
  const uploaded: Array<{ fileName: string; name: string }> = [];
  const rejected: Array<{ fileName: string; reason: string }> = [];

  for (const file of Array.from(files)) {
    const cleanName = file.name.replace(/[\\/]/g, "_").trim();
    if (!cleanName.toLowerCase().endsWith(".css")) {
      rejected.push({
        fileName: file.name,
        reason: "Only .css files are supported for themes.",
      });
      continue;
    }
    const text = await file.text();
    const parsed = parseThemeMetadata(text, cleanName);
    if (!parsed.valid) {
      rejected.push({
        fileName: cleanName,
        reason: parsed.error ?? "Missing YAML metadata comment header.",
      });
      continue;
    }
    await writeVaultFile(vaultPath, `.riddlenote/themes/${cleanName}`, text);
    uploaded.push({ fileName: cleanName, name: parsed.meta.name });
  }

  return { uploaded, rejected };
}

export async function uploadVaultSnippetFiles(
  vaultPath: string,
  files: FileList | File[]
): Promise<{
  uploaded: string[];
  rejected: Array<{ fileName: string; reason: string }>;
}> {
  const uploaded: string[] = [];
  const rejected: Array<{ fileName: string; reason: string }> = [];

  for (const file of Array.from(files)) {
    const cleanName = file.name.replace(/[\\/]/g, "_").trim();
    if (!cleanName.toLowerCase().endsWith(".css")) {
      rejected.push({
        fileName: file.name,
        reason: "Only .css files are supported for snippets.",
      });
      continue;
    }
    const text = await file.text();
    await writeVaultFile(vaultPath, `.riddlenote/snippets/${cleanName}`, text);
    uploaded.push(cleanName);
  }

  return { uploaded, rejected };
}

export async function saveVaultSnippetText(
  vaultPath: string,
  fileName: string,
  cssText: string
): Promise<string> {
  const cleanName = sanitizeCssFileName(fileName);
  if (!cleanName) throw new Error("Snippet file name cannot be empty.");
  await writeVaultFile(vaultPath, `.riddlenote/snippets/${cleanName}`, cssText);
  return cleanName;
}

export async function deleteVaultThemeFile(
  vaultPath: string,
  relPath: string
): Promise<void> {
  await deleteVaultEntry(vaultPath, relPath);
}

export async function deleteVaultSnippetFile(
  vaultPath: string,
  relPath: string
): Promise<void> {
  await deleteVaultEntry(vaultPath, relPath);
}
