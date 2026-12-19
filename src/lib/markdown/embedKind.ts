/**
 * Classify a `![[...]]` embed target by extension: "database", "html",
 * "svg", "image", "video", "audio", "pdf", or "note". The single
 * implementation shared by the markdown renderer, embed hydration, and
 * the live-preview editor widget.
 */
export function classifyEmbed(target: string): string {
  const base = target.split("#")[0];
  const ext = base.split(".").pop()?.toLowerCase() ?? "";
  if (ext === "rdb") return "database";
  if (ext === "html" || ext === "htm") return "html";
  if (ext === "svg") return "svg";
  if (ext === "typ") return "typst";
  if (["png", "jpg", "jpeg", "gif", "webp", "avif"].includes(ext)) return "image";
  if (["mp4", "webm", "mov"].includes(ext)) return "video";
  if (["mp3", "wav", "ogg", "m4a"].includes(ext)) return "audio";
  if (ext === "pdf") return "pdf";
  return "note";
}
