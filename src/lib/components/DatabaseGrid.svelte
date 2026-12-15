<script lang="ts">
  import { Button } from "@ui-sdk/svelte/button";
  import { Input } from "@ui-sdk/svelte/input";
  import { CaretLeft, CaretRight, Hash, Link, Plus, TextT, ToggleLeft, Trash } from "phosphor-svelte";
  import {
    dbAbsolutePath,
    dbAddColumn,
    dbAddTable,
    dbCreate,
    dbDeleteRow,
    dbInsertRow,
    dbListRows,
    dbOpenSchema,
    dbUpdateCells,
    formatDbValue,
    type DbColumn,
    type DbSchema,
  } from "$lib/api/database";

  interface Props {
    vaultPath: string;
    relPath: string;
  }

  let { vaultPath, relPath }: Props = $props();
  const dbPath = $derived(dbAbsolutePath(vaultPath, relPath));
  const PAGE = 200;

  let schema = $state<DbSchema | null>(null);
  let selectedTable = $state<string>("");
  let columns = $state<DbColumn[]>([]);
  let rows = $state<Array<{ rowId: string; values: Record<string, unknown> }>>([]);
  let cursorStack = $state<Array<string | null>>([null]);
  let nextCursor = $state<string | null>(null);
  let loading = $state(true);
  let error = $state("");
  let needsInit = $state(false);
  let editing = $state<{ rowId: string; columnId: string; text: string } | null>(null);
  let newColName = $state("");
  let newColKind = $state("text");
  let newTableName = $state("");
  let newTableCol = $state("title");
  let showAddCol = $state(false);

  const currentTable = $derived(
    schema?.tables.find((t) => t.tableId === selectedTable) ?? schema?.tables[0] ?? null
  );

  async function loadSchema() {
    loading = true;
    error = "";
    needsInit = false;
    try {
      schema = await dbOpenSchema(dbPath);
      const first = schema.tables[0];
      if (first && !schema.tables.some((t) => t.tableId === selectedTable)) {
        selectedTable = first.tableId;
      }
      cursorStack = [null];
      await loadRows(null);
    } catch (e) {
      const msg = String(e);
      error = msg;
      needsInit = /does not exist|not a database|no such|invalid/i.test(msg);
    } finally {
      loading = false;
    }
  }

  async function loadRows(after: string | null) {
    const table = currentTable;
    if (!table) {
      rows = [];
      columns = [];
      nextCursor = null;
      return;
    }
    try {
      const page = await dbListRows(dbPath, table.name, PAGE, after);
      columns = page.columns;
      rows = page.rows;
      nextCursor = page.nextCursor;
      error = "";
    } catch (e) {
      error = String(e);
    }
  }

  async function selectTable(tableId: string) {
    selectedTable = tableId;
    cursorStack = [null];
    await loadRows(null);
  }

  async function goNext() {
    if (!nextCursor) return;
    cursorStack = [...cursorStack, nextCursor];
    await loadRows(nextCursor);
  }

  async function goPrev() {
    if (cursorStack.length <= 1) return;
    cursorStack = cursorStack.slice(0, -1);
    await loadRows(cursorStack[cursorStack.length - 1]);
  }

  async function reload() {
    await loadSchema();
  }

  async function initDatabase() {
    loading = true;
    try {
      await dbCreate(dbPath);
      await loadSchema();
    } catch (e) {
      error = String(e);
    } finally {
      loading = false;
    }
  }

  function startEdit(rowId: string, col: DbColumn, current: unknown) {
    editing = { rowId, columnId: col.columnId, text: formatDbValue(current) };
  }

  async function commitEdit() {
    const ed = editing;
    editing = null;
    if (!ed || !currentTable) return;
    const col = columns.find((c) => c.columnId === ed.columnId);
    if (!col) return;
    let value: unknown = ed.text;
    if (col.kind === "int") {
      const n = Number(ed.text);
      value = ed.text.trim() === "" ? null : Number.isFinite(n) ? Math.trunc(n) : ed.text;
    } else if (col.kind === "real") {
      const n = Number(ed.text);
      value = ed.text.trim() === "" ? null : Number.isFinite(n) ? n : ed.text;
    } else if (col.kind === "bool" || col.kind === "checkbox") {
      value = /^(true|1|yes)$/i.test(ed.text.trim());
    } else if (ed.text.trim() === "") {
      value = null;
    }
    try {
      await dbUpdateCells(dbPath, currentTable.name, ed.rowId, { [col.name]: value });
      await loadRows(cursorStack[cursorStack.length - 1]);
    } catch (e) {
      error = String(e);
    }
  }

  async function toggleBool(rowId: string, col: DbColumn, checked: boolean) {
    if (!currentTable) return;
    try {
      await dbUpdateCells(dbPath, currentTable.name, rowId, { [col.name]: checked });
      await loadRows(cursorStack[cursorStack.length - 1]);
    } catch (e) {
      error = String(e);
    }
  }

  async function addRow() {
    if (!currentTable) return;
    try {
      await dbInsertRow(dbPath, currentTable.name, {});
      await loadRows(cursorStack[cursorStack.length - 1]);
    } catch (e) {
      error = String(e);
    }
  }

  async function deleteRow(rowId: string) {
    if (!currentTable) return;
    try {
      await dbDeleteRow(dbPath, currentTable.name, rowId);
      await loadRows(cursorStack[cursorStack.length - 1]);
    } catch (e) {
      error = String(e);
    }
  }

  async function addColumn() {
    const name = newColName.trim();
    if (!name || !currentTable) return;
    try {
      await dbAddColumn(dbPath, currentTable.name, name, newColKind);
      newColName = "";
      await loadSchema();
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
      cursorStack = [null];
      await loadRows(null);
    } catch (e) {
      error = String(e);
    }
  }

  $effect(() => {
    void dbPath;
    void loadSchema();
  });
