<script lang="ts">
  import type { Snippet } from "svelte";
  import {
    Resizable,
    ResizableHandle,
    ResizablePanel,
  } from "@ui-sdk/svelte/resizable";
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
</script>

{#if node.type === "pane"}
  <DockPane pane={node} {headerLead} {headerTrail} />
{:else}
  <Resizable
    class="rn-dock-split"
    orientation={node.orientation}
    layout={node.sizes}
    onLayoutChange={(sizes) => ctx.layout.setSizes(node.id, sizes)}
  >
    {#each node.children as child, index (child.id)}
      <ResizablePanel id={child.id} minSize={8}>
        <DockNode node={child} {headerLead} {headerTrail} />
      </ResizablePanel>
      {#if index < node.children.length - 1}
        <ResizableHandle aria-label="Resize panels" />
      {/if}
    {/each}
  </Resizable>
{/if}
