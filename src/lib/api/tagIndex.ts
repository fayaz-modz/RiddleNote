import { invoke } from "@tauri-apps/api/core";
import { readVaultFile, writeVaultFile } from "./vault";

export interface TagIndexStatus {
  state: "indexing" | "idle";
  indexed: number;
  total: number;
  tagCount: number;
}

export interface IndexedTagRow {
  tag: string;
  count: number;
}

export interface PinnedTagEntry {
  pinned: boolean;
  updatedAt: number;
}

export interface PinnedTagsFile {
  tags: Record<string, PinnedTagEntry>;
}

const PINNED_TAGS_REL = ".riddlenote/pinned-tags.json";

export async function vaultIndexRebuild(vaultPath: string): Promise<TagIndexStatus> {
  return invoke<TagIndexStatus>("vault_index_rebuild", { vaultPath });
}

export async function vaultIndexUpdateFile(
  vaultPath: string,
  relPath: string,
  content: string
): Promise<number> {
  return invoke<number>("vault_index_update_file", { vaultPath, relPath, content });
}

export async function vaultIndexRemoveFile(
  vaultPath: string,
  relPath: string
): Promise<number> {
  return invoke<number>("vault_index_remove_file", { vaultPath, relPath });
}

export async function vaultIndexQueryTags(
  vaultPath: string,
  prefix?: string
): Promise<IndexedTagRow[]> {
  return invoke<IndexedTagRow[]>("vault_index_query_tags", {
    vaultPath,
    prefix: prefix ?? null,
  });
}

export async function loadPinnedTagsFile(vaultPath: string): Promise<PinnedTagsFile> {
  try {
    const raw = await readVaultFile(vaultPath, PINNED_TAGS_REL);
    const parsed = JSON.parse(raw) as Partial<PinnedTagsFile>;
    if (parsed && typeof parsed.tags === "object" && parsed.tags) {
      return { tags: parsed.tags };
    }
  } catch {
    // Missing or unreadable file defaults to empty.
  }
  return { tags: {} };
}

export async function savePinnedTagsFile(
  vaultPath: string,
  file: PinnedTagsFile
): Promise<void> {
  await writeVaultFile(vaultPath, PINNED_TAGS_REL, JSON.stringify(file, null, 2));
}

export function getPinnedTagList(file: PinnedTagsFile): string[] {
  return Object.entries(file.tags)
    .filter(([, entry]) => entry?.pinned)
    .map(([tag]) => tag);
}
