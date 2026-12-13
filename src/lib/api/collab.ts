import { invoke } from "@tauri-apps/api/core";
import type {
  CollabDocInit,
  CollabStateResponse,
  CollabSyncResult,
  ShareEntry,
} from "$lib/types";

export async function collabGetState(vaultPath: string, deviceName?: string) {
  return invoke<CollabStateResponse>("collab_get_state", {
    vaultPath,
    deviceName,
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
  localPath: string
) {
  return invoke<CollabStateResponse>("collab_mount_share", {
    vaultPath,
    shareId,
    localPath,
  });
}

export async function collabSetOpenFile(vaultPath: string, relPath: string) {
  return invoke<void>("collab_set_open_file", { vaultPath, relPath });
}

export async function collabOpenDoc(
  vaultPath: string,
  shareId: string,
  shareRelPath: string,
  seedContent: string
) {
  return invoke<CollabDocInit>("collab_open_doc", {
    vaultPath,
    shareId,
    shareRelPath,
    seedContent,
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

export async function collabSyncNow(vaultPath: string, shareId: string) {
  return invoke<CollabSyncResult>("collab_sync_now", { vaultPath, shareId });
}
