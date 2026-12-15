import type { DropZone } from "./types";

export interface TabDrag {
  tabId: string;
  fromPaneId: string;
  width: number;
}

/**
 * The tab currently being dragged, shared by every pane so a drag that crosses
 * panes keeps one payload.
 */
export const tabDrag = $state<{ current: TabDrag | null }>({ current: null });

export interface DropTarget {
  paneId: string;
  /** Index in the pane's tab strip where the placeholder gap is shown. */
  tabIndex: number | null;
  /** Split zone when the pointer is over the pane body instead of its tabs. */
  zone: DropZone | null;
}

/**
 * A single drop indicator for the whole dock. Keeping it here (instead of one
 * `dropZone` per pane) means moving across panes replaces the indicator rather
 * than leaving stale overlays behind.
 */
export const dropTarget = $state<{ current: DropTarget | null }>({
  current: null,
});

export function setDropTarget(next: DropTarget | null) {
  const current = dropTarget.current;
  if (!next) {
    if (current) dropTarget.current = null;
    return;
  }
  if (
    current &&
    current.paneId === next.paneId &&
    current.tabIndex === next.tabIndex &&
    current.zone === next.zone
  ) {
    return;
  }
  dropTarget.current = next;
}

export function clearTabDrag() {
  tabDrag.current = null;
  dropTarget.current = null;
}

/** A single file being dragged from the explorer onto a pane (to open it
 *  there or split). Folders and multi-selections don't qualify. */
export const explorerDrag = $state<{ current: { relPath: string } | null }>({
  current: null,
});

export function clearExplorerDrag() {
  explorerDrag.current = null;
  dropTarget.current = null;
}
