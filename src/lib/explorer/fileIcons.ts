import type { Component } from "svelte";
import {
  Database,
  File,
  FileCode,
  FileHtml,
  FileImage,
  FilePdf,
  FileText,
  FilmStrip,
  MusicNote,
  PenNib,
} from "phosphor-svelte";

export type FileIconSpec =
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  | { kind: "component"; component: Component<any> }
  | { kind: "svg"; svg: string };

const pluginIcons = new Map<string, FileIconSpec>();

function normExt(ext: string): string {
  return ext.trim().replace(/^\./, "").toLowerCase();
}

/** Register a custom file icon for one or more extensions (plugin hook). Returns an unsubscribe. */
export function registerFileIcon(extensions: string[], icon: FileIconSpec): () => void {
  const keys = extensions.map(normExt).filter(Boolean);
  for (const k of keys) pluginIcons.set(k, icon);
  return () => {
    for (const k of keys) {
      if (pluginIcons.get(k) === icon) pluginIcons.delete(k);
    }
  };
}

export function resolveFileIcon(ext: string): FileIconSpec {
  const key = normExt(ext);
  const custom = pluginIcons.get(key);
  if (custom) return custom;

  if (key === "rdb") return { kind: "component", component: Database };
  if (key === "pdf") return { kind: "component", component: FilePdf };
  if (key === "html" || key === "htm") return { kind: "component", component: FileHtml };
  if (["png", "jpg", "jpeg", "gif", "webp", "avif", "svg"].includes(key)) {
    return { kind: "component", component: FileImage };
  }
  if (["mp4", "webm", "mov", "mkv"].includes(key)) {
    return { kind: "component", component: FilmStrip };
  }
  if (["mp3", "wav", "ogg", "m4a", "flac"].includes(key)) {
    return { kind: "component", component: MusicNote };
  }
  if (["excalidraw", "draw"].includes(key)) {
    return { kind: "component", component: PenNib };
  }
  if (["css", "js", "ts", "svelte", "json", "csv", "typ", "rs", "py", "sh", "toml", "yaml", "yml"].includes(key)) {
    return { kind: "component", component: FileCode };
  }
  if (["md", "markdown", "txt", ""].includes(key)) {
    return { kind: "component", component: FileText };
  }
  return { kind: "component", component: File };
}