</script>

<div class="rn-db-wrap" data-rn-database={relPath}>
  {#if loading && !schema}
    <div class="rn-db-empty">Loading database…</div>
  {:else if needsInit}
    <div class="rn-db-empty">
      <p>This file is not an initialized RiddleNote database.</p>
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
      <div class="rn-db-tables" role="tablist">
        {#each schema?.tables ?? [] as t (t.tableId)}
          <button
            type="button"
            class="rn-db-tab"
            data-active={t.tableId === currentTable.tableId}
            onclick={() => void selectTable(t.tableId)}
          >
            {t.name}
          </button>
        {/each}
      </div>
      <div class="rn-db-actions">
        <Button onclick={() => void addRow()}><Plus size={14} /> Row</Button>
        <Button onclick={() => void goPrev()} disabled={cursorStack.length <= 1}>
          <CaretLeft size={14} />
        </Button>
        <Button onclick={() => void goNext()} disabled={!nextCursor}>
          <CaretRight size={14} />
        </Button>
      </div>
    </div>

    {#if error}<div class="rn-db-error rn-db-errbar">{error}</div>{/if}

    <div class="rn-db-scroll">
      <table class="rn-db-table">
        <thead>
          <tr>
            {#each columns as col (col.columnId)}
              <th>
                <span class="rn-db-colhead">
                  {#if col.kind === "int" || col.kind === "real"}<Hash size={13} />
                  {:else if col.kind === "bool"}<ToggleLeft size={13} />
                  {:else if col.kind === "ref"}<Link size={13} />
                  {:else}<TextT size={13} />{/if}
                  <span>{col.name}</span>
                  <span class="rn-db-kindlabel">{col.kind}</span>
                </span>
              </th>
            {/each}
            <th class="rn-db-rowhead">
              <button type="button" class="rn-db-addcol-head" title="Add property"
                onclick={() => (showAddCol = !showAddCol)}>
                <Plus size={14} />
              </button>
            </th>
          </tr>
        </thead>
        <tbody>
          {#each rows as row (row.rowId)}
            <tr>
              {#each columns as col (col.columnId)}
                <td
                  class="rn-db-cell{col.kind === "int" || col.kind === "real" ? " rn-db-num" : ""}"
                  title={col.name}
                  onclick={() => {
                    if (col.kind !== "bool") startEdit(row.rowId, col, row.values[col.columnId]);
                  }}
                >
                  {#if col.kind === "bool" && !(editing?.rowId === row.rowId && editing?.columnId === col.columnId)}
                    <input
                      type="checkbox"
                      checked={row.values[col.columnId] === true || row.values[col.columnId] === 1}
                      onclick={(e) => e.stopPropagation()}
                      onchange={(e) =>
                        void toggleBool(row.rowId, col, (e.target as HTMLInputElement).checked)}
                    />
                  {:else if editing?.rowId === row.rowId && editing?.columnId === col.columnId}
                    <Input
                      class="rn-db-cell-input"
                      value={editing.text}
                      autofocus
                      oninput={(e) => {
                        if (editing) editing.text = (e.target as HTMLInputElement).value;
                      }}
                      onkeydown={(e) => {
                        if (e.key === "Enter") void commitEdit();
                        if (e.key === "Escape") editing = null;
                      }}
                      onblur={() => void commitEdit()}
                    />
                  {:else}
                    {formatDbValue(row.values[col.columnId])}
                  {/if}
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
          {/if}
        </tbody>
      </table>
    </div>

    <button type="button" class="rn-db-newrow" onclick={() => void addRow()}>
      <Plus size={14} /> New row
    </button>

    {#if showAddCol}
    <div class="rn-db-addcol">
      <Input bind:value={newColName} placeholder="New column name" />
      <select bind:value={newColKind} class="rn-db-kind">
        <option value="text">text</option>
        <option value="int">int</option>
        <option value="real">real</option>
        <option value="bool">bool</option>
      </select>
      <Button onclick={() => void addColumn()}>Add column</Button>
      <span class="rn-db-hint">Click a cell to edit</span>
    </div>
    {/if}
  {/if}
</div>
