<script lang="ts">
  import { onDestroy, onMount } from "svelte";
  import { pluginManager } from "$lib/plugins/manager.svelte";
  import type { PluginViewContext } from "$lib/plugins/types";

  interface Props {
    pluginId: string;
    viewId: string;
    vaultPath: string;
    colorScheme: "light" | "dark";
    openFile: (relPath: string) => void;
    onTitleChange?: (title: string) => void;
  }

  let { pluginId, viewId, vaultPath, colorScheme, openFile, onTitleChange }: Props = $props();

  let hostEl = $state<HTMLDivElement | null>(null);
  let loading = $state(true);
  let errorMsg = $state<string | null>(null);
  let cleanupView: (() => void) | null = null;
  let releaseLease: (() => void) | null = null;
  const themeListeners = new Set<(theme: "light" | "dark") => void>();

  function teardown() {
    if (cleanupView) {
      try {
        cleanupView();
      } catch {
        // Ignore plugin cleanup errors during unmount
      }
      cleanupView = null;
    }
    if (hostEl) hostEl.replaceChildren();
    if (releaseLease) {
      releaseLease();
      releaseLease = null;
    }
  }

  $effect(() => {
    const theme = colorScheme;
    for (const cb of themeListeners) cb(theme);
  });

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

      const container = hostEl;
      if (!container) {
        loading = false;
        return;
      }

      const viewCtx: PluginViewContext = {
        viewId,
        vaultPath,
        theme: colorScheme,
        plugin: lease.ctx,
        openFile,
        setTitle: onTitleChange,
        onThemeChange: (cb) => {
          themeListeners.add(cb);
          return () => themeListeners.delete(cb);
        },
      };

      try {
        if (lease.module.mountView) {
          const disposer = await lease.module.mountView(container, viewCtx);
          if (cancelled) {
            if (typeof disposer === "function") disposer();
            teardown();
            return;
          }
          if (typeof disposer === "function") cleanupView = disposer;
        } else if (lease.module.viewWebComponent) {
          const el = document.createElement(lease.module.viewWebComponent) as HTMLElement & {
            rnContext?: PluginViewContext;
          };
          el.rnContext = viewCtx;
          container.appendChild(el);
          cleanupView = () => el.remove();
        } else {
          errorMsg = `Plugin "${pluginId}" does not export mountView or viewWebComponent.`;
        }
      } catch (err) {
        errorMsg = err instanceof Error ? err.message : String(err);
      } finally {
        loading = false;
      }
    })();

    return () => {
      cancelled = true;
      themeListeners.clear();
      teardown();
    };
  });

  onDestroy(() => {
    themeListeners.clear();
    teardown();
  });
</script>

<div class="rn-plugin-view-wrap" data-rn-plugin-context={pluginId}>
  {#if loading}
    <div class="rn-pane-empty">Loading view…</div>
  {:else if errorMsg}
    <div class="rn-pane-empty">{errorMsg}</div>
  {/if}
  <div class="rn-plugin-view-host" bind:this={hostEl} hidden={loading || !!errorMsg}></div>
</div>

<style>
  .rn-plugin-view-wrap {
    display: flex;
    flex-direction: column;
    width: 100%;
    height: 100%;
    min-height: 0;
  }
  .rn-plugin-view-host {
    flex: 1 1 0%;
    min-width: 0;
    min-height: 0;
    overflow: auto;
  }
</style>
