<script lang="ts">
  import { CaretDown, CaretRight } from "phosphor-svelte";
  import { noteLabel } from "$lib/markdown/links";
  import { getDockContext } from "$lib/panels/context";

  const ctx = getDockContext();
  let expanded = $state<string | null>(null);
  const groups = $derived(ctx.index.tagGroups());
</script>

<div class="rn-side-panel">
  <header class="rn-side-header">
    <span>Tags</span>
    <span class="rn-side-count">{groups.length}</span>
  </header>
  <div class="rn-side-scroll">
    {#if groups.length === 0}
      <p class="rn-side-muted">No tags in this vault yet.</p>
    {/if}
    {#each groups as group (group.tag)}
      <div class="rn-tag-group">
        <button
          type="button"
          class="rn-tag-row"
          aria-expanded={expanded === group.tag}
          onclick={() => (expanded = expanded === group.tag ? null : group.tag)}
        >
          {#if expanded === group.tag}
            <CaretDown size={11} />
          {:else}
            <CaretRight size={11} />
          {/if}
          <span class="rn-tag-name">#{group.tag}</span>
          <span class="rn-side-count">{group.notes.length}</span>
        </button>
        {#if expanded === group.tag}
          <div class="rn-tag-notes">
            {#each group.notes as note (note)}
              <button type="button" class="rn-link-row" onclick={() => ctx.openNote(note)}>
                <span class="rn-link-name">{noteLabel(note)}</span>
                <span class="rn-link-path">{note}</span>
              </button>
            {/each}
          </div>
        {/if}
      </div>
    {/each}
  </div>
</div>
