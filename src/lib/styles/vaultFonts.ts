import {
  deleteVaultEntry,
  listVaultFonts,
  readVaultBinaryDataUrl,
  readVaultFile,
  writeVaultBinaryFile,
  writeVaultFile,
} from "$lib/api/vault";
import type { VaultFontEntry } from "$lib/types";

const FONT_EXTENSIONS = new Set(["ttf", "otf", "woff", "woff2"]);
const ALLOWED_EXTENSIONS = new Set(["ttf", "otf", "woff", "woff2", "css"]);

function fontFormat(ext: string): string {
  switch (ext) {
    case "woff2":
      return "woff2";
    case "woff":
      return "woff";
    case "otf":
      return "opentype";
    default:
      return "truetype";
  }
}

function inferWeightAndStyle(stem: string): {
  family: string;
  weight: number;
  style: "normal" | "italic";
} {
  const lower = stem.toLowerCase();
  const style: "normal" | "italic" = /(italic|oblique)/i.test(lower)
    ? "italic"
    : "normal";
  let weight = 400;
  if (/thin|hairline/i.test(lower)) weight = 100;
  else if (/extralight|ultralight/i.test(lower)) weight = 200;
  else if (/light/i.test(lower)) weight = 300;
  else if (/medium/i.test(lower)) weight = 500;
  else if (/semibold|demibold/i.test(lower)) weight = 600;
  else if (/extrabold|ultrabold/i.test(lower)) weight = 800;
  else if (/black|heavy/i.test(lower)) weight = 900;
  else if (/bold/i.test(lower)) weight = 700;

  const cleaned = stem
    .replace(
      /[-_ ]*(thin|hairline|extralight|ultralight|light|regular|normal|book|medium|semibold|demibold|extrabold|ultrabold|bold|black|heavy|italic|oblique)+/gi,
      ""
    )
    .replace(/[-_ ]+$/g, "")
    .trim();

  return {
    family: cleaned || stem,
    weight,
    style,
  };
}

function extractFontFamilies(cssText: string): string[] {
  const found = new Set<string>();
  const re = /font-family\s*:\s*([^;{}]+)/gi;
  let match: RegExpExecArray | null;
  while ((match = re.exec(cssText)) !== null) {
    const first = match[1].split(",")[0]?.trim().replace(/^["']|["']$/g, "");
    if (first && !/^(inherit|initial|unset|sans-serif|serif|monospace)$/i.test(first)) {
      found.add(first);
    }
  }
  return Array.from(found);
}

function getVaultFontStyleEl(): HTMLStyleElement {
  let el = document.getElementById("rn-vault-fonts") as HTMLStyleElement | null;
  if (!el) {
    el = document.createElement("style");
    el.id = "rn-vault-fonts";
    for (const id of [
      "rn-plugin-css",
      "rn-theme-css",
      "rn-settings-vars",
      "rn-user-snippets",
      "rn-user-css",
    ]) {
      const target = document.getElementById(id);
      if (target?.parentNode) {
        target.parentNode.insertBefore(el, target);
        return el;
      }
    }
    document.head.appendChild(el);
  }
  return el;
}

export function clearVaultFonts() {
  const el = document.getElementById("rn-vault-fonts");
  if (el) el.textContent = "";
}

export async function loadVaultFonts(vaultPath: string): Promise<{
  entries: VaultFontEntry[];
  families: string[];
}> {
  const entries = await listVaultFonts(vaultPath);
  const fontFiles = entries.filter((entry) => FONT_EXTENSIONS.has(entry.ext));
  const cssFiles = entries.filter((entry) => entry.ext === "css");

  const dataUrlMap = new Map<string, string>();
  await Promise.all(
    fontFiles.map(async (entry) => {
      try {
        const dataUrl = await readVaultBinaryDataUrl(vaultPath, entry.relPath);
        dataUrlMap.set(entry.name.toLowerCase(), dataUrl);
      } catch {
        // Skip unreadable font file.
      }
    })
  );

  const referencedFonts = new Set<string>();
  const cssBlocks: string[] = [];

  for (const cssEntry of cssFiles) {
    try {
      const rawCss = await readVaultFile(vaultPath, cssEntry.relPath);
      const rewritten = rawCss.replace(
        /url\(\s*(['"]?)([^)'"]+)\1\s*\)/gi,
        (full, _quote: string, rawRef: string) => {
          const cleanRef = rawRef.split(/[?#]/)[0].trim();
          const baseName = cleanRef.split("/").pop()?.toLowerCase() ?? "";
          const dataUrl = dataUrlMap.get(baseName);
          if (!dataUrl) return full;
          referencedFonts.add(baseName);
          return `url("${dataUrl}")`;
        }
      );
      if (rewritten.trim()) cssBlocks.push(rewritten);
    } catch {
      // Skip unreadable CSS file.
    }
  }

  for (const fontEntry of fontFiles) {
    const key = fontEntry.name.toLowerCase();
    if (referencedFonts.has(key)) continue;
    const dataUrl = dataUrlMap.get(key);
    if (!dataUrl) continue;
    const stem = fontEntry.name.replace(/\.[^.]+$/, "");
    const meta = inferWeightAndStyle(stem);
    const safeFamily = meta.family.replace(/"/g, '\\"');
    cssBlocks.push(
      `@font-face {\n  font-family: "${safeFamily}";\n  src: url("${dataUrl}") format("${fontFormat(fontEntry.ext)}");\n  font-weight: ${meta.weight};\n  font-style: ${meta.style};\n  font-display: swap;\n}`
    );
  }

  const combinedCss = cssBlocks.join("\n\n");
  if (typeof document !== "undefined") {
    getVaultFontStyleEl().textContent = combinedCss;
  }

  return {
    entries,
    families: extractFontFamilies(combinedCss),
  };
}

export async function uploadVaultFontFiles(
  vaultPath: string,
  files: FileList | File[]
): Promise<{ uploaded: string[]; skipped: string[] }> {
  const uploaded: string[] = [];
  const skipped: string[] = [];

  for (const file of Array.from(files)) {
    const cleanName = file.name.replace(/[\\/]/g, "_").trim();
    const ext = cleanName.split(".").pop()?.toLowerCase() ?? "";
    if (!cleanName || !ALLOWED_EXTENSIONS.has(ext)) {
      skipped.push(file.name);
      continue;
    }
    const relPath = `.riddlenote/fonts/${cleanName}`;
    if (ext === "css") {
      const text = await file.text();
      await writeVaultFile(vaultPath, relPath, text);
    } else {
      const buf = new Uint8Array(await file.arrayBuffer());
      await writeVaultBinaryFile(vaultPath, relPath, Array.from(buf));
    }
    uploaded.push(cleanName);
  }

  return { uploaded, skipped };
}

export async function deleteVaultFontFile(
  vaultPath: string,
  relPath: string
): Promise<void> {
  await deleteVaultEntry(vaultPath, relPath);
}
