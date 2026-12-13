<script lang="ts">
  import { ArrowDownLeft, ArrowUpRight } from "phosphor-svelte";
  import { noteLabel } from "$lib/markdown/links";
  import { getDockContext } from "$lib/panels/context";

  const ctx = getDockContext();
  const activePath = $derived(ctx.activeNotePath);
  const outgoing = $derived(ctx.index.outgoing(activePath));
  const incoming = $derived(ctx.index.incoming(activePath));
</script>

<div class="rn-side-panel">
  <header class="rn-side-header">
    <span>Links</span>
    <span class="rn-side-count">{outgoing.length + incoming.length}</span>
  </header>

  {#if !activePath}
    <div class="rn-side-empty"><p>Open a note to see its links.</p></div>
  {:else}
    <div class="rn-side-scroll">
      <section class="rn-side-section">
        <h3 class="rn-side-section-title">
          <ArrowUpRight size={13} />
          <span>Outgoing</span>
          <span class="rn-side-count">{outgoing.length}</span>
        </h3>
        {#each outgoing as ref (ref.target + (ref.resolved ?? ""))}
          <button
            type="button"
            class="rn-link-row"
            data-rn-missing={!ref.resolved}
            disabled={!ref.resolved}
            onclick={() => ref.resolved && ctx.openNote(ref.resolved)}
          >
            <span class="rn-link-name">{ref.target}</span>
            <span class="rn-link-path">{ref.resolved ?? "Not found"}</span>
          </button>
        {:else}
          <p class="rn-side-muted">No outgoing links.</p>
        {/each}
      </section>

      <section class="rn-side-section">
        <h3 class="rn-side-section-title">
          <ArrowDownLeft size={13} />
          <span>Incoming</span>
          <span class="rn-side-count">{incoming.length}</span>
        </h3>
        {#each incoming as path (path)}
          <button type="button" class="rn-link-row" onclick={() => ctx.openNote(path)}>
            <span class="rn-link-name">{noteLabel(path)}</span>
            <span class="rn-link-path">{path}</span>
          </button>
        {:else}
          <p class="rn-side-muted">No incoming links.</p>
        {/each}
      </section>
    </div>
  {/if}
</div>
