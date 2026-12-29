import type { SyncV2PendingItem } from "$lib/api/syncV2";

export interface MassDeleteFolderBreakdown {
  folder: string;
  count: number;
}

export interface MassDeletePrompt {
  id: string;
  deleted: number;
  total: number;
  folders: MassDeleteFolderBreakdown[];
  samplePaths: string[];
}

export interface FileDeletePrompt {
  id: string;
  fileId: string;
  relPath: string;
  folder: string;
}

export interface FolderDeleteGroup {
  folder: string;
  count: number;
  files: FileDeletePrompt[];
}

export interface GroupedPendingApprovals {
  massDeletes: MassDeletePrompt[];
  folderDeletes: FolderDeleteGroup[];
  fileDeletes: FileDeletePrompt[];
}

function parentFolderOf(relPath: string): string {
  const idx = relPath.lastIndexOf("/");
  if (idx <= 0) return "(root)";
  return relPath.slice(0, idx);
}

export function groupPendingApprovals(items: SyncV2PendingItem[]): GroupedPendingApprovals {
  const massDeletes: MassDeletePrompt[] = [];
  const rawFileDeletes: FileDeletePrompt[] = [];

  for (const item of items) {
    let payload: Record<string, unknown> = {};
    try {
      payload = JSON.parse(item.payload_json) as Record<string, unknown>;
    } catch {
      payload = {};
    }

    if (item.kind === "mass_delete") {
      const deleted = typeof payload.deleted === "number" ? payload.deleted : 0;
      const total = typeof payload.total === "number" ? payload.total : 0;
      const folders: MassDeleteFolderBreakdown[] = Array.isArray(payload.folders)
        ? payload.folders
            .filter(
              (f): f is { folder: string; count: number } =>
                Boolean(f) &&
                typeof (f as { folder?: unknown }).folder === "string" &&
                typeof (f as { count?: unknown }).count === "number"
            )
            .map((f) => ({ folder: f.folder, count: f.count }))
        : [];
      const samplePaths: string[] = Array.isArray(payload.samplePaths)
        ? payload.samplePaths.filter((p): p is string => typeof p === "string")
        : [];
      const candidate: MassDeletePrompt = { id: item.id, deleted, total, folders, samplePaths };
      if (massDeletes.length === 0) {
        massDeletes.push(candidate);
      } else {
        const cur = massDeletes[0];
        // Prefer the entry with folder breakdown or larger counts (superseding legacy timestamped rows).
        if (
          (candidate.folders.length > cur.folders.length) ||
          (candidate.folders.length === cur.folders.length && candidate.deleted >= cur.deleted)
        ) {
          massDeletes[0] = candidate;
        }
      }
    } else if (item.kind === "delete_approval") {
      const relPath =
        typeof payload.relPath === "string" && payload.relPath.length > 0
          ? payload.relPath
          : item.file_id.slice(0, 12);
      rawFileDeletes.push({
        id: item.id,
        fileId: item.file_id,
        relPath,
        folder: parentFolderOf(relPath),
      });
    }
  }

  const byFolder = new Map<string, FileDeletePrompt[]>();
  for (const f of rawFileDeletes) {
    const list = byFolder.get(f.folder) ?? [];
    list.push(f);
    byFolder.set(f.folder, list);
  }

  const folderDeletes: FolderDeleteGroup[] = [];
  const fileDeletes: FileDeletePrompt[] = [];
  for (const [folder, files] of byFolder.entries()) {
    if (files.length >= 2) {
      folderDeletes.push({ folder, count: files.length, files });
    } else {
      fileDeletes.push(...files);
    }
  }

  folderDeletes.sort((a, b) => b.count - a.count || a.folder.localeCompare(b.folder));
  fileDeletes.sort((a, b) => a.relPath.localeCompare(b.relPath));

  return { massDeletes, folderDeletes, fileDeletes };
}
