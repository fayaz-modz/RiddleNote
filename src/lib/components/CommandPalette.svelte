<script lang="ts">
  import {
    Command,
    CommandEmpty,
    CommandGroup,
    CommandGroupLabel,
    CommandInput,
    CommandItem,
    CommandList,
    CommandSeparator,
    CommandShortcut,
  } from "@ui-sdk/svelte/command";
  import {
    Dialog,
    DialogBackdrop,
    DialogContent,
    DialogTitle,
  } from "@ui-sdk/svelte/dialog";
  import { MagnifyingGlass } from "phosphor-svelte";
  import { noteLabel } from "$lib/markdown/links";
  import {
    getPluginCommands,
    getPluginViews,
    matchPluginSearchProviders,
    runPluginSearchSelect,
    type PluginSearchResultEntry,
  } from "$lib/plugins/contributions";
  import { pluginManager } from "$lib/plugins/manager.svelte";

  interface Props {
    open?: boolean;
    notes?: string[];
    presets?: { name: string }[];
    onAction: (value: string) => void;
  }

  let {
    open = $bindable(false),
    notes = [],
    presets = [],
    onAction,
  }: Props = $props();

  const baseActions = [
    { value: "action:new-note", label: "New note", shortcut: "mod+n" },
    { value: "action:new-typst", label: "New Typst file", shortcut: "", plugin: "typst" },
    { value: "action:typst-init", label: "Typst: Init template (@preview/…)", shortcut: "", plugin: "typst" },
    { value: "action:new-database", label: "New database", shortcut: "" },
    { value: "action:settings", label: "Open settings", shortcut: "mod+," },
    { value: "action:toggle-theme", label: "Toggle light / dark theme", shortcut: "" },
    { value: "action:graph", label: "Open local graph", shortcut: "" },
    { value: "action:global-graph", label: "Open global graph", shortcut: "" },
    { value: "action:links", label: "Open links panel", shortcut: "" },
    { value: "action:tags", label: "Open tags panel", shortcut: "" },
    { value: "action:properties", label: "Open all properties", shortcut: "" },
    { value: "action:save-layout-preset", label: "Save current layout as preset…", shortcut: "" },
    { value: "action:reset-layout", label: "Reset layout to default", shortcut: "" },
  ];
  const actions = $derived(
    baseActions.filter((a) => !a.plugin || pluginManager.isEnabled(a.plugin))
  );
  let searchQuery = $state("");
  let pluginResults = $state<PluginSearchResultEntry[]>([]);
  let exclusiveSearch = $state(false);
  let searchAbort: AbortController | null = null;
  let searchTimer: ReturnType<typeof setTimeout> | null = null;

  const pluginCommands = $derived(open ? getPluginCommands() : []);
  const pluginViews = $derived(open ? getPluginViews() : []);
  const pluginResultMap = $derived(
    new Map(pluginResults.map((r) => [`plugin-search:${r.pluginId}:${r.providerId}:${r.id}`, r]))
  );

  $effect(() => {
    if (!open) {
      if (searchTimer) clearTimeout(searchTimer);
      searchAbort?.abort();
      searchQuery = "";
      pluginResults = [];
      exclusiveSearch = false;
      return;
    }
    const q = searchQuery;
    if (searchTimer) clearTimeout(searchTimer);
    searchAbort?.abort();

    const { exclusive, matches } = matchPluginSearchProviders(q);
    exclusiveSearch = exclusive;
    if (matches.length === 0) {
      pluginResults = [];
      return;
    }

    const controller = new AbortController();
    searchAbort = controller;
    searchTimer = setTimeout(() => {
      void (async () => {
        const collected: PluginSearchResultEntry[] = [];
        await Promise.allSettled(
          matches.map(async ({ entry, query }) => {
            const lease = await pluginManager.acquire(entry.pluginId);
            if (!lease || controller.signal.aborted) {
              lease?.release();
              return;
            }
            try {
              const items = await lease.module.search?.(
                query,
                entry.id,
                lease.ctx,
                controller.signal
              );
              if (controller.signal.aborted || !Array.isArray(items)) return;
              for (const item of items) {
                collected.push({
                  ...item,
                  pluginId: entry.pluginId,
                  pluginName: entry.pluginName,
                  providerId: entry.id,
                });
              }
            } finally {
              lease.release();
            }
          })
        );
        if (!controller.signal.aborted) {
          pluginResults = collected;
        }
      })();
    }, 90);
  });

  function run(value: string) {
    const searchItem = pluginResultMap.get(value);
    if (searchItem) {
      void runPluginSearchSelect(searchItem);
      open = false;
      return;
    }
    onAction(value);
    open = false;
  }
