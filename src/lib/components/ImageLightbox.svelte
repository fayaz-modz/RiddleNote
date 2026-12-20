<script lang="ts">
  import {
    Dialog,
    DialogBackdrop,
    DialogClose,
    DialogContent,
    DialogTitle,
  } from "@ui-sdk/svelte/dialog";
  import {
    ArrowsOutSimple,
    MagnifyingGlassMinus,
    MagnifyingGlassPlus,
    X,
  } from "phosphor-svelte";
  import { imageLightbox } from "$lib/editor/imageLightbox.svelte";
  import Viewport from "$lib/components/ui/Viewport.svelte";

  let viewportRef = $state<Viewport | null>(null);
  let zoom = $state(1);
  let wasOpen = false;

  $effect(() => {
    const isOpen = imageLightbox.open;
    if (isOpen && !wasOpen) {
      zoom = 1;
      viewportRef?.reset();
    }
    wasOpen = isOpen;
  });

  function resetZoom() {
    viewportRef?.reset();
  }

  function toggleZoom() {
    if (zoom > 1.05) resetZoom();
    else viewportRef?.zoomIn(2.2);
  }

  let label = $derived(
    imageLightbox.svg
      ? imageLightbox.alt || "Mermaid diagram"
      : imageLightbox.alt.split("/").pop() || "Image preview"
  );
</script>

<Dialog bind:open={imageLightbox.open}>
  <DialogBackdrop class="rn-lightbox-backdrop" />
  <DialogContent class="rn-lightbox-content" aria-label={label}>
    <header class="rn-lightbox-bar">
      <DialogTitle class="rn-lightbox-title">{label}</DialogTitle>
      <div class="rn-lightbox-actions">
        <button
          type="button"
          class="rn-lightbox-btn"
          aria-label="Zoom out"
          title="Zoom out"
          onclick={() => viewportRef?.zoomOut(1 / 1.25)}
        >
          <MagnifyingGlassMinus size={16} />
        </button>
        <button
          type="button"
          class="rn-lightbox-btn rn-lightbox-zoom-pct"
          aria-label="Reset zoom"
          title="Reset zoom"
          onclick={resetZoom}
        >
          {Math.round(zoom * 100)}%
        </button>
        <button
          type="button"
          class="rn-lightbox-btn"
          aria-label="Zoom in"
          title="Zoom in"
          onclick={() => viewportRef?.zoomIn(1.25)}
        >
          <MagnifyingGlassPlus size={16} />
        </button>
        <button
          type="button"
          class="rn-lightbox-btn"
          aria-label="Fit to screen"
          title="Fit to screen"
          onclick={resetZoom}
        >
          <ArrowsOutSimple size={16} />
        </button>
        <DialogClose class="rn-lightbox-btn" aria-label="Close image preview">
          <X size={16} />
        </DialogClose>
      </div>
    </header>

    <div class="rn-lightbox-stage">
      {#if imageLightbox.svg || imageLightbox.src}
        <Viewport
          bind:this={viewportRef}
          minZoom={0.5}
          maxZoom={6}
          wheelZoom={true}
          ariaLabel={label}
          onViewportChange={(vp) => (zoom = vp.zoom)}
        >
          {#if imageLightbox.svg}
            <!-- svelte-ignore a11y_no_static_element_interactions -->
            <div class="rn-lightbox-svg-wrap" ondblclick={toggleZoom}>
              {@html imageLightbox.svg}
            </div>
          {:else}
            <img
              class="rn-lightbox-img"
              src={imageLightbox.src}
              alt={imageLightbox.alt}
              draggable="false"
              ondblclick={toggleZoom}
            />
          {/if}
        </Viewport>
      {/if}
    </div>
  </DialogContent>
</Dialog>
