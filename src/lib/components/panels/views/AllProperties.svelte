<script lang="ts">
  import { CaretDown, CaretRight } from "phosphor-svelte";
  import { noteLabel } from "$lib/markdown/links";
  import { getDockContext } from "$lib/panels/context";

  const ctx = getDockContext();
  let expanded = $state<string | null>(null);
  const groups = $derived(ctx.index.propertyGroups());
</script>

<div class="rn-side-panel">
  <header class="rn-side-header">
    <span>All properties</span>
    <span class="rn-side-count">{groups.length}</span>
  </header>
  <div class="rn-side-scroll">
    {#if groups.length === 0}
      <p class="rn-side-muted">No properties in this vault yet.</p>
    {/if}
    {#each groups as group (group.key)}
      <div class="rn-prop-group">
        <button
          type="button"
          class="rn-prop-key"
          aria-expanded={expanded === group.key}
          onclick={() => (expanded = expanded === group.key ? null : group.key)}
        >
          {#if expanded === group.key}
            <CaretDown size={11} />
          {:else}
            <CaretRight size={11} />
          {/if}
          <span class="rn-prop-key-name">{group.key}</span>
          <span class="rn-side-count">{group.values.length}</span>
        </button>
        {#if expanded === group.key}
          {#each group.values as value (value.value)}
            <div class="rn-prop-value">
              <div class="rn-prop-value-head">
                <span class="rn-prop-value-text">{value.value || "—"}</span>
                <span class="rn-side-count">{value.notes.length}</span>
              </div>
              <div class="rn-prop-notes">
                {#each value.notes as note (note)}
                  <button type="button" class="rn-link-row" onclick={() => ctx.openNote(note)}>
                    <span class="rn-link-name">{noteLabel(note)}</span>
                    <span class="rn-link-path">{note}</span>
                  </button>
                {/each}
              </div>
            </div>
          {/each}
        {/if}
      </div>
    {/each}
  </div>
</div>
