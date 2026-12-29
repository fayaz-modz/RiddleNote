import { invoke } from "@tauri-apps/api/core";
import type {
  CollabDocInit,
  CollabStateResponse,
  CollabSyncResult,
  ShareEntry,
} from "$lib/types";

export async function collabGetState(
  vaultPath: string,
  deviceName?: string,
  avatarId?: string
) {
  return invoke<CollabStateResponse>("collab_get_state", {
    vaultPath,
    deviceName,
    avatarId,
  });
}

export async function collabSaveShare(vaultPath: string, share: ShareEntry) {
  return invoke<CollabStateResponse>("collab_save_share", { vaultPath, share });
}

export async function collabDeleteShare(vaultPath: string, shareId: string) {
  return invoke<CollabStateResponse>("collab_delete_share", {
    vaultPath,
    shareId,
  });
}

export async function collabRequestJoin(
  vaultPath: string,
  invite: string,
  deviceName?: string
) {
  return invoke<CollabStateResponse>("collab_request_join", {
    vaultPath,
    invite,
    deviceName,
  });
}

export async function collabJoinStatus(vaultPath: string, deviceName?: string) {
  return invoke<CollabStateResponse>("collab_join_status", {
    vaultPath,
    deviceName,
  });
}

export async function collabRespondJoin(
  vaultPath: string,
  requestId: string,
  accept: boolean
) {
  return invoke<CollabStateResponse>("collab_respond_join", {
    vaultPath,
    requestId,
    accept,
  });
}

export async function collabMountShare(
  vaultPath: string,
  shareId: string,
  localPath: string,
  supersedeShareIds?: string[],
  targetVaultPath?: string
) {
  return invoke<CollabStateResponse>("collab_mount_share", {
    vaultPath,
    shareId,
    localPath,
    supersedeShareIds: supersedeShareIds?.length ? supersedeShareIds : null,
    targetVaultPath: targetVaultPath ?? null,
  });
}

export async function collabSetOpenFile(vaultPath: string, relPath: string) {
  return invoke<void>("collab_set_open_file", { vaultPath, relPath });
}

export async function collabOpenDoc(
  vaultPath: string,
  shareId: string,
  shareRelPath: string,
  seedContent: string,
  seedIsDirty?: boolean
) {
  return invoke<CollabDocInit>("collab_open_doc", {
    vaultPath,
    shareId,
    shareRelPath,
    seedContent,
    seedIsDirty: seedIsDirty ?? false,
  });
}

export async function collabSendDocUpdate(
  vaultPath: string,
  relPath: string,
  shareId: string,
  updateB64: string
) {
  return invoke<void>("collab_send_doc_update", {
    vaultPath,
    relPath,
    shareId,
    updateB64,
  });
}

export async function collabAckDiskSaved(
  vaultPath: string,
  shareId: string,
  relPath: string,
  content: string
) {
  return invoke<void>("collab_ack_disk_saved", {
    vaultPath,
    shareId,
    relPath,
    content,
  });
}

export async function collabSendAwareness(
  vaultPath: string,
  relPath: string,
  shareId: string,
  updateB64: string
) {
  return invoke<void>("collab_send_awareness", {
    vaultPath,
    relPath,
    shareId,
    updateB64,
  });
}

export async function collabSendLivePreview(
  vaultPath: string,
  relPath: string,
  shareId: string,
  payloadJson: string
) {
  return invoke<void>("collab_send_live_preview", {
    vaultPath,
    relPath,
    shareId,
    payloadJson,
  });
}

export async function collabSendDbCursor(
  vaultPath: string,
  relPath: string,
  tableId: string,
  rowId: string | null,
  columnId: string | null,
  seq = 0
) {
  return invoke<void>("collab_send_db_cursor", {
    vaultPath,
    relPath,
    tableId,
    rowId,
    columnId,
    seq,
  });
}

export async function collabSyncNow(vaultPath: string, shareId: string) {
  return invoke<CollabSyncResult>("collab_sync_now", { vaultPath, shareId });
}

export async function collabPushShareToPeer(
  vaultPath: string,
  shareId: string,
  peerNodeId: string,
  deviceName?: string,
  avatarId?: string
) {
  return invoke<CollabStateResponse>("collab_push_share_to_peer", {
    vaultPath,
    shareId,
    peerNodeId,
    deviceName,
    avatarId,
  });
}

export async function collabRespondShareOffer(
  vaultPath: string,
  offerId: string,
  accept: boolean,
  localPath?: string,
  supersedeShareIds?: string[]
) {
  return invoke<CollabStateResponse>("collab_respond_share_offer", {
    vaultPath,
    offerId,
    accept,
    localPath: localPath ?? null,
    supersedeShareIds: supersedeShareIds?.length ? supersedeShareIds : null,
  });
}

export async function collabReplacePeerId(
  vaultPath: string,
  shareId: string,
  oldNodeId: string,
  newNodeId: string,
  newName?: string
) {
  return invoke<CollabStateResponse>("collab_replace_peer_id", {
    vaultPath,
    shareId,
    oldNodeId,
    newNodeId,
    newName: newName ?? null,
  });
}

export async function collabRemoveTrustedDevice(
  vaultPath: string,
  peerNodeId: string
) {
  return invoke<CollabStateResponse>("collab_remove_trusted_device", {
    vaultPath,
    peerNodeId,
  });
}

export async function collabRespondDeleteNotice(
  vaultPath: string,
  noticeId: string,
  accept: boolean
) {
  return invoke<CollabStateResponse>("collab_respond_delete_notice", {
    vaultPath,
    noticeId,
    accept,
  });
}

export async function collabRestoreRejectedDelete(
  vaultPath: string,
  shareId: string,
  relPath: string
) {
  return invoke<CollabStateResponse>("collab_restore_rejected_delete", {
    vaultPath,
    shareId,
    relPath,
  });
}

export async function collabDismissRejectedDelete(
  vaultPath: string,
  shareId: string,
  relPath: string
) {
  return invoke<CollabStateResponse>("collab_dismiss_rejected_delete", {
    vaultPath,
    shareId,
    relPath,
  });
}
