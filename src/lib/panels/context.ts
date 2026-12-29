import { getContext, setContext } from "svelte";
import type { VaultIndex } from "$lib/markdown/vaultIndex.svelte";
import type {
  DockTab,
} from "./types";
import type {
  EditorViewMode,
  OpenTab,
  VaultEntry,
  VaultSettings,
} from "$lib/types";
import type { DockLayout } from "./layout.svelte";

export interface DockContext {
  layout: DockLayout;
  index: VaultIndex;
  vaultPath: string;
  entries: VaultEntry[];
  documents: OpenTab[];
  viewMode: EditorViewMode;
  getViewMode: (paneId: string) => EditorViewMode;
  setViewMode: (mode: EditorViewMode, paneId?: string) => void;
  colorScheme: "light" | "dark";
  settings: VaultSettings;
  isMobile: boolean;
  deviceName: string;
  canGoBack: boolean;
  canGoForward: boolean;
  goBack: () => void;
  goForward: () => void;
  activeNotePath: string | null;
  sidebarPaneId: string | null;
  headingTarget: { relPath: string; heading: string; nonce: number } | null;
  activateTab: (paneId: string, tabId: string) => void;
  openNote: (relPath: string, paneId?: string) => void;
  openWikilink: (target: string, paneId: string) => void;
  updateContent: (relPath: string, content: string) => void;
  setTabPendingEdit: (relPath: string, pending: boolean) => void;
  registerEditorFlush: (relPath: string, flush: () => void) => () => void;
  saveTab: (relPath: string) => void;
  createNote: (paneId: string) => void;
  createDatabase?: (parentDir?: string) => void;
  openCommandPalette?: () => void;
  closeTab: (tab: DockTab) => void;
  showTabMenu: (event: MouseEvent, paneId: string, tabId: string) => void;
  renameFile: (relPath: string) => void;
  renameNoteTitle: (relPath: string, nextTitle: string) => Promise<void>;
  deleteFile: (relPath: string) => void;
}

const DOCK_CONTEXT = Symbol("riddlenote-dock");

export function setDockContext(context: DockContext) {
  setContext(DOCK_CONTEXT, context);
}

export function getDockContext(): DockContext {
  return getContext<DockContext>(DOCK_CONTEXT);
}
