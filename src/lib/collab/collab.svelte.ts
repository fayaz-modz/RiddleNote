import {
  collabDeleteShare,
  collabGetState,
  collabJoinStatus,
  collabMountShare,
  collabPushShareToPeer,
  collabRemoveTrustedDevice,
  collabRequestJoin,
  collabRespondDeleteNotice,
  collabRespondJoin,
  collabRespondShareOffer,
  collabSaveShare,
  collabSetOpenFile,
  collabSyncNow,
} from "$lib/api/collab";
import { resolveVaultRelPath } from "$lib/markdown/htmlUtils";
import type {
  CollabPresence,
  CollabStateResponse,
  DirectShareOffer,
  IncomingDeleteNotice,
  OutgoingJoin,
  PairingRequest,
  PeerStatus,
  ShareEntry,
  ShareScope,
  SyncStatusPayload,
  TrustedDevice,
} from "$lib/types";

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
  shares: ShareEntry[];
  pendingRequests: PairingRequest[];
  outgoingJoins: OutgoingJoin[];
  trustedDevices: TrustedDevice[];
  incomingOffers: DirectShareOffer[];
  incomingDeletes: IncomingDeleteNotice[];
  peerStatuses: PeerStatus[];
  presence: CollabPresence[];
  peerAliases: Record<string, string>;
  syncing: boolean;
  syncStatus: SyncStatusPayload;
  status: string;
  dialogRequest: ShareDialogRequest | null;
}>({
  localNodeId: "",
  shares: [],
  pendingRequests: [],
  outgoingJoins: [],
  trustedDevices: [],
  incomingOffers: [],
  incomingDeletes: [],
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
  status: "",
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

export function getPeerDisplayName(nodeId: string, fallbackName = ""): string {
  const alias = collabStore.peerAliases[nodeId]?.trim();
  if (alias) return alias;
  if (fallbackName.trim()) return fallbackName.trim();
  const status = collabStore.peerStatuses.find((p) => p.nodeId === nodeId);
  if (status?.name) return status.name;
  const trusted = collabStore.trustedDevices.find((d) => d.nodeId === nodeId);
  if (trusted?.name) return trusted.name;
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
  try {
    const res = await collabGetState(vaultPath, deviceName, avatarId);
    applyState(res);
    return Boolean(res.localNodeId);
  } catch (err) {
    console.error("[RN_COLLAB] refreshCollabState failed", err);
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
  supersedeShareIds?: string[]
) {
  const res = await collabMountShare(vaultPath, shareId, localPath, supersedeShareIds);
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
): { id?: string; ownerNodeId?: string; name?: string } | null {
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

export async function syncCollabShare(vaultPath: string, shareId: string) {
  collabStore.syncing = true;
  try {
    const res = await collabSyncNow(vaultPath, shareId);
    const total =
      res.updatedFiles.length +
      res.mergedFiles.length +
      (res.pushedFiles?.length ?? 0) +
      res.conflictFiles.length;
    collabStore.status =
      total > 0
        ? `Synced ${res.updatedFiles.length} down, ${res.pushedFiles?.length ?? 0} up, ${res.mergedFiles.length} merged`
        : `Synced (${res.peersContacted} peer${res.peersContacted === 1 ? "" : "s"})`;
    if (res.errors.length > 0 && res.peersContacted === 0) {
      collabStore.status = `Sync offline: ${res.errors[0]}`;
    }
    return res;
  } finally {
    collabStore.syncing = false;
  }
}

export function buildInviteLink(share: ShareEntry): string {
  const payload = {
    id: share.id,
    name: share.name,
    scope: share.scope,
    targetPath: share.targetPath,
    topicId: share.topicId,
    ownerNodeId: share.ownerNodeId || collabStore.localNodeId,
    ownerName: share.ownerName ?? "",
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
  if (share.scope === "file") {
    if (share.ownerNodeId && share.ownerNodeId === collabStore.localNodeId) {
      return "";
    }
    return (share.localRoot ?? "").replace(/^\/+|\/+$/g, "");
  }
  const target = share.targetPath.replace(/^\/+|\/+$/g, "");
  if (share.ownerNodeId && share.ownerNodeId === collabStore.localNodeId) {
    return target;
  }
  const local = (share.localRoot ?? "").replace(/^\/+|\/+$/g, "");
  return local || target;
}

export interface ShareOverlap {
  share: ShareEntry;
  relation: "same" | "contains" | "inside";
  circular: boolean;
  existingPath: string;
  candidatePath: string;
}

function cleanScopePath(p: string): string {
  return (p ?? "").replace(/\\/g, "/").replace(/^\/+|\/+$/g, "");
}

function effectiveShareScopePath(
  scope: "vault" | "folder" | "file",
  localRoot: string,
  targetPath: string
): string {
  const root = cleanScopePath(localRoot);
  const target = cleanScopePath(targetPath);
  if (scope === "file") {
    if (root && target) return `${root}/${target}`;
    return root || target;
  }
  if (scope === "folder") {
    return root || target;
  }
  return root;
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
  const root = shareLocalRoot(share);
  const clean = relPath.replace(/^\/+|\/+$/g, "");
  if (root && (clean === root || clean.startsWith(`${root}/`))) {
    return clean === root ? "" : clean.slice(root.length + 1);
  }
  return clean;
}

/** Share-relative path -> local vault path. */
export function shareLocalPath(share: ShareEntry, relPath: string): string {
  const root = shareLocalRoot(share);
  const clean = relPath.replace(/^\/+|\/+$/g, "");
  if (!root) return clean;
  return clean ? `${root}/${clean}` : root;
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

  const folderMatches = collabStore.shares
    .filter((s) => {
      if (s.scope !== "folder") return false;
      const folder = shareLocalRoot(s);
      return !!folder && (clean === folder || clean.startsWith(`${folder}/`));
    })
    .sort((a, b) => shareLocalRoot(b).length - shareLocalRoot(a).length);
  if (folderMatches.length > 0) return folderMatches[0];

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
  const folderShare = collabStore.shares
    .filter((s) => {
      if (s.scope !== "folder") return false;
      const folder = shareLocalRoot(s);
      return !!folder && (clean === folder || clean.startsWith(`${folder}/`));
    })
    .sort((a, b) => shareLocalRoot(b).length - shareLocalRoot(a).length)[0];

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
  const hasFolderShare = collabStore.shares.some((s) => {
    if (s.scope !== "folder") return false;
    const folder = shareLocalRoot(s);
    return !!folder && (clean === folder || clean.startsWith(`${folder}/`));
  });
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
