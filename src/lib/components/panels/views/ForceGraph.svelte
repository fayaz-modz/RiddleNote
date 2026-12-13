<script lang="ts">
  import { onDestroy } from "svelte";
  import { drag } from "d3-drag";
  import {
    forceCenter,
    forceCollide,
    forceLink,
    forceManyBody,
    forceSimulation,
    forceX,
    forceY,
    type SimulationLinkDatum,
    type SimulationNodeDatum,
  } from "d3-force";
  import { select } from "d3-selection";
  import { Crosshair } from "phosphor-svelte";
  import "d3-transition";
  import { zoom, zoomIdentity } from "d3-zoom";
  import type { GraphLink, GraphNode } from "$lib/panels/graphTypes";

  interface Props {
    nodes: GraphNode[];
    links: GraphLink[];
    arrows?: boolean;
    textFade?: number;
    nodeScale?: number;
    linkScale?: number;
    chargeStrength?: number;
    linkDistance?: number;
    centerStrength?: number;
    animateNonce?: number;
    onOpen?: (target: string) => void;
  }

  let {
    nodes,
    links,
    arrows = true,
    textFade = 0.5,
    nodeScale = 1,
    linkScale = 1,
    chargeStrength = -220,
    linkDistance = 80,
    centerStrength = 0.05,
    animateNonce = 0,
    onOpen,
  }: Props = $props();

  interface SimNode extends SimulationNodeDatum, GraphNode {}
  interface SimLink extends SimulationLinkDatum<SimNode> {
    value?: number;
  }

  let hostEl = $state<HTMLDivElement | null>(null);
  let markerCounter = 0;
  let lastKey = "";
  let dispose: (() => void) | null = null;
  let resetView: (() => void) | null = null;

  onDestroy(() => dispose?.());

  function radius(node: GraphNode): number {
    if (node.kind === "center") return 10;
    if (node.kind === "tag") return 5;
    if (node.kind === "attachment") return 4;
    if (node.kind === "ghost") return 4;
    return 7;
  }

  $effect(() => {
    const host = hostEl;
    const inputNodes = nodes;
    const inputLinks = links;
    const nodeSize = nodeScale;
    const edgeSize = linkScale;
    const showArrows = arrows;
    const fadeThreshold = textFade;
    const charge = chargeStrength;
    const distance = linkDistance;
    const gravity = centerStrength;
    void animateNonce;
    if (!host) return;

    const key = JSON.stringify([
      inputNodes,
      inputLinks,
      showArrows,
      fadeThreshold,
      nodeSize,
      edgeSize,
      charge,
      distance,
      gravity,
      animateNonce,
    ]);
    if (key === lastKey) return;
    lastKey = key;
    dispose?.();

    let width = Math.max(host.clientWidth, 200);
    let boxHeight = Math.max(host.clientHeight, 200);
    let userInteracted = false;
    const simNodes: SimNode[] = inputNodes.map((node) => ({ ...node }));
    const simLinks: SimLink[] = inputLinks.map((link) => ({ ...link }));
    markerCounter += 1;
    const markerId = `rn-force-arrow-${markerCounter}`;

    const svg = select(host)
      .append("svg")
      .attr("class", "rn-force-svg")
      .attr("width", "100%")
      .attr("height", "100%")
      .attr("viewBox", [0, 0, width, boxHeight])
      .attr("role", "img")
      .attr("aria-label", "Link graph");

    if (showArrows) {
      svg
        .append("defs")
        .append("marker")
        .attr("id", markerId)
        .attr("viewBox", "0 0 10 10")
        .attr("refX", 12)
        .attr("refY", 5)
        .attr("markerWidth", 5)
        .attr("markerHeight", 5)
        .attr("orient", "auto-start-reverse")
        .append("path")
        .attr("d", "M 0 0 L 10 5 L 0 10 z")
        .attr("class", "rn-force-arrow");
    }

    const root = svg.append("g");

    const simulation = forceSimulation(simNodes)
      .force(
        "link",
        forceLink<SimNode, SimLink>(simLinks)
          .id((node) => node.id)
          .distance(distance)
          .strength(0.5)
      )
      .force("charge", forceManyBody<SimNode>().strength(charge))
      .force("center", forceCenter(width / 2, boxHeight / 2))
      .force("x", forceX<SimNode>(width / 2).strength(gravity))
      .force("y", forceY<SimNode>(boxHeight / 2).strength(gravity))
      .force(
        "collide",
        forceCollide<SimNode>().radius((node) => radius(node) * nodeSize + 16)
      );

    for (const node of simNodes) {
      if (node.kind === "center") {
        node.fx = width / 2;
        node.fy = boxHeight / 2;
      }
    }

    const link = root
      .append("g")
      .attr("class", "rn-force-links")
      .selectAll("line")
      .data(simLinks)
      .join("line")
      .attr("class", "rn-force-link")
      .attr("stroke-width", Math.max(1, edgeSize))
      .attr("marker-end", showArrows ? `url(#${markerId})` : null);

    const node = root
      .append("g")
      .attr("class", "rn-force-nodes")
      .selectAll<SVGGElement, SimNode>("g")
      .data(simNodes)
      .join("g")
      .attr("class", "rn-force-node")
      .attr("data-kind", (d) => d.kind)
      .attr("role", (d) => (d.kind === "tag" ? "img" : "button"))
      .attr("tabindex", (d) => (d.kind === "tag" ? -1 : 0))
      .attr("aria-label", (d) => d.label)
      .on("click", (_event, d) => {
        if (d.kind !== "tag" && d.target) onOpen?.(d.target);
      });

    node
      .append("circle")
      .attr("r", (d) => radius(d) * nodeSize)
      .attr("fill", (d) => d.color ?? null);

    node
      .append("text")
      .attr("y", (d) => radius(d) * nodeSize + 11)
      .attr("text-anchor", "middle")
      .text((d) => d.label)
      .style("opacity", fadeThreshold > 1 ? 0 : 1);

    node.call(
      drag<SVGGElement, SimNode>()
        .on("start", (event, d) => {
          userInteracted = true;
          if (!event.active) simulation.alphaTarget(0.3).restart();
          d.fx = d.x;
          d.fy = d.y;
        })
        .on("drag", (event, d) => {
          d.fx = event.x;
          d.fy = event.y;
        })
        .on("end", (event, d) => {
          if (!event.active) simulation.alphaTarget(0);
          if (d.kind === "center") {
            d.fx = width / 2;
            d.fy = boxHeight / 2;
          } else {
            d.fx = null;
            d.fy = null;
          }
        })
    );

    const zoomBehavior = zoom<SVGSVGElement, unknown>()
      .scaleExtent([0.25, 4])
      .on("zoom", (event) => {
        root.attr("transform", event.transform.toString());
        node
          .select("text")
          .style("opacity", event.transform.k < fadeThreshold ? 0 : 1);
        if (event.sourceEvent) userInteracted = true;
      });
    svg.call(zoomBehavior);

    /** Frame all nodes (and their labels) inside the current panel size. */
    function fitToView(animate = false) {
      if (simNodes.length === 0) return;
      let minX = Infinity;
      let minY = Infinity;
      let maxX = -Infinity;
      let maxY = -Infinity;
      for (const entry of simNodes) {
        const padding = radius(entry) * nodeSize + 26;
        const x = entry.x ?? width / 2;
        const y = entry.y ?? boxHeight / 2;
        minX = Math.min(minX, x - padding);
        maxX = Math.max(maxX, x + padding);
        minY = Math.min(minY, y - padding);
        maxY = Math.max(maxY, y + padding);
      }
      const boundsWidth = Math.max(maxX - minX, 1);
      const boundsHeight = Math.max(maxY - minY, 1);
      const scale = Math.max(
        0.25,
        Math.min(width / boundsWidth, boxHeight / boundsHeight, 2)
      );
      const transform = zoomIdentity
        .translate(
          width / 2 - (scale * (minX + maxX)) / 2,
          boxHeight / 2 - (scale * (minY + maxY)) / 2
        )
        .scale(scale);
      if (animate) {
        svg.transition().duration(220).call(zoomBehavior.transform, transform);
      } else {
        svg.call(zoomBehavior.transform, transform);
      }
    }

    resetView = () => {
      userInteracted = false;
      fitToView(true);
    };

    simulation.on("tick", () => {
      link
        .attr("x1", (d) => (d.source as SimNode).x ?? 0)
        .attr("y1", (d) => (d.source as SimNode).y ?? 0)
        .attr("x2", (d) => (d.target as SimNode).x ?? 0)
        .attr("y2", (d) => (d.target as SimNode).y ?? 0);
      node.attr(
        "transform",
        (d) => `translate(${d.x ?? 0}, ${d.y ?? 0})`
      );
    });
    // Fit once the layout settles (and on resize) instead of chasing every
    // tick, which made the viewport jitter while physics was running.
    simulation.on("end", () => {
      if (!userInteracted) fitToView(true);
    });

    function resize(nextWidth: number, nextHeight: number) {
      if (
        Math.abs(nextWidth - width) < 1 &&
        Math.abs(nextHeight - boxHeight) < 1
      ) {
        return;
      }
      width = nextWidth;
      boxHeight = nextHeight;
      svg.attr("viewBox", [0, 0, width, boxHeight]);
      simulation
        .force("center", forceCenter(width / 2, boxHeight / 2))
        .force("x", forceX<SimNode>(width / 2).strength(gravity))
        .force("y", forceY<SimNode>(boxHeight / 2).strength(gravity));
      for (const entry of simNodes) {
        if (entry.kind === "center") {
          entry.fx = width / 2;
          entry.fy = boxHeight / 2;
        }
      }
      simulation.alpha(0.35).restart();
    }

    const observer = new ResizeObserver((entries) => {
      const rect = entries[0]?.contentRect;
      if (!rect) return;
      resize(Math.max(rect.width, 200), Math.max(rect.height, 200));
    });
    observer.observe(host);

    dispose = () => {
      resetView = null;
      observer.disconnect();
      simulation.stop();
      svg.remove();
    };
  });
</script>

<div class="rn-force-host" bind:this={hostEl}>
  <button
    type="button"
    class="rn-icon-btn rn-force-reset"
    title="Reset view"
    aria-label="Reset graph view"
    onclick={() => resetView?.()}
  >
    <Crosshair size={14} />
  </button>
</div>
