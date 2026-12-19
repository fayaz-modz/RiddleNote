<script lang="ts">
  import {
    ArrowsOutSimple,
    CornersOut,
    MagnifyingGlassMinus,
    MagnifyingGlassPlus,
  } from "phosphor-svelte";
  import { untrack } from "svelte";
  import { readVaultBinaryDataUrl } from "$lib/api/vault";
  import { openImageLightbox } from "$lib/editor/imageLightbox.svelte";
  import Viewport from "$lib/components/ui/Viewport.svelte";

  interface Props {
    vaultPath: string;
    relPath: string;
  }

  let { vaultPath, relPath }: Props = $props();

  let src = $state<string | null>(null);
  let error = $state<string | null>(null);
  let zoom = $state(1);
  let viewportRef = $state<Viewport | null>(null);

  const ext = $derived(relPath.split(".").pop()?.toLowerCase() ?? "");
  const kind = $derived(
    ["png", "jpg", "jpeg", "gif", "webp", "avif", "bmp", "ico"].includes(ext)
      ? "image"
      : ["mp4", "webm", "mov", "m4v", "ogv"].includes(ext)
        ? "video"
        : "audio"
  );
  const name = $derived(relPath.split("/").pop() ?? relPath);

  function resetView() {
    viewportRef?.reset();
  }

  $effect(() => {
    const vp = vaultPath;
    const rp = relPath;
    if (!vp || !rp) return;
    let cancelled = false;
    src = null;
    error = null;
    zoom = 1;
    untrack(() => viewportRef?.reset());
    void readVaultBinaryDataUrl(vp, rp)
      .then((url) => {
        if (!cancelled) src = url;
      })
      .catch((err) => {
        if (!cancelled) error = String(err);
      });
    return () => {
      cancelled = true;
    };
  });
</script>

<div class="rn-media-viewer">
  {#if kind === "image" && src}
    <div class="rn-media-toolbar" role="toolbar" aria-label="Image viewer controls">
      <span class="rn-media-title" title={name}>{name}</span>
      <div class="rn-media-actions">
        <button
          type="button"
          class="rn-media-btn"
          title="Zoom out"
          aria-label="Zoom out"
          onclick={() => viewportRef?.zoomOut(1 / 1.25)}
        >
          <MagnifyingGlassMinus size={15} />
        </button>
        <button
          type="button"
          class="rn-media-btn rn-media-pct"
          title="Reset zoom"
          aria-label="Reset zoom"
          onclick={resetView}
        >
          {Math.round(zoom * 100)}%
        </button>
        <button
          type="button"
          class="rn-media-btn"
          title="Zoom in"
          aria-label="Zoom in"
          onclick={() => viewportRef?.zoomIn(1.25)}
        >
          <MagnifyingGlassPlus size={15} />
        </button>
        <button
          type="button"
          class="rn-media-btn"
          title="Fit to pane"
          aria-label="Fit to pane"
          onclick={resetView}
        >
          <ArrowsOutSimple size={15} />
        </button>
        <button
          type="button"
          class="rn-media-btn"
          title="Fullscreen"
          aria-label="Fullscreen"
          onclick={() => {
            if (src) openImageLightbox(src, name);
          }}
        >
          <CornersOut size={15} />
        </button>
      </div>
    </div>
  {/if}

  <div class="rn-media-stage">
    {#if error}
      <p class="rn-media-error">Could not load {name}: {error}</p>
    {:else if !src}
      <p class="rn-media-loading">Loading {name}…</p>
    {:else if kind === "image"}
      <Viewport
        bind:this={viewportRef}
        minZoom={0.5}
        maxZoom={6}
        ariaLabel={name}
        onViewportChange={(vp) => (zoom = vp.zoom)}
      >
        <!-- svelte-ignore a11y_click_events_have_key_events -->
        <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
        <img
          class="rn-media-img"
          {src}
          alt={name}
          draggable="false"
          ondblclick={() => {
            if (zoom > 1.05) resetView();
            else viewportRef?.zoomIn(2);
          }}
          onclick={() => {
            if (zoom <= 1.01 && src) openImageLightbox(src, name);
          }}
        />
      </Viewport>
    {:else if kind === "video"}
      <!-- svelte-ignore a11y_media_has_caption -->
      <video class="rn-media-video" {src} controls playsinline></video>
    {:else}
      <div class="rn-media-audio-wrap">
        <div class="rn-media-audio-name">{name}</div>
        <audio class="rn-media-audio" {src} controls></audio>
      </div>
    {/if}
  </div>
</div>

<style>
  .rn-media-viewer {
    position: relative;
    display: flex;
    flex-direction: column;
    width: 100%;
    height: 100%;
    min-height: 0;
    overflow: hidden;
    background: var(--ui-background);
  }
  .rn-media-toolbar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 8px 12px;
    border-bottom: 1px solid var(--ui-border);
    background: var(--ui-background);
    flex-shrink: 0;
  }
  .rn-media-title {
    font-size: 0.8rem;
    font-weight: 500;
    color: var(--ui-foreground);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    min-width: 0;
  }
  .rn-media-actions {
    display: flex;
    align-items: center;
    gap: 4px;
    flex-shrink: 0;
  }
  .rn-media-btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    min-width: 30px;
    height: 30px;
    padding: 0 7px;
    border: 1px solid transparent;
    border-radius: 6px;
    background: transparent;
    color: var(--ui-foreground);
    font: inherit;
    font-size: 0.74rem;
    cursor: pointer;
    -webkit-tap-highlight-color: transparent;
  }
  @media (hover: hover) {
    .rn-media-btn:hover {
      background: var(--ui-accent);
      color: var(--ui-accent-foreground);
    }
  }
  .rn-media-pct {
    min-width: 3.4rem;
    font-variant-numeric: tabular-nums;
  }
  .rn-media-stage {
    flex: 1;
    min-height: 0;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 20px;
    overflow: hidden;
    overscroll-behavior: contain;
    box-sizing: border-box;
  }
  .rn-media-img {
    max-width: 100%;
    max-height: 100%;
    object-fit: contain;
    border-radius: 6px;
    outline: 1px solid oklch(0 0 0 / 0.1);
    outline-offset: -1px;
    cursor: zoom-in;
  }
  :global([data-color-scheme="dark"]) .rn-media-img {
    outline-color: oklch(1 0 0 / 0.1);
  }
  .rn-media-video {
    max-width: 100%;
    max-height: 100%;
    border-radius: 6px;
    outline: 1px solid oklch(0 0 0 / 0.1);
    outline-offset: -1px;
  }
  .rn-media-audio-wrap {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 12px;
    width: min(460px, 100%);
  }
  .rn-media-audio-name {
    font-size: 0.9rem;
    color: var(--ui-foreground);
    word-break: break-word;
    text-align: center;
  }
  .rn-media-audio {
    width: 100%;
  }
  .rn-media-loading,
  .rn-media-error {
    color: var(--ui-muted-foreground);
    font-size: 0.85rem;
  }
  @media (max-width: 640px) {
    .rn-media-toolbar {
      padding: 6px 8px;
    }
    .rn-media-btn {
      min-width: 36px;
      height: 36px;
    }
    .rn-media-stage {
      padding: 12px;
    }
  }
</style>
