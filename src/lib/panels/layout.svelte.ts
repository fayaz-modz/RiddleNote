import type {
  DockTab,
  DockViewKind,
  LayoutNode,
  PaneNode,
  SplitNode,
} from "./types";
import { SIDEBAR_VIEWS } from "./types";

let idCounter = 0;

export function makeId(prefix: string): string {
  idCounter += 1;
  return `${prefix}-${Date.now().toString(36)}-${idCounter.toString(36)}`;
}

export function makePane(tabs: DockTab[] = [], activeTabId?: string): PaneNode {
  return {
    type: "pane",
    id: makeId("pane"),
    tabs,
    activeTabId: activeTabId ?? tabs[0]?.id ?? null,
  };
}

export function makeNoteTab(relPath: string): DockTab {
  return { id: makeId("note"), kind: "note", relPath };
}

export function makeViewTab(view: DockViewKind): DockTab {
  return { id: makeId("view"), kind: "view", view };
}

export function makePluginViewTab(
  pluginId: string,
  pluginViewId: string,
  pluginViewTitle?: string
): DockTab {
  return {
    id: makeId("pview"),
    kind: "plugin-view",
    pluginId,
    pluginViewId,
    pluginViewTitle,
  };
}

export function defaultSidebarPane(): PaneNode {
  const tabs = SIDEBAR_VIEWS.map((view) => makeViewTab(view));
  const pane = makePane(tabs, tabs.find((tab) => tab.view === "links")?.id ?? tabs[0]?.id);
  pane.sidebar = true;
  return pane;
}

function sum(values: number[]): number {
  return values.reduce((total, value) => total + value, 0);
}

function normalizeSizes(node: SplitNode) {
  const total = sum(node.sizes);
  const count = node.children.length;
  if (total <= 0 || node.sizes.length !== count) {
    node.sizes = node.children.map(() => 100 / count);
    return;
  }
  node.sizes = node.sizes.map((size) => (size / total) * 100);
}

function isEmptyNode(node: LayoutNode, preservePaneId?: string): boolean {
  if (node.type === "pane") {
    if (preservePaneId && node.id === preservePaneId) return false;
    return node.tabs.length === 0;
  }
  return node.children.every((child) => isEmptyNode(child, preservePaneId));
}

function normalize(
  node: LayoutNode | null,
  preservePaneId?: string
): LayoutNode | null {
  if (!node) return null;
  if (node.type === "pane") {
    const tabs = node.tabs;
    if (tabs.length === 0) return node;
    if (!tabs.some((tab) => tab.id === node.activeTabId)) {
      node.activeTabId = tabs[0].id;
    }
    return node;
  }

  const mapped = node.children
    .map((child, index) => ({
      child: normalize(child, preservePaneId),
      size: node.sizes[index] ?? 100 / node.children.length,
    }))
    .filter(
      (entry): entry is { child: LayoutNode; size: number } => entry.child !== null
    );
  if (mapped.length === 0) return null;

  const nonEmpty = mapped.filter(
    (entry) => !isEmptyNode(entry.child, preservePaneId)
  );
  const kept = nonEmpty.length > 0 ? nonEmpty : [mapped[0]];
  if (kept.length === 1) return kept[0].child;

  node.children = kept.map((entry) => entry.child);
  node.sizes = kept.map((entry) => entry.size);
  normalizeSizes(node);
  return node;
}

export function findPane(node: LayoutNode, paneId: string): PaneNode | null {
  if (node.type === "pane") return node.id === paneId ? node : null;
  for (const child of node.children) {
    const found = findPane(child, paneId);
    if (found) return found;
  }
  return null;
}

export function findSplit(node: LayoutNode, splitId: string): SplitNode | null {
  if (node.type === "split") {
    if (node.id === splitId) return node;
    for (const child of node.children) {
      const found = findSplit(child, splitId);
      if (found) return found;
    }
  }
  return null;
}

export function collectPanes(node: LayoutNode, out: PaneNode[] = []): PaneNode[] {
  if (node.type === "pane") {
    out.push(node);
  } else {
    for (const child of node.children) collectPanes(child, out);
  }
  return out;
}

