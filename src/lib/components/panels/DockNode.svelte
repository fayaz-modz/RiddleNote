<script lang="ts">
  import type { Snippet } from "svelte";
  import { getDockContext } from "$lib/panels/context";
  import type { LayoutNode } from "$lib/panels/types";
  import DockNode from "./DockNode.svelte";
  import DockPane from "./DockPane.svelte";

  interface Props {
    node: LayoutNode;
    headerLead?: Snippet<[string]>;
    headerTrail?: Snippet<[string]>;
  }

  let { node, headerLead, headerTrail }: Props = $props();
  const ctx = getDockContext();

  let splitEl = $state<HTMLDivElement | null>(null);
  let draggingIndex = $state<number | null>(null);

  function startResize(event: PointerEvent, index: number) {
    if (node.type !== "split" || !splitEl) return;
    event.preventDefault();
    const el = splitEl;
    const isHorizontal = node.orientation === "horizontal";
    const rect = el.getBoundingClientRect();
    const total = isHorizontal ? rect.width : rect.height;
    if (total <= 0) return;

    const startPos = isHorizontal ? event.clientX : event.clientY;
    const startSizes = [...node.sizes];
    const minPct = 8;
    draggingIndex = index;
    const target = event.currentTarget as HTMLElement;
    target.setPointerCapture(event.pointerId);

    const onMove = (e: PointerEvent) => {
      const curPos = isHorizontal ? e.clientX : e.clientY;
      const deltaPct = ((curPos - startPos) / total) * 100;
      const a = startSizes[index] + deltaPct;
      const b = startSizes[index + 1] - deltaPct;
      if (a < minPct || b < minPct) return;
      const next = [...startSizes];
      next[index] = a;
      next[index + 1] = b;
      ctx.layout.setSizes(node.id, next);
    };

    const onUp = () => {
      draggingIndex = null;
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      window.removeEventListener("pointercancel", onUp);
    };

    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    window.addEventListener("pointercancel", onUp);
  }
</script>

{#if node.type === "pane"}
  <DockPane pane={node} {headerLead} {headerTrail} />
{:else}
  <div
    bind:this={splitEl}
    class="rn-dock-split"
    data-orientation={node.orientation}
    data-dragging={draggingIndex !== null}
  >
    {#each node.children as child, index (child.id)}
      {@const total = node.sizes.reduce((a, b) => a + b, 0) || node.children.length}
      {@const pct = ((node.sizes[index] ?? total / node.children.length) / total) * 100}
      <div
        class="rn-dock-child"
        data-rn-child-id={child.id}
        style={`flex: ${pct} 1 0%;`}
      >
        <DockNode node={child} {headerLead} {headerTrail} />
      </div>
      {#if index < node.children.length - 1}
        <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
        <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
        <div
          class="rn-dock-handle"
          role="separator"
          tabindex="-1"
          aria-orientation={node.orientation === "horizontal" ? "vertical" : "horizontal"}
          aria-label="Resize panels"
          data-orientation={node.orientation}
          data-dragging={draggingIndex === index}
          onpointerdown={(e) => startResize(e, index)}
        ></div>
      {/if}
    {/each}
  </div>
{/if}
