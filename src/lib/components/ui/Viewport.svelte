<script lang="ts">
  import { onDestroy, type Snippet } from "svelte";
  import { createViewport, type Viewport as ViewportValue } from "@ui-sdk/core";

  interface Props {
    minZoom?: number;
    maxZoom?: number;
    wheelZoom?: boolean;
    clampPan?: boolean;
    class?: string;
    ariaLabel?: string;
    onViewportChange?: (vp: ViewportValue) => void;
    children: Snippet;
  }

  let {
    minZoom = 0.25,
    maxZoom = 6,
    wheelZoom = false,
    clampPan = true,
    class: className = "",
    ariaLabel = "Zoomable viewport",
    onViewportChange,
    children,
  }: Props = $props();

  let frameEl = $state<HTMLDivElement | null>(null);
  let vp = $state<ViewportValue>({ x: 0, y: 0, zoom: 1 });
  const cleanups: Array<() => void> = [];

  function clampViewport(next: ViewportValue): ViewportValue {
    if (!clampPan || !frameEl) return { ...next };
    const w = frameEl.clientWidth;
    const h = frameEl.clientHeight;
    if (w <= 0 || h <= 0) return { ...next };
    const cx = (w - w * next.zoom) / 2;
    const cy = (h - h * next.zoom) / 2;
    if (next.zoom <= 1) {
      return { x: cx, y: cy, zoom: next.zoom };
    }
    const content = frameEl.querySelector<Element>("img, svg");
    let contentW = w;
    let contentH = h;
    if (content instanceof HTMLImageElement) {
      if (content.offsetWidth > 0) {
        contentW = content.offsetWidth;
        contentH = content.offsetHeight;
      }
    } else if (content) {
      // SVG has no offsetWidth; undo the world transform to get its layout box.
      const r = content.getBoundingClientRect();
      const scale = vp.zoom || 1;
      if (r.width > 0 && r.height > 0) {
        contentW = r.width / scale;
        contentH = r.height / scale;
      }
    }
    const maxPanX = Math.max(0, (contentW * next.zoom - w) / 2) + 120;
    const maxPanY = Math.max(0, (contentH * next.zoom - h) / 2) + 120;
    return {
      x: Math.max(cx - maxPanX, Math.min(cx + maxPanX, next.x)),
      y: Math.max(cy - maxPanY, Math.min(cy + maxPanY, next.y)),
      zoom: next.zoom,
    };
  }

  const viewport = createViewport(
    {
      store: {
        get: () => ({ viewport: vp }),
        set: (patch: { viewport?: ViewportValue }) => {
          if (patch.viewport) {
            vp = clampViewport(patch.viewport);
            onViewportChange?.(vp);
          }
        },
        subscribe: () => () => {},
        raw: () => ({ viewport: vp }),
      } as never,
      onDestroy: (fn: () => void) => {
        cleanups.push(fn);
      },
    },
    {
      key: "viewport",
      surface: () => frameEl,
      minZoom: () => minZoom,
      maxZoom: () => maxZoom,
      set: (value) => {
        vp = clampViewport(value);
        onViewportChange?.(vp);
        return true;
      },
    }
  );

  onDestroy(() => {
    for (const fn of cleanups) fn();
  });

  $effect(() => {
    const el = frameEl;
    if (!el) return;
    const unbindPan = viewport.bindPan(el);
    const onWheel = (e: WheelEvent) => {
      if (wheelZoom && !e.ctrlKey && !e.metaKey) {
        if (e.cancelable) e.preventDefault();
        const factor = e.deltaY < 0 ? 1.15 : 1 / 1.15;
        viewport.zoomBy(factor, { x: e.clientX, y: e.clientY }, { reason: "wheel", event: e });
        return;
      }
      viewport.wheel(e);
    };
    el.addEventListener("wheel", onWheel, { passive: false });

    let prevW = el.clientWidth;
    let prevH = el.clientHeight;
    const ro = new ResizeObserver(() => {
      const nextW = el.clientWidth;
      const nextH = el.clientHeight;
      if (prevW > 0 && prevH > 0 && (nextW !== prevW || nextH !== prevH)) {
        const dx = (nextW - prevW) / 2;
        const dy = (nextH - prevH) / 2;
        vp = clampViewport({
          x: vp.x + dx * (1 - vp.zoom),
          y: vp.y + dy * (1 - vp.zoom),
          zoom: vp.zoom,
        });
        onViewportChange?.(vp);
      }
      prevW = nextW;
      prevH = nextH;
    });
    ro.observe(el);

    return () => {
      ro.disconnect();
      el.removeEventListener("wheel", onWheel);
      unbindPan();
    };
  });

  export function zoomIn(factor = 1.25) {
    viewport.zoomBy(factor);
  }
  export function zoomOut(factor = 1 / 1.25) {
    viewport.zoomBy(factor);
  }
  export function reset() {
    viewport.setViewport({ x: 0, y: 0, zoom: 1 }, { reason: "imperative" });
  }
  export function getZoom(): number {
    return viewport.get().zoom;
  }
  export function setViewport(next: ViewportValue) {
    viewport.setViewport(next, { reason: "imperative" });
  }
</script>

<!-- svelte-ignore a11y_no_noninteractive_tabindex -->
<!-- svelte-ignore a11y_no_static_element_interactions -->
<div
  bind:this={frameEl}
  class={`rn-ui-viewport-frame ${className}`.trim()}
  tabindex="0"
  aria-label={ariaLabel}
  onpointerdown={(e) => viewport.pointerdown(e)}
  onkeydown={(e) => viewport.keydown(e)}
>
  <div
    class="rn-ui-viewport-world"
    style={`transform: translate(${vp.x}px, ${vp.y}px) scale(${vp.zoom});`}
  >
    {@render children()}
  </div>
</div>

<style>
  .rn-ui-viewport-frame {
    position: relative;
    width: 100%;
    height: 100%;
    overflow: clip;
    touch-action: none;
    user-select: none;
    -webkit-user-select: none;
    outline: none;
  }
  :global(.rn-ui-viewport-frame[data-panning]) {
    cursor: grabbing;
  }
  .rn-ui-viewport-world {
    position: absolute;
    inset: 0;
    display: flex;
    align-items: center;
    justify-content: center;
    transform-origin: 0 0;
  }
</style>