export function filterLayout(
  node: LayoutNode,
  keep: (pane: PaneNode) => boolean
): LayoutNode | null {
  if (node.type === "pane") {
    return keep(node) ? node : null;
  }
  const mapped = node.children
    .map((child, index) => ({
      child: filterLayout(child, keep),
      size: node.sizes[index] ?? 100 / node.children.length,
    }))
    .filter(
      (entry): entry is { child: LayoutNode; size: number } => entry.child !== null
    );
  if (mapped.length === 0) return null;
  if (mapped.length === 1) return mapped[0].child;
  const total = mapped.reduce((acc, entry) => acc + entry.size, 0) || 1;
  return {
    ...node,
    children: mapped.map((entry) => entry.child),
    sizes: mapped.map((entry) => (entry.size / total) * 100),
  };
}

function findParentSplit(
  node: LayoutNode,
  childId: string
): SplitNode | null {
  if (node.type === "pane") return null;
  if (node.children.some((child) => child.id === childId)) return node;
  for (const child of node.children) {
    const found = findParentSplit(child, childId);
    if (found) return found;
  }
  return null;
}

function containsNonSidebarPane(node: LayoutNode): boolean {
  if (node.type === "pane") return !node.sidebar;
  return node.children.some(containsNonSidebarPane);
}

function removeNode(node: LayoutNode, targetId: string): LayoutNode | null {
  if (node.id === targetId) return null;
  if (node.type === "pane") return node;
  const children: LayoutNode[] = [];
  const sizes: number[] = [];
  let freedSize = 0;
  node.children.forEach((child, index) => {
    const childSize = node.sizes[index] ?? 100 / node.children.length;
    const next = removeNode(child, targetId);
    if (next) {
      children.push(next);
      sizes.push(childSize);
    } else {
      freedSize += childSize;
    }
  });
  if (freedSize > 0 && children.length > 0) {
    // Preserve sidebar width: return freed split space to remaining non-sidebar siblings.
    const mainIndices = children
      .map((child, idx) => (containsNonSidebarPane(child) ? idx : -1))
      .filter((idx) => idx >= 0);
    if (mainIndices.length > 0) {
      const mainTotal = mainIndices.reduce((acc, idx) => acc + sizes[idx], 0) || mainIndices.length;
      for (const idx of mainIndices) {
        const share = mainTotal > 0 ? sizes[idx] / mainTotal : 1 / mainIndices.length;
        sizes[idx] += freedSize * share;
      }
    }
  }
  node.children = children;
  node.sizes = sizes;
  return node;
}

function replaceNode(
  node: LayoutNode,
  targetId: string,
  replacement: LayoutNode
): LayoutNode {
  if (node.id === targetId) return replacement;
  if (node.type === "pane") return node;
  node.children = node.children.map((child) =>
    child.id === targetId ? replacement : replaceNode(child, targetId, replacement)
  );
  return node;
}

export interface SerializedLayout {
  root: LayoutNode;
  focusedPaneId: string;
}

export class DockLayout {
  root = $state<LayoutNode>(makePane());
  focusedPaneId = $state<string>("");

  constructor(root?: LayoutNode) {
    if (root) this.root = root;
    const first = collectPanes(this.root)[0];
    this.focusedPaneId = first?.id ?? "";
  }

  panes(): PaneNode[] {
    return collectPanes(this.root);
  }

  pane(paneId: string): PaneNode | null {
    return findPane(this.root, paneId);
  }

  findPaneByTab(tabId: string): PaneNode | null {
    return this.panes().find((pane) => pane.tabs.some((tab) => tab.id === tabId)) ?? null;
  }

  tab(tabId: string): DockTab | null {
    for (const pane of this.panes()) {
      const tab = pane.tabs.find((entry) => entry.id === tabId);
      if (tab) return tab;
    }
    return null;
  }

  setFocused(paneId: string) {
    if (this.pane(paneId)) this.focusedPaneId = paneId;
  }

  setActive(paneId: string, tabId: string) {
    const pane = this.pane(paneId);
    if (!pane || !pane.tabs.some((tab) => tab.id === tabId)) return;
    pane.activeTabId = tabId;
    this.focusedPaneId = paneId;
  }

  setSizes(splitId: string, sizes: number[]) {
    const split = findSplit(this.root, splitId);
    if (split) split.sizes = sizes;
  }

  remapPaths(remap: (relPath: string) => string) {
    for (const pane of this.panes()) {
      for (const tab of pane.tabs) {
        if (tab.kind === "note" && tab.relPath) tab.relPath = remap(tab.relPath);
      }
    }
  }

  tabIdsMatching(match: (relPath: string) => boolean): string[] {
    const ids: string[] = [];
    for (const pane of this.panes()) {
      for (const tab of pane.tabs) {
        if (tab.kind === "note" && tab.relPath && match(tab.relPath)) ids.push(tab.id);
      }
    }
    return ids;
  }

