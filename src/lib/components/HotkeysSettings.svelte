<script lang="ts">
  import { onDestroy } from "svelte";
  import { Button } from "@ui-sdk/svelte/button";
  import { Input } from "@ui-sdk/svelte/input";
  import {
    ArrowCounterClockwise,
    ArrowElbowDownRight,
    Keyboard,
    MagnifyingGlass,
    Warning,
    WarningCircle,
    X,
  } from "phosphor-svelte";
  import {
    eventToHotkey,
    formatHotkey,
    hotkeyRegistry,
    type HotkeyScope,
    type ResolvedHotkeyEntry,
  } from "$lib/hotkeys/registry.svelte";

  interface Props {
    hotkeys: Record<string, string>;
    onChange: (next: Record<string, string>) => void;
  }

  let { hotkeys, onChange }: Props = $props();

  type FilterKind = "all" | "issues" | HotkeyScope;
  let query = $state("");
  let keyFilter = $state("");
  let keySearchMode = $state(false);
  let filter = $state<FilterKind>("all");
  let recordingId = $state<string | null>(null);
  let pendingConflict = $state<{
    targetId: string;
    combo: string;
    others: ResolvedHotkeyEntry[];
  } | null>(null);

  const entries = $derived(hotkeyRegistry.resolved);
  const contexts = $derived(hotkeyRegistry.contexts);
  const conflictCount = $derived(hotkeyRegistry.conflictCount);
  const blockedCount = $derived(hotkeyRegistry.blockedDefaultCount);
  const issueCount = $derived(hotkeyRegistry.issueCount);
  const customCount = $derived(Object.keys(hotkeys ?? {}).length);

  const filtered = $derived.by(() => {
    const q = query.trim().toLowerCase();
    return entries.filter((entry) => {
      if (keyFilter) {
        if (entry.hotkey !== keyFilter && entry.defaultHotkey !== keyFilter) return false;
      } else if (filter === "issues") {
        const isIssue = entry.conflicts.length > 0 || (Boolean(entry.defaultBlockedBy) && !entry.hotkey);
        if (!isIssue) return false;
      } else if (filter !== "all" && entry.scope !== filter) {
        return false;
      }
      if (!q) return true;
      const hay = [
        entry.label,
        entry.category,
        entry.contextLabel,
        entry.pluginName ?? "",
        entry.keywords ?? "",
        entry.hotkey,
        formatHotkey(entry.hotkey),
        ...entry.conflicts.map((c) => c.label),
      ]
        .join(" ")
        .toLowerCase();
      return hay.includes(q);
    });
  });

  const groups = $derived.by(() => {
    const map = new Map<string, ResolvedHotkeyEntry[]>();
    for (const entry of filtered) {
      let list = map.get(entry.category);
      if (!list) {
        list = [];
        map.set(entry.category, list);
      }
      list.push(entry);
    }
    return [...map.entries()];
  });

  function stopRecording() {
    recordingId = null;
    keySearchMode = false;
    hotkeyRegistry.recording = false;
  }

  function startRecording(id: string) {
    pendingConflict = null;
    if (recordingId === id) {
      stopRecording();
      return;
    }
    keySearchMode = false;
    recordingId = id;
    hotkeyRegistry.recording = true;
  }

  function toggleKeySearch() {
    pendingConflict = null;
    recordingId = null;
    if (keySearchMode) {
      stopRecording();
      return;
    }
    keySearchMode = true;
    hotkeyRegistry.recording = true;
  }

  function applyChanges(patch: Record<string, string>) {
    onChange({ ...(hotkeys ?? {}), ...patch });
  }

  function applyBinding(id: string, combo: string) {
    pendingConflict = null;
    applyChanges({ [id]: combo });
  }

  function keepOnlyHere(winnerId: string, combo: string, loserIds: string[]) {
    const patch: Record<string, string> = { [winnerId]: combo };
    for (const id of loserIds) patch[id] = "";
    pendingConflict = null;
    applyChanges(patch);
  }

  function resetBinding(id: string) {
    pendingConflict = null;
    const next = { ...(hotkeys ?? {}) };
    delete next[id];
    onChange(next);
  }

  function resetAll() {
    pendingConflict = null;
    stopRecording();
    keyFilter = "";
    query = "";
    onChange({});
  }

  function inspectKey(combo: string) {
    pendingConflict = null;
    query = "";
    filter = "all";
    keyFilter = combo;
  }

  $effect(() => {
    if (!recordingId && !keySearchMode) return;
    const targetId = recordingId;
    const searchingByKey = keySearchMode;
    const onKeyDown = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();
      if (e.key === "Escape") {
        stopRecording();
        return;
      }
      const combo = eventToHotkey(e);
      if (!combo) return;

      if (searchingByKey) {
        keyFilter = combo;
        filter = "all";
        stopRecording();
        return;
      }

      if (!targetId) return;
      const target = hotkeyRegistry.getEntry(targetId);
      if (!target) {
        stopRecording();
        return;
      }
      const clashes = hotkeyRegistry.findInScope(target.scope, combo, targetId);
      if (clashes.length > 0) {
        pendingConflict = { targetId, combo, others: clashes };
        stopRecording();
        return;
      }
      applyBinding(targetId, combo);
      stopRecording();
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => {
      window.removeEventListener("keydown", onKeyDown, true);
    };
  });

  onDestroy(() => {
    hotkeyRegistry.recording = false;
  });
