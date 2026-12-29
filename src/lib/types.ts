export interface VaultSummary {
  name: string;
  path: string;
  lastOpened: number;
}

export interface SyncDevice {
  id: string;
  name: string;
  nodeId: string;
  addedAt: number;
}

export interface SyncConfig {
  enabled: boolean;
  onboardingCompleted: boolean;
  deviceName: string;
  avatarId?: string;
  localNodeId: string;
  pairedDevices: SyncDevice[];
  pendingInvite: string | null;
}

export interface AppConfig {
  activeVaultPath: string | null;
  recentVaults: VaultSummary[];
  sync: SyncConfig;
}

export interface VaultEntry {
  name: string;
  relPath: string;
  isDir: boolean;
  ext: string;
  size: number;
}

export interface VaultFontEntry {
  name: string;
  relPath: string;
  ext: string;
  size: number;
}

export interface VaultCssEntry {
  name: string;
  relPath: string;
  size: number;
}

export interface MovedEntry {
  oldRel: string;
  newRel: string;
}

export interface OpenTab {
  relPath: string;
  name: string;
  content: string;
  savedContent: string;
  dirty: boolean;
  /** True once the user has edited this tab since opening it (survives auto-save). */
  edited?: boolean;
  externalVersion?: number;
}

export type EditorViewMode = "edit" | "preview";

/** A named layout saved in the vault (`.riddlenote/settings.json`). */
export interface LayoutPreset {
  name: string;
  /** JSON-encoded SerializedLayout. */
  layout: string;
  savedAt?: number;
}

export interface VaultSettings {
  colorScheme: "system" | "light" | "dark";
  accentColor: string;
  activeTheme: string;
  enabledSnippets: string[];
  fontSize: number;
  uiFontSize: number;
  fontFamily: string;
  /** Per-slot font stacks; empty falls back to the unified `fontFamily`. */
  uiFontFamily?: string;
  textFontFamily?: string;
  monoFontFamily?: string;
  defaultViewMode: EditorViewMode;
  tabSize: number;
  vimMode?: boolean;
  hotkeys?: Record<string, string>;
  showProperties: boolean;
  showFileExtensions?: boolean;
  confirmDelete: boolean;
  updateLinksOnRename?: "ask" | "always" | "never";
  attachmentsFolder: string;
  imagePasteLocation: "attachments" | "same-folder";
  customCss: string;
  layoutPresets: LayoutPreset[];
  allowInlineJs: boolean;
  showDevToolsInQuickMenu?: boolean;
}

export type ShareScope = "vault" | "folder" | "file";

export interface SharePeerPermission {
  nodeId: string;
  name: string;
  role: "editor" | "viewer" | string;
  allowedPaths: string[];
}

export interface ShareEntry {
  id: string;
  name: string;
  scope: ShareScope;
  targetPath: string;
  topicId: string;
  ownerNodeId: string;
  ownerName?: string;
  shareMedia: boolean;
  peers: SharePeerPermission[];
  /** Local folder this share is mounted into on a receiving device. */
  localRoot?: string;
  createdAt: number;
}

export interface PairingRequest {
  id: string;
  shareId: string;
  shareName: string;
  requesterNodeId: string;
  requesterName: string;
  pairingCode: string;
  status: "pending" | "accepted" | "rejected" | string;
  createdAt: number;
}

export interface OutgoingJoin {
  shareId: string;
  shareName: string;
  scope: ShareScope;
  targetPath: string;
  topicId: string;
  ownerNodeId: string;
  ownerName: string;
  inviterNodeId?: string;
  inviterName?: string;
  pairingCode: string;
  status: "waiting" | "accepted" | "rejected" | "mounted" | string;
  localPath: string;
  lastError?: string;
  createdAt: number;
}

export interface TrustedDevice {
  nodeId: string;
  name: string;
  avatarId?: string;
  trustedAt: number;
}

export interface DirectShareOffer {
  id: string;
  shareId: string;
  shareName: string;
  scope: ShareScope;
  targetPath: string;
  topicId: string;
  ownerNodeId: string;
  ownerName: string;
  ownerAvatarId?: string;
  shareMedia: boolean;
  status: "pending" | "accepted" | "dismissed" | string;
  createdAt: number;
}

export interface CollabPresence {
  shareId: string;
  relPath: string;
  senderId: string;
  senderName: string;
}

export interface PeerStatus {
  nodeId: string;
  name: string;
  avatarId?: string;
  online: boolean;
  lastSeen: number;
  openFiles: Record<string, string>;
}

export interface IncomingDeleteNotice {
  id: string;
  shareId: string;
  shareName: string;
  relPath: string;
  isDir: boolean;
  senderNodeId: string;
  senderName: string;
  senderAvatarId?: string;
  status: string;
  createdAt: number;
}

export type SyncStatusState = "indexing" | "syncing" | "synced" | "pending" | "offline" | "error" | "conflict";

export interface SyncStatusPayload {
  state: SyncStatusState;
  bytesPerSec: number;
  completedFiles: number;
  totalFiles: number;
  message: string;
}

export interface RejectedDeleteNotice {
  opId: string;
  shareId: string;
  shareName: string;
  relPath: string;
  isDir: boolean;
  rejectedBy: string[];
  createdAt: number;
}

export interface CollabStateResponse {
  localNodeId: string;
  shares: ShareEntry[];
  pendingRequests: PairingRequest[];
  outgoingJoins: OutgoingJoin[];
  trustedDevices: TrustedDevice[];
  incomingOffers?: DirectShareOffer[];
  incomingDeletes?: IncomingDeleteNotice[];
  rejectedDeletes?: RejectedDeleteNotice[];
  peerStatuses: PeerStatus[];
  syncStatus?: SyncStatusPayload;
}

export interface CollabDocInit {
  stateVectorB64: string;
  updateB64: string;
}

export interface CollabSyncResult {
  updatedFiles: string[];
  mergedFiles: string[];
  pushedFiles: string[];
  conflictFiles: string[];
  peersContacted: number;
  errors: string[];
}
