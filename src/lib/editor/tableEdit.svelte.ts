export interface TableEditActions {
  addRow: () => void;
  deleteRow: () => void;
  addColumn: () => void;
  deleteColumn: () => void;
}

export type TableFormatKind =
  | "bold"
  | "italic"
  | "strikethrough"
  | "highlight"
  | "code"
  | "math"
  | "comment"
  | "clear";

export interface TableContextMenuActions {
  row: number;
  col: number;
  rowCount: number;
  colCount: number;
  hasSelection: boolean;
  isMultiCellSelection: boolean;
  wrapSelection: (before: string, after: string) => void;
  formatCells: (kind: TableFormatKind) => void;
  alignColumns: (align: "left" | "center" | "right") => void;
  clearCells: () => void;
  deleteCells: () => void;
  cut: () => void;
  copy: () => void;
  paste: () => void;
  selectAll: () => void;
  addRowAbove: () => void;
  addRowBelow: () => void;
  moveRowUp: () => void;
  moveRowDown: () => void;
  duplicateRow: () => void;
  deleteRow: () => void;
  addColumnLeft: () => void;
  addColumnRight: () => void;
  moveColumnLeft: () => void;
  moveColumnRight: () => void;
  duplicateColumn: () => void;
  deleteColumn: () => void;
  sortAscending: () => void;
  sortDescending: () => void;
}

/** The table currently being edited, so the mobile ribbon can offer its actions. */
export const tableEdit = $state<{ actions: TableEditActions | null }>({
  actions: null,
});

export function setTableEdit(actions: TableEditActions | null) {
  tableEdit.actions = actions;
}

let pendingTableContextMenu: TableContextMenuActions | null = null;

export function setPendingTableContextMenu(
  actions: TableContextMenuActions | null
) {
  pendingTableContextMenu = actions;
}

export function consumePendingTableContextMenu(): TableContextMenuActions | null {
  const next = pendingTableContextMenu;
  pendingTableContextMenu = null;
  return next;
}
