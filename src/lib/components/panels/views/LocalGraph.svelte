<script lang="ts">
  import { noteLabel } from "$lib/markdown/links";
  import { getDockContext } from "$lib/panels/context";
  import type { GraphLink, GraphNode } from "$lib/panels/graphTypes";
  import ForceGraph from "./ForceGraph.svelte";

  const ctx = getDockContext();
  const activePath = $derived(ctx.activeNotePath);

  const graph = $derived.by(() => {
    const nodes: GraphNode[] = [];
    const links: GraphLink[] = [];
    const center = activePath;
    if (!center) return { nodes, links };

    nodes.push({
      id: `note:${center}`,
      label: noteLabel(center),
      kind: "center",
      target: center,
    });
    for (const path of ctx.index.neighbors(center).slice(0, 30)) {
      nodes.push({
        id: `note:${path}`,
        label: noteLabel(path),
        kind: "note",
        target: path,
      });
      links.push({ source: `note:${center}`, target: `note:${path}` });
    }
    for (const tag of ctx.index.tags(center).slice(0, 20)) {
      nodes.push({ id: `tag:${tag}`, label: `#${tag}`, kind: "tag" });
      links.push({ source: `note:${center}`, target: `tag:${tag}` });
    }
    return { nodes, links };
  });
</script>

<div class="rn-side-panel">
  <header class="rn-side-header">
    <span>Local graph</span>
    <span class="rn-side-count">{graph.nodes.length}</span>
  </header>
  {#if !activePath}
    <div class="rn-side-empty"><p>Open a note to see its graph.</p></div>
  {:else}
    <div class="rn-graph">
      <ForceGraph
        nodes={graph.nodes}
        links={graph.links}
        arrows={true}
        textFade={0.55}
        onOpen={(path) => ctx.openNote(path)}
      />
    </div>
    <p class="rn-graph-hint">
      Drag nodes to rearrange, scroll to zoom. Click a note to open it.
    </p>
  {/if}
</div>
