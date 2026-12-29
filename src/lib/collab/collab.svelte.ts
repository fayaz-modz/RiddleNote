import {
  collabDeleteShare,
  collabGetState,
  collabJoinStatus,
  collabMountShare,
  collabPushShareToPeer,
  collabReplacePeerId,
  collabRemoveTrustedDevice,
  collabRequestJoin,
  collabRespondDeleteNotice,
  collabRestoreRejectedDelete,
  collabDismissRejectedDelete,
  collabRespondJoin,
  collabRespondShareOffer,
  collabSaveShare,
  collabSetOpenFile,
} from "$lib/api/collab";
import {
  syncV2ApproveDelete,
  syncV2ApproveDeleteFolder,
  syncV2ApproveMassDelete,
  syncV2ListVersions,
  syncV2RejectDelete,
  syncV2RejectDeleteFolder,
  syncV2RejectMassDelete,
  syncV2RestoreVersion,
  syncV2RunBgWindow,
  syncV2Scan,
  syncV2Status,
  syncV2SyncPeer,
  type SyncV2Status,
  type SyncV2VersionRecord,
} from "$lib/api/syncV2";
import { resolveVaultRelPath } from "$lib/markdown/htmlUtils";
import { pushPluginNotification } from "$lib/plugins/notifications.svelte";
import type {
  CollabPresence,
  CollabStateResponse,
  DirectShareOffer,
  IncomingDeleteNotice,
  RejectedDeleteNotice,
  OutgoingJoin,
  PairingRequest,
  PeerStatus,
  ShareEntry,
  ShareScope,
  SyncStatusPayload,
  TrustedDevice,
} from "$lib/types";
import {
  effectiveShareScopePath,
  shareLocalPath as shareLocalPathPure,
  shareLocalRoot as shareLocalRootPure,
  shareRelativePath as shareRelativePathPure,
} from "./sharePaths";

export interface ShareDialogRequest {
  scope: ShareScope;
  targetPath: string;
  shareId?: string;
  initialTab?: "share" | "join" | "scan";
  invite?: string;
}

const ALIAS_STORAGE_KEY = "rn:peer-aliases";

function loadPeerAliases(): Record<string, string> {
  if (typeof localStorage === "undefined") return {};
  try {
    const raw = localStorage.getItem(ALIAS_STORAGE_KEY);
    return raw ? (JSON.parse(raw) as Record<string, string>) : {};
  } catch {
    return {};
  }
}

export const collabStore = $state<{
  localNodeId: string;
  localDeviceName: string;
  shares: ShareEntry[];
  pendingRequests: PairingRequest[];
  outgoingJoins: OutgoingJoin[];
  trustedDevices: TrustedDevice[];
  incomingOffers: DirectShareOffer[];
  incomingDeletes: IncomingDeleteNotice[];
  rejectedDeletes: RejectedDeleteNotice[];
  peerStatuses: PeerStatus[];
  presence: CollabPresence[];
  peerAliases: Record<string, string>;
  syncing: boolean;
  syncStatus: SyncStatusPayload;
  lastSyncResult: {
    at: number;
    updatedFiles: string[];
    pushedFiles: string[];
    mergedFiles: string[];
    conflictFiles: string[];
    errors: string[];
    peersContacted: number;
  } | null;
  status: string;
  syncV2: SyncV2Status | null;
  syncV2Versions: SyncV2VersionRecord[];
  syncV2Errors: string[];
  dialogRequest: ShareDialogRequest | null;
}>({
  localNodeId: "",
  localDeviceName: "",
  shares: [],
  pendingRequests: [],
  outgoingJoins: [],
  trustedDevices: [],
  incomingOffers: [],
  incomingDeletes: [],
  rejectedDeletes: [],
  peerStatuses: [],
  presence: [],
  peerAliases: loadPeerAliases(),
  syncing: false,
  syncStatus: {
    state: "synced",
    bytesPerSec: 0,
    completedFiles: 0,
    totalFiles: 0,
    message: "Synced",
  },
  lastSyncResult: null,
  status: "",
  syncV2: null,
  syncV2Versions: [],
  syncV2Errors: [],
  dialogRequest: null,
});

