<script lang="ts">
  import { onDestroy, tick, untrack } from "svelte";
  import { MediaQuery } from "svelte/reactivity";
  import {
    AlertDialog,
    AlertDialogBackdrop,
    AlertDialogClose,
    AlertDialogContent,
    AlertDialogDescription,
    AlertDialogTitle,
  } from "@ui-sdk/svelte/alert-dialog";
  import { Button } from "@ui-sdk/svelte/button";
  import { Input } from "@ui-sdk/svelte/input";
  import { Textarea } from "@ui-sdk/svelte/textarea";
  import { Field, FieldLabel } from "@ui-sdk/svelte/field";
  import {
    Dialog,
    DialogBackdrop,
    DialogClose,
    DialogContent,
    DialogTitle,
  } from "@ui-sdk/svelte/dialog";
  import {
    Select,
    SelectContent,
    SelectItem,
    SelectTrigger,
    SelectValue,
  } from "@ui-sdk/svelte/select";
  import { Checkbox } from "@ui-sdk/svelte/checkbox";
  import {
    Calendar,
    CalendarGrid,
    CalendarHeading,
    CalendarNext,
    CalendarPrevious,
  } from "@ui-sdk/svelte/calendar";
  import { TimeInput } from "@ui-sdk/svelte/time-input";
  import {
    Combobox,
    ComboboxContent,
    ComboboxEmpty,
    ComboboxInput,
    ComboboxItem,
    ComboboxList,
  } from "@ui-sdk/svelte/combobox";
  import {
    ArrowClockwise,
    ArrowCounterClockwise,
    CalendarBlank,
    Check,
    CaretLeft,
    CaretRight,
    ClipboardText,
    Clock,
    Columns,
    Copy,
    DotsThreeVertical,
    Eraser,
    Hash,
    Link,
    PencilSimple,
    Plus,
    Scissors,
    SelectionAll,
    Table,
    TextT,
    ToggleLeft,
    Trash,
    Warning,
  } from "phosphor-svelte";
  import {
    dbAbsolutePath,
    dbAddColumn,
    dbAddTable,
    dbCreate,
    dbDeleteRow,
    dbDropColumn,
    dbDropTable,
    dbInsertRow,
    dbListRows,
    dbOpenSchema,
    dbRenameColumn,
    dbSetColumnIndexed,
    dbRestoreRow,
    dbRefValue,
    dbRenameTable,
    dbUpdateCells,
    formatDbValue,
    parseDbRefKey,
    parseDbRefUuid,
    subscribeDbChanges,
    type DbColumn,
    type DbSchema,
  } from "$lib/api/database";
  import { listen } from "@tauri-apps/api/event";
  import { collabSendDbCursor } from "$lib/api/collab";
  import {
    collabStore,
    findShareForPath,
    getPeerDisplayName,
    shareLocalPath,
  } from "$lib/collab/collab.svelte";

  const PEER_COLORS = ["#e06c75", "#98c379", "#e5c07b", "#61afef", "#c678dd", "#56b6c2"];
  function peerCursorColor(id: string): string {
    let h = 0;
    for (let i = 0; i < id.length; i++) h = (h * 31 + id.charCodeAt(i)) | 0;
    return PEER_COLORS[Math.abs(h) % PEER_COLORS.length];
  }
  import { clampFixedMenu } from "$lib/utils/clampMenu";
  import { parseDbClipboardGrid } from "$lib/utils/clipboardGrid";
  import { readClipboardText, writeClipboardText } from "$lib/utils/clipboard";

  interface Props {
    vaultPath: string;
    relPath: string;
    tableRef?: string;
    embedded?: boolean;
    onLayout?: () => void;
  }

  let { vaultPath, relPath, tableRef = "", embedded = false, onLayout }: Props = $props();
  const dbPath = $derived(dbAbsolutePath(vaultPath, relPath));
  const PAGE = 100;
  const mobileQuery = new MediaQuery("max-width: 768px");
  const isMobile = $derived(mobileQuery.current);

  interface RowData {
    rowId: string;
    values: Record<string, unknown>;
  }
  interface RefOption {
    rowId: string;
    key: unknown;
    label: string;
  }
  interface RefTargetState {
    options: RefOption[];
    complete: boolean;
    loading: boolean;
  }
  interface EditState {
    rowId: string;
    columnId: string;
    text: string;
    clickX: number;
    clickY: number;
  }

  let schema = $state<DbSchema | null>(null);
  let selectedTable = $state<string>("");
  let columns = $state<DbColumn[]>([]);
  let rows = $state<RowData[]>([]);
  let pageBounds = $state<Array<{ start: string | null; count: number }>>([
    { start: null, count: 0 },
  ]);
  let nextCursor = $state<string | null>(null);
  let loadingMore = $state(false);
  let loading = $state(true);
  let error = $state("");
  let needsInit = $state(false);
  let editing = $state<EditState | null>(null);
  let newColName = $state("");
  let newColKind = $state("text");
  let newRefTableId = $state("");
  let newRefColumnId = $state("");
  let newTableName = $state("");
  let newTableCol = $state("title");
  let showAddCol = $state(false);
  let colWidths = $state<Record<string, number>>({});
  let resizingCol = $state<string | null>(null);
  let refTargets = $state<Record<string, RefTargetState>>({});

  type ManageMenu =
    | {
        kind: "table";
        tableId: string;
        tableName: string;
        x: number;
        y: number;
      }
    | {
        kind: "column";
        tableId: string;
        tableName: string;
        columnId: string;
        columnName: string;
        columnKind: string;
        x: number;
        y: number;
      };

  type RenameTarget =
    | { kind: "table"; tableId: string; currentName: string }
    | {
        kind: "column";
        tableId: string;
        tableName: string;
        columnId: string;
        currentName: string;
      };

  type DeleteTarget =
    | { kind: "table"; tableId: string; tableName: string }
    | {
        kind: "column";
        tableId: string;
        tableName: string;
        columnId: string;
        columnName: string;
      };

  let manageMenu = $state<ManageMenu | null>(null);
  let manageMenuEl = $state<HTMLElement | null>(null);
  let renameOpen = $state(false);
  let renameTarget = $state<RenameTarget | null>(null);
  let renameValue = $state("");
  let renameError = $state("");
  let renameBusy = $state(false);
  let deleteOpen = $state(false);
  let deleteTarget = $state<DeleteTarget | null>(null);
  let tabLongPressTimer: ReturnType<typeof setTimeout> | null = null;

  type DatePopup = {
    rowId: string;
    tableId: string;
    columnId: string;
    columnName: string;
    kind: "date" | "datetime";
    date: string;
    time: string;
    x: number;
    y: number;
  };

  let datePopup = $state<DatePopup | null>(null);
  let datePopupEl = $state<HTMLElement | null>(null);
  let calMonth = $state("");
  const calMonthNum = $derived(
    calMonth ? String(Math.max(1, Math.min(12, parseInt(calMonth.slice(5, 7), 10) || 1))) : "1"
  );
  const calYearNum = $derived(calMonth ? calMonth.slice(0, 4) : String(new Date().getFullYear()));
  let tabLongPressBlockUntil = 0;

  // ---- Cell range selection / clipboard / context menu (mirrors the note table) ----
  type CellRange = { anchorR: number; anchorC: number; endR: number; endC: number };
  type CellBox = { r0: number; r1: number; c0: number; c1: number };
  type CellCtxMenu = {
    x: number;
    y: number;
    row: number;
    col: number;
    range: CellBox | null;
    selText: string;
    selStart: number;
    selEnd: number;
    selSource: "display" | "input" | null;
    selValue: string;
  };

  let cellRange = $state<CellRange | null>(null);
  let cellAnchor = $state({ row: 0, col: 0 });
  let activeCell = $state<{ row: number; col: number } | null>(null);
  let selectingCells = $state(false);
  let scrollEl = $state<HTMLElement | null>(null);
  let suppressCellClickUntil = 0;
  let cellDragCleanup: (() => void) | null = null;
  let cellCtxMenu = $state<CellCtxMenu | null>(null);
  let cellCtxMenuEl = $state<HTMLElement | null>(null);

  type RemoteDbCursor = {
    senderId: string;
    name: string;
    color: string;
    tableId: string;
    rowId: string;
    columnId: string;
    seq: number;
    seenAt: number;
  };
  let remoteDbCursors = $state<Record<string, RemoteDbCursor>>({});
  const remoteDbCursorSeq: Record<string, number> = {};
  let localDbCursorSeq = 0;

  $effect(() => {
    const vp = vaultPath;
    const rp = relPath;
    const share = findShareForPath(rp);
    const shareId = share?.id;
    if (!vp || !rp || !share || !shareId) return;
    let cancelled = false;
    let unlisten: (() => void) | null = null;
    const pruneTimer = setInterval(() => {
      const onlineIds = new Set(
        collabStore.peerStatuses.filter((p) => p.online).map((p) => p.nodeId)
      );
      let changed = false;
      const next: Record<string, RemoteDbCursor> = {};
      for (const [k, v] of Object.entries(remoteDbCursors)) {
        if (onlineIds.size === 0 || onlineIds.has(v.senderId)) next[k] = v;
        else changed = true;
      }
      if (changed) remoteDbCursors = next;
    }, 5_000);

    void listen<{
      shareId: string;
      relPath: string;
      senderId: string;
      senderName: string;
      tableId: string;
      rowId: string | null;
      columnId: string | null;
      seq?: number;
    }>("collab-db-cursor", (ev) => {
      if (cancelled || ev.payload.shareId !== shareId) return;
      const curShare = untrack(() => findShareForPath(rp)) ?? share;
      const localMapped = shareLocalPath(curShare, ev.payload.relPath);
      if (
        ev.payload.relPath !== rp &&
        localMapped !== rp &&
        ev.payload.relPath.toLowerCase() !== rp.toLowerCase()
      ) {
        return;
      }
      const seq = ev.payload.seq ?? 0;
      const prevSeq = remoteDbCursorSeq[ev.payload.senderId] ?? 0;
      if (seq > 0 && prevSeq > 0 && seq <= prevSeq) {
        return;
      }
      if (seq > 0) {
        remoteDbCursorSeq[ev.payload.senderId] = seq;
      }
      if (!ev.payload.rowId || !ev.payload.columnId) {
        const next = { ...remoteDbCursors };
        delete next[ev.payload.senderId];
        remoteDbCursors = next;
        return;
      }
      const color = peerCursorColor(ev.payload.senderId);
      remoteDbCursors = {
        ...remoteDbCursors,
        [ev.payload.senderId]: {
          senderId: ev.payload.senderId,
          name: getPeerDisplayName(ev.payload.senderId, ev.payload.senderName),
          color,
          tableId: ev.payload.tableId,
          rowId: ev.payload.rowId,
          columnId: ev.payload.columnId,
          seq,
          seenAt: Date.now(),
        },
      };
    }).then((fn) => {
      if (cancelled) fn();
      else unlisten = fn;
    });

    return () => {
      cancelled = true;
      clearInterval(pruneTimer);
      unlisten?.();
    };
  });

  onDestroy(() => {
    const tid = currentTable?.tableId ?? "";
    if (vaultPath && relPath && tid && findShareForPath(relPath)) {
      localDbCursorSeq += 1;
      void collabSendDbCursor(vaultPath, relPath, tid, null, null, localDbCursorSeq).catch(
        () => {}
      );
    }
  });

  let lastSentDbCursorKey = "";

  $effect(() => {
    const vp = vaultPath;
    const rp = relPath;
    const tid = currentTable?.tableId;
    if (!vp || !rp || !tid || !findShareForPath(rp)) return;
    const rowId = editing?.rowId ?? (activeCell ? rows[activeCell.row]?.rowId ?? null : null);
    const colId = editing?.columnId ?? (activeCell ? columns[activeCell.col]?.columnId ?? null : null);
    const key = `${vp}|${rp}|${tid}|${rowId ?? ""}|${colId ?? ""}`;
    if (key === lastSentDbCursorKey) return;
    const isInitialEmpty = lastSentDbCursorKey === "" && !rowId && !colId;
    lastSentDbCursorKey = key;
    if (isInitialEmpty) return;
    localDbCursorSeq += 1;
    void collabSendDbCursor(vp, rp, tid, rowId, colId, localDbCursorSeq).catch(() => {});
  });

  // ---- Undo/redo history (cell edits + row insert/delete) ----
  type CellChange = { rowId: string; columnId: string; before: unknown; after: unknown };
  type HistoryEntry =
    | { kind: "cells"; label: string; tableId: string; changes: CellChange[] }
    | {
        kind: "insertRows";
        label: string;
        tableId: string;
        rows: Array<{ rowId: string; values: Record<string, unknown> }>;
      }
    | {
        kind: "deleteRows";
        label: string;
        tableId: string;
        rows: Array<{ rowId: string; values: Record<string, unknown> }>;
      };

  let undoStack = $state<HistoryEntry[]>([]);
  let redoStack = $state<HistoryEntry[]>([]);
  let wrapEl = $state<HTMLElement | null>(null);
  let historyBusy = false;
  const historyInstanceId = Math.random().toString(36).slice(2);

  const COL_WIDTH = 190;
  const MIN_COL_WIDTH = 72;
  const MAX_AUTO_WIDTH = 380;
  const ROWHEAD_WIDTH = 40;
  const MONTH_OPTIONS = Array.from({ length: 12 }, (_, i) => ({
    value: String(i + 1),
    label: new Intl.DateTimeFormat(undefined, { month: "short" }).format(
      new Date(2000, i, 1)
    ),
  }));
  const YEAR_OPTIONS = Array.from({ length: 2200 - 1800 + 1 }, (_, i) => ({
    value: String(1800 + i),
    label: String(1800 + i),
  }));

  const COLUMN_TYPES = [
    { value: "text", label: "Text" },
    { value: "int", label: "Number (int)" },
    { value: "real", label: "Number (real)" },
    { value: "bool", label: "Checkbox" },
    { value: "date", label: "Date" },
    { value: "datetime", label: "Date & time" },
    { value: "time", label: "Time" },
    { value: "ref", label: "Reference" },
  ];

  const currentTable = $derived(
    schema?.tables.find((t) => t.tableId === selectedTable) ?? schema?.tables[0] ?? null
  );
  const targetTable = $derived(schema?.tables.find((t) => t.tableId === newRefTableId) ?? null);

  function tableByRef(ref: string) {
    const r = ref.trim();
    if (!r || !schema) return null;
    return (
      schema.tables.find((t) => t.name === r) ??
      schema.tables.find((t) => t.tableId === r) ??
      schema.tables.find((t) => t.name.toLowerCase() === r.toLowerCase()) ??
      null
    );
  }

  function refKey(col: DbColumn) {
    return `${col.targetTableId ?? ""}|${col.targetColumnId ?? ""}`;
  }

  function refDisplay(col: DbColumn, v: unknown): { text: string; broken: boolean } {
    const target = refTargets[refKey(col)];
    const uuid = parseDbRefUuid(v);
    const stored = formatDbValue(parseDbRefKey(v));
    if (target && uuid) {
      const match = target.options.find((o) => o.rowId === uuid);
      if (match) return { text: match.label, broken: false };
      if (target.complete) return { text: stored || "(missing)", broken: true };
    }
    return { text: stored, broken: false };
  }

  function cellText(col: DbColumn, v: unknown): string {
    if (col.kind === "ref") return refDisplay(col, v).text;
    if (col.kind === "date" || col.kind === "datetime" || col.kind === "time") {
      const s = formatDbValue(v);
      return col.kind === "datetime" ? s.replace("T", " ") : s;
    }
    return formatDbValue(v);
  }

  function autoColWidth(col: DbColumn): number {
    const base: Record<string, number> = {
      bool: 74,
      checkbox: 74,
      int: 96,
      real: 110,
      date: 126,
      datetime: 190,
      time: 108,
      ref: 180,
      text: 128,
    };
    let min = base[col.kind] ?? 120;
    let maxLen = Math.max(col.name.length + col.kind.length + 4, 8);
    for (const row of rows) {
      const text = cellText(col, row.values[col.columnId]);
      for (const line of text.split("\n")) {
        maxLen = Math.max(maxLen, line.length);
      }
    }
    const wanted = Math.min(Math.min(maxLen, 46) * 7.4 + 30, MAX_AUTO_WIDTH);
    return Math.max(min, wanted);
  }

  function colWidth(col: DbColumn): number {
    return colWidths[col.columnId] ?? autoColWidth(col);
  }

  function resizeColWidth(col: DbColumn): boolean {
    return Object.prototype.hasOwnProperty.call(colWidths, col.columnId);
  }

  const tableWidth = $derived(
    columns.reduce((sum, col) => sum + colWidth(col), 0) + ROWHEAD_WIDTH
  );

  function resetColWidth(col: DbColumn) {
    if (!resizeColWidth(col)) return;
    const next = { ...colWidths };
    delete next[col.columnId];
    colWidths = next;
  }

  function startColumnResize(event: MouseEvent, col: DbColumn) {
    if (event.button !== 0) return;
    event.preventDefault();
    event.stopPropagation();
    const startX = event.clientX;
    const startW = colWidth(col);
    resizingCol = col.columnId;
    document.body.classList.add("rn-col-resizing");
    const onMove = (ev: MouseEvent) => {
      const next = Math.max(MIN_COL_WIDTH, Math.round(startW + ev.clientX - startX));
      colWidths = { ...colWidths, [col.columnId]: Math.min(900, next) };
    };
    const onUp = () => {
      resizingCol = null;
      document.body.classList.remove("rn-col-resizing");
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
    };
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
  }

  function applyTableSelection() {
    if (!schema) return;
    if (tableRef) {
      const wanted = tableByRef(tableRef);
      if (wanted) {
        selectedTable = wanted.tableId;
        return;
      }
    }
    if (!schema.tables.some((t) => t.tableId === selectedTable)) {
      selectedTable = schema.tables[0]?.tableId ?? "";
    }
  }

  async function loadSchema(resetCursors = true) {
    loading = true;
    error = "";
    needsInit = false;
    try {
      const prevTable = selectedTable;
      const next = await dbOpenSchema(dbPath);
      schema = next;
      clearHistory();
      applyTableSelection();
      if (resetCursors || selectedTable !== prevTable || pageBounds.length === 0) {
        pageBounds = [{ start: null, count: 0 }];
      }
      await refreshLoadedPages();
    } catch (e) {
      const msg = String(e);
      error = msg;
      needsInit = /does not exist|not a database|no such table: _rn_meta/i.test(msg);
    } finally {
      loading = false;
      onLayout?.();
    }
  }

  async function refreshLoadedPages() {
    const table = currentTable;
    if (!table) {
      rows = [];
      columns = [];
      nextCursor = null;
      pageBounds = [{ start: null, count: 0 }];
      return;
    }
    try {
      const starts = pageBounds.map((b) => b.start);
      if (starts.length === 0) starts.push(null);
      const allRows: RowData[] = [];
      const bounds: Array<{ start: string | null; count: number }> = [];
      let cols: DbColumn[] = columns;
      let next: string | null = null;
      for (let i = 0; i < starts.length; i++) {
        const page = await dbListRows(dbPath, table.name, PAGE, starts[i]);
        cols = page.columns;
        allRows.push(...page.rows);
        bounds.push({ start: starts[i], count: page.rows.length });
        next = page.nextCursor;
        if (!next) break;
      }
      columns = cols;
      rows = allRows;
      clampCellRange();
      pageBounds = bounds;
      nextCursor = next;
      error = "";
      for (const col of columns) {
        if (col.kind === "ref") void loadRefTarget(col);
      }
    } catch (e) {
      error = String(e);
    } finally {
      onLayout?.();
    }
  }

  async function loadMore() {
    if (!nextCursor || loadingMore || !currentTable) return;
    loadingMore = true;
    const after = nextCursor;
    try {
      const page = await dbListRows(dbPath, currentTable.name, PAGE, after);
      columns = page.columns;
      rows = [...rows, ...page.rows];
      pageBounds = [...pageBounds, { start: after, count: page.rows.length }];
      nextCursor = page.nextCursor;
      error = "";
      for (const col of columns) {
        if (col.kind === "ref") void loadRefTarget(col);
      }
    } catch (e) {
      error = String(e);
    } finally {
      loadingMore = false;
      onLayout?.();
    }
  }

  async function loadRefTarget(col: DbColumn) {
    if (col.kind !== "ref" || !col.targetTableId || !col.targetColumnId || !schema) return;
    const key = refKey(col);
    if (refTargets[key]) return;
    const table = schema.tables.find((t) => t.tableId === col.targetTableId);
    if (!table) return;
    refTargets = { ...refTargets, [key]: { options: [], complete: false, loading: true } };
    try {
      const page = await dbListRows(dbPath, table.name, 1000, null);
      const opts: RefOption[] = page.rows.map((r) => ({
        rowId: r.rowId,
        key: r.values[col.targetColumnId!],
        label: formatDbValue(r.values[col.targetColumnId!]) || "(empty)",
      }));
      refTargets = {
        ...refTargets,
        [key]: { options: opts, complete: page.nextCursor === null, loading: false },
      };
    } catch {
      refTargets = { ...refTargets, [key]: { options: [], complete: false, loading: false } };
    }
  }

  function reloadRefTargets() {
    refTargets = {};
    for (const col of columns) {
      if (col.kind === "ref") void loadRefTarget(col);
    }
  }

  let reloadTimer: ReturnType<typeof setTimeout> | null = null;
  async function reloadFromChange() {
    if (!schema) {
      await loadSchema();
      return;
    }
    try {
      const prevTable = selectedTable;
      const next = await dbOpenSchema(dbPath);
      schema = next;
      applyTableSelection();
      if (selectedTable !== prevTable) pageBounds = [{ start: null, count: 0 }];
      await refreshLoadedPages();
      reloadRefTargets();
    } catch (e) {
      error = String(e);
    }
  }

  function scheduleReload() {
    if (reloadTimer) clearTimeout(reloadTimer);
    reloadTimer = setTimeout(() => {
      reloadTimer = null;
      void reloadFromChange();
    }, 60);
  }

  $effect(() => {
    const path = dbPath;
    void path;
    void loadSchema(true);
  });

  $effect(() => {
    const path = dbPath;
    return subscribeDbChanges((changed) => {
      if (changed === path || changed.endsWith(path) || path.endsWith(changed)) scheduleReload();
    });
  });

  $effect(() => {
    if (!showAddCol) return;
    if (!newRefTableId && schema?.tables.length) {
      newRefTableId = currentTable?.tableId ?? schema.tables[0].tableId;
    }
    if (!newRefColumnId && targetTable?.columns.length) {
      newRefColumnId = targetTable.columns[0].columnId;
    }
  });

  async function selectTable(tableId: string) {
    if (tableRef) return;
    clearCellSelection();
    clearHistory();
    selectedTable = tableId;
    pageBounds = [{ start: null, count: 0 }];
    await refreshLoadedPages();
  }

  async function goNext() {
    await loadMore();
  }

  async function goPrev() {
    if (pageBounds.length <= 1) return;
    const last = pageBounds[pageBounds.length - 1];
    pageBounds = pageBounds.slice(0, -1);
    rows = rows.slice(0, Math.max(0, rows.length - last.count));
    nextCursor = last.start;
    onLayout?.();
  }

  async function reload() {
    await loadSchema(true);
  }

  async function initDatabase() {
    loading = true;
    error = "";
    try {
      await dbCreate(dbPath);
      await loadSchema(true);
    } catch (e) {
      error = String(e);
    } finally {
      loading = false;
    }
  }

  function startEdit(rowId: string, col: DbColumn, current: unknown, event?: MouseEvent) {
    if (col.kind === "bool" || col.kind === "checkbox") return;
    const ri = rows.findIndex((r) => r.rowId === rowId);
    const ci = columns.findIndex((c) => c.columnId === col.columnId);
    if (ri >= 0 && ci >= 0) {
      cellRange = null;
      cellAnchor = { row: ri, col: ci };
      activeCell = { row: ri, col: ci };
    }
    if (col.kind === "date" || col.kind === "datetime") {
      openDatePopup(rowId, col, current, event);
      return;
    }
    const td = event?.currentTarget as HTMLElement | null;
    const rect = td?.getBoundingClientRect();
    const clickX = rect && event ? event.clientX - rect.left : -1;
    const clickY = rect && event ? event.clientY - rect.top : -1;
    let text = "";
    if (col.kind === "ref") {
      text = parseDbRefUuid(current) ?? "";
    } else if (col.kind === "date" || col.kind === "datetime" || col.kind === "time") {
      text = typeof current === "string" ? current : formatDbValue(current);
      if (col.kind === "datetime") text = text.replace(" ", "T");
    } else if (col.kind === "bool" || col.kind === "checkbox") {
      text = current === true || current === 1 ? "true" : "";
    } else {
      text = formatDbValue(current);
    }
    editing = { rowId, columnId: col.columnId, text, clickX, clickY };
  }

  function focusEdit(
    node: HTMLInputElement | HTMLTextAreaElement,
    pos: { x: number; y: number }
  ) {
    node.focus();
    const clickX = pos?.x ?? -1;
    const clickY = pos?.y ?? -1;
    if (clickX < 0) {
      node.setSelectionRange(node.value.length, node.value.length);
      return;
    }
    const style = getComputedStyle(node);
    const cellStyle = node.parentElement ? getComputedStyle(node.parentElement) : null;
    const padLeft = cellStyle ? parseFloat(cellStyle.paddingLeft) || 0 : 0;
    const padTop = cellStyle ? parseFloat(cellStyle.paddingTop) || 0 : 0;
    const lineHeight = parseFloat(style.lineHeight) || 18;
    const lines = node.value.split("\n");
    let lineIdx = 0;
    if (node instanceof HTMLTextAreaElement && clickY >= 0) {
      lineIdx = Math.max(0, Math.min(lines.length - 1, Math.floor((clickY - padTop) / lineHeight)));
    }
    let lineText = lines[lineIdx];
    if (node instanceof HTMLTextAreaElement) {
      const charsPerLine = Math.max(1, Math.floor((node.clientWidth - padLeft) / (parseFloat(style.fontSize) * 0.55 || 8)));
      const visualLines = Math.max(1, Math.ceil(lineText.length / charsPerLine));
      const visualOffset = Math.max(0, Math.min(visualLines - 1, Math.floor((clickY - padTop) / lineHeight) - lineIdx));
      if (visualOffset > 0) {
        lineText = lineText.slice(visualOffset * charsPerLine, (visualOffset + 1) * charsPerLine);
      }
    }
    const x = Math.max(0, clickX - padLeft);
    const ctx = document.createElement("canvas").getContext("2d");
    let idx = 0;
    if (ctx) {
      ctx.font = `${style.fontWeight} ${style.fontSize} ${style.fontFamily}`;
      let best = Infinity;
      for (let i = 0; i <= lineText.length; i++) {
        const w = ctx.measureText(lineText.slice(0, i)).width;
        const d = Math.abs(w - x);
        if (d < best) {
          best = d;
          idx = i;
        }
      }
    } else {
      idx = lineText.length;
    }
    let base = 0;
    for (let i = 0; i < lineIdx; i++) base += lines[i].length + 1;
    const caret = base + idx;
    node.setSelectionRange(caret, caret);
  }

  function focusRefCombo(node: HTMLElement) {
    queueMicrotask(() => {
      const input = node.querySelector<HTMLInputElement>("input");
      input?.focus();
      input?.select();
    });
  }

  function focusEditContainer(node: HTMLElement, pos: { x: number; y: number }) {
    const focusNow = () => {
      const field = node.querySelector<HTMLInputElement | HTMLTextAreaElement>("input, textarea");
      if (field) focusEdit(field, pos);
    };
    void tick().then(() => {
      focusNow();
      requestAnimationFrame(() => {
        const field = node.querySelector<HTMLInputElement | HTMLTextAreaElement>("input, textarea");
        if (field && document.activeElement !== field) {
          focusEdit(field, pos);
        }
      });
    });
  }

  function estimateRows(text: string, width: number): number {
    const chars = Math.max(6, Math.floor((width - 18) / 7.4));
    let lines = 0;
    for (const line of text.split("\n")) lines += Math.max(1, Math.ceil(line.length / chars));
    return Math.max(1, Math.min(12, lines));
  }

  function cloneVal(v: unknown): unknown {
    return v === undefined ? null : JSON.parse(JSON.stringify(v));
  }

  function sameVal(a: unknown, b: unknown): boolean {
    return JSON.stringify(a ?? null) === JSON.stringify(b ?? null);
  }

  function storedAt(rowId: string, columnId: string): unknown {
    const row = rows.find((r) => r.rowId === rowId);
    return row ? (row.values[columnId] ?? null) : null;
  }

  function pushHistory(entry: HistoryEntry) {
    undoStack = [...undoStack.slice(-99), entry];
    redoStack = [];
    (window as unknown as Record<string, string>)["__rnDbUndoOwner"] = historyInstanceId;
  }

  function clearHistory() {
    undoStack = [];
    redoStack = [];
  }

  function recordCellChanges(label: string, changes: CellChange[]) {
    if (!currentTable) return;
    const filtered = changes.filter((c) => !sameVal(c.before, c.after));
    if (filtered.length === 0) return;
    pushHistory({ kind: "cells", label, tableId: currentTable.tableId, changes: filtered });
  }

  async function replayCellChanges(changes: CellChange[], dir: "undo" | "redo") {
    if (!currentTable) return;
    const byRow = new Map<string, Record<string, unknown>>();
    for (const ch of changes) {
      const vals = byRow.get(ch.rowId) ?? {};
      vals[ch.columnId] = cloneVal(dir === "undo" ? ch.before : ch.after);
      byRow.set(ch.rowId, vals);
    }
    try {
      for (const [rowId, vals] of byRow) {
        await dbUpdateCells(dbPath, currentTable.name, rowId, vals);
      }
      await refreshLoadedPages();
      reloadRefTargets();
    } catch (e) {
      error = String(e);
    }
  }

  async function applyHistoryEntry(entry: HistoryEntry, dir: "undo" | "redo") {
    if (!currentTable || entry.tableId !== currentTable.tableId) return;
    const table = currentTable.name;
    try {
      if (entry.kind === "cells") {
        await replayCellChanges(entry.changes, dir);
        return;
      }
      if (entry.kind === "insertRows") {
        if (dir === "undo") {
          for (const r of entry.rows) await dbDeleteRow(dbPath, table, r.rowId);
        } else {
          for (const r of entry.rows) {
            r.rowId = await dbInsertRow(
              dbPath,
              table,
              cloneVal(r.values) as Record<string, unknown>
            );
          }
        }
      } else {
        if (dir === "undo") {
          for (const r of entry.rows) {
            try {
              await dbRestoreRow(dbPath, table, r.rowId);
            } catch {
              r.rowId = await dbInsertRow(
                dbPath,
                table,
                cloneVal(r.values) as Record<string, unknown>
              );
            }
          }
        } else {
          for (const r of entry.rows) await dbDeleteRow(dbPath, table, r.rowId);
        }
      }
      await refreshLoadedPages();
      reloadRefTargets();
    } catch (e) {
      error = String(e);
    }
  }

  async function undoHistory() {
    closeCellMenu();
    if (historyBusy) return;
    if (editing) await commitEdit();
    if (undoStack.length === 0) return;
    historyBusy = true;
    const entry = undoStack[undoStack.length - 1];
    undoStack = undoStack.slice(0, -1);
    redoStack = [...redoStack, entry];
    editing = null;
    datePopup = null;
    clearCellSelection();
    try {
      await applyHistoryEntry(entry, "undo");
    } finally {
      historyBusy = false;
    }
  }

  async function redoHistory() {
    closeCellMenu();
    if (historyBusy) return;
    if (editing) await commitEdit();
    if (redoStack.length === 0) return;
    historyBusy = true;
    const entry = redoStack[redoStack.length - 1];
    redoStack = redoStack.slice(0, -1);
    undoStack = [...undoStack.slice(-99), entry];
    editing = null;
    datePopup = null;
    clearCellSelection();
    try {
      await applyHistoryEntry(entry, "redo");
    } finally {
      historyBusy = false;
    }
  }

  $effect(() => {
    if (undoStack.length === 0 && redoStack.length === 0) return;
    const onKey = (e: KeyboardEvent) => {
      const mod = e.ctrlKey || e.metaKey;
      if (!mod || e.altKey) return;
      const k = e.key.toLowerCase();
      const isUndo = k === "z" && !e.shiftKey;
      const isRedo = k === "y" || (k === "z" && e.shiftKey);
      if (!isUndo && !isRedo) return;
      if (renameOpen || deleteOpen || showAddCol) return;
      const t = e.target;
      if (
        t instanceof Element &&
        t.closest('[data-slot="select-content"], [data-slot="combobox-content"]')
      ) {
        return;
      }
      const field =
        t instanceof Element
          ? t.closest<HTMLInputElement | HTMLTextAreaElement>(
              "input, textarea, [contenteditable='true']"
            )
          : null;
      if (field) {
        if (!field.closest(".rn-db-cell-editor")) return;
        if (editing) return;
      }
      if (t === document.body) {
        const owner = (window as unknown as Record<string, string>)["__rnDbUndoOwner"];
        if (owner !== historyInstanceId) return;
      } else if (!(t instanceof Node) || !wrapEl?.contains(t)) {
        return;
      }
      e.preventDefault();
      void (isUndo ? undoHistory() : redoHistory());
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  });

  async function applyUpdate(
    rowId: string,
    col: DbColumn,
    value: unknown,
    tableName = currentTable?.name,
    record = true,
    label = "Edit cell"
  ) {
    if (!tableName) return;
    const before = cloneVal(storedAt(rowId, col.columnId));
    try {
      await dbUpdateCells(dbPath, tableName, rowId, { [col.name]: value });
      if (record) {
        recordCellChanges(label, [
          { rowId, columnId: col.columnId, before, after: cloneVal(value) },
        ]);
      }
      await refreshLoadedPages();
      reloadRefTargets();
    } catch (e) {
      error = String(e);
    }
  }

  async function commitEdit(overrideText?: string) {
    const ed = editing;
    editing = null;
    if (!ed || !currentTable) return;
    const col = columns.find((c) => c.columnId === ed.columnId);
    if (!col || col.kind === "ref") return;
    const raw = overrideText ?? ed.text;
    await applyUpdate(ed.rowId, col, coerceCellValue(col, raw), undefined, true, "Edit cell");
  }

  async function commitRefEdit(targetRowId: string) {
    const ed = editing;
    editing = null;
    if (!ed || !currentTable) return;
    const col = columns.find((c) => c.columnId === ed.columnId);
    if (!col) return;
    if (targetRowId === "__none__") {
      await applyUpdate(ed.rowId, col, null);
      return;
    }
    const target = refTargets[refKey(col)];
    const opt = target?.options.find((o) => o.rowId === targetRowId);
    if (!opt) return;
    await applyUpdate(
      ed.rowId,
      col,
      dbRefValue(opt.rowId, opt.key),
      undefined,
      true,
      "Edit reference"
    );
  }

  async function toggleBool(rowId: string, col: DbColumn, checked: boolean) {
    if (!currentTable) return;
    await applyUpdate(rowId, col, checked, undefined, true, "Toggle cell");
  }

  async function addRow() {
    if (!currentTable) return;
    try {
      const id = await dbInsertRow(dbPath, currentTable.name, {});
      pushHistory({
        kind: "insertRows",
        label: "Insert row",
        tableId: currentTable.tableId,
        rows: [{ rowId: id, values: {} }],
      });
      await refreshLoadedPages();
    } catch (e) {
      error = String(e);
    }
  }

  async function deleteRow(rowId: string) {
    if (!currentTable) return;
    const row = rows.find((r) => r.rowId === rowId);
    const values: Record<string, unknown> = {};
    if (row) {
      for (const col of columns) {
        const v = row.values[col.columnId];
        if (v !== null && v !== undefined) values[col.name] = cloneVal(v);
      }
    }
    try {
      await dbDeleteRow(dbPath, currentTable.name, rowId);
      pushHistory({
        kind: "deleteRows",
        label: "Delete row",
        tableId: currentTable.tableId,
        rows: [{ rowId, values }],
      });
      await refreshLoadedPages();
    } catch (e) {
      error = String(e);
    }
  }

  // ---- Cell selection / clipboard helpers ----

  const PASTE_SKIP = Symbol("paste-skip");

  function rangeBoxOf(range: CellRange | null = cellRange): CellBox | null {
    if (!range) return null;
    return {
      r0: Math.min(range.anchorR, range.endR),
      r1: Math.max(range.anchorR, range.endR),
      c0: Math.min(range.anchorC, range.endC),
      c1: Math.max(range.anchorC, range.endC),
    };
  }

  function isInBox(box: CellBox, r: number, c: number): boolean {
    return r >= box.r0 && r <= box.r1 && c >= box.c0 && c <= box.c1;
  }

  function clearCellSelection() {
    cellRange = null;
  }

  function clampCellRange() {
    const box = rangeBoxOf();
    if (box) {
      if (
        rows.length === 0 ||
        columns.length === 0 ||
        box.r0 < 0 ||
        box.c0 < 0 ||
        box.r1 >= rows.length ||
        box.c1 >= columns.length
      ) {
        clearCellSelection();
      }
    }
    if (
      activeCell &&
      (activeCell.row >= rows.length || activeCell.col >= columns.length)
    ) {
      activeCell = null;
    }
  }

  function setCellRange(anchorR: number, anchorC: number, endR: number, endC: number) {
    cellRange = { anchorR, anchorC, endR, endC };
    cellAnchor = { row: anchorR, col: anchorC };
    activeCell = { row: endR, col: endC };
  }

  function focusTableScroll() {
    scrollEl?.focus({ preventScroll: true });
  }

  function displayAt(r: number, c: number): string {
    const col = columns[c];
    const row = rows[r];
    if (!col || !row) return "";
    return cellText(col, row.values[col.columnId]);
  }

  function rangeTsv(box: CellBox): string {
    const lines: string[] = [];
    for (let r = box.r0; r <= box.r1; r++) {
      const cells: string[] = [];
      for (let c = box.c0; c <= box.c1; c++) cells.push(displayAt(r, c));
      lines.push(cells.join("\t"));
    }
    return lines.join("\n");
  }

  function coerceCellValue(col: DbColumn, raw: string): unknown {
    const text = raw.trim();
    if (col.kind === "ref") {
      if (text === "") return null;
      const target = refTargets[refKey(col)];
      const opt = target?.options.find(
        (o) => o.label === text || o.rowId === text || String(o.key ?? "") === text
      );
      return opt ? dbRefValue(opt.rowId, opt.key) : PASTE_SKIP;
    }
    if (col.kind === "bool" || col.kind === "checkbox") {
      if (/^(true|1|yes)$/i.test(text)) return true;
      if (/^(false|0|no)$/i.test(text)) return false;
      return text === "" ? null : PASTE_SKIP;
    }
    if (col.kind === "int") {
      const n = Number(text);
      return text === "" ? null : Number.isFinite(n) ? Math.trunc(n) : raw;
    }
    if (col.kind === "real") {
      const n = Number(text);
      return text === "" ? null : Number.isFinite(n) ? n : raw;
    }
    if (col.kind === "date" || col.kind === "datetime" || col.kind === "time") {
      if (text === "") return null;
      return col.kind === "datetime" ? text.replace(" ", "T") : text;
    }
    return text === "" ? null : raw;
  }

  async function applyCellUpdates(
    updates: Array<{ rowId: string; col: DbColumn; value: unknown }>,
    label = "Edit cells"
  ) {
    if (!currentTable || updates.length === 0) return;
    const changes: CellChange[] = updates.map((u) => ({
      rowId: u.rowId,
      columnId: u.col.columnId,
      before: cloneVal(storedAt(u.rowId, u.col.columnId)),
      after: cloneVal(u.value),
    }));
    const byRow = new Map<string, Record<string, unknown>>();
    for (const u of updates) {
      const vals = byRow.get(u.rowId) ?? {};
      vals[u.col.name] = u.value;
      byRow.set(u.rowId, vals);
    }
    try {
      for (const [rowId, vals] of byRow) {
        await dbUpdateCells(dbPath, currentTable.name, rowId, vals);
      }
      recordCellChanges(label, changes);
      await refreshLoadedPages();
      reloadRefTargets();
    } catch (e) {
      error = String(e);
    }
  }

  async function clearBox(box: CellBox) {
    const updates: Array<{ rowId: string; col: DbColumn; value: unknown }> = [];
    for (let r = box.r0; r <= box.r1; r++) {
      const row = rows[r];
      if (!row) continue;
      for (let c = box.c0; c <= box.c1; c++) {
        const col = columns[c];
        if (col) updates.push({ rowId: row.rowId, col, value: null });
      }
    }
    await applyCellUpdates(updates, "Clear cells");
  }

  async function pasteGridAt(r: number, c: number, grid: string[][]) {
    if (!currentTable || grid.length === 0) return;
    const box = rangeBoxOf();
    // A single value pasted into a multi-cell range fills the whole range.
    if (
      box &&
      grid.length === 1 &&
      (grid[0]?.length ?? 0) === 1 &&
      (box.r1 > box.r0 || box.c1 > box.c0)
    ) {
      const updates: Array<{ rowId: string; col: DbColumn; value: unknown }> = [];
      for (let rr = box.r0; rr <= box.r1; rr++) {
        const row = rows[rr];
        if (!row) continue;
        for (let cc = box.c0; cc <= box.c1; cc++) {
          const col = columns[cc];
          if (!col) continue;
          const v = coerceCellValue(col, grid[0][0]);
          if (v !== PASTE_SKIP) updates.push({ rowId: row.rowId, col, value: v });
        }
      }
      await applyCellUpdates(updates, "Paste");
      return;
    }
    const updates: Array<{ rowId: string; col: DbColumn; value: unknown }> = [];
    let maxR = r;
    let maxC = c;
    for (let dr = 0; dr < grid.length; dr++) {
      const rr = r + dr;
      if (rr >= rows.length) break;
      const row = rows[rr];
      if (!row) continue;
      const line = grid[dr];
      for (let dc = 0; dc < line.length; dc++) {
        const cc = c + dc;
        if (cc >= columns.length) break;
        const col = columns[cc];
        if (!col) continue;
        const v = coerceCellValue(col, line[dc]);
        if (v === PASTE_SKIP) continue;
        updates.push({ rowId: row.rowId, col, value: v });
        maxR = rr;
        maxC = cc;
      }
    }
    await applyCellUpdates(updates, "Paste");
    if (maxR > r || maxC > c) setCellRange(r, c, maxR, maxC);
  }

  async function pasteTextAt(r: number, c: number, text: string) {
    const grid = parseDbClipboardGrid(text);
    const isGrid = grid.length > 1 || (grid[0]?.length ?? 0) > 1;
    if (isGrid) {
      await pasteGridAt(r, c, grid);
      return;
    }
    const box = rangeBoxOf();
    if (box && (box.r1 > box.r0 || box.c1 > box.c0)) {
      await pasteGridAt(box.r0, box.c0, grid);
      return;
    }
    const col = columns[c];
    const row = rows[r];
    if (!col || !row) return;
    const v = coerceCellValue(col, text);
    if (v === PASTE_SKIP) {
      error =
        col.kind === "ref"
          ? "No matching reference row for the pasted value."
          : "That value does not fit this column.";
      return;
    }
    await applyCellUpdates([{ rowId: row.rowId, col, value: v }], "Paste");
  }

  function cellElement(r: number, c: number): HTMLElement | null {
    return (
      scrollEl?.querySelector<HTMLElement>(`td[data-rn-row="${r}"][data-rn-col="${c}"]`) ??
      null
    );
  }

  function displaySelectionInCell(r: number, c: number) {
    const sel = window.getSelection();
    if (!sel || sel.isCollapsed || sel.rangeCount === 0) return null;
    const range = sel.getRangeAt(0);
    const td = cellElement(r, c);
    if (!td || !td.contains(range.startContainer) || !td.contains(range.endContainer)) {
      return null;
    }
    const preStart = range.cloneRange();
    preStart.selectNodeContents(td);
    preStart.setEnd(range.startContainer, range.startOffset);
    const start = preStart.toString().length;
    const preEnd = range.cloneRange();
    preEnd.selectNodeContents(td);
    preEnd.setEnd(range.endContainer, range.endOffset);
    const end = preEnd.toString().length;
    return { text: sel.toString(), start, end };
  }

  function inputSelectionInCell(r: number, c: number) {
    const field = cellElement(r, c)?.querySelector<HTMLInputElement | HTMLTextAreaElement>(
      "input, textarea"
    );
    if (!field || field.selectionStart === null || field.selectionEnd === null) return null;
    const start = field.selectionStart;
    const end = field.selectionEnd;
    if (start === end) return null;
    return { text: field.value.slice(start, end), start, end, value: field.value };
  }

  function selectCellText(r: number, c: number): boolean {
    const td = cellElement(r, c);
    if (!td) return false;
    const range = document.createRange();
    range.selectNodeContents(td);
    const sel = window.getSelection();
    sel?.removeAllRanges();
    sel?.addRange(range);
    return true;
  }

  function cellAtPoint(x: number, y: number): { row: number; col: number } | null {
    const el = document.elementFromPoint(x, y);
    const td = el?.closest("td.rn-db-cell");
    if (!td || !scrollEl?.contains(td)) return null;
    const r = Number(td.getAttribute("data-rn-row"));
    const c = Number(td.getAttribute("data-rn-col"));
    return Number.isFinite(r) && Number.isFinite(c) ? { row: r, col: c } : null;
  }

  function handleCellPointerDown(e: PointerEvent, r: number, c: number) {
    const target = e.target instanceof Element ? e.target : null;
    if (!target || target.closest(".rn-db-resize")) return;
    const inThisEditor =
      !!target.closest(".rn-db-cell-editor") &&
      editing?.rowId === rows[r]?.rowId &&
      editing?.columnId === columns[c]?.columnId;
    const hitInteractive = target.closest(
      "button, input, textarea, select, [contenteditable='true']"
    );
    if (!inThisEditor && hitInteractive && wrapEl?.contains(hitInteractive)) {
      return;
    }
    if (e.pointerType === "mouse" && e.button !== 0) return;
    if (e.pointerType === "pen" && e.button !== 0) return;
    activeCell = { row: r, col: c };
    if (e.shiftKey) {
      e.preventDefault();
      suppressCellClickUntil = Date.now() + 500;
      if (editing) void commitEdit();
      setCellRange(cellAnchor.row, cellAnchor.col, r, c);
      focusTableScroll();
      return;
    }
    cellAnchor = { row: r, col: c };
    const startX = e.clientX;
    const startY = e.clientY;
    const isTouch = e.pointerType === "touch";
    let lastX = startX;
    let lastY = startY;
    let multi = false;
    let touchArmed = !isTouch;
    let touchCancelled = false;
    let longTimer: ReturnType<typeof setTimeout> | null = null;

    const cleanup = () => {
      if (longTimer) {
        clearTimeout(longTimer);
        longTimer = null;
      }
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      window.removeEventListener("pointercancel", onCancel);
      window.removeEventListener("touchmove", onTouchMove);
      window.removeEventListener("touchend", onUp);
      window.removeEventListener("touchcancel", onCancel);
      selectingCells = false;
      cellDragCleanup = null;
    };

    function updateAt(x: number, y: number, ev?: Event) {
      if (cellCtxMenu) return;
      const hover = cellAtPoint(x, y);
      if (!hover) return;
      if (!multi) {
        if (hover.row === r && hover.col === c) return;
        multi = true;
        if (ev?.cancelable) ev.preventDefault();
        selectingCells = true;
        if (editing) void commitEdit();
        window.getSelection()?.removeAllRanges();
      } else if (ev?.cancelable) {
        ev.preventDefault();
      }
      setCellRange(r, c, hover.row, hover.col);
    }

    function onMove(ev: PointerEvent) {
      lastX = ev.clientX;
      lastY = ev.clientY;
      if (isTouch) {
        if (!touchArmed) {
          if (Math.hypot(ev.clientX - startX, ev.clientY - startY) > 8) {
            touchCancelled = true;
            cleanup();
          }
          return;
        }
        return;
      }
      updateAt(ev.clientX, ev.clientY, ev);
    }

    function onTouchMove(ev: TouchEvent) {
      if (!touchArmed || touchCancelled || ev.touches.length !== 1) return;
      const t = ev.touches[0];
      lastX = t.clientX;
      lastY = t.clientY;
      updateAt(t.clientX, t.clientY, ev);
    }

    function onUp() {
      const wasMulti = multi;
      const wasTouchScroll = isTouch && touchCancelled;
      cleanup();
      if (wasMulti) {
        suppressCellClickUntil = Date.now() + 500;
        window.getSelection()?.removeAllRanges();
        focusTableScroll();
      } else if (wasTouchScroll) {
        suppressCellClickUntil = Date.now() + 500;
      } else if (
        Math.hypot(lastX - startX, lastY - startY) > 6 ||
        displaySelectionInCell(r, c)
      ) {
        suppressCellClickUntil = Date.now() + 500;
      }
    }

    function onCancel() {
      const wasMulti = multi;
      cleanup();
      if (wasMulti || Math.hypot(lastX - startX, lastY - startY) > 6) {
        suppressCellClickUntil = Date.now() + 500;
      }
    }

    cellDragCleanup = cleanup;
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    window.addEventListener("pointercancel", onCancel);
    if (isTouch) {
      longTimer = setTimeout(() => {
        longTimer = null;
        if (touchCancelled) return;
        touchArmed = true;
        window.addEventListener("touchmove", onTouchMove, { passive: false });
        window.addEventListener("touchend", onUp);
        window.addEventListener("touchcancel", onCancel);
      }, 450);
    }
  }

  function openCellMenu(e: MouseEvent, r: number, c: number) {
    e.preventDefault();
    e.stopPropagation();
    if (!rows[r] || !columns[c]) return;
    closeManageMenu();
    datePopup = null;
    activeCell = { row: r, col: c };
    const box = rangeBoxOf();
    const keepRange = box && isInBox(box, r, c) ? box : null;
    if (!keepRange) {
      cellRange = null;
      cellAnchor = { row: r, col: c };
    }
    const isEditingThis =
      editing?.rowId === rows[r].rowId && editing?.columnId === columns[c].columnId;
    const inputSel = isEditingThis ? inputSelectionInCell(r, c) : null;
    const dispSel = !isEditingThis ? displaySelectionInCell(r, c) : null;
    const sel = inputSel ?? dispSel;
    cellCtxMenu = {
      x: e.clientX,
      y: e.clientY,
      row: r,
      col: c,
      range: keepRange,
      selText: sel?.text ?? "",
      selStart: sel?.start ?? 0,
      selEnd: sel?.end ?? 0,
      selSource: inputSel ? "input" : dispSel ? "display" : null,
      selValue: inputSel ? inputSel.value : displayAt(r, c),
    };
  }

  function closeCellMenu() {
    cellCtxMenu = null;
  }

  async function cellCut() {
    const m = cellCtxMenu;
    closeCellMenu();
    if (!m) return;
    if (m.range) {
      const tsv = rangeTsv(m.range);
      if (tsv) await writeClipboardText(tsv);
      await clearBox(m.range);
      return;
    }
    if (!m.selText) return;
    await writeClipboardText(m.selText);
    const col = columns[m.col];
    const row = rows[m.row];
    if (!col || !row) return;
    const next = m.selValue.slice(0, m.selStart) + m.selValue.slice(m.selEnd);
    if (m.selSource === "input") {
      await commitEdit(next);
      return;
    }
    const v = coerceCellValue(col, next);
    if (v !== PASTE_SKIP) await applyCellUpdates([{ rowId: row.rowId, col, value: v }], "Cut");
  }

  async function cellCopy() {
    const m = cellCtxMenu;
    closeCellMenu();
    if (!m) return;
    if (m.range) {
      const tsv = rangeTsv(m.range);
      if (tsv) await writeClipboardText(tsv);
      return;
    }
    const text = m.selText || displayAt(m.row, m.col);
    if (text) await writeClipboardText(text);
  }

  async function cellPaste() {
    const p = cellCtxMenu;
    closeCellMenu();
    if (!p) return;
    const text = await readClipboardText();
    if (!text) return;
    if (p.range) {
      await pasteTextAt(p.range.r0, p.range.c0, text);
      return;
    }
    const col = columns[p.col];
    const row = rows[p.row];
    if (!col || !row) return;
    const grid = parseDbClipboardGrid(text);
    const isGrid = grid.length > 1 || (grid[0]?.length ?? 0) > 1;
    if (isGrid) {
      if (editing) editing = null;
      await pasteGridAt(p.row, p.col, grid);
      return;
    }
    if (p.selSource === "input" && editing) {
      const before = p.selValue.slice(0, p.selStart);
      const after = p.selValue.slice(p.selEnd);
      editing = { ...editing, text: before + text + after };
      const caret = before.length + text.length;
      void tick().then(() => {
        const f = cellElement(p.row, p.col)?.querySelector<
          HTMLInputElement | HTMLTextAreaElement
        >("input, textarea");
        f?.focus();
        f?.setSelectionRange(caret, caret);
      });
      return;
    }
    if (editing) editing = null;
    await pasteTextAt(p.row, p.col, text);
  }

  async function cellClear() {
    const m = cellCtxMenu;
    closeCellMenu();
    if (!m) return;
    if (m.range) {
      await clearBox(m.range);
      return;
    }
    const col = columns[m.col];
    const row = rows[m.row];
    if (!col || !row) return;
    if (editing) editing = null;
    await applyCellUpdates([{ rowId: row.rowId, col, value: null }], "Clear cell");
  }

  function cellSelectAll() {
    closeCellMenu();
    if (rows.length > 0 && columns.length > 0) {
      setCellRange(0, 0, rows.length - 1, columns.length - 1);
      focusTableScroll();
    }
  }

  async function duplicateRowAt(r: number) {
    closeCellMenu();
    const row = rows[r];
    if (!row || !currentTable) return;
    const values: Record<string, unknown> = {};
    for (const col of columns) {
      const v = row.values[col.columnId];
      if (v !== null && v !== undefined) values[col.name] = v;
    }
    try {
      const id = await dbInsertRow(dbPath, currentTable.name, values);
      pushHistory({
        kind: "insertRows",
        label: "Duplicate row",
        tableId: currentTable.tableId,
        rows: [{ rowId: id, values: cloneVal(values) as Record<string, unknown> }],
      });
      await refreshLoadedPages();
    } catch (e) {
      error = String(e);
    }
  }

  async function duplicateColumnAt(c: number) {
    closeCellMenu();
    const col = columns[c];
    const table = currentTable;
    if (!col || !table) return;
    let name = `${col.name} copy`;
    let n = 2;
    while (columnNameTaken(table.tableId, name, "__new__")) {
      name = `${col.name} copy ${n++}`;
    }
    let tName: string | null = null;
    let cName: string | null = null;
    if (col.kind === "ref" && col.targetTableId && col.targetColumnId) {
      const tt = schema?.tables.find((t) => t.tableId === col.targetTableId);
      tName = tt?.name ?? null;
      cName = tt?.columns.find((x) => x.columnId === col.targetColumnId)?.name ?? null;
      if (!tName || !cName) {
        error = "Could not resolve the reference target for the copied column.";
        return;
      }
    }
    try {
      await dbAddColumn(dbPath, table.name, name, col.kind, tName, cName);
      let after: string | null = null;
      for (;;) {
        const page = await dbListRows(dbPath, table.name, 1000, after);
        for (const row of page.rows) {
          const v = row.values[col.columnId];
          if (v !== null && v !== undefined) {
            await dbUpdateCells(dbPath, table.name, row.rowId, { [name]: v });
          }
        }
        after = page.nextCursor;
        if (!after) break;
      }
      await loadSchema(false);
      reloadRefTargets();
    } catch (e) {
      error = String(e);
    }
  }

  function deleteColumnAt(c: number) {
    closeCellMenu();
    const col = columns[c];
    if (!col || !currentTable) return;
    deleteTarget = {
      kind: "column",
      tableId: currentTable.tableId,
      tableName: currentTable.name,
      columnId: col.columnId,
      columnName: col.name,
    };
    deleteOpen = true;
  }

  $effect(() => {
    if (!cellCtxMenu) return;
    const onPointerDown = (e: PointerEvent) => {
      const target = e.target as Node | null;
      if (target && cellCtxMenuEl?.contains(target)) return;
      if (target instanceof Element && target.closest(".rn-ctx-backdrop")) return;
      closeCellMenu();
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") closeCellMenu();
    };
    window.addEventListener("pointerdown", onPointerDown, true);
    window.addEventListener("keydown", onKey, true);
    return () => {
      window.removeEventListener("pointerdown", onPointerDown, true);
      window.removeEventListener("keydown", onKey, true);
    };
  });

  $effect(() => {
    if (!cellRange && !activeCell) return;
    const inScroll = (e: Event) => {
      const t = e.target;
      return t === document.body || (t instanceof Node && !!scrollEl?.contains(t));
    };
    const editorField = (e: Event) => {
      const t = e.target;
      return t instanceof Element
        ? t.closest<HTMLInputElement | HTMLTextAreaElement>(
            ".rn-db-cell-editor input, .rn-db-cell-editor textarea"
          )
        : null;
    };
    const selectAllCells = () => {
      if (rows.length > 0 && columns.length > 0) {
        setCellRange(0, 0, rows.length - 1, columns.length - 1);
        focusTableScroll();
      }
    };
    const onCopy = (e: ClipboardEvent) => {
      const box = rangeBoxOf();
      if (!box || editorField(e) || !inScroll(e)) return;
      const tsv = rangeTsv(box);
      if (!tsv) return;
      e.preventDefault();
      e.clipboardData?.setData("text/plain", tsv);
    };
    const onCut = (e: ClipboardEvent) => {
      const box = rangeBoxOf();
      if (!box || editorField(e) || !inScroll(e)) return;
      const tsv = rangeTsv(box);
      if (!tsv) return;
      e.preventDefault();
      e.clipboardData?.setData("text/plain", tsv);
      void clearBox(box);
    };
    const onPaste = (e: ClipboardEvent) => {
      const box = rangeBoxOf();
      if (editorField(e) && !box) return;
      if (!inScroll(e)) return;
      const r = box ? box.r0 : activeCell?.row;
      const c = box ? box.c0 : activeCell?.col;
      if (r === undefined || c === undefined) return;
      const text = e.clipboardData?.getData("text/plain") ?? "";
      e.preventDefault();
      if (editorField(e)) editing = null;
      if (!text) {
        void readClipboardText().then((t) => {
          if (t) void pasteTextAt(r, c, t);
        });
        return;
      }
      void pasteTextAt(r, c, text);
    };
    const onKey = (e: KeyboardEvent) => {
      if (cellCtxMenu || manageMenu || datePopup) return;
      const mod = e.ctrlKey || e.metaKey;
      const field = editorField(e);
      if (mod && !e.altKey && e.key.toLowerCase() === "a") {
        if (field) {
          const s = field.selectionStart ?? 0;
          const en = field.selectionEnd ?? 0;
          if (s === 0 && en === field.value.length) {
            e.preventDefault();
            void commitEdit();
            selectAllCells();
          }
          return;
        }
        if (!inScroll(e)) return;
        if (rangeBoxOf()) {
          e.preventDefault();
          selectAllCells();
          return;
        }
        const act = activeCell;
        if (!act) return;
        e.preventDefault();
        const td = cellElement(act.row, act.col);
        const full = td?.textContent ?? displayAt(act.row, act.col);
        const sel = window.getSelection();
        const range = sel && sel.rangeCount > 0 ? sel.getRangeAt(0) : null;
        const already =
          !!range &&
          !sel?.isCollapsed &&
          !!td?.contains(range.startContainer) &&
          sel?.toString() === full;
        if (already) selectAllCells();
        else selectCellText(act.row, act.col);
        return;
      }
      if (mod) return;
      const range = cellRange;
      const box = rangeBoxOf(range);
      if (!range || !box || field || !inScroll(e)) return;
      const key = e.key;
      if (key === "Delete" || key === "Backspace") {
        e.preventDefault();
        void clearBox(box);
        return;
      }
      if (key === "Escape") {
        e.preventDefault();
        clearCellSelection();
        return;
      }
      if (key === "Tab") {
        e.preventDefault();
        const cols = Math.max(1, columns.length);
        const total = Math.max(1, rows.length * cols);
        let idx = range.anchorR * cols + range.anchorC + (e.shiftKey ? -1 : 1);
        idx = Math.max(0, Math.min(total - 1, idx));
        const nr = Math.floor(idx / cols);
        const nc = idx % cols;
        setCellRange(nr, nc, nr, nc);
        focusTableScroll();
        return;
      }
      if (key.startsWith("Arrow")) {
        e.preventDefault();
        const dr = key === "ArrowUp" ? -1 : key === "ArrowDown" ? 1 : 0;
        const dc = key === "ArrowLeft" ? -1 : key === "ArrowRight" ? 1 : 0;
        if (e.shiftKey) {
          const endR = Math.max(0, Math.min(rows.length - 1, range.endR + dr));
          const endC = Math.max(0, Math.min(columns.length - 1, range.endC + dc));
          cellRange = { ...range, endR, endC };
          activeCell = { row: endR, col: endC };
        } else {
          const cols = Math.max(1, columns.length);
          const total = Math.max(1, rows.length * cols);
          let idx = range.anchorR * cols + range.anchorC + dr * cols + dc;
          idx = Math.max(0, Math.min(total - 1, idx));
          const nr = Math.floor(idx / cols);
          const nc = idx % cols;
          setCellRange(nr, nc, nr, nc);
        }
        focusTableScroll();
        return;
      }
      if (key === "Enter" || key === "F2") {
        e.preventDefault();
        const ar = range.anchorR;
        const ac = range.anchorC;
        const row = rows[ar];
        const col = columns[ac];
        if (!row || !col) return;
        clearCellSelection();
        startEdit(row.rowId, col, row.values[col.columnId]);
        if (col.kind === "text" || col.kind === "int" || col.kind === "real") {
          void tick().then(() => {
            const f = cellElement(ar, ac)?.querySelector<
              HTMLInputElement | HTMLTextAreaElement
            >("input, textarea");
            f?.focus();
            f?.select();
          });
        }
        return;
      }
      if (key.length === 1 && !e.altKey) {
        const ar = range.anchorR;
        const ac = range.anchorC;
        const row = rows[ar];
        const col = columns[ac];
        if (!row || !col) return;
        if (col.kind !== "text" && col.kind !== "int" && col.kind !== "real") return;
        e.preventDefault();
        clearCellSelection();
        startEdit(row.rowId, col, row.values[col.columnId]);
        if (editing) editing = { ...editing, text: key };
        void tick().then(() => {
          const f = cellElement(ar, ac)?.querySelector<
            HTMLInputElement | HTMLTextAreaElement
          >("input, textarea");
          f?.focus();
          f?.setSelectionRange(f.value.length, f.value.length);
        });
      }
    };
    window.addEventListener("copy", onCopy, true);
    window.addEventListener("cut", onCut, true);
    window.addEventListener("paste", onPaste, true);
    window.addEventListener("keydown", onKey, true);
    return () => {
      window.removeEventListener("copy", onCopy, true);
      window.removeEventListener("cut", onCut, true);
      window.removeEventListener("paste", onPaste, true);
      window.removeEventListener("keydown", onKey, true);
    };
  });


  function openAddColDialog() {
    newColName = "";
    newColKind = "text";
    const targetDefault =
      schema?.tables.find((t) => t.tableId !== currentTable?.tableId) ??
      schema?.tables.find((t) => t.tableId === currentTable?.tableId) ??
      schema?.tables[0];
    newRefTableId = targetDefault?.tableId ?? "";
    newRefColumnId = targetDefault?.columns[0]?.columnId ?? "";
    showAddCol = true;
  }

  async function addColumn() {
    const name = newColName.trim();
    if (!name || !currentTable) return;
    let tName: string | null = null;
    let cName: string | null = null;
    if (newColKind === "ref") {
      const tt = schema?.tables.find((t) => t.tableId === newRefTableId);
      const tc = tt?.columns.find((c) => c.columnId === newRefColumnId);
      if (!tt || !tc) {
        error = "Choose a target table and column for the reference.";
        return;
      }
      tName = tt.name;
      cName = tc.name;
    }
    try {
      await dbAddColumn(dbPath, currentTable.name, name, newColKind, tName, cName);
      newColName = "";
      showAddCol = false;
      await loadSchema(false);
    } catch (e) {
      error = String(e);
    }
  }

  async function addTable() {
    const name = newTableName.trim();
    const col = newTableCol.trim() || "title";
    if (!name) return;
    try {
      const tableId = await dbAddTable(dbPath, name, [{ name: col, kind: "text" }]);
      newTableName = "";
      schema = await dbOpenSchema(dbPath);
      selectedTable = tableId;
      pageBounds = [{ start: null, count: 0 }];
      await refreshLoadedPages();
    } catch (e) {
      error = String(e);
    }
  }

  // ---- Calendar popover (desktop) / bottom sheet (mobile) for date cells ----

  function todayIsoDate(): string {
    const now = new Date();
    const y = now.getFullYear();
    const m = String(now.getMonth() + 1).padStart(2, "0");
    const d = String(now.getDate()).padStart(2, "0");
    return `${y}-${m}-${d}`;
  }

  function focusDatePopup() {
    void tick().then(() => {
      if (!datePopupEl) return;
      const day = datePopupEl.querySelector<HTMLElement>(
        '[data-slot="calendar-day"][data-selected], [data-slot="calendar-day"][data-today], [data-slot="calendar-day"]'
      );
      day?.focus();
    });
  }

  function openDatePopup(
    rowId: string,
    col: DbColumn,
    current: unknown,
    event?: MouseEvent
  ) {
    if (!currentTable || (col.kind !== "date" && col.kind !== "datetime")) return;
    const td = event?.currentTarget as HTMLElement | null;
    const rect = td?.getBoundingClientRect();
    const raw = (typeof current === "string" ? current : formatDbValue(current))
      .trim()
      .replace(" ", "T");
    const match = /^(\d{4}-\d{2}-\d{2})(?:T(\d{2}:\d{2}))?/.exec(raw);
    const date = match?.[1] ?? "";
    const time = match?.[2] ?? "00:00";
    calMonth = (date || todayIsoDate()).slice(0, 7);
    editing = null;
    closeManageMenu();
    datePopup = {
      rowId,
      tableId: currentTable.tableId,
      columnId: col.columnId,
      columnName: col.name,
      kind: col.kind,
      date,
      time,
      x: rect ? rect.left : (event?.clientX ?? 8),
      y: rect ? rect.bottom + 6 : (event?.clientY ?? 8),
    };
    focusDatePopup();
  }

  function setCalMonthPart(part: "month" | "year", v: unknown) {
    if (typeof v !== "string") return;
    const cur = calMonth || todayIsoDate().slice(0, 7);
    const [y, m] = cur.split("-");
    const month =
      part === "month"
        ? String(Math.max(1, Math.min(12, parseInt(v, 10) || 1))).padStart(2, "0")
        : m;
    const year = part === "year" ? v : y;
    calMonth = `${year}-${month}`;
  }

  async function saveDatePopup(popup: DatePopup, value: string | null) {
    const table = schema?.tables.find((t) => t.tableId === popup.tableId);
    const col = table?.columns.find((c) => c.columnId === popup.columnId);
    datePopup = null;
    if (!table || !col) return;
    await applyUpdate(popup.rowId, col, value, table.name);
  }

  function pickDate(popup: DatePopup, value: unknown) {
    if (typeof value !== "string" || !value) return;
    if (popup.kind === "date") {
      void saveDatePopup(popup, value);
      return;
    }
    if (datePopup) datePopup = { ...datePopup, date: value };
  }

  function setDateToday(popup: DatePopup) {
    const today = todayIsoDate();
    if (popup.kind === "date") {
      void saveDatePopup(popup, today);
      return;
    }
    void saveDatePopup(popup, `${today}T${popup.time || "00:00"}`);
  }

  function applyDatetimePopup(popup: DatePopup) {
    if (!popup.date) return;
    void saveDatePopup(popup, `${popup.date}T${popup.time || "00:00"}`);
  }

  $effect(() => {
    if (!datePopup) return;
    const onPointerDown = (e: PointerEvent) => {
      const target = e.target as Node | null;
      if (target && datePopupEl?.contains(target)) return;
      if (
        target instanceof Element &&
        (target.closest(".rn-ctx-backdrop") || target.closest('[data-slot="select-content"]'))
      ) {
        return;
      }
      datePopup = null;
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      // Let an open month/year Select consume Escape to close its own popup.
      if (document.querySelector('[data-slot="select-content"]')) return;
      datePopup = null;
    };
    window.addEventListener("pointerdown", onPointerDown, true);
    window.addEventListener("keydown", onKey, true);
    return () => {
      window.removeEventListener("pointerdown", onPointerDown, true);
      window.removeEventListener("keydown", onKey, true);
    };
  });

  // ---- Table / column management (context menu on desktop, bottom sheet on mobile) ----

  function menuCoords(event: MouseEvent): { x: number; y: number } {
    if (event.type === "contextmenu") {
      return { x: event.clientX, y: event.clientY };
    }
    const rect = (event.currentTarget as HTMLElement | null)?.getBoundingClientRect();
    if (rect) return { x: rect.left + 10, y: rect.bottom + 4 };
    return { x: event.clientX, y: event.clientY };
  }

  function openTableMenu(event: MouseEvent, table: { tableId: string; name: string }) {
    event.preventDefault();
    event.stopPropagation();
    const { x, y } = menuCoords(event);
    manageMenu = {
      kind: "table",
      tableId: table.tableId,
      tableName: table.name,
      x,
      y,
    };
  }

  function openColumnMenu(event: MouseEvent, col: DbColumn) {
    if (!currentTable) return;
    event.preventDefault();
    event.stopPropagation();
    const { x, y } = menuCoords(event);
    manageMenu = {
      kind: "column",
      tableId: currentTable.tableId,
      tableName: currentTable.name,
      columnId: col.columnId,
      columnName: col.name,
      columnKind: col.kind,
      x,
      y,
    };
  }

  function closeManageMenu() {
    manageMenu = null;
  }

  function cancelTabLongPress() {
    if (tabLongPressTimer) {
      clearTimeout(tabLongPressTimer);
      tabLongPressTimer = null;
    }
  }

  onDestroy(() => {
    cancelTabLongPress();
    cellDragCleanup?.();
  });

  function startTabLongPress(
    event: PointerEvent,
    table: { tableId: string; name: string }
  ) {
    if (event.pointerType !== "touch" && !isMobile) return;
    cancelTabLongPress();
    const x = event.clientX;
    const y = event.clientY;
    tabLongPressTimer = setTimeout(() => {
      tabLongPressTimer = null;
      tabLongPressBlockUntil = Date.now() + 800;
      manageMenu = {
        kind: "table",
        tableId: table.tableId,
        tableName: table.name,
        x,
        y,
      };
    }, 480);
  }

  function handleTabClick(
    event: MouseEvent,
    table: { tableId: string; name: string }
  ) {
    if (Date.now() < tabLongPressBlockUntil) {
      event.preventDefault();
      return;
    }
    if (currentTable?.tableId === table.tableId) {
      openTableMenu(event, table);
      return;
    }
    void selectTable(table.tableId);
  }

  function openRenameFromMenu(menu: ManageMenu) {
    closeManageMenu();
    renameError = "";
    renameBusy = false;
    if (menu.kind === "table") {
      renameTarget = {
        kind: "table",
        tableId: menu.tableId,
        currentName: menu.tableName,
      };
      renameValue = menu.tableName;
    } else {
      renameTarget = {
        kind: "column",
        tableId: menu.tableId,
        tableName: menu.tableName,
        columnId: menu.columnId,
        currentName: menu.columnName,
      };
      renameValue = menu.columnName;
    }
    renameOpen = true;
    void tick().then(() => {
      const input = document.querySelector<HTMLInputElement>(
        ".rn-db-rename-dialog input"
      );
      input?.focus();
      input?.select();
    });
  }

  async function toggleColumnIndexed(menu: Extract<ManageMenu, { kind: "column" }>) {
    closeManageMenu();
    const table = schema?.tables.find((t) => t.tableId === menu.tableId);
    const col = table?.columns.find((c) => c.columnId === menu.columnId);
    if (!table || !col) return;
    try {
      await dbSetColumnIndexed(dbPath, table.name, col.columnId, !(col.indexed ?? false));
      await loadSchema(false);
    } catch (e) {
      error = String(e);
    }
  }

  function openDeleteFromMenu(menu: ManageMenu) {
    closeManageMenu();
    if (menu.kind === "table") {
      deleteTarget = {
        kind: "table",
        tableId: menu.tableId,
        tableName: menu.tableName,
      };
    } else {
      deleteTarget = {
        kind: "column",
        tableId: menu.tableId,
        tableName: menu.tableName,
        columnId: menu.columnId,
        columnName: menu.columnName,
      };
    }
    deleteOpen = true;
  }

  function tableNameTaken(name: string, exceptTableId: string): boolean {
    const lower = name.toLowerCase();
    return (schema?.tables ?? []).some(
      (t) => t.tableId !== exceptTableId && t.name.trim().toLowerCase() === lower
    );
  }

  function columnNameTaken(
    tableId: string,
    name: string,
    exceptColumnId: string
  ): boolean {
    const lower = name.toLowerCase();
    const table = schema?.tables.find((t) => t.tableId === tableId);
    return (table?.columns ?? []).some(
      (c) => c.columnId !== exceptColumnId && c.name.trim().toLowerCase() === lower
    );
  }

  async function confirmRename() {
    const target = renameTarget;
    if (!target || renameBusy) return;
    const name = renameValue.trim();
    if (!name) {
      renameError = "Enter a name.";
      return;
    }
    if (name === target.currentName) {
      renameOpen = false;
      return;
    }
    if (target.kind === "table" && tableNameTaken(name, target.tableId)) {
      renameError = "A table with this name already exists.";
      return;
    }
    if (
      target.kind === "column" &&
      columnNameTaken(target.tableId, name, target.columnId)
    ) {
      renameError = "A column with this name already exists.";
      return;
    }
    renameBusy = true;
    renameError = "";
    try {
      if (target.kind === "table") {
        await dbRenameTable(dbPath, target.tableId, name);
      } else {
        await dbRenameColumn(dbPath, target.tableId, target.columnId, name);
      }
      renameOpen = false;
      await loadSchema(false);
      reloadRefTargets();
    } catch (e) {
      renameError = String(e);
    } finally {
      renameBusy = false;
    }
  }

  async function confirmDelete() {
    const target = deleteTarget;
    if (!target) return;
    clearCellSelection();
    try {
      if (target.kind === "table") {
        if (editing && target.tableId === currentTable?.tableId) editing = null;
        await dbDropTable(dbPath, target.tableId);
      } else {
        if (
          editing &&
          target.tableId === currentTable?.tableId &&
          editing.columnId === target.columnId
        ) {
          editing = null;
        }
        if (resizingCol === target.columnId) resizingCol = null;
        if (Object.prototype.hasOwnProperty.call(colWidths, target.columnId)) {
          const next = { ...colWidths };
          delete next[target.columnId];
          colWidths = next;
        }
        await dbDropColumn(dbPath, target.tableId, target.columnId);
      }
      await loadSchema(false);
      reloadRefTargets();
    } catch (e) {
      error = String(e);
    }
  }

  $effect(() => {
    if (!manageMenu) return;
    const onPointerDown = (e: PointerEvent) => {
      const target = e.target as Node | null;
      if (target && manageMenuEl?.contains(target)) return;
      if (target instanceof Element && target.closest(".rn-ctx-backdrop")) return;
      closeManageMenu();
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") closeManageMenu();
    };
    window.addEventListener("pointerdown", onPointerDown, true);
    window.addEventListener("keydown", onKey, true);
    return () => {
      window.removeEventListener("pointerdown", onPointerDown, true);
      window.removeEventListener("keydown", onKey, true);
    };
  });

</script>

<div
  bind:this={wrapEl}
  class="rn-db-wrap"
  onfocusout={() => {
    queueMicrotask(() => {
      const active = document.activeElement;
      if (
        active &&
        active !== document.body &&
        !wrapEl?.contains(active) &&
        !editing &&
        !datePopup &&
        !cellCtxMenu
      ) {
        activeCell = null;
      }
    });
  }}
  class:is-cell-selecting={selectingCells}
  data-rn-database={relPath}
  data-rn-embedded={embedded ? "true" : undefined}
>
  {#if loading && !schema}
    <div class="rn-db-empty">Loading database…</div>
  {:else if needsInit}
    <div class="rn-db-empty">
      <p>This file is not an initialized RiddleNote database.</p>
      {#if error}
        <p class="rn-db-error">{error}</p>
      {/if}
      <Button onclick={() => void initDatabase()}>Initialize database</Button>
    </div>
  {:else if error && !schema}
    <div class="rn-db-empty">
      <p class="rn-db-error">{error}</p>
      <Button onclick={() => void reload()}>Retry</Button>
    </div>
  {:else if !currentTable}
    <div class="rn-db-empty">
      <p>No tables yet.</p>
      <div class="rn-db-addrow">
        <Input bind:value={newTableName} placeholder="Table name" />
        <Input bind:value={newTableCol} placeholder="First column" />
        <Button onclick={() => void addTable()}>Create table</Button>
      </div>
    </div>
  {:else}
    <div class="rn-db-toolbar">
      {#if !embedded || !tableRef}
        <div class="rn-db-tables" role="tablist">
          {#each schema?.tables ?? [] as t (t.tableId)}
            {@const active = t.tableId === currentTable.tableId}
            <button
              type="button"
              class="rn-db-tab"
              data-active={active}
              aria-haspopup="menu"
              title={active ? `Manage table ${t.name}` : `Switch to ${t.name}`}
              onclick={(e) => handleTabClick(e, t)}
              oncontextmenu={(e) => {
                cancelTabLongPress();
                openTableMenu(e, t);
              }}
              onpointerdown={(e) => startTabLongPress(e, t)}
              onpointerup={() => cancelTabLongPress()}
              onpointercancel={() => cancelTabLongPress()}
              onpointerleave={() => cancelTabLongPress()}
            >
              <span class="rn-db-tab-label">{t.name}</span>
              {#if active}<DotsThreeVertical size={14} class="rn-db-tab-dots" />{/if}
            </button>
          {/each}
        </div>
      {:else}
        <button
          type="button"
          class="rn-db-embed-title"
          aria-haspopup="menu"
          title={`Manage table ${currentTable.name}`}
          onclick={(e) => openTableMenu(e, currentTable)}
          oncontextmenu={(e) => openTableMenu(e, currentTable)}
        >
          <span class="rn-db-embed-title-name">{currentTable.name}</span>
          <DotsThreeVertical size={15} />
        </button>
      {/if}
      <div class="rn-db-actions">
        <Button onclick={() => void addRow()}><Plus size={14} /> Row</Button>
        <Button onclick={() => void goPrev()} disabled={pageBounds.length <= 1}>
          <CaretLeft size={14} />
        </Button>
        <Button onclick={() => void goNext()} disabled={!nextCursor || loadingMore}>
          <CaretRight size={14} />
        </Button>
      </div>
    </div>

    {#if error}<div class="rn-db-error rn-db-errbar">{error}</div>{/if}

    <div
      class="rn-db-scroll"
      bind:this={scrollEl}
      tabindex="-1"
      onscroll={(e) => {
        const el = e.currentTarget as HTMLElement;
        if (el.scrollTop + el.clientHeight >= el.scrollHeight - 120) void loadMore();
      }}
    >
      <table class="rn-db-table" style={`width: ${tableWidth}px`}>
        <colgroup>
          {#each columns as col (col.columnId)}
            <col style={`width: ${colWidth(col)}px`} />
          {/each}
          <col style={`width: ${ROWHEAD_WIDTH}px`} />
        </colgroup>
        <thead>
          <tr>
            {#each columns as col (col.columnId)}
              <th class:rn-db-resizing={resizingCol === col.columnId}>
                <button
                  type="button"
                  class="rn-db-colhead-btn"
                  aria-haspopup="menu"
                  title={`Manage column ${col.name}`}
                  onclick={(e) => openColumnMenu(e, col)}
                  oncontextmenu={(e) => openColumnMenu(e, col)}
                >
                  <span class="rn-db-colhead">
                    {#if col.kind === "int" || col.kind === "real"}<Hash size={13} />
                    {:else if col.kind === "bool" || col.kind === "checkbox"}<ToggleLeft size={13} />
                    {:else if col.kind === "ref"}<Link size={13} />
                    {:else if col.kind === "date" || col.kind === "datetime"}<CalendarBlank size={13} />
                    {:else if col.kind === "time"}<Clock size={13} />
                    {:else}<TextT size={13} />{/if}
                    <span class="rn-db-colname">{col.name}</span>
                    <span class="rn-db-kindlabel">{col.kind}</span>
                  </span>
                </button>
                <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
                <span
                  class="rn-db-resize"
                  role="separator"
                  aria-orientation="vertical"
                  aria-label={`Resize ${col.name} column`}
                  title="Drag to resize, double-click to auto-fit"
                  onmousedown={(e) => startColumnResize(e, col)}
                  ondblclick={(e) => {
                    e.preventDefault();
                    e.stopPropagation();
                    resetColWidth(col);
                  }}
                ></span>
              </th>
            {/each}
            <th class="rn-db-rowhead">
              <button
                type="button"
                class="rn-db-addcol-head"
                title="Add property"
                aria-label="Add column"
                onclick={openAddColDialog}
              >
                <Plus size={14} />
              </button>
            </th>
          </tr>
        </thead>
        <tbody>
          {#each rows as row, rowIndex (row.rowId)}
            <tr>
              {#each columns as col, colIndex (col.columnId)}
                {@const isEditing = editing?.rowId === row.rowId && editing?.columnId === col.columnId}
                {@const refState = col.kind === "ref" ? refTargets[refKey(col)] : undefined}
                {@const refInfo = col.kind === "ref" ? refDisplay(col, row.values[col.columnId]) : null}
                {@const cellBox = rangeBoxOf()}
                {@const inRange = cellBox ? isInBox(cellBox, rowIndex, colIndex) : false}
                {@const isActiveCell = activeCell?.row === rowIndex && activeCell?.col === colIndex}
                {@const remoteHere = Object.values(remoteDbCursors).find(
                  (rc) =>
                    rc.tableId === currentTable?.tableId &&
                    rc.rowId === row.rowId &&
                    rc.columnId === col.columnId
                )}
                <td
                  class="rn-db-cell{col.kind === "int" || col.kind === "real" ? " rn-db-num" : ""}{col.kind === "bool" || col.kind === "checkbox" ? " rn-db-bool" : ""}"
                  class:rn-db-cell-selected={inRange}
                  class:rn-db-cell-active={isActiveCell}
                  class:rn-db-cell-remote={!!remoteHere}
                  style={remoteHere ? `--rn-remote-color: ${remoteHere.color};` : undefined}
                  data-rn-row={rowIndex}
                  data-rn-col={colIndex}
                  title={isEditing ? undefined : cellText(col, row.values[col.columnId])}
                  onpointerdown={(e) => handleCellPointerDown(e, rowIndex, colIndex)}
                  oncontextmenu={(e) => openCellMenu(e, rowIndex, colIndex)}
                  onclick={(e) => {
                    if (Date.now() < suppressCellClickUntil || cellCtxMenu) return;
                    const target = e.target instanceof Element ? e.target : null;
                    const hitInteractive = target?.closest(
                      "input, textarea, button, select, [contenteditable='true'], .rn-db-cell-editor, .rn-db-resize"
                    );
                    if (hitInteractive && wrapEl?.contains(hitInteractive)) {
                      return;
                    }
                    if (displaySelectionInCell(rowIndex, colIndex)) return;
                    startEdit(row.rowId, col, row.values[col.columnId], e);
                  }}
                >
                  {#if col.kind === "bool" || col.kind === "checkbox"}
                    <Checkbox
                      class="rn-checkbox-ui"
                      aria-label={col.name}
                      checked={row.values[col.columnId] === true || row.values[col.columnId] === 1}
                      onCheckedChange={(checked) =>
                        void toggleBool(row.rowId, col, checked === true)}
                    />
                  {:else if isEditing && editing}
                    {#if col.kind === "text"}
                      <div
                        class="rn-db-cell-editor"
                        use:focusEditContainer={{ x: editing.clickX, y: editing.clickY }}
                      >
                        <Textarea
                          class="rn-db-cell-edit rn-db-cell-textarea"
                          value={editing.text}
                          rows={estimateRows(editing.text, colWidth(col))}
                          oninput={(e) => {
                            if (editing) editing.text = (e.target as HTMLTextAreaElement).value;
                          }}
                          onkeydown={(e) => {
                            if (e.key === "Escape") {
                              e.preventDefault();
                              editing = null;
                            } else if (e.key === "Enter" && !e.shiftKey) {
                              e.preventDefault();
                              void commitEdit();
                            }
                          }}
                          onblur={() => void commitEdit()}
                        />
                      </div>
                    {:else if col.kind === "time"}
                      <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
                      <div
                        class="rn-db-cell-editor"
                        role="group"
                        onfocusout={(e) => {
                          const box = e.currentTarget as HTMLElement;
                          queueMicrotask(() => {
                            if (box.isConnected && !box.contains(document.activeElement)) {
                              void commitEdit();
                            }
                          });
                        }}
                        onkeydown={(e) => {
                          if (e.key === "Escape") {
                            e.preventDefault();
                            editing = null;
                          } else if (e.key === "Enter") {
                            e.preventDefault();
                            void commitEdit();
                          }
                        }}
                      >
                        <TimeInput
                          class="rn-db-cell-date"
                          value={editing.text || null}
                          onValueChange={(v) => {
                            if (editing) editing.text = v ?? "";
                          }}
                        />
                      </div>
                    {:else if col.kind === "ref"}
                      <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
                      <div
                        class="rn-db-cell-editor"
                        role="group"
                        use:focusRefCombo
                        onkeydown={(e) => {
                          if (e.key === "Escape") {
                            e.preventDefault();
                            editing = null;
                          }
                        }}
                      >
                        <Combobox
                          defaultOpen
                          onValueChange={(value) => {
                            if (typeof value === "string") void commitRefEdit(value);
                          }}
                        >
                          <ComboboxInput
                            class="rn-db-cell-edit"
                            aria-label={`Select reference for ${col.name}`}
                            placeholder="Search…"
                          />
                          <ComboboxContent>
                            <ComboboxEmpty>No matches</ComboboxEmpty>
                            <ComboboxList>
                              <ComboboxItem value="__none__">(none)</ComboboxItem>
                              {#each refState?.options ?? [] as opt (opt.rowId)}
                                <ComboboxItem value={opt.rowId}>{opt.label}</ComboboxItem>
                              {/each}
                            </ComboboxList>
                          </ComboboxContent>
                        </Combobox>
                      </div>
                    {:else}
                      <div
                        class="rn-db-cell-editor"
                        use:focusEditContainer={{ x: editing.clickX, y: editing.clickY }}
                      >
                        <Input
                          class="rn-db-cell-edit"
                          value={editing.text}
                          inputmode={col.kind === "int" || col.kind === "real" ? "decimal" : undefined}
                          oninput={(e) => {
                            if (editing) editing.text = (e.target as HTMLInputElement).value;
                          }}
                          onkeydown={(e) => {
                            if (e.key === "Enter") void commitEdit();
                            if (e.key === "Escape") editing = null;
                          }}
                          onblur={() => void commitEdit()}
                        />
                      </div>
                    {/if}
                  {:else if col.kind === "ref"}
                    {#if refInfo?.broken}
                      <span class="rn-db-ref-broken" title="Referenced row no longer exists">
                        {refInfo.text}
                      </span>
                    {:else}
                      {refInfo?.text ?? ""}
                    {/if}
                  {:else}
                    {cellText(col, row.values[col.columnId])}
                  {/if}
                  {#if remoteHere}
                    <span class="rn-db-remote-badge" style={`background: ${remoteHere.color};`}>
                      {remoteHere.name}
                    </span>
                  {/if}
                  <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
                  <span
                    class="rn-db-resize rn-db-resize-cell"
                    role="separator"
                    aria-orientation="vertical"
                    aria-label={`Resize ${col.name} column`}
                    onmousedown={(e) => startColumnResize(e, col)}
                    ondblclick={(e) => {
                      e.preventDefault();
                      e.stopPropagation();
                      resetColWidth(col);
                    }}
                  ></span>
                </td>
              {/each}
              <td class="rn-db-rowhead">
                <button
                  type="button"
                  class="rn-db-del"
                  title="Delete row"
                  onclick={() => void deleteRow(row.rowId)}
                >
                  <Trash size={14} />
                </button>
              </td>
            </tr>
          {/each}
          {#if rows.length === 0}
            <tr>
              <td class="rn-db-emptycell" colspan={columns.length + 1}>
                No rows. Add one to get started — click a cell to edit.
              </td>
            </tr>
          {:else if loadingMore}
            <tr>
              <td class="rn-db-emptycell" colspan={columns.length + 1}>Loading more rows…</td>
            </tr>
          {/if}
        </tbody>
      </table>
    </div>

    <button type="button" class="rn-db-newrow" onclick={() => void addRow()}>
      <Plus size={14} /> New row
    </button>
  {/if}

  <Dialog bind:open={showAddCol}>
    <DialogBackdrop />
    <DialogContent class="rn-db-col-dialog" aria-label="Add column">
      <DialogTitle>Add column</DialogTitle>
      <Field>
        <FieldLabel>Name</FieldLabel>
        <Input bind:value={newColName} placeholder="Column name" />
      </Field>
      <Field>
        <FieldLabel>Type</FieldLabel>
        <Select bind:value={newColKind} items={COLUMN_TYPES}>
          <SelectTrigger>
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            {#each COLUMN_TYPES as t (t.value)}
              <SelectItem value={t.value}>{t.label}</SelectItem>
            {/each}
          </SelectContent>
        </Select>
      </Field>
      {#if newColKind === "ref"}
        <Field>
          <FieldLabel>Target table</FieldLabel>
          <Select
            value={newRefTableId}
            items={(schema?.tables ?? []).map((t) => ({ value: t.tableId, label: t.name }))}
            onValueChange={(value) => {
              if (typeof value !== "string") return;
              newRefTableId = value;
              const t = schema?.tables.find((x) => x.tableId === value);
              newRefColumnId = t?.columns[0]?.columnId ?? "";
            }}
          >
            <SelectTrigger>
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {#each schema?.tables ?? [] as t (t.tableId)}
                <SelectItem value={t.tableId}>{t.name}</SelectItem>
              {/each}
            </SelectContent>
          </Select>
        </Field>
        <Field>
          <FieldLabel>Target column</FieldLabel>
          <Select
            bind:value={newRefColumnId}
            items={(targetTable?.columns ?? []).map((c) => ({
              value: c.columnId,
              label: `${c.name} (${c.kind})`,
            }))}
          >
            <SelectTrigger>
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {#each targetTable?.columns ?? [] as c (c.columnId)}
                <SelectItem value={c.columnId}>{c.name} ({c.kind})</SelectItem>
              {/each}
            </SelectContent>
          </Select>
        </Field>
      {/if}
      <div class="rn-db-dialog-actions">
        <DialogClose class="rn-db-dialog-cancel">Cancel</DialogClose>
        <Button onclick={() => void addColumn()}>Add column</Button>
      </div>
    </DialogContent>
  </Dialog>

  {#if manageMenu}
    {@const menu = manageMenu}
    {#if isMobile}
      <button
        type="button"
        class="rn-ctx-backdrop"
        aria-label="Close menu"
        onclick={closeManageMenu}
      ></button>
    {/if}
    <div
      bind:this={manageMenuEl}
      class={isMobile
        ? "rn-context-menu rn-ctx-bottom-sheet rn-db-manage-menu"
        : "rn-context-menu rn-db-manage-menu"}
      style={isMobile ? "" : `left: ${menu.x}px; top: ${menu.y}px;`}
      use:clampFixedMenu={menu}
      role="menu"
      tabindex="-1"
      onclick={(e) => e.stopPropagation()}
      onkeydown={(e) => {
        if (e.key === "Escape") closeManageMenu();
      }}
    >
      {#if isMobile}<div class="rn-prop-sheet-handle"></div>{/if}
      <div class="rn-db-menu-head">
        {#if menu.kind === "table"}
          <Table size={14} />
          <span class="rn-db-menu-title">{menu.tableName}</span>
          <span class="rn-db-menu-kind">table</span>
        {:else}
          <Columns size={14} />
          <span class="rn-db-menu-title">{menu.columnName}</span>
          <span class="rn-db-menu-kind">{menu.columnKind}</span>
        {/if}
      </div>
      <button
        type="button"
        class="rn-ctx-item"
        onclick={() => openRenameFromMenu(menu)}
      >
        <PencilSimple size={15} />
        <span>{menu.kind === "table" ? "Rename table" : "Rename column"}</span>
      </button>
      {#if menu.kind === "column"}
        {@const colInfo = schema?.tables
          .find((t) => t.tableId === menu.tableId)
          ?.columns.find((c) => c.columnId === menu.columnId)}
        <button
          type="button"
          class="rn-ctx-item"
          onclick={() => void toggleColumnIndexed(menu)}
        >
          <Hash size={15} />
          <span>{colInfo?.indexed ? "Remove index" : "Index column"}</span>
          {#if colInfo?.indexed}
            <Check size={15} class="rn-ctx-chevron" />
          {/if}
        </button>
      {/if}
      <div class="rn-ctx-sep"></div>
      <button
        type="button"
        class="rn-ctx-item rn-ctx-danger"
        onclick={() => openDeleteFromMenu(menu)}
      >
        <Trash size={15} />
        <span>{menu.kind === "table" ? "Delete table" : "Delete column"}</span>
      </button>
    </div>
  {/if}

  {#if cellCtxMenu}
    {@const m = cellCtxMenu}
    {@const hasRange = !!m.range}
    {@const hasSel = hasRange || m.selText.length > 0}
    {#if isMobile}
      <button
        type="button"
        class="rn-ctx-backdrop"
        aria-label="Close menu"
        onclick={closeCellMenu}
      ></button>
    {/if}
    <div
      bind:this={cellCtxMenuEl}
      class={isMobile
        ? "rn-context-menu rn-ctx-bottom-sheet rn-db-cell-menu"
        : "rn-context-menu rn-db-cell-menu"}
      style={isMobile ? "" : `left: ${m.x}px; top: ${m.y}px;`}
      use:clampFixedMenu={m}
      role="menu"
      tabindex="-1"
      onmousedown={(e) => e.preventDefault()}
      onclick={(e) => e.stopPropagation()}
      onkeydown={(e) => {
        if (e.key === "Escape") closeCellMenu();
      }}
    >
      {#if isMobile}<div class="rn-prop-sheet-handle"></div>{/if}
      <div class="rn-db-menu-head">
        <span class="rn-db-menu-title">{columns[m.col]?.name ?? ""}</span>
        <span class="rn-db-menu-kind">{columns[m.col]?.kind ?? ""}</span>
      </div>
      <button
        type="button"
        class="rn-ctx-item"
        disabled={undoStack.length === 0}
        onclick={() => void undoHistory()}
      >
        <ArrowCounterClockwise size={15} />
        <span>Undo</span>
      </button>
      <button
        type="button"
        class="rn-ctx-item"
        disabled={redoStack.length === 0}
        onclick={() => void redoHistory()}
      >
        <ArrowClockwise size={15} />
        <span>Redo</span>
      </button>
      <div class="rn-ctx-sep"></div>
      <button
        type="button"
        class="rn-ctx-item"
        disabled={!hasSel}
        onclick={() => void cellCut()}
      >
        <Scissors size={15} />
        <span>Cut</span>
      </button>
      <button
        type="button"
        class="rn-ctx-item"
        disabled={!hasSel}
        onclick={() => void cellCopy()}
      >
        <Copy size={15} />
        <span>Copy</span>
      </button>
      <button type="button" class="rn-ctx-item" onclick={() => void cellPaste()}>
        <ClipboardText size={15} />
        <span>Paste</span>
      </button>
      <button type="button" class="rn-ctx-item" onclick={cellSelectAll}>
        <SelectionAll size={15} />
        <span>Select all</span>
      </button>
      <div class="rn-ctx-sep"></div>
      <button type="button" class="rn-ctx-item" onclick={() => void cellClear()}>
        <Eraser size={15} />
        <span>{hasRange ? "Clear cells" : "Clear cell"}</span>
      </button>
      <div class="rn-ctx-sep"></div>
      <button
        type="button"
        class="rn-ctx-item"
        onclick={() => {
          closeCellMenu();
          void addRow();
        }}
      >
        <Plus size={15} />
        <span>Add row</span>
      </button>
      <button
        type="button"
        class="rn-ctx-item"
        onclick={() => void duplicateRowAt(m.row)}
      >
        <Copy size={15} />
        <span>Duplicate row</span>
      </button>
      <button
        type="button"
        class="rn-ctx-item rn-ctx-danger"
        onclick={() => {
          const rowId = rows[m.row]?.rowId;
          closeCellMenu();
          if (rowId) void deleteRow(rowId);
        }}
      >
        <Trash size={15} />
        <span>Delete row</span>
      </button>
      <div class="rn-ctx-sep"></div>
      <button
        type="button"
        class="rn-ctx-item"
        onclick={() => {
          closeCellMenu();
          openAddColDialog();
        }}
      >
        <Plus size={15} />
        <span>Add column</span>
      </button>
      <button
        type="button"
        class="rn-ctx-item"
        onclick={() => void duplicateColumnAt(m.col)}
      >
        <Columns size={15} />
        <span>Duplicate column</span>
      </button>
      <button
        type="button"
        class="rn-ctx-item rn-ctx-danger"
        onclick={() => deleteColumnAt(m.col)}
      >
        <Trash size={15} />
        <span>Delete column</span>
      </button>
    </div>
  {/if}

  {#if datePopup}
    {@const popup = datePopup}
    {#if isMobile}
      <button
        type="button"
        class="rn-ctx-backdrop"
        aria-label="Close date picker"
        onclick={() => (datePopup = null)}
      ></button>
    {/if}
    <div
      bind:this={datePopupEl}
      class={isMobile
        ? "rn-db-cal-popover rn-ctx-bottom-sheet"
        : "rn-db-cal-popover"}
      style={isMobile ? "" : `left: ${popup.x}px; top: ${popup.y}px;`}
      use:clampFixedMenu={popup}
      role="dialog"
      aria-label={popup.kind === "datetime" ? "Choose date and time" : "Choose date"}
      tabindex="-1"
      onclick={(e) => e.stopPropagation()}
      onkeydown={(e) => {
        if (e.key === "Escape") datePopup = null;
      }}
    >
      {#if isMobile}<div class="rn-prop-sheet-handle"></div>{/if}
      <div class="rn-db-cal-head">
        <CalendarBlank size={15} />
        <span class="rn-db-cal-title">{popup.columnName}</span>
        <span class="rn-db-cal-kind">
          {popup.kind === "datetime" ? "Date & time" : "Date"}
        </span>
      </div>
      <Calendar
        class="rn-db-calendar"
        value={popup.date || null}
        bind:month={calMonth}
        fixedWeeks
        monthFormat="short"
        min="1800-01-01"
        max="2200-12-31"
        onValueChange={(v) => pickDate(popup, v)}
      >
        <div class="rn-db-cal-nav">
          <CalendarPrevious class="rn-db-cal-navbtn">
            <CaretLeft size={14} aria-hidden="true" />
          </CalendarPrevious>
          <div class="rn-db-cal-select rn-db-cal-month">
            <Select
              value={calMonthNum}
              items={MONTH_OPTIONS}
              onValueChange={(v) => setCalMonthPart("month", v)}
            >
              <SelectTrigger aria-label="Month">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {#each MONTH_OPTIONS as o (o.value)}
                  <SelectItem value={o.value}>{o.label}</SelectItem>
                {/each}
              </SelectContent>
            </Select>
          </div>
          <div class="rn-db-cal-select rn-db-cal-year">
            <Select
              value={calYearNum}
              items={YEAR_OPTIONS}
              onValueChange={(v) => setCalMonthPart("year", v)}
            >
              <SelectTrigger aria-label="Year">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {#each YEAR_OPTIONS as o (o.value)}
                  <SelectItem value={o.value}>{o.label}</SelectItem>
                {/each}
              </SelectContent>
            </Select>
          </div>
          <CalendarNext class="rn-db-cal-navbtn">
            <CaretRight size={14} aria-hidden="true" />
          </CalendarNext>
        </div>
        <CalendarHeading class="rn-db-cal-heading-sr" />
        <CalendarGrid />
      </Calendar>
      {#if popup.kind === "datetime"}
        <div class="rn-db-cal-time">
          <Clock size={14} />
          <span>Time</span>
          <TimeInput
            class="rn-db-cal-timeinput"
            value={popup.time || null}
            onValueChange={(v) => {
              if (datePopup) datePopup = { ...datePopup, time: v ?? "" };
            }}
          />
        </div>
      {/if}
      <div class="rn-db-cal-actions">
        <button
          type="button"
          class="rn-db-cal-action"
          onclick={() => setDateToday(popup)}
        >
          Today
        </button>
        <button
          type="button"
          class="rn-db-cal-action"
          onclick={() => void saveDatePopup(popup, null)}
        >
          Clear
        </button>
        {#if popup.kind === "datetime"}
          <button
            type="button"
            class="rn-db-cal-action rn-db-cal-primary"
            disabled={!popup.date}
            onclick={() => applyDatetimePopup(popup)}
          >
            Apply
          </button>
        {/if}
      </div>
    </div>
  {/if}

  <Dialog bind:open={renameOpen}>
    <DialogBackdrop />
    <DialogContent
      class="rn-db-col-dialog rn-db-rename-dialog rn-db-manage-dialog"
      aria-label={renameTarget?.kind === "column" ? "Rename column" : "Rename table"}
    >
      <DialogTitle>
        {renameTarget?.kind === "column" ? "Rename column" : "Rename table"}
      </DialogTitle>
      <form
        class="rn-db-manage-form"
        onsubmit={(event) => {
          event.preventDefault();
          void confirmRename();
        }}
      >
        <Field>
          <FieldLabel>Name</FieldLabel>
          <Input
            bind:value={renameValue}
            placeholder={renameTarget?.kind === "column" ? "Column name" : "Table name"}
            aria-label={renameTarget?.kind === "column" ? "Column name" : "Table name"}
            oninput={() => {
              if (renameError) renameError = "";
            }}
          />
        </Field>
        {#if renameTarget?.kind === "column"}
          <div class="rn-db-manage-hint">
            Column in table “{renameTarget.tableName}”
          </div>
        {/if}
        {#if renameError}
          <div class="rn-db-error" role="alert">{renameError}</div>
        {/if}
        <div class="rn-db-dialog-actions">
          <button
            type="button"
            class="rn-db-dialog-cancel"
            onclick={() => (renameOpen = false)}
          >
            Cancel
          </button>
          <Button type="submit" disabled={renameBusy}>
            {renameBusy ? "Renaming…" : "Rename"}
          </Button>
        </div>
      </form>
    </DialogContent>
  </Dialog>

  <AlertDialog bind:open={deleteOpen}>
    <AlertDialogBackdrop />
    <AlertDialogContent class="rn-db-delete-dialog">
      <div data-slot="stack">
        <AlertDialogTitle>
          {#if deleteTarget?.kind === "column"}
            Delete column “{deleteTarget.columnName}”?
          {:else}
            Delete table “{deleteTarget?.tableName ?? ""}”?
          {/if}
        </AlertDialogTitle>
        <AlertDialogDescription>
          {#if deleteTarget?.kind === "column"}
            Notes that reference this column by name may break. Existing foreign keys
            and stored values stay intact because the database uses virtual tables
            with stable schema IDs.
          {:else}
            Notes that reference this table by name (SQL/js blocks, embeds, or queries)
            may break. Existing foreign keys and stored rows stay intact because tables
            are virtual and keyed by stable schema IDs.
          {/if}
        </AlertDialogDescription>
      </div>
      <div class="rn-db-warning" role="note">
        <Warning size={16} />
        <span>
          {#if deleteTarget?.kind === "column"}
            Deleting only hides “{deleteTarget.columnName}” from the table view; other
            columns keep their data and foreign-key links remain intact.
          {:else}
            Deleting only removes “{deleteTarget?.tableName ?? ""}” from the database
            schema view; foreign-key links from other tables stay intact.
          {/if}
        </span>
      </div>
      <div class="rn-db-dialog-actions">
        <AlertDialogClose class="rn-btn-neutral">Cancel</AlertDialogClose>
        <AlertDialogClose
          data-rn-variant="destructive"
          class="rn-btn-danger"
          value="confirm"
          onclick={() => void confirmDelete()}
        >
          Delete {deleteTarget?.kind === "column" ? "column" : "table"}
        </AlertDialogClose>
      </div>
    </AlertDialogContent>
  </AlertDialog>
</div>
