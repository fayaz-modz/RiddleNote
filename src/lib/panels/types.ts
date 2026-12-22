export type DockViewKind =
  | "graph"
  | "global-graph"
  | "all-properties"
  | "file-properties"
  | "file-permissions"
  | "collab"
  | "tags"
  | "links";

export interface DockTab {
  id: string;
  kind: "note" | "view" | "plugin-view";
  relPath?: string;
  view?: DockViewKind;
  pluginId?: string;
  pluginViewId?: string;
  pluginViewTitle?: string;
}

export interface PaneNode {
  type: "pane";
  id: string;
  tabs: DockTab[];
  activeTabId: string | null;
  /** True for the one right-sidebar pane (stable identity, survives layout
   *  normalization collapsing the root onto it). */
  sidebar?: boolean;
}

export interface SplitNode {
  type: "split";
  id: string;
  orientation: "horizontal" | "vertical";
  sizes: number[];
  children: LayoutNode[];
}

export type LayoutNode = PaneNode | SplitNode;

export type DropZone = "center" | "left" | "right" | "top" | "bottom";

export const DOCK_VIEWS: DockViewKind[] = [
  "graph",
  "global-graph",
  "all-properties",
  "file-properties",
  "file-permissions",
  "collab",
  "tags",
  "links",
];

/** Views that belong in the right sidebar (global-graph and collab open from the ribbon). */
export const SIDEBAR_VIEWS: DockViewKind[] = DOCK_VIEWS.filter(
  (view) => view !== "global-graph" && view !== "collab"
);

export const DOCK_VIEW_LABELS: Record<DockViewKind, string> = {
  graph: "Local graph",
  "global-graph": "Global graph",
  "all-properties": "All properties",
  "file-properties": "File properties",
  "file-permissions": "File permissions",
  collab: "Collab",
  tags: "Tags",
  links: "Links",
};
