import { findAnyPluginForExtension } from "$lib/plugins/contributions";

/**
 * Classify a `![[...]]` embed target by extension: "database", "html",
 * "svg", "typst", "image", "video", "audio", "pdf", "plugin",
 * "plugin-disabled", "unsupported", or "note".
 */
export function classifyEmbed(target: string): string {
  const base = target.split("#")[0];
  const fileName = base.split("/").pop() ?? base;
  const dotIdx = fileName.lastIndexOf(".");
  const ext = dotIdx > 0 ? fileName.slice(dotIdx + 1).toLowerCase() : "";
  if (ext === "rdb") return "database";
  if (ext === "html" || ext === "htm") return "html";
  if (ext === "svg") return "svg";
  if (ext === "typ") return "typst";
  if (["png", "jpg", "jpeg", "gif", "webp", "avif"].includes(ext)) return "image";
  if (["mp4", "webm", "mov"].includes(ext)) return "video";
  if (["mp3", "wav", "ogg", "m4a"].includes(ext)) return "audio";
  if (ext === "pdf") return "pdf";
  if (ext && ext !== "md" && ext !== "markdown") {
    const pluginMatch = findAnyPluginForExtension(ext);
    if (pluginMatch) {
      return pluginMatch.enabled ? "plugin" : "plugin-disabled";
    }
    // Treat alphabetic/alphanumeric file extensions as unsupported rather than notes,
    // while keeping date-like note names (e.g. "Meeting.2026") as notes.
    if (/^[a-z][a-z0-9]{1,15}$/.test(ext)) {
      return "unsupported";
    }
  }
  return "note";
}