export function setSyncStatus(next: SyncStatusPayload) {
  collabStore.syncStatus = next;
  collabStore.syncing = next.state === "indexing" || next.state === "syncing";
}

function applyState(res: CollabStateResponse) {
  collabStore.localNodeId = res.localNodeId;
  if (res.localNodeId && collabStore.status.startsWith("Collab init:")) {
    collabStore.status = "";
  }
  collabStore.shares = res.shares;
  collabStore.pendingRequests = res.pendingRequests ?? [];
  collabStore.outgoingJoins = res.outgoingJoins ?? [];
  collabStore.trustedDevices = res.trustedDevices ?? [];
  collabStore.incomingOffers = res.incomingOffers ?? [];
  collabStore.incomingDeletes = res.incomingDeletes ?? [];
  collabStore.rejectedDeletes = res.rejectedDeletes ?? [];
  collabStore.peerStatuses = res.peerStatuses ?? [];
  if (res.syncStatus && res.syncStatus.state) {
    setSyncStatus(res.syncStatus);
  }
}

export function applyCollabState(res: CollabStateResponse) {
  applyState(res);
}

export async function respondDeleteNotice(
  vaultPath: string,
  noticeId: string,
  accept: boolean
) {
  const res = await collabRespondDeleteNotice(vaultPath, noticeId, accept);
  applyState(res);
  return res;
}

export async function restoreRejectedDelete(
  vaultPath: string,
  shareId: string,
  relPath: string
) {
  const res = await collabRestoreRejectedDelete(vaultPath, shareId, relPath);
  applyState(res);
  return res;
}

export async function dismissRejectedDelete(
  vaultPath: string,
  shareId: string,
  relPath: string
) {
  const res = await collabDismissRejectedDelete(vaultPath, shareId, relPath);
  applyState(res);
  return res;
}

export function getPeerDisplayName(nodeId: string, fallbackName = ""): string {
  const alias = collabStore.peerAliases[nodeId]?.trim();
  if (alias) return alias;
  const status = collabStore.peerStatuses.find((p) => p.nodeId === nodeId);
  if (status?.name?.trim()) return status.name.trim();
  const trusted = collabStore.trustedDevices.find((d) => d.nodeId === nodeId);
  if (trusted?.name?.trim()) return trusted.name.trim();
  if (fallbackName.trim()) return fallbackName.trim();
  return nodeId ? nodeId.slice(0, 8) : "Peer";
}

export function setPeerDisplayName(nodeId: string, alias: string) {
  const next = { ...collabStore.peerAliases };
  const trimmed = alias.trim();
  if (trimmed) {
    next[nodeId] = trimmed;
  } else {
    delete next[nodeId];
  }
  collabStore.peerAliases = next;
  if (typeof localStorage !== "undefined") {
    try {
      localStorage.setItem(ALIAS_STORAGE_KEY, JSON.stringify(next));
    } catch {
      // Ignore quota errors.
    }
  }
}

export function getPeerAvatarId(nodeId: string): string {
  const status = collabStore.peerStatuses.find((p) => p.nodeId === nodeId);
  if (status?.avatarId) return status.avatarId;
  const trusted = collabStore.trustedDevices.find((d) => d.nodeId === nodeId);
  if (trusted?.avatarId) return trusted.avatarId;
  return "";
}

export function onlinePeerCount(): number {
  return collabStore.peerStatuses.filter((p) => p.online).length;
}

export function totalKnownPeers(): number {
  const ids = new Set<string>();
  for (const d of collabStore.trustedDevices) ids.add(d.nodeId);
  for (const s of collabStore.shares) {
    if (s.ownerNodeId && s.ownerNodeId !== collabStore.localNodeId) {
      ids.add(s.ownerNodeId);
    }
    for (const p of s.peers) {
      if (p.nodeId !== collabStore.localNodeId) ids.add(p.nodeId);
    }
  }
  return ids.size;
}

export function openShareDialog(req: ShareDialogRequest) {
  collabStore.dialogRequest = req;
}

export function closeShareDialog() {
  collabStore.dialogRequest = null;
}