</script>

<div class="rn-hk">
  {#if issueCount > 0}
    <div class="rn-hk-banner" data-severity={conflictCount > 0 ? "error" : "warn"} role="status">
      <div class="rn-hk-banner-body">
        {#if conflictCount > 0}
          <WarningCircle size={15} weight="fill" aria-hidden="true" />
        {:else}
          <Warning size={15} weight="fill" aria-hidden="true" />
        {/if}
        <span>
          {#if conflictCount > 0}
            <strong>{conflictCount}</strong> duplicate hotkey{conflictCount === 1 ? "" : "s"} in the same context
          {/if}
          {#if conflictCount > 0 && blockedCount > 0}
            <span class="rn-hk-dot" aria-hidden="true">·</span>
          {/if}
          {#if blockedCount > 0}
            <strong>{blockedCount}</strong> plugin default{blockedCount === 1 ? "" : "s"} skipped
          {/if}
        </span>
      </div>
      {#if filter !== "issues" || keyFilter}
        <button
          type="button"
          class="rn-hk-link-btn"
          onclick={() => {
            keyFilter = "";
            filter = "issues";
          }}
        >
          Show issues
        </button>
      {/if}
    </div>
  {/if}

  <div class="rn-hk-toolbar">
    <div class="rn-hk-search" data-key-mode={keySearchMode}>
      <MagnifyingGlass size={14} aria-hidden="true" />
      <Input
        type="text"
        value={query}
        placeholder={keySearchMode ? "Press any shortcut to find it…" : "Search actions, contexts, or keys…"}
        aria-label="Search hotkeys"
        oninput={(e) => {
          query = (e.currentTarget as HTMLInputElement).value;
        }}
      />
      {#if keyFilter}
        <button
          type="button"
          class="rn-hk-key-chip"
          title="Clear key filter"
          onclick={() => (keyFilter = "")}
        >
          <span>{formatHotkey(keyFilter)}</span>
          <X size={11} />
        </button>
      {/if}
      {#if query}
        <button
          type="button"
          class="rn-hk-icon-btn"
          aria-label="Clear search"
          onclick={() => (query = "")}
        >
          <X size={13} />
        </button>
      {/if}
      <button
        type="button"
        class="rn-hk-icon-btn rn-hk-key-btn"
        data-active={keySearchMode}
        title="Search by pressing a key combination"
        aria-label="Search by pressing a key combination"
        aria-pressed={keySearchMode}
        onclick={toggleKeySearch}
      >
        <Keyboard size={14} />
      </button>
    </div>
    {#if customCount > 0}
      <Button variant="outline" size="sm" onclick={resetAll}>
        <ArrowCounterClockwise size={13} />
        Reset all ({customCount})
      </Button>
    {/if}
  </div>

  <div class="rn-hk-filters" role="tablist" aria-label="Filter hotkeys by context">
    <button
      type="button"
      role="tab"
      aria-selected={filter === "all" && !keyFilter}
      class="rn-hk-pill"
      data-active={filter === "all" && !keyFilter}
      onclick={() => {
        keyFilter = "";
        filter = "all";
      }}
    >
      All <span class="rn-hk-count">{entries.length}</span>
    </button>
    {#if issueCount > 0 || filter === "issues"}
      <button
        type="button"
        role="tab"
        aria-selected={filter === "issues" && !keyFilter}
        class="rn-hk-pill"
        data-active={filter === "issues" && !keyFilter}
        data-severity={conflictCount > 0 ? "error" : "warn"}
        onclick={() => {
          keyFilter = "";
          filter = "issues";
        }}
      >
        Issues <span class="rn-hk-count">{issueCount}</span>
      </button>
    {/if}
    {#each contexts as ctx (ctx.id)}
      <button
        type="button"
        role="tab"
        aria-selected={filter === ctx.id && !keyFilter}
        class="rn-hk-pill"
        data-active={filter === ctx.id && !keyFilter}
        onclick={() => {
          keyFilter = "";
          filter = ctx.id;
        }}
      >
        {ctx.label} <span class="rn-hk-count">{ctx.count}</span>
      </button>
    {/each}
  </div>

  <div class="rn-hk-scroll">
    {#if groups.length === 0}
      <div class="rn-hk-empty">
        <Keyboard size={20} aria-hidden="true" />
        <span>
          {#if keyFilter}
            No hotkeys use {formatHotkey(keyFilter)}.
          {:else if filter === "issues"}
            No hotkey conflicts or skipped defaults.
          {:else}
            No hotkeys match your filter.
          {/if}
        </span>
      </div>
    {:else}
      <div class="rn-hk-groups">
        {#each groups as [category, list] (category)}
          <div class="rn-hk-group">
            <div class="rn-hk-group-title">{category}</div>
            <div class="rn-settings-group rn-hk-list-card">
              {#each list as entry (entry.id)}
                {@const isRecording = recordingId === entry.id}
                {@const isPending = pendingConflict?.targetId === entry.id}
                {@const hasConflict = entry.conflicts.length > 0}
                {@const isBlocked = Boolean(entry.defaultBlockedBy) && !entry.hotkey}
                <div
                  class="rn-setting-row rn-hk-row"
                  data-conflict={hasConflict}
                  data-blocked={isBlocked}
                >
                  <div class="rn-hk-row-main">
                    <div class="rn-hk-meta">
                      <div class="rn-setting-title rn-hk-title">
                        <span>{entry.label}</span>
                        <span class="rn-hk-ctx" data-scope={entry.scope === "global" ? "global" : entry.scope === "editor" ? "editor" : "plugin"}>
                          {entry.contextLabel}
                        </span>
                      </div>

                      {#if hasConflict}
                        <div class="rn-hk-note" data-tone="error">
                          <WarningCircle size={13} weight="fill" aria-hidden="true" />
                          <span>
                            Duplicate in {entry.contextLabel}: also bound to
                            <strong>{entry.conflicts.map((c) => c.label).join(", ")}</strong>
                          </span>
                          <button
                            type="button"
                            class="rn-hk-inline-action"
                            onclick={() =>
                              keepOnlyHere(
                                entry.id,
                                entry.hotkey,
                                entry.conflicts.map((c) => c.id)
                              )}
                          >
                            Keep here
                          </button>
                          <button
                            type="button"
                            class="rn-hk-inline-action"
                            onclick={() => inspectKey(entry.hotkey)}
                          >
                            Inspect
                          </button>
                        </div>
                      {:else if isBlocked}
                        <div class="rn-hk-note" data-tone="warn">
                          <Warning size={13} weight="fill" aria-hidden="true" />
                          <span>
                            Default {formatHotkey(entry.defaultHotkey)} skipped — used by
                            <strong>{entry.defaultBlockedBy}</strong>
                          </span>
                          <button
                            type="button"
                            class="rn-hk-inline-action"
                            onclick={() => {
                              if (entry.defaultHotkey) {
                                applyBinding(entry.id, entry.defaultHotkey);
                              }
                            }}
                          >
                            Bind anyway
                          </button>
                        </div>
                      {:else if entry.overrides.length > 0}
                        <div class="rn-hk-note" data-tone="info">
                          <ArrowElbowDownRight size={12} aria-hidden="true" />
                          <span>
                            Overrides Global ({entry.overrides.map((o) => o.label).join(", ")}) while in {entry.contextLabel}
                          </span>
                        </div>
                      {:else if entry.overriddenBy.length > 0}
                        <div class="rn-hk-note" data-tone="muted">
                          <ArrowElbowDownRight size={12} aria-hidden="true" />
                          <span>
                            Overridden in {entry.overriddenBy.map((o) => `${o.contextLabel} (${o.label})`).join(", ")}
                          </span>
                        </div>
                      {/if}
                    </div>

                    <div class="rn-hk-controls">
                      {#if entry.hotkey}
                        <button
                          type="button"
                          class="rn-hk-icon-btn"
                          title="Clear hotkey"
                          aria-label={`Clear hotkey for ${entry.label}`}
                          onclick={() => applyBinding(entry.id, "")}
                        >
                          <X size={13} />
                        </button>
                      {/if}
                      {#if entry.overridden}
                        <button
                          type="button"
                          class="rn-hk-icon-btn"
                          title="Reset to default"
                          aria-label={`Reset hotkey for ${entry.label}`}
                          onclick={() => resetBinding(entry.id)}
                        >
                          <ArrowCounterClockwise size={13} />
                        </button>
                      {/if}
                      <button
                        type="button"
                        class="rn-hk-cap"
                        data-recording={isRecording}
                        data-empty={!entry.hotkey}
                        data-conflict={hasConflict}
                        onclick={() => startRecording(entry.id)}
                        aria-label={isRecording ? `Press keys for ${entry.label}` : `Bind hotkey for ${entry.label}`}
                      >
                        {#if isRecording}
                          Press keys…
                        {:else if entry.hotkey}
                          {formatHotkey(entry.hotkey)}
                        {:else}
                          Unbound
                        {/if}
                      </button>
                    </div>
                  </div>

                  {#if isPending && pendingConflict}
                    <div class="rn-hk-resolve" role="alert">
                      <span class="rn-hk-resolve-text">
                        <kbd class="rn-hk-inline-key">{formatHotkey(pendingConflict.combo)}</kbd>
                        is already used in <strong>{entry.contextLabel}</strong> by
                        <strong>{pendingConflict.others.map((o) => o.label).join(", ")}</strong>.
                      </span>
                      <div class="rn-hk-resolve-actions">
                        <Button
                          size="sm"
                          onclick={() =>
                            pendingConflict &&
                            keepOnlyHere(
                              pendingConflict.targetId,
                              pendingConflict.combo,
                              pendingConflict.others.map((o) => o.id)
                            )}
                        >
                          Replace
                        </Button>
                        <Button
                          variant="outline"
                          size="sm"
                          onclick={() =>
                            pendingConflict &&
                            applyBinding(pendingConflict.targetId, pendingConflict.combo)}
                        >
                          Keep both
                        </Button>
                        <Button variant="ghost" size="sm" onclick={() => (pendingConflict = null)}>
                          Cancel
                        </Button>
                      </div>
                    </div>
                  {/if}
                </div>
              {/each}
            </div>
          </div>
        {/each}
      </div>
    {/if}
  </div>
</div>

<style>
  .rn-hk {
    display: flex;
    flex-direction: column;
    gap: 0.75rem;
    min-height: 0;
  }

  .rn-hk-banner {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.75rem;
    padding: 0.55rem 0.75rem;
    border-radius: 10px;
    border: 1px solid color-mix(in srgb, var(--ui-destructive, #b91c1c) 32%, var(--ui-border));
    background: color-mix(in srgb, var(--ui-destructive, #b91c1c) 8%, var(--ui-background));
    font-size: 0.8rem;
    color: var(--ui-foreground);
  }

  .rn-hk-banner[data-severity="warn"] {
    border-color: color-mix(in srgb, var(--rn-accent) 36%, var(--ui-border));
    background: color-mix(in srgb, var(--rn-accent) 8%, var(--ui-background));
  }

  .rn-hk-banner-body {
    display: flex;
    align-items: center;
    gap: 0.45rem;
    min-width: 0;
    color: var(--ui-destructive, #b91c1c);
  }

  .rn-hk-banner[data-severity="warn"] .rn-hk-banner-body {
    color: var(--rn-accent);
  }

  .rn-hk-banner-body > span {
    color: var(--ui-foreground);
  }

  .rn-hk-dot {
    margin-inline: 0.25rem;
    color: var(--ui-muted-foreground);
  }

  .rn-hk-link-btn {
    appearance: none;
    border: 1px solid transparent;
    background: transparent;
    color: var(--rn-accent);
    font-size: 0.78rem;
    font-weight: 500;
    padding: 0.2rem 0.45rem;
    border-radius: 6px;
    cursor: pointer;
    flex-shrink: 0;
    -webkit-tap-highlight-color: transparent;
  }

  .rn-hk-toolbar {
    display: flex;
    align-items: center;
    gap: 0.5rem;
    flex-wrap: wrap;
  }

  .rn-hk-search {
    flex: 1;
    min-width: 12rem;
    display: flex;
    align-items: center;
    gap: 0.4rem;
    padding: 0 0.35rem 0 0.6rem;
    border: 1px solid var(--ui-border);
    border-radius: 10px;
    background: var(--ui-background);
    color: var(--ui-muted-foreground);
    transition: border-color 120ms ease, box-shadow 120ms ease;
  }

  .rn-hk-search[data-key-mode="true"] {
    border-color: var(--rn-accent);
    box-shadow: 0 0 0 2px color-mix(in srgb, var(--rn-accent) 18%, transparent);
  }

  .rn-hk-search :global(input) {
    border: 0;
    background: transparent;
    padding-inline: 0;
    box-shadow: none;
    flex: 1;
    min-width: 0;
  }

  .rn-hk-key-chip {
    appearance: none;
    display: inline-flex;
    align-items: center;
    gap: 0.25rem;
    padding: 0.16rem 0.42rem;
    border-radius: 6px;
    border: 1px solid color-mix(in srgb, var(--rn-accent) 45%, var(--ui-border));
    background: color-mix(in srgb, var(--rn-accent) 12%, var(--ui-background));
    color: var(--ui-foreground);
    font-family: var(--rn-font-mono, ui-monospace, monospace);
    font-size: 0.72rem;
    cursor: pointer;
    flex-shrink: 0;
    -webkit-tap-highlight-color: transparent;
  }

  .rn-hk-key-btn[data-active="true"] {
    color: var(--rn-accent-foreground);
    background: var(--rn-accent);
  }

  .rn-hk-filters {
    display: flex;
    gap: 0.35rem;
    flex-wrap: wrap;
  }

  .rn-hk-pill {
    appearance: none;
    display: inline-flex;
    align-items: center;
    gap: 0.32rem;
    border: 1px solid var(--ui-border);
    background: transparent;
    color: var(--ui-muted-foreground);
    border-radius: 999px;
    padding: 0.24rem 0.65rem;
    font-size: 0.77rem;
    font-weight: 500;
    cursor: pointer;
    -webkit-tap-highlight-color: transparent;
    transition: background-color 120ms ease, color 120ms ease, border-color 120ms ease;
  }

  .rn-hk-count {
    font-size: 0.7rem;
    opacity: 0.75;
    font-variant-numeric: tabular-nums;
  }

  .rn-hk-pill[data-active="true"] {
    background: var(--rn-accent);
    border-color: var(--rn-accent);
    color: var(--rn-accent-foreground);
  }

  .rn-hk-pill[data-severity="error"][data-active="false"] {
    color: var(--ui-destructive, #b91c1c);
    border-color: color-mix(in srgb, var(--ui-destructive, #b91c1c) 40%, var(--ui-border));
  }

  .rn-hk-pill[data-severity="warn"][data-active="false"] {
    color: var(--rn-accent);
    border-color: color-mix(in srgb, var(--rn-accent) 40%, var(--ui-border));
  }

  .rn-hk-scroll {
    overflow-y: auto;
    overscroll-behavior: contain;
    min-height: 0;
  }

  .rn-hk-groups {
    display: flex;
    flex-direction: column;
    gap: 1rem;
  }

  .rn-hk-group-title {
    font-size: 0.72rem;
    font-weight: 600;
    text-transform: uppercase;
    letter-spacing: 0.05em;
    color: var(--ui-muted-foreground);
    margin: 0 0 0.35rem 0.25rem;
  }

  .rn-hk-list-card {
    border-radius: 10px;
    overflow: hidden;
  }

  .rn-hk-row {
    display: flex;
    flex-direction: column;
    align-items: stretch;
    gap: 0.5rem;
  }

  .rn-hk-row[data-conflict="true"] {
    background: color-mix(in srgb, var(--ui-destructive, #b91c1c) 5%, transparent);
  }

  .rn-hk-row[data-blocked="true"] {
    background: color-mix(in srgb, var(--rn-accent) 4%, transparent);
  }

  .rn-hk-row-main {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.75rem;
  }

  .rn-hk-meta {
    min-width: 0;
    flex: 1;
    display: flex;
    flex-direction: column;
    gap: 0.2rem;
  }

  .rn-hk-title {
    display: flex;
    align-items: center;
    gap: 0.4rem;
    flex-wrap: wrap;
  }

  .rn-hk-ctx {
    font-size: 0.67rem;
    font-weight: 500;
    padding: 0.08rem 0.42rem;
    border-radius: 999px;
    border: 1px solid var(--ui-border);
    color: var(--ui-muted-foreground);
    background: transparent;
  }

  .rn-hk-ctx[data-scope="plugin"] {
    color: var(--rn-accent);
    border-color: color-mix(in srgb, var(--rn-accent) 32%, var(--ui-border));
    background: color-mix(in srgb, var(--rn-accent) 8%, transparent);
  }

  .rn-hk-note {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 0.3rem 0.45rem;
    font-size: 0.74rem;
    line-height: 1.35;
    color: var(--ui-muted-foreground);
  }

  .rn-hk-note[data-tone="error"] {
    color: var(--ui-destructive, #b91c1c);
  }

  .rn-hk-note[data-tone="warn"] {
    color: var(--rn-accent);
  }

  .rn-hk-note[data-tone="info"] {
    color: var(--ui-muted-foreground);
  }

  .rn-hk-inline-action {
    appearance: none;
    border: 1px solid currentColor;
    border-radius: 6px;
    background: transparent;
    color: inherit;
    font-size: 0.69rem;
    font-weight: 600;
    padding: 0.08rem 0.4rem;
    cursor: pointer;
    opacity: 0.88;
    -webkit-tap-highlight-color: transparent;
  }

  .rn-hk-controls {
    display: flex;
    align-items: center;
    gap: 0.25rem;
    flex-shrink: 0;
  }

  .rn-hk-icon-btn {
    appearance: none;
    border: 1px solid transparent;
    background: transparent;
    color: var(--ui-muted-foreground);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 1.65rem;
    height: 1.65rem;
    border-radius: 6px;
    cursor: pointer;
    -webkit-tap-highlight-color: transparent;
  }

  .rn-hk-cap {
    appearance: none;
    min-width: 6.4rem;
    padding: 0.28rem 0.55rem;
    font-family: var(--rn-font-mono, ui-monospace, monospace);
    font-size: 0.75rem;
    border-radius: 6px;
    border: 1px solid var(--ui-border);
    background: var(--ui-muted);
    color: var(--ui-foreground);
    cursor: pointer;
    text-align: center;
    -webkit-tap-highlight-color: transparent;
    transition: border-color 120ms ease, background-color 120ms ease, box-shadow 120ms ease;
  }

  .rn-hk-cap[data-empty="true"] {
    color: var(--ui-muted-foreground);
    background: transparent;
  }

  .rn-hk-cap[data-conflict="true"] {
    border-color: var(--ui-destructive, #b91c1c);
  }

  .rn-hk-cap[data-recording="true"] {
    border-color: var(--rn-accent);
    background: color-mix(in srgb, var(--rn-accent) 12%, var(--ui-background));
    box-shadow: 0 0 0 2px color-mix(in srgb, var(--rn-accent) 20%, transparent);
    color: var(--ui-foreground);
  }

  .rn-hk-resolve {
    display: flex;
    align-items: center;
    justify-content: space-between;
    flex-wrap: wrap;
    gap: 0.5rem;
    padding: 0.5rem 0.6rem;
    border-radius: 8px;
    border: 1px solid color-mix(in srgb, var(--ui-destructive, #b91c1c) 30%, var(--ui-border));
    background: color-mix(in srgb, var(--ui-destructive, #b91c1c) 6%, var(--ui-background));
    font-size: 0.78rem;
  }

  .rn-hk-resolve-text {
    color: var(--ui-foreground);
  }

  .rn-hk-inline-key {
    display: inline-block;
    padding: 0.08rem 0.35rem;
    border-radius: 5px;
    border: 1px solid var(--ui-border);
    background: var(--ui-muted);
    font-family: var(--rn-font-mono, ui-monospace, monospace);
    font-size: 0.72rem;
  }

  .rn-hk-resolve-actions {
    display: flex;
    align-items: center;
    gap: 0.35rem;
  }

  .rn-hk-empty {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 0.45rem;
    padding: 2rem 1rem;
    color: var(--ui-muted-foreground);
    border: 1px dashed var(--ui-border);
    border-radius: 10px;
    font-size: 0.85rem;
  }

  @media (hover: hover) {
    .rn-hk-link-btn:hover {
      background: color-mix(in srgb, var(--rn-accent) 10%, transparent);
    }

    .rn-hk-pill:hover:not([data-active="true"]) {
      color: var(--ui-foreground);
      background: var(--ui-muted);
    }

    .rn-hk-icon-btn:hover:not([data-active="true"]) {
      color: var(--ui-foreground);
      background: var(--ui-muted);
    }

    .rn-hk-cap:hover:not([data-recording="true"]) {
      border-color: var(--rn-accent);
    }

    .rn-hk-inline-action:hover {
      opacity: 1;
      background: color-mix(in srgb, currentColor 10%, transparent);
    }
  }
</style>
