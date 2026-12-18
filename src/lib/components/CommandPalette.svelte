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

  const actions = [
    { value: "action:new-note", label: "New note", shortcut: "mod+n" },
    { value: "action:new-typst", label: "New Typst file", shortcut: "" },
    { value: "action:typst-init", label: "Typst: Init template (@preview/…)", shortcut: "" },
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

  function run(value: string) {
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
        />
      </div>
      <CommandEmpty>No results.</CommandEmpty>
      <CommandList>
        <CommandGroup>
          <CommandGroupLabel>Notes</CommandGroupLabel>
          {#each notes as note (note)}
            <CommandItem value={`note:${note}`}>
              <span>{noteLabel(note)}</span>
              <span class="rn-command-hint">{note}</span>
            </CommandItem>
          {/each}
        </CommandGroup>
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
      </CommandList>
    </Command>
  </DialogContent>
</Dialog>