  addTab(paneId: string | null, tab: DockTab, index?: number) {
    let pane = paneId ? this.pane(paneId) : null;
    if (!pane) pane = this.panes()[0] ?? null;
    if (!pane) {
      pane = makePane([tab]);
      this.root = pane;
    } else {
      const at = index ?? pane.tabs.length;
      pane.tabs.splice(at, 0, tab);
      pane.activeTabId = tab.id;
    }
    this.focusedPaneId = pane.id;
  }

  removeTab(tabId: string, keepEmptyPane = false, preservePaneId?: string) {
    const tree = $state.snapshot(this.root) as LayoutNode;
    const pane = findPane(tree, this.findPaneByTab(tabId)?.id ?? "");
    if (!pane) return;
    const index = pane.tabs.findIndex((tab) => tab.id === tabId);
    if (index < 0) return;
    pane.tabs.splice(index, 1);
    if (pane.activeTabId === tabId) {
      pane.activeTabId = pane.tabs[Math.min(index, pane.tabs.length - 1)]?.id ?? null;
    }
    let next: LayoutNode | null = tree;
    if (!keepEmptyPane && pane.tabs.length === 0 && collectPanes(tree).length > 1) {
      next = removeNode(tree, pane.id);
    }
    this.root = normalize(next, preservePaneId) ?? makePane();
    this.ensureMainPaneExists();
    if (!findPane(this.root, this.focusedPaneId)) {
      this.focusedPaneId = this.panes()[0]?.id ?? "";
    }
  }

  moveTab(tabId: string, targetPaneId: string, index?: number) {
    const source = this.findPaneByTab(tabId);
    const tab = source?.tabs.find((entry) => entry.id === tabId);
    if (!source || !tab) return;
    if (source.id === targetPaneId) {
      const from = source.tabs.findIndex((entry) => entry.id === tabId);
      source.tabs.splice(from, 1);
      const at = index === undefined ? source.tabs.length : index > from ? index - 1 : index;
      source.tabs.splice(at, 0, tab);
      source.activeTabId = tab.id;
      this.focusedPaneId = source.id;
      return;
    }
    const tree = $state.snapshot(this.root) as LayoutNode;
    const src = findPane(tree, source.id);
    const target = findPane(tree, targetPaneId);
    if (!src || !target) return;
    const from = src.tabs.findIndex((entry) => entry.id === tabId);
    src.tabs.splice(from, 1);
    if (src.activeTabId === tabId) {
      src.activeTabId = src.tabs[Math.min(from, src.tabs.length - 1)]?.id ?? null;
    }
    const at = index ?? target.tabs.length;
    target.tabs.splice(at, 0, tab);
    target.activeTabId = tab.id;
    let next: LayoutNode | null = tree;
    if (src.tabs.length === 0) next = removeNode(tree, src.id);
    this.root = normalize(next) ?? makePane();
    this.ensureMainPaneExists();
    this.focusedPaneId = targetPaneId;
  }

  /** The root must always contain a non-sidebar pane; moving the last main
   *  tab into/onto the sidebar would otherwise collapse the whole layout
   *  onto the sidebar pane (which then renders as the main pane). */
  private ensureMainPaneExists() {
    const panes = collectPanes(this.root);
    if (panes.length === 0) {
      this.root = makePane();
      return;
    }
    if (panes.every((p) => p.sidebar)) {
      const split: SplitNode = {
        type: "split",
        id: makeId("split"),
        orientation: "horizontal",
        sizes: [75, 25],
        children: [makePane(), this.root],
      };
      this.root = split;
    }
  }