export async function refreshCollabState(
  vaultPath: string,
  deviceName?: string,
  avatarId?: string
): Promise<boolean> {
  if (!vaultPath) return false;
  if (deviceName?.trim()) collabStore.localDeviceName = deviceName.trim();
  try {
    const res = await collabGetState(vaultPath, deviceName, avatarId);
    applyState(res);
    void refreshSyncV2(vaultPath);
    return Boolean(res.localNodeId);
  } catch (err) {
    collabStore.status = `Collab init: ${String(err)}`;
    return false;
  }
}

export async function pushShareToPeer(
  vaultPath: string,
  shareId: string,
  peerNodeId: string,
  deviceName?: string,
  avatarId?: string
) {
  const res = await collabPushShareToPeer(
    vaultPath,
    shareId,
    peerNodeId,
    deviceName,
    avatarId
  );
  applyState(res);
  return res;
}

export async function respondShareOffer(
  vaultPath: string,
  offerId: string,
  accept: boolean,
  localPath?: string,
  supersedeShareIds?: string[]
) {
  const res = await collabRespondShareOffer(
    vaultPath,
    offerId,
    accept,
    localPath,
    supersedeShareIds
  );
  applyState(res);
  return res;
}

export async function replacePeerId(
  vaultPath: string,
  shareId: string,
  oldNodeId: string,
  newNodeId: string,
  newName?: string
) {
  const res = await collabReplacePeerId(
    vaultPath,
    shareId,
    oldNodeId,
    newNodeId,
    newName
  );
  applyState(res);
  return res;
}

export async function removeTrustedDevice(
  vaultPath: string,
  peerNodeId: string
) {
  const res = await collabRemoveTrustedDevice(vaultPath, peerNodeId);
  applyState(res);
  return res;
}

export async function saveCollabShare(vaultPath: string, share: ShareEntry) {
  const res = await collabSaveShare(vaultPath, share);
  applyState(res);
  return res;
}

export async function deleteCollabShare(vaultPath: string, shareId: string) {
  const res = await collabDeleteShare(vaultPath, shareId);
  applyState(res);
  return res;
}

export async function requestCollabJoin(
  vaultPath: string,
  invite: string,
  deviceName?: string
) {
  const res = await collabRequestJoin(vaultPath, invite, deviceName);
  applyState(res);
  return res;
}

export async function pollCollabJoin(
  vaultPath: string,
  deviceName?: string
) {
  const res = await collabJoinStatus(vaultPath, deviceName);
  applyState(res);
  return res;
}

export async function respondCollabJoin(
  vaultPath: string,
  requestId: string,
  accept: boolean
) {
  const res = await collabRespondJoin(vaultPath, requestId, accept);
  applyState(res);
  return res;
}

export async function mountCollabShare(
  vaultPath: string,
  shareId: string,
  localPath: string,
  supersedeShareIds?: string[],
  targetVaultPath?: string
) {
  const res = await collabMountShare(
    vaultPath,
    shareId,
    localPath,
    supersedeShareIds,
    targetVaultPath
  );
  applyState(res);
  return res;
}

export async function setOpenCollabFile(vaultPath: string, relPath: string) {
  if (!vaultPath) return;
  try {
    await collabSetOpenFile(vaultPath, relPath);
  } catch {
    // Presence is best-effort.
  }
}

export function upsertPresence(next: CollabPresence) {
  if (!next.relPath) {
    collabStore.presence = collabStore.presence.filter(
      (p) => p.senderId !== next.senderId
    );
    return;
  }
  collabStore.presence = [
    ...collabStore.presence.filter((p) => p.senderId !== next.senderId),
    next,
  ];
}

export function clearPresence() {
  collabStore.presence = [];
}

/** Open the pairing flow for a scanned / deep-linked invite. */
export async function beginCollabScan(
  vaultPath: string,
  invite: string,
  deviceName?: string
) {
  const res = await requestCollabJoin(vaultPath, invite, deviceName);
  const parsed = parseInviteLink(invite);
  const join = parsed?.id
    ? res.outgoingJoins.find((j) => j.shareId === parsed.id)
    : res.outgoingJoins[res.outgoingJoins.length - 1];
  openShareDialog({
    scope: "vault",
    targetPath: "",
    initialTab: "scan",
    invite,
    shareId: join?.shareId,
  });
  return join;
}

