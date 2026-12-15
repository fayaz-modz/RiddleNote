import {
  readImage,
  readText,
  writeText,
} from "@tauri-apps/plugin-clipboard-manager";

/** Clipboard access via the native Tauri plugin first (WebKitGTK has no
 *  working `navigator.clipboard` async API), falling back to the web API
 *  where available. Failures resolve to null/false instead of rejecting. */
export async function readClipboardText(): Promise<string | null> {
  try {
    return await readText();
  } catch {
    // Fall through to the web clipboard.
  }
  try {
    if (typeof navigator.clipboard?.readText !== "function") return null;
    return await navigator.clipboard.readText();
  } catch {
    return null;
  }
}

export async function writeClipboardText(text: string): Promise<boolean> {
  try {
    await writeText(text);
    return true;
  } catch {
    // Fall through to the web clipboard.
  }
  try {
    if (typeof navigator.clipboard?.writeText !== "function") return false;
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return false;
  }
}

/** Read a clipboard image as a PNG blob, or null when the clipboard holds
 *  no image (or the platform can't provide one, e.g. Android). */
export async function readClipboardImage(): Promise<Blob | null> {
  try {
    const image = await readImage();
    const [rgba, size] = await Promise.all([image.rgba(), image.size()]);
    if (!size.width || !size.height) return null;
    const canvas = document.createElement("canvas");
    canvas.width = size.width;
    canvas.height = size.height;
    const ctx = canvas.getContext("2d");
    if (!ctx) return null;
    ctx.putImageData(
      new ImageData(new Uint8ClampedArray(rgba), size.width, size.height),
      0,
      0
    );
    return await new Promise<Blob | null>((resolve) =>
      canvas.toBlob((blob) => resolve(blob), "image/png")
    );
  } catch {
    return null;
  }
}
