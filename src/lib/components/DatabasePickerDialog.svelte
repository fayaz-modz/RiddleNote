<script lang="ts">
  import { Dialog, DialogBackdrop, DialogClose, DialogContent, DialogTitle } from "@ui-sdk/svelte/dialog";
  import { Input } from "@ui-sdk/svelte/input";
  import { Clock, Folder, Table, X } from "phosphor-svelte";
  import { dbAbsolutePath, dbOpenSchema } from "$lib/api/database";
  import type { VaultEntry } from "$lib/types";

  interface Props {
    open?: boolean;
    vaultPath: string;
    vaultEntries?: VaultEntry[];
    onPick: (dbRelPath: string, tableName: string) => void;
  }

  let { open = $bindable(false), vaultPath, vaultEntries = [], onPick }: Props = $props();

  interface LoadedDb {
    relPath: string;
    name: string;
    folder: string;
    tables: Array<{ tableId: string; name: string }>;
    error: string;
  }
  interface PickerItem {
    key: string;
    dbRelPath: string;
    dbName: string;
    folder: string;
    tableName: string;
  }

  const RECENT_KEY = "rn:db-picker-recent";

  let query = $state("");
  let loading = $state(false);
  let loaded = $state<LoadedDb[]>([]);
  let loadedKey = "";
  let recent = $state<string[]>([]);

  function readRecent(): string[] {
    try {
      const raw = localStorage.getItem(RECENT_KEY);
      const parsed = raw ? JSON.parse(raw) : [];
      return Array.isArray(parsed) ? parsed.filter((x) => typeof x === "string") : [];
    } catch {
      return [];
    }
  }

  function recordRecent(key: string) {
    const next = [key, ...readRecent().filter((k) => k !== key)].slice(0, 10);
    recent = next;
    try {
      localStorage.setItem(RECENT_KEY, JSON.stringify(next));
    } catch {
      // storage unavailable
    }
  }

  $effect(() => {
    if (!open) return;
    query = "";
    recent = readRecent();
    const files = vaultEntries
      .filter((e) => !e.isDir && e.relPath.toLowerCase().endsWith(".rdb"))
      .map((e) => e.relPath);
    const key = `${vaultPath}|${files.join("|")}`;
    if (key === loadedKey && loaded.length > 0) return;
    loadedKey = key;
    loading = true;
    void (async () => {
      const result = await Promise.all(
        files.map(async (relPath): Promise<LoadedDb> => {
          const base = relPath.split("/").pop() ?? relPath;
          const folder = relPath.includes("/") ? relPath.slice(0, relPath.lastIndexOf("/")) : "";
          try {
            const schema = await dbOpenSchema(dbAbsolutePath(vaultPath, relPath));
            return {
              relPath,
              name: base.replace(/\.rdb$/i, ""),
              folder,
              tables: schema.tables.map((t) => ({ tableId: t.tableId, name: t.name })),
              error: "",
            };
          } catch (e) {
            return {
              relPath,
              name: base.replace(/\.rdb$/i, ""),
              folder,
              tables: [],
              error: String(e),
            };
          }
        })
      );
      result.sort((a, b) => a.relPath.localeCompare(b.relPath));
      loaded = result;
      loading = false;
    })();
  });

  const allItems = $derived<PickerItem[]>(
    loaded.flatMap((db) =>
      db.tables.map((t) => ({
        key: `${db.relPath}#${t.name}`,
        dbRelPath: db.relPath,
        dbName: db.name,
        folder: db.folder,
        tableName: t.name,
      }))
    )
  );

  const filteredItems = $derived.by(() => {
    const q = query.trim().toLowerCase();
    if (!q) return allItems;
    return allItems.filter((i) =>
      [i.dbRelPath, i.dbName, i.folder, i.tableName].some((s) =>
        s.toLowerCase().includes(q)
      )
    );
  });

  const recentItems = $derived.by(() => {
    const map = new Map(allItems.map((i) => [i.key, i]));
    return recent.map((k) => map.get(k)).filter((v): v is PickerItem => Boolean(v));
  });

  const groups = $derived.by(() => {
    const byDb = new Map<string, PickerItem[]>();
    for (const item of filteredItems) {
      const list = byDb.get(item.dbRelPath) ?? [];
      list.push(item);
      byDb.set(item.dbRelPath, list);
    }
    return [...byDb.entries()]
      .map(([dbRelPath, items]) => ({
        dbRelPath,
        dbName: items[0].dbName,
        folder: items[0].folder,
        tables: items,
      }))
      .sort((a, b) => a.dbRelPath.localeCompare(b.dbRelPath));
  });

  function pick(dbRelPath: string, tableName: string) {
    recordRecent(`${dbRelPath}#${tableName}`);
    open = false;
    onPick(dbRelPath, tableName);
  }
</script>

<Dialog bind:open>
  <DialogBackdrop />
  <DialogContent class="rn-db-picker-dialog" aria-label="Insert database table">
    <div class="rn-db-picker-head">
      <DialogTitle>Insert database table</DialogTitle>
      <DialogClose class="rn-db-picker-close" aria-label="Close">
        <X size={16} />
      </DialogClose>
    </div>
    <div class="rn-db-picker-search">
      <Input bind:value={query} placeholder="Search databases and tables…" aria-label="Search databases and tables" />
    </div>
    <div class="rn-db-picker-list">
      {#if loading}
        <div class="rn-db-picker-empty">Loading databases…</div>
      {:else if allItems.length === 0}
        <div class="rn-db-picker-empty">No database tables found in this vault.</div>
      {:else}
        {#if recentItems.length > 0 && !query.trim()}
          <div class="rn-db-picker-section">
            <Clock size={12} /> Recent
          </div>
          {#each recentItems as item (item.key)}
            <button
              type="button"
              class="rn-db-picker-item rn-db-picker-recent"
              onclick={() => pick(item.dbRelPath, item.tableName)}
            >
              <Table size={14} />
              <span>{item.tableName}</span>
              <span class="rn-db-picker-path">{item.dbRelPath}</span>
            </button>
          {/each}
        {/if}
        <div class="rn-db-picker-section">All databases</div>
        {#if groups.length === 0}
          <div class="rn-db-picker-empty">No matching tables.</div>
        {/if}
        {#each groups as group (group.dbRelPath)}
          <div class="rn-db-picker-group">
            <div class="rn-db-picker-grouphead">
              <Folder size={14} />
              <span class="rn-db-picker-dbname">{group.dbName}</span>
              {#if group.folder}<span class="rn-db-picker-path">{group.folder}</span>{/if}
            </div>
            {#each group.tables as item (item.key)}
              <button
                type="button"
                class="rn-db-picker-item"
                onclick={() => pick(item.dbRelPath, item.tableName)}
              >
                <Table size={14} />
                <span>{item.tableName}</span>
              </button>
            {/each}
          </div>
        {/each}
      {/if}
    </div>
  </DialogContent>
</Dialog>