export function parseInviteLink(
  invite: string
): { id?: string; ownerNodeId?: string; inviterNodeId?: string; inviterName?: string; name?: string } | null {
  const trimmed = invite.trim();
  if (!trimmed.startsWith("riddlenote://invite")) return null;
  const encoded = trimmed.split("payload=")[1]?.split("&")[0];
  if (!encoded) return null;
  try {
    const normalized = encoded.replace(/-/g, "+").replace(/_/g, "/");
    const bin = atob(normalized);
    const json = new TextDecoder().decode(
      Uint8Array.from(bin, (c) => c.charCodeAt(0))
    );
    return JSON.parse(json);
  } catch {
    return null;
  }
}

let lastNotifiedPendingKey = "";

export async function refreshSyncV2(vaultPath: string): Promise<SyncV2Status | null> {
  if (!vaultPath) return null;
  try {
    const status = await syncV2Status(vaultPath);
    collabStore.syncV2 = status;
    if (status.pendingItems.length === 0) {
      lastNotifiedPendingKey = "";
    } else {
      const grouped = groupPendingApprovals(status.pendingItems);
      const md = grouped.massDeletes[0];
      const totalFolderDeletes = grouped.folderDeletes.reduce((acc, g) => acc + g.count, 0);
      const totalDelApprovals = totalFolderDeletes + grouped.fileDeletes.length;
      const key = md
        ? `md:${md.deleted}/${md.total}`
        : totalDelApprovals > 0
          ? `del:${totalDelApprovals}`
          : "";
      if (key && key !== lastNotifiedPendingKey) {
        lastNotifiedPendingKey = key;
        if (md) {
          const folderHint =
            md.folders.length > 0
              ? ` (${md.folders.slice(0, 2).map((f) => `${f.folder}: ${f.count}`).join(", ")})`
              : "";
          pushPluginNotification(
            "collab",
            `${md.deleted} of ${md.total} files removed${folderHint}. Open Sync to Confirm Delete or Restore from Peers.`,
            {
              title: "Mass delete paused",
              kind: "warning",
              durationMs: 10000,
            }
          );
        } else if (totalDelApprovals > 0) {
          pushPluginNotification(
            "collab",
            `${totalDelApprovals} incoming file deletion${totalDelApprovals === 1 ? "" : "s"} awaiting approval. Open Sync to review.`,
            {
              title: "Delete approval needed",
              kind: "warning",
              durationMs: 8000,
            }
          );
        }
      }
    }
    return status;
  } catch {
    return null;
  }
}

export async function scanSyncV2(vaultPath: string) {
  if (!vaultPath) return null;
  const counts = await syncV2Scan(vaultPath);
  void refreshSyncV2(vaultPath);
  return counts;
}

export async function syncPeerV2(
  vaultPath: string,
  peerId: string,
  shareId?: string
) {
  const res = await syncV2SyncPeer(vaultPath, peerId, shareId);
  void refreshSyncV2(vaultPath);
  return res;
}

export async function runSyncV2Window() {
  const res = await syncV2RunBgWindow();
  if (res.vaultPath) {
    void refreshSyncV2(res.vaultPath);
  }
  return res;
}

export async function refreshSyncV2Versions(
  vaultPath: string,
  limit = 20
): Promise<SyncV2VersionRecord[]> {
  if (!vaultPath) return [];
  try {
    const versions = await syncV2ListVersions(vaultPath, limit);
    collabStore.syncV2Versions = versions;
    return versions;
  } catch {
    return [];
  }
}

export async function restoreVersionV2(
  vaultPath: string,
  versionId: string,
  targetRelPath?: string
) {
  const res = await syncV2RestoreVersion(vaultPath, versionId, targetRelPath);
  if (res.status === "error") {
    pushPluginNotification("collab", res.message, {
      title: "Restore failed",
      kind: "error",
      durationMs: 5000,
    });
  } else {
    pushPluginNotification("collab", "Backup restored cleanly", {
      title: "Version restored",
      kind: "info",
      durationMs: 3500,
    });
  }
  await refreshSyncV2(vaultPath);
  await refreshSyncV2Versions(vaultPath);
  return res;
}