  moveTabToSide(tabId: string, targetPaneId: string, side: "left" | "right" | "top" | "bottom") {
    const source = this.findPaneByTab(tabId);
    const tab = source?.tabs.find((entry) => entry.id === tabId);
    if (!source || !tab) return;
    const orientation = side === "left" || side === "right" ? "horizontal" : "vertical";
    const before = side === "left" || side === "top";

    const tree = $state.snapshot(this.root) as LayoutNode;
    const src = findPane(tree, source.id);
    const target = findPane(tree, targetPaneId);
    if (!src || !target) return;

    const from = src.tabs.findIndex((entry) => entry.id === tabId);
    src.tabs.splice(from, 1);
    if (src.activeTabId === tabId) {
      src.activeTabId = src.tabs[Math.min(from, src.tabs.length - 1)]?.id ?? null;
    }

    const newPane = makePane([tab], tab.id);
    if (target.sidebar) newPane.sidebar = true;
    const parent = findParentSplit(tree, target.id);

    if (parent && parent.orientation === orientation) {
      const index = parent.children.findIndex((child) => child.id === target.id);
      const insertAt = before ? index : index + 1;
      const targetSize = parent.sizes[index] ?? 100 / parent.children.length;
      parent.children.splice(insertAt, 0, newPane);
      parent.sizes[index] = targetSize / 2;
      parent.sizes.splice(insertAt, 0, targetSize / 2);
      if (src.tabs.length === 0 && src.id !== target.id) {
        removeNode(tree, src.id);
      }
    } else {
      const split: SplitNode = {
        type: "split",
        id: makeId("split"),
        orientation,
        sizes: [50, 50],
        children: before ? [newPane, target] : [target, newPane],
      };
      let next = replaceNode(tree, target.id, split);
      if (src.tabs.length === 0 && src.id !== target.id) {
        next = removeNode(next, src.id) ?? next;
      }
      this.root = normalize(next) ?? split;
      this.ensureMainPaneExists();
      this.focusedPaneId = newPane.id;
      return;
    }
    this.root = normalize(tree) ?? newPane;
    this.ensureMainPaneExists();
    this.focusedPaneId = newPane.id;
  }

  splitPane(paneId: string, side: "left" | "right" | "top" | "bottom", tab?: DockTab): string | null {
    const orientation = side === "left" || side === "right" ? "horizontal" : "vertical";
    const before = side === "left" || side === "top";
    const newTab = tab ?? makeNoteTab("");
    if (!newTab.relPath && newTab.kind === "note") return null;
    const tree = $state.snapshot(this.root) as LayoutNode;
    const target = findPane(tree, paneId);
    if (!target) return null;
    const newPane = makePane([newTab], newTab.id);
    if (target.sidebar) newPane.sidebar = true;
    const parent = findParentSplit(tree, paneId);
    if (parent && parent.orientation === orientation) {
      const index = parent.children.findIndex((child) => child.id === paneId);
      const insertAt = before ? index : index + 1;
      const targetSize = parent.sizes[index] ?? 100 / parent.children.length;
      parent.children.splice(insertAt, 0, newPane);
      parent.sizes[index] = targetSize / 2;
      parent.sizes.splice(insertAt, 0, targetSize / 2);
    } else {
      const split: SplitNode = {
        type: "split",
        id: makeId("split"),
        orientation,
        sizes: [50, 50],
        children: before ? [newPane, target] : [target, newPane],
      };
      const next = replaceNode(tree, paneId, split);
      this.root = normalize(next) ?? split;
      this.focusedPaneId = newPane.id;
      return newPane.id;
    }
    this.root = normalize(tree) ?? newPane;
    this.focusedPaneId = newPane.id;
    return newPane.id;
  }

  attachRight(node: LayoutNode) {
    const tree = $state.snapshot(this.root) as LayoutNode;
    const split: SplitNode = {
      type: "split",
      id: makeId("split"),
      orientation: "horizontal",
      sizes: [75, 25],
      children: [tree, node],
    };
    this.root = split;
  }

  detachPane(paneId: string): LayoutNode | null {
    const tree = $state.snapshot(this.root) as LayoutNode;
    const pane = findPane(tree, paneId);
    if (!pane) return null;
    if (collectPanes(tree).length === 1) return null;
    const next = removeNode(tree, paneId);
    this.root = normalize(next) ?? makePane();
    this.ensureMainPaneExists();
    if (!findPane(this.root, this.focusedPaneId)) {
      this.focusedPaneId = this.panes()[0]?.id ?? "";
    }
    return pane;
  }

  detachSidebar(): LayoutNode | null {
    return detachSidebar(this);
  }

  serialize(): SerializedLayout {
    return {
      root: $state.snapshot(this.root) as LayoutNode,
      focusedPaneId: this.focusedPaneId,
    };
  }
}

export function detachSidebar(layout: DockLayout): LayoutNode | null {
  const tree = $state.snapshot(layout.root) as LayoutNode;
  const sidebarTree = filterLayout(tree, (pane) => Boolean(pane.sidebar));
  if (!sidebarTree) return null;
  const mainTree = filterLayout(tree, (pane) => !pane.sidebar);
  if (!mainTree) return null;
  layout.root = normalize(mainTree) ?? makePane();
  if (!findPane(layout.root, layout.focusedPaneId)) {
    layout.focusedPaneId = layout.panes()[0]?.id ?? "";
  }
  return sidebarTree;
}
