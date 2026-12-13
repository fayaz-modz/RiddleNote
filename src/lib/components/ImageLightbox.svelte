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

  const MIN_SCALE = 1;
  const MAX_SCALE = 6;

  let stageEl = $state<HTMLDivElement | null>(null);
  let scale = $state(1);
  let tx = $state(0);
  let ty = $state(0);

  let pointers = new Map<number, { x: number; y: number }>();
  let lastPinchDist = 0;
  let lastPinchMid = { x: 0, y: 0 };
  let lastTapTime = 0;

  $effect(() => {
    if (imageLightbox.open) {
      scale = 1;
      tx = 0;
      ty = 0;
      pointers.clear();
      lastPinchDist = 0;
    }
  });

  function clampScale(next: number): number {
    return Math.max(MIN_SCALE, Math.min(MAX_SCALE, next));
  }

  function zoomAt(nextScale: number, clientX: number, clientY: number, panDx = 0, panDy = 0) {
    const clamped = clampScale(nextScale);
    if (!stageEl) {
      scale = clamped;
      return;
    }
    const rect = stageEl.getBoundingClientRect();
    const px = clientX - (rect.left + rect.width / 2);
    const py = clientY - (rect.top + rect.height / 2);
    const ratio = clamped / scale;
    if (clamped <= 1) {
      scale = 1;
      tx = 0;
      ty = 0;
      return;
    }
    tx = px - (px - tx) * ratio + panDx;
    ty = py - (py - ty) * ratio + panDy;
    scale = clamped;
  }

  function resetZoom() {
    scale = 1;
    tx = 0;
    ty = 0;
  }

  function zoomByStep(factor: number) {
    if (!stageEl) {
      scale = clampScale(scale * factor);
      if (scale <= 1) resetZoom();
      return;
    }
    const rect = stageEl.getBoundingClientRect();
    zoomAt(
      scale * factor,
      rect.left + rect.width / 2,
      rect.top + rect.height / 2
    );
  }

  function onWheel(event: WheelEvent) {
    event.preventDefault();
    const factor = event.deltaY < 0 ? 1.15 : 1 / 1.15;
    zoomAt(scale * factor, event.clientX, event.clientY);
  }

  function pinchDistance(a: { x: number; y: number }, b: { x: number; y: number }) {
    return Math.hypot(b.x - a.x, b.y - a.y);
  }

  function pinchMidpoint(a: { x: number; y: number }, b: { x: number; y: number }) {
    return { x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 };
  }

  function onPointerDown(event: PointerEvent) {
    if (event.button !== 0 && event.pointerType === "mouse") return;
    (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
    pointers.set(event.pointerId, { x: event.clientX, y: event.clientY });

    if (pointers.size === 2) {
      const [a, b] = [...pointers.values()];
      lastPinchDist = pinchDistance(a, b);
      lastPinchMid = pinchMidpoint(a, b);
    } else if (pointers.size === 1) {
      const now = Date.now();
      if (now - lastTapTime < 280) {
        lastTapTime = 0;
        if (scale > 1.05) resetZoom();
        else zoomAt(2.5, event.clientX, event.clientY);
      } else {
        lastTapTime = now;
      }
    }
  }

  function onPointerMove(event: PointerEvent) {
    const prev = pointers.get(event.pointerId);
    if (!prev) return;
    const dx = event.clientX - prev.x;
    const dy = event.clientY - prev.y;
    pointers.set(event.pointerId, { x: event.clientX, y: event.clientY });

    if (pointers.size === 2) {
      const [a, b] = [...pointers.values()];
      const dist = pinchDistance(a, b);
      const mid = pinchMidpoint(a, b);
      if (lastPinchDist > 0) {
        const ratio = dist / lastPinchDist;
        zoomAt(
          scale * ratio,
          mid.x,
          mid.y,
          mid.x - lastPinchMid.x,
          mid.y - lastPinchMid.y
        );
      }
      lastPinchDist = dist;
      lastPinchMid = mid;
    } else if (pointers.size === 1 && scale > 1) {
      tx += dx;
      ty += dy;
    }
  }

  function onPointerUp(event: PointerEvent) {
    pointers.delete(event.pointerId);
    if (pointers.size < 2) {
      lastPinchDist = 0;
    }
  }

  let label = $derived(
    imageLightbox.alt.split("/").pop() || "Image preview"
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
          onclick={() => zoomByStep(1 / 1.25)}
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
          {Math.round(scale * 100)}%
        </button>
        <button
          type="button"
          class="rn-lightbox-btn"
          aria-label="Zoom in"
          title="Zoom in"
          onclick={() => zoomByStep(1.25)}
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

    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div
      class="rn-lightbox-stage"
      bind:this={stageEl}
      onwheel={onWheel}
      onpointerdown={onPointerDown}
      onpointermove={onPointerMove}
      onpointerup={onPointerUp}
      onpointercancel={onPointerUp}
    >
      {#if imageLightbox.src}
        <img
          class="rn-lightbox-img"
          src={imageLightbox.src}
          alt={imageLightbox.alt}
          draggable="false"
          style={`transform: translate(${tx}px, ${ty}px) scale(${scale});`}
        />
      {/if}
    </div>
  </DialogContent>
</Dialog>