export async function decidePendingDeleteV2(
  vaultPath: string,
  fileId: string,
  accept: boolean
) {
  const res = accept
    ? await syncV2ApproveDelete(vaultPath, fileId)
    : await syncV2RejectDelete(vaultPath, fileId);
  await refreshSyncV2(vaultPath);
  await refreshSyncV2Versions(vaultPath);
  return res;
}

export async function decidePendingDeleteFolderV2(
  vaultPath: string,
  folderPrefix: string,
  accept: boolean
) {
  const res = accept
    ? await syncV2ApproveDeleteFolder(vaultPath, folderPrefix)
    : await syncV2RejectDeleteFolder(vaultPath, folderPrefix);
  await refreshSyncV2(vaultPath);
  await refreshSyncV2Versions(vaultPath);
  void syncNowV2(vaultPath);
  return res;
}

export async function decideMassDeleteV2(
  vaultPath: string,
  approve: boolean
) {
  const res = approve
    ? await syncV2ApproveMassDelete(vaultPath)
    : await syncV2RejectMassDelete(vaultPath);
  await refreshSyncV2(vaultPath);
  await refreshSyncV2Versions(vaultPath);
  void syncNowV2(vaultPath);
  return res;
}

/** Reindex the active vault and sync all trusted/share peers via `rn-sync` v2. */
export async function syncNowV2(vaultPath: string) {
  collabStore.syncing = true;
  collabStore.syncV2Errors = [];
  try {
    const win = await syncV2RunBgWindow();
    const errors = win.errors ?? [];
    collabStore.syncV2Errors = errors;
    collabStore.lastSyncResult = {
      at: Date.now(),
      updatedFiles: [],
      pushedFiles: [],
      mergedFiles: [],
      conflictFiles: [],
      errors,
      peersContacted: win.syncedPeers ?? 0,
    };
    if (errors.length > 0) {
      collabStore.status =
        (win.syncedPeers ?? 0) === 0
          ? `Sync error: ${errors[0]}`
          : `Sync warning (${errors.length}): ${errors[0]}`;
      pushPluginNotification("collab", errors[0], {
        title: `Sync error (${errors.length})`,
        kind: "error",
        durationMs: 6000,
      });
    } else {
      const idx = win.totalIndexed ?? 0;
      const peers = win.syncedPeers ?? 0;
      collabStore.status = `Indexed ${idx} files · synced ${peers} peer${peers === 1 ? "" : "s"}`;
    }
    if (vaultPath) {
      await refreshSyncV2(vaultPath);
      await refreshSyncV2Versions(vaultPath);
    }
    return win;
  } catch (err) {
    const msg = String(err);
    collabStore.syncV2Errors = [msg];
    collabStore.status = `Sync failed: ${msg}`;
    collabStore.syncStatus = {
      state: "error",
      bytesPerSec: 0,
      completedFiles: 0,
      totalFiles: 0,
      message: msg,
    };
    pushPluginNotification("collab", msg, {
      title: "Sync failed",
      kind: "error",
      durationMs: 6000,
    });
    throw err;
  } finally {
    collabStore.syncing = false;
  }
}

