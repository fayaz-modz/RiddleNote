import { invoke } from "@tauri-apps/api/core";

export interface SyncV2ScanCounts {
  unchanged: number;
  created: number;
  edited: number;
  moved: number;
  deleted: number;
}

export interface SyncV2PendingItem {
  id: string;
  kind: string;
  file_id: string;
  peer_id: string | null;
  payload_json: string;
  created_at_ms: number;
}

export interface SyncV2VersionRecord {
  version_id: string;
  file_id: string;
  orig_path: string;
  hash: string;
  size: number;
  created_at_ms: number;
  expires_at_ms: number;
}

export interface SyncV2Status {
  protocol: string;
  vaultId: string;
  vaultRoot: string;
  nodeId: string;
  ipcSocket: string;
  liveFiles: number;
  tombstones: number;
  pendingItems: SyncV2PendingItem[];
  initialScan: SyncV2ScanCounts;
}

export interface SyncV2WindowResult {
  skipped?: boolean;
  reason?: string;
  vaultPath?: string;
  nodeId?: string;
  totalIndexed?: number;
  changedFiles?: number;
  syncedPeers?: number;
  totalPeers?: number;
  fetchedBlobs?: number;
  dbOpsApplied?: number;
  errors?: string[];
  scan?: SyncV2ScanCounts;
}

export type SyncV2IpcRequest =
  | { op: "hello"; client_name: string; protocol_version: number }
  | { op: "read_file"; rel_path: string }
  | {
      op: "write_file";
      request_id: string;
      rel_path: string;
      base_generation: number;
      bytes_b64: string;
    }
  | { op: "resync_session"; file_id: string; client_state_vector_b64: string }
  | { op: "file_sync_state"; file_id: string; peer_id: string }
  | { op: "approve_delete"; file_id: string }
  | { op: "reject_delete"; file_id: string }
  | { op: "approve_delete_folder"; folder_prefix: string }
  | { op: "reject_delete_folder"; folder_prefix: string }
  | { op: "approve_mass_delete" }
  | { op: "reject_mass_delete" }
  | { op: "list_versions"; limit?: number }
  | { op: "restore_version"; version_id: string; target_rel_path?: string };

export type SyncV2IpcResponse =
  | { status: "hello_ack"; protocol_version: number; upgrade_required: boolean }
  | {
      status: "file_content";
      file_id: string;
      rel_path: string;
      generation: number;
      hash: string;
      bytes_b64: string;
    }
  | {
      status: "write_ack";
      file_id: string;
      generation: number;
      hash: string;
      deduplicated: boolean;
    }
  | {
      status: "resync_ack";
      file_id: string;
      generation: number;
      missing_update_b64: string;
    }
  | { status: "sync_state_ack"; file_id: string; peer_id: string; state: string }
  | { status: "versions_list"; versions: SyncV2VersionRecord[] }
  | { status: "ok" }
  | { status: "error"; code: string; message: string };

export async function syncV2Status(vaultPath: string): Promise<SyncV2Status> {
  return invoke<SyncV2Status>("sync_v2_status", { vaultPath });
}

export async function syncV2Scan(vaultPath: string): Promise<SyncV2ScanCounts> {
  return invoke<SyncV2ScanCounts>("sync_v2_scan", { vaultPath });
}

export async function syncV2Ipc(
  vaultPath: string,
  request: SyncV2IpcRequest
): Promise<SyncV2IpcResponse> {
  return invoke<SyncV2IpcResponse>("sync_v2_ipc", { vaultPath, request });
}

export async function syncV2SyncPeer(
  vaultPath: string,
  peerId: string,
  shareId?: string
): Promise<Record<string, unknown>> {
  return invoke<Record<string, unknown>>("sync_v2_sync_peer", {
    vaultPath,
    peerId,
    shareId,
  });
}

export async function syncV2RunBgWindow(): Promise<SyncV2WindowResult> {
  return invoke<SyncV2WindowResult>("sync_v2_run_bg_window");
}

export async function syncV2ApproveDelete(
  vaultPath: string,
  fileId: string
): Promise<SyncV2IpcResponse> {
  return syncV2Ipc(vaultPath, { op: "approve_delete", file_id: fileId });
}

export async function syncV2RejectDelete(
  vaultPath: string,
  fileId: string
): Promise<SyncV2IpcResponse> {
  return syncV2Ipc(vaultPath, { op: "reject_delete", file_id: fileId });
}

export async function syncV2ApproveDeleteFolder(
  vaultPath: string,
  folderPrefix: string
): Promise<SyncV2IpcResponse> {
  return syncV2Ipc(vaultPath, { op: "approve_delete_folder", folder_prefix: folderPrefix });
}

export async function syncV2RejectDeleteFolder(
  vaultPath: string,
  folderPrefix: string
): Promise<SyncV2IpcResponse> {
  return syncV2Ipc(vaultPath, { op: "reject_delete_folder", folder_prefix: folderPrefix });
}

export async function syncV2ApproveMassDelete(
  vaultPath: string
): Promise<SyncV2IpcResponse> {
  return syncV2Ipc(vaultPath, { op: "approve_mass_delete" });
}

export async function syncV2RejectMassDelete(
  vaultPath: string
): Promise<SyncV2IpcResponse> {
  return syncV2Ipc(vaultPath, { op: "reject_mass_delete" });
}

export async function syncV2ListVersions(
  vaultPath: string,
  limit = 20
): Promise<SyncV2VersionRecord[]> {
  const res = await syncV2Ipc(vaultPath, { op: "list_versions", limit });
  if (res.status === "versions_list") return res.versions;
  return [];
}

export async function syncV2RestoreVersion(
  vaultPath: string,
  versionId: string,
  targetRelPath?: string
): Promise<SyncV2IpcResponse> {
  return syncV2Ipc(vaultPath, {
    op: "restore_version",
    version_id: versionId,
    target_rel_path: targetRelPath,
  });
}