</script>

<Dialog bind:open>
  <DialogBackdrop />
  <DialogContent class="rn-command-dialog">
    <DialogTitle class="rn-sr-only">Command palette</DialogTitle>
    <Command onAction={run}>
      <div class="rn-command-input">
        <MagnifyingGlass size={14} aria-hidden="true" />
        <CommandInput
          aria-label="Search notes and commands"
          placeholder="Search notes or run a command…"
          oninput={(e) => {
            searchQuery = (e.currentTarget as HTMLInputElement).value;
          }}
        />
      </div>
      <CommandEmpty>No results.</CommandEmpty>
      <CommandList>
        {#if pluginResults.length > 0}
          <CommandGroup>
            <CommandGroupLabel>Quick results</CommandGroupLabel>
            {#each pluginResults as item (`ps:${item.pluginId}:${item.providerId}:${item.id}`)}
              <CommandItem
                value={`plugin-search:${item.pluginId}:${item.providerId}:${item.id}`}
              >
                <span>{item.title}</span>
                {#if item.shortcut}
                  <CommandShortcut keys={item.shortcut} />
                {:else}
                  <span class="rn-command-hint">{item.subtitle ?? item.group ?? item.pluginName}</span>
                {/if}
              </CommandItem>
            {/each}
          </CommandGroup>
          {#if !exclusiveSearch}
            <CommandSeparator />
          {/if}
        {/if}
        {#if !exclusiveSearch}
        <CommandGroup>
          <CommandGroupLabel>Notes</CommandGroupLabel>
          {#each notes as note (note)}
            <CommandItem value={`note:${note}`}>
              <span>{noteLabel(note)}</span>
              <span class="rn-command-hint">{note}</span>
            </CommandItem>
          {/each}
        </CommandGroup>
        {#if pluginCommands.length > 0 || pluginViews.length > 0}
          <CommandSeparator />
          <CommandGroup>
            <CommandGroupLabel>Plugins</CommandGroupLabel>
            {#each pluginViews as view (`pv:${view.pluginId}:${view.id}`)}
              <CommandItem value={`plugin-view:${view.pluginId}:${view.id}`}>
                <span>{view.title}</span>
                {#if view.shortcut}
                  <CommandShortcut keys={view.shortcut} />
                {:else}
                  <span class="rn-command-hint">{view.pluginName}</span>
                {/if}
              </CommandItem>
            {/each}
            {#each pluginCommands as cmd (`${cmd.pluginId}:${cmd.id}`)}
              <CommandItem value={`plugin:${cmd.pluginId}:${cmd.id}`}>
                <span>{cmd.label}</span>
                {#if cmd.shortcut}
                  <CommandShortcut keys={cmd.shortcut} />
                {:else}
                  <span class="rn-command-hint">{cmd.pluginName}</span>
                {/if}
              </CommandItem>
            {/each}
          </CommandGroup>
        {/if}
        {#if presets.length > 0}
          <CommandSeparator />
          <CommandGroup>
            <CommandGroupLabel>Layout presets</CommandGroupLabel>
            {#each presets as preset (preset.name)}
              <CommandItem value={`preset:${preset.name}`}>
                <span>{preset.name}</span>
              </CommandItem>
            {/each}
          </CommandGroup>
        {/if}
        <CommandSeparator />
        <CommandGroup>
          <CommandGroupLabel>Actions</CommandGroupLabel>
          {#each actions as action (action.value)}
            <CommandItem value={action.value} shortcut={action.shortcut || undefined}>
              <span>{action.label}</span>
              {#if action.shortcut}
                <CommandShortcut />
              {/if}
            </CommandItem>
          {/each}
        </CommandGroup>
        {/if}
      </CommandList>
    </Command>
  </DialogContent>
</Dialog>