export async function syncCollabShare(vaultPath: string, _shareId: string) {
  collabStore.syncing = true;
  try {
    const win = await syncNowV2(vaultPath);
    const errors = win.errors ?? [];
    const peersContacted = win.syncedPeers ?? 0;
    const res = {
      updatedFiles: [] as string[],
      pushedFiles: [] as string[],
      mergedFiles: [] as string[],
      conflictFiles: [] as string[],
      errors,
      peersContacted,
    };
    collabStore.lastSyncResult = {
      at: Date.now(),
      ...res,
    };
    if (errors.length > 0) {
      collabStore.status =
        peersContacted === 0
          ? `Sync offline: ${errors[0]}`
          : `Sync warning (${errors.length}): ${errors[0]}`;
      pushPluginNotification("collab", errors[0], {
        title: `Sync error (${errors.length})`,
        kind: "error",
        durationMs: 6000,
      });
    } else {
      const blobs = win.fetchedBlobs ?? 0;
      const dbOps = win.dbOpsApplied ?? 0;
      collabStore.status =
        blobs > 0 || dbOps > 0
          ? `Synced (${peersContacted} peer${peersContacted === 1 ? "" : "s"} · ${blobs} blobs, ${dbOps} db ops)`
          : `Synced (${peersContacted} peer${peersContacted === 1 ? "" : "s"})`;
    }
    return res;
  } catch (err) {
    const msg = String(err);
    collabStore.status = `Sync failed: ${msg}`;
    collabStore.lastSyncResult = {
      at: Date.now(),
      updatedFiles: [],
      pushedFiles: [],
      mergedFiles: [],
      conflictFiles: [],
      errors: [msg],
      peersContacted: 0,
    };
    collabStore.syncStatus = {
      state: "error",
      bytesPerSec: 0,
      completedFiles: 0,
      totalFiles: 0,
      message: msg,
    };
    pushPluginNotification("collab", msg, {
      title: "Sync failed",
      kind: "error",
      durationMs: 6000,
    });
    throw err;
  } finally {
    collabStore.syncing = false;
  }
}

export function buildInviteLink(share: ShareEntry, inviterName = ""): string {
  const payload = {
    id: share.id,
    name: share.name,
    scope: share.scope,
    targetPath: share.targetPath,
    topicId: share.topicId,
    ownerNodeId: share.ownerNodeId || collabStore.localNodeId,
    ownerName: share.ownerName ?? "",
    inviterNodeId: collabStore.localNodeId,
    inviterName: inviterName || "",
    shareMedia: share.shareMedia,
  };
  const json = JSON.stringify(payload);
  const bytes = new TextEncoder().encode(json);
  let bin = "";
  for (const b of bytes) bin += String.fromCharCode(b);
  const b64 = btoa(bin).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
  return `riddlenote://invite?payload=${b64}`;
}

/** Local root of a share: the owner uses the target, a receiver uses its mount. */
export function shareLocalRoot(share: ShareEntry): string {
  return shareLocalRootPure(share, collabStore.localNodeId);
}

export interface ShareOverlap {
  share: ShareEntry;
  relation: "same" | "contains" | "inside";
  circular: boolean;
  existingPath: string;
  candidatePath: string;
}

function sharePeerNodeIds(share: ShareEntry): string[] {
  const ids = new Set<string>();
  if (share.ownerNodeId && share.ownerNodeId !== collabStore.localNodeId) {
    ids.add(share.ownerNodeId);
  }
  for (const p of share.peers) {
    if (p.nodeId && p.nodeId !== collabStore.localNodeId) {
      ids.add(p.nodeId);
    }
  }
  return [...ids];
}

export function findOverlappingShares(candidate: {
  shareId?: string;
  scope: "vault" | "folder" | "file";
  localRoot: string;
  targetPath: string;
  peerNodeIds: string[];
}): ShareOverlap[] {
  const candidatePath = effectiveShareScopePath(
    candidate.scope,
    candidate.localRoot,
    candidate.targetPath
  );
  const peerSet = new Set(
    candidate.peerNodeIds.filter((id) => id && id !== collabStore.localNodeId)
  );
  const overlaps: ShareOverlap[] = [];

  for (const existing of collabStore.shares) {
    if (candidate.shareId && existing.id === candidate.shareId) continue;
    const existingPath = effectiveShareScopePath(
      existing.scope,
      shareLocalRoot(existing),
      existing.targetPath
    );

    let relation: "same" | "contains" | "inside" | null = null;
    if (candidatePath === existingPath) {
      relation = "same";
    } else if (
      candidatePath === "" ||
      existingPath.startsWith(`${candidatePath}/`)
    ) {
      relation = "contains";
    } else if (
      existingPath === "" ||
      candidatePath.startsWith(`${existingPath}/`)
    ) {
      relation = "inside";
    }

    if (!relation) continue;

    const existingPeers = sharePeerNodeIds(existing);
    const circular = existingPeers.some((id) => peerSet.has(id));
    overlaps.push({
      share: existing,
      relation,
      circular,
      existingPath,
      candidatePath,
    });
  }

  return overlaps;
}

