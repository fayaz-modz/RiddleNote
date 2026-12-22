<script lang="ts">
  import { onDestroy, onMount } from "svelte";
  import { pluginManager } from "$lib/plugins/manager.svelte";

  interface Props {
    pluginId: string;
  }

  let { pluginId }: Props = $props();

  let hostEl = $state<HTMLDivElement | null>(null);
  let loading = $state(true);
  let errorMsg = $state<string | null>(null);
  let cleanup: (() => void) | null = null;
  let releaseLease: (() => void) | null = null;

  function teardown() {
    if (cleanup) {
      try {
        cleanup();
      } catch {
        // Ignore plugin settings cleanup error
      }
      cleanup = null;
    }
    if (hostEl) hostEl.replaceChildren();
    if (releaseLease) {
      releaseLease();
      releaseLease = null;
    }
  }

  onMount(() => {
    let cancelled = false;
    void (async () => {
      const lease = await pluginManager.acquire(pluginId);
      if (cancelled) {
        lease?.release();
        return;
      }
      if (!lease) {
        errorMsg = `Plugin "${pluginId}" is disabled or failed to load.`;
        loading = false;
        return;
      }
      releaseLease = () => pluginManager.release(pluginId, true);
      if (!lease.module.mountSettings || !hostEl) {
        errorMsg = `Plugin "${pluginId}" has no custom settings UI.`;
        loading = false;
        return;
      }
      try {
        const disposer = await lease.module.mountSettings(hostEl, lease.ctx);
        if (cancelled) {
          if (typeof disposer === "function") disposer();
          teardown();
          return;
        }
        if (typeof disposer === "function") cleanup = disposer;
      } catch (err) {
        errorMsg = err instanceof Error ? err.message : String(err);
      } finally {
        loading = false;
      }
    })();

    return () => {
      cancelled = true;
      teardown();
    };
  });

  onDestroy(teardown);
</script>

{#if loading}
  <p class="rn-setting-desc">Loading settings…</p>
{:else if errorMsg}
  <p class="rn-setting-desc">{errorMsg}</p>
{/if}
<div bind:this={hostEl} hidden={loading || !!errorMsg}></div>
