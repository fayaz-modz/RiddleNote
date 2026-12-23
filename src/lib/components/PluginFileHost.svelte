<script lang="ts">
  import { onDestroy, onMount, untrack } from "svelte";
  import { setSystemBarsHidden } from "$lib/api/vault";
  import { pluginManager } from "$lib/plugins/manager.svelte";
  import type { PluginContext, PluginModule } from "$lib/plugins/types";

  interface Props {
    pluginId: string;
    vaultPath: string;
    relPath: string;
    content: string;
    colorScheme: "light" | "dark";
    onChange: (next: string) => void;
    onSave: () => void;
  }

  let { pluginId, vaultPath, relPath, content, colorScheme, onChange, onSave }: Props = $props();

  let loadedModule = $state<PluginModule | null>(null);
  let loadedCtx = $state<PluginContext | null>(null);
  let errorMsg = $state<string | null>(null);
  let loading = $state(true);
  let webHostEl = $state<HTMLDivElement | null>(null);
  let releaseLease: (() => void) | null = null;
  let customEl: HTMLElement | null = null;
  let boundContext: {
    vaultPath: string;
    relPath: string;
    plugin: PluginContext;
    onChange: (next: string) => void;
    onSave: () => void;
  } | null = null;

  function unmountCustomEl() {
    if (customEl) {
      customEl.remove();
      customEl = null;
    }
    boundContext = null;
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
      loadedModule = lease.module;
      loadedCtx = lease.ctx;
      loading = false;
    })();

    return () => {
      cancelled = true;
      unmountCustomEl();
      releaseLease?.();
      releaseLease = null;
    };
  });

  $effect(() => {
    const mod = loadedModule;
    const ctx = loadedCtx;
    const host = webHostEl;
    if (!mod?.editorWebComponent || !ctx || !host) return;
    unmountCustomEl();
    const el = document.createElement(mod.editorWebComponent) as HTMLElement & {
      rnContext?: unknown;
    };
    // Freeze file path and save/change callbacks to this mounted editor instance so
    // an async unmount (e.g. React root.unmount) can never write into a newly opened tab.
    const frozen = untrack(() => ({
      vaultPath,
      relPath,
      plugin: ctx,
      onChange,
      onSave,
    }));
    boundContext = frozen;
    el.rnContext = {
      ...frozen,
      content: untrack(() => content),
      theme: untrack(() => colorScheme),
    };
    const onSaveEv = (ev: Event) => {
      const detail = (ev as CustomEvent<{ content?: string }>).detail;
      if (typeof detail?.content === "string") frozen.onChange(detail.content);
      frozen.onSave();
    };
    const onChangeEv = (ev: Event) => {
      const detail = (ev as CustomEvent<{ content?: string }>).detail;
      if (typeof detail?.content === "string") frozen.onChange(detail.content);
    };
    const onFullscreenEv = (ev: Event) => {
      const detail = (ev as CustomEvent<{ active?: boolean }>).detail;
      void setSystemBarsHidden(Boolean(detail?.active));
    };
    el.addEventListener("rn-save", onSaveEv);
    el.addEventListener("rn-change", onChangeEv);
    el.addEventListener("rn-fullscreen", onFullscreenEv);
    host.appendChild(el);
    customEl = el;
    return () => {
      el.removeEventListener("rn-save", onSaveEv);
      el.removeEventListener("rn-change", onChangeEv);
      el.removeEventListener("rn-fullscreen", onFullscreenEv);
      void setSystemBarsHidden(false);
      unmountCustomEl();
    };
  });

  $effect(() => {
    const el = customEl as (HTMLElement & { rnContext?: unknown }) | null;
    const theme = colorScheme;
    const frozen = boundContext;
    if (!el || !frozen) return;
    el.rnContext = {
      ...frozen,
      content: untrack(() => content),
      theme,
    };
  });

  onDestroy(() => {
    unmountCustomEl();
    releaseLease?.();
    releaseLease = null;
  });
</script>

{#if loading}
  <div class="rn-pane-empty">Loading plugin…</div>
{:else if errorMsg}
  <div class="rn-pane-empty">{errorMsg}</div>
{:else if loadedModule?.editorComponent && loadedCtx}
  {@const EditorComp = loadedModule.editorComponent}
  <div class="rn-plugin-web-host" data-rn-plugin-context={pluginId}>
    <EditorComp
      {vaultPath}
      {relPath}
      {content}
      {colorScheme}
      plugin={loadedCtx}
      {onChange}
      {onSave}
    />
  </div>
{:else if loadedModule?.editorWebComponent}
  <div bind:this={webHostEl} class="rn-plugin-web-host" data-rn-plugin-context={pluginId}></div>
{:else}
  <div class="rn-pane-empty">Plugin "{pluginId}" has no file editor registered.</div>
{/if}

<style>
  .rn-plugin-web-host {
    width: 100%;
    height: 100%;
    min-width: 0;
    min-height: 0;
    overflow: hidden;
    position: relative;
  }
</style>