/** Local vault path -> path relative to the share root (the wire format). */
export function shareRelativePath(share: ShareEntry, relPath: string): string {
  return shareRelativePathPure(share, collabStore.localNodeId, relPath);
}

/** Share-relative path -> local vault path. */
export function shareLocalPath(share: ShareEntry, relPath: string): string {
  return shareLocalPathPure(share, collabStore.localNodeId, relPath);
}

/** Longest-root folder Share containing `clean` (already slash-cleaned), if any. */
function findFolderShareForPath(clean: string): ShareEntry | null {
  const folderMatches = collabStore.shares
    .filter((s) => {
      if (s.scope !== "folder") return false;
      const folder = shareLocalRoot(s);
      return !!folder && (clean === folder || clean.startsWith(`${folder}/`));
    })
    .sort((a, b) => shareLocalRoot(b).length - shareLocalRoot(a).length);
  return folderMatches[0] ?? null;
}

export function findShareForPath(relPath: string): ShareEntry | null {
  if (!relPath) return null;
  const clean = relPath.replace(/^\/+|\/+$/g, "");
  const fileMatch = collabStore.shares.find((s) => {
    if (s.scope !== "file") return false;
    const target = s.targetPath.replace(/^\/+|\/+$/g, "");
    const root = shareLocalRoot(s);
    return clean === target || (!!root && clean === `${root}/${target}`);
  });
  if (fileMatch) return fileMatch;

  const folderMatch = findFolderShareForPath(clean);
  if (folderMatch) return folderMatch;

  return collabStore.shares.find((s) => s.scope === "vault") ?? null;
}

export function shouldStoreImageAsBase64(relPath: string): boolean {
  const clean = relPath.replace(/^\/+|\/+$/g, "");
  const fileShare = collabStore.shares.find(
    (s) => s.scope === "file" && s.targetPath.replace(/^\/+|\/+$/g, "") === clean
  );
  return Boolean(fileShare && !fileShare.shareMedia);
}

/**
 * Check if `noteRelPath` belongs to a shared project folder and `target` points outside that folder.
 */
export function isOutOfSharedFolder(
  noteRelPath: string,
  rawTarget: string
): { outOfScope: boolean; folderPath: string; resolvedTarget: string } {
  const clean = noteRelPath.replace(/^\/+|\/+$/g, "");
  const folderShare = findFolderShareForPath(clean);

  if (!folderShare) {
    return { outOfScope: false, folderPath: "", resolvedTarget: rawTarget };
  }

  const folder = shareLocalRoot(folderShare);
  const targetClean = rawTarget.split("#")[0]?.trim() ?? "";
  if (!targetClean) {
    return { outOfScope: false, folderPath: folder, resolvedTarget: rawTarget };
  }

  const resolved =
    resolveVaultRelPath(noteRelPath, targetClean) ??
    targetClean.replace(/^\/+/, "");
  const inside =
    resolved === folder ||
    resolved.startsWith(`${folder}/`) ||
    `${resolved}.md` === folder ||
    `${resolved}.md`.startsWith(`${folder}/`);

  return {
    outOfScope: !inside,
    folderPath: folder,
    resolvedTarget: resolved,
  };
}

export function findOutOfScopeLinks(
  noteRelPath: string,
  markdown: string
): Array<{ raw: string; resolved: string; folderPath: string }> {
  const clean = noteRelPath.replace(/^\/+|\/+$/g, "");
  const hasFolderShare = !!findFolderShareForPath(clean);
  if (!hasFolderShare) return [];

  const warnings: Array<{ raw: string; resolved: string; folderPath: string }> = [];
  const seen = new Set<string>();
  const re = /!?\[\[([^\]|]+)(?:\|[^\]]+)?\]\]/g;
  let m: RegExpExecArray | null;
  while ((m = re.exec(markdown)) !== null) {
    const raw = m[1].trim();
    if (!raw || seen.has(raw)) continue;
    const check = isOutOfSharedFolder(noteRelPath, raw);
    if (check.outOfScope) {
      seen.add(raw);
      warnings.push({
        raw,
        resolved: check.resolvedTarget,
        folderPath: check.folderPath,
      });
    }
  }
  return warnings;
}
