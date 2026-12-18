import { openUrl } from "@tauri-apps/plugin-opener";

const EXTERNAL_SCHEME_RE = /^(https?:|mailto:|tel:)/i;

export function isExternalUrl(url: string): boolean {
  return EXTERNAL_SCHEME_RE.test(url.trim());
}

export async function openExternalUrl(url: string): Promise<void> {
  const trimmed = url.trim();
  if (!trimmed) return;
  try {
    await openUrl(trimmed);
  } catch (err) {
    console.error("Failed to open external URL:", trimmed, err);
  }
}
