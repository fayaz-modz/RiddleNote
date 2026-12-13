<script lang="ts">
  import { Input } from "@ui-sdk/svelte/input";
  import { Switch, SwitchThumb } from "@ui-sdk/svelte/switch";
  import { Gear, Plus, Trash, X } from "phosphor-svelte";
  import { noteLabel } from "$lib/markdown/links";
  import { getDockContext } from "$lib/panels/context";
  import type { GraphLink, GraphNode } from "$lib/panels/graphTypes";
  import ForceGraph from "./ForceGraph.svelte";
  import RangeField from "./RangeField.svelte";

  const ctx = getDockContext();
  const palette = ["#e05252", "#e0a452", "#4f9de0", "#7bd88f", "#b07de0", "#e07bb0"];

  let search = $state("");
  let showTags = $state(true);
  let showAttachments = $state(false);
  let existingOnly = $state(false);
  let showOrphans = $state(true);
  let arrows = $state(true);
  let textFade = $state(0.5);
  let nodeScale = $state(1);
  let linkScale = $state(1);
  let centerForce = $state(0.05);
  let chargeStrength = $state(-220);
  let linkDistance = $state(80);
  let animateNonce = $state(0);
  let settingsOpen = $state(true);
  let groups = $state<Array<{ query: string; color: string }>>([]);

  function groupColorForNote(path: string): string | undefined {
    const tags = ctx.index.files[path]?.tags ?? [];
    const label = noteLabel(path).toLowerCase();
    for (const group of groups) {
      const query = group.query.trim().toLowerCase();
      if (!query) continue;
      if (query.startsWith("tag:")) {
        const tag = query.slice(4).replace(/^#/, "");
        if (tags.some((entry) => entry === tag || entry.startsWith(`${tag}/`))) {
          return group.color;
        }
      } else if (query.startsWith("path:")) {
        if (path.toLowerCase().includes(query.slice(5))) return group.color;
      } else if (query.startsWith("file:")) {
        if (label.includes(query.slice(5))) return group.color;
      } else if (label.includes(query) || path.toLowerCase().includes(query)) {
        return group.color;
      }
    }
    return undefined;
  }

  function groupColorForTag(tag: string): string | undefined {
    for (const group of groups) {
      const query = group.query.trim().toLowerCase();
      if (!query) continue;
      if (query.startsWith("tag:")) {
        const wanted = query.slice(4).replace(/^#/, "");
        if (tag === wanted || tag.startsWith(`${wanted}/`)) return group.color;
      } else if (tag.includes(query)) {
        return group.color;
      }
    }
    return undefined;
  }

  const graph = $derived.by(() => {
    const paths = ctx.index.paths();
    const query = search.trim().toLowerCase();
    const matches = (path: string) =>
      !query ||
      path.toLowerCase().includes(query) ||
      noteLabel(path).toLowerCase().includes(query);

    let included = paths.filter(matches);
    if (!showOrphans) {
      included = included.filter((path) => ctx.index.neighbors(path).length > 0);
    }
    const includedSet = new Set(included);

    const nodes: GraphNode[] = [];
    const nodeIds = new Set<string>();
    const links: GraphLink[] = [];
    const linkKeys = new Set<string>();

    const addNode = (node: GraphNode) => {
      if (nodeIds.has(node.id)) return;
      nodeIds.add(node.id);
      nodes.push(node);
    };
    const addLink = (link: GraphLink) => {
      const key = `${link.source}->${link.target}`;
      if (linkKeys.has(key) || link.source === link.target) return;
      linkKeys.add(key);
      links.push(link);
    };

    for (const path of included) {
      addNode({
        id: `note:${path}`,
        label: noteLabel(path),
        kind: "note",
        target: path,
        color: groupColorForNote(path),
      });
    }

    for (const path of included) {
      const meta = ctx.index.files[path];
      for (const ref of ctx.index.outgoing(path)) {
        if (ref.resolved && includedSet.has(ref.resolved)) {
          addLink({ source: `note:${path}`, target: `note:${ref.resolved}` });
        }
      }

      if (showTags) {
        for (const tag of meta?.tags ?? []) {
          addNode({
            id: `tag:${tag}`,
            label: `#${tag}`,
            kind: "tag",
            color: groupColorForTag(tag),
          });
          addLink({ source: `note:${path}`, target: `tag:${tag}` });
        }
      }

      if (showAttachments) {
        for (const raw of meta?.links ?? []) {
          const clean = raw.split("|")[0].split("#")[0].trim().toLowerCase();
          const attachment = ctx.entries.find(
            (entry) =>
              !entry.isDir &&
              !["md", "markdown", "txt"].includes(entry.ext) &&
              (entry.relPath.toLowerCase() === clean ||
                entry.name.toLowerCase() === clean)
          );
          if (attachment) {
            addNode({
              id: `file:${attachment.relPath}`,
              label: attachment.name,
              kind: "attachment",
              target: attachment.relPath,
            });
            addLink({
              source: `note:${path}`,
              target: `file:${attachment.relPath}`,
            });
          }
        }
      }

      if (!existingOnly) {
        for (const ref of ctx.index.outgoing(path)) {
          if (ref.resolved) continue;
          addNode({ id: `ghost:${ref.target}`, label: ref.target, kind: "ghost" });
          addLink({ source: `note:${path}`, target: `ghost:${ref.target}` });
        }
      }
    }

    return { nodes, links };
  });
</script>

<div class="rn-side-panel rn-global-graph">
  <header class="rn-side-header">
    <span>Global graph</span>
    <span class="rn-side-count">{graph.nodes.length}</span>
  </header>

  <div class="rn-graph-stage">
    <div class="rn-graph">
      <ForceGraph
        nodes={graph.nodes}
        links={graph.links}
        {arrows}
        {textFade}
        {nodeScale}
        {linkScale}
        centerStrength={centerForce}
        {chargeStrength}
        {linkDistance}
        {animateNonce}
        onOpen={(path) => ctx.openNote(path)}
      />
    </div>

    <div class="rn-graph-float">
      {#if settingsOpen}
        <div class="rn-graph-float-panel">
          <div class="rn-graph-float-head">
            <span>Graph settings</span>
            <button
              type="button"
              class="rn-icon-btn"
              aria-label="Close graph settings"
              title="Close graph settings"
              onclick={() => (settingsOpen = false)}
            >
              <X size={12} />
            </button>
          </div>
          <div class="rn-graph-settings">
            <details open>
            <summary>Filters</summary>
            <div class="rn-graph-settings-body">
              <Input bind:value={search} placeholder="Search files…" aria-label="Search files" />
              <label class="rn-switch-row">
                <span>Tags</span>
                <Switch bind:checked={showTags}><SwitchThumb /></Switch>
              </label>
              <label class="rn-switch-row">
                <span>Attachments</span>
                <Switch bind:checked={showAttachments}><SwitchThumb /></Switch>
              </label>
              <label class="rn-switch-row">
                <span>Existing files only</span>
                <Switch bind:checked={existingOnly}><SwitchThumb /></Switch>
              </label>
              <label class="rn-switch-row">
                <span>Orphans</span>
                <Switch bind:checked={showOrphans}><SwitchThumb /></Switch>
              </label>
            </div>
          </details>

          <details>
            <summary>Groups</summary>
            <div class="rn-graph-settings-body">
              {#each groups as group, index (index)}
                <div class="rn-group-row">
                  <Input bind:value={group.query} placeholder="tag:#life or path:folder" aria-label="Group query" />
                  <input
                    class="rn-color-input"
                    type="color"
                    bind:value={group.color}
                    aria-label="Group color"
                  />
                  <button
                    type="button"
                    class="rn-icon-btn"
                    aria-label="Remove group"
                    onclick={() => (groups = groups.filter((_, i) => i !== index))}
                  >
                    <X size={12} />
                  </button>
                </div>
              {/each}
              <button
                type="button"
                class="rn-sel-btn"
                onclick={() =>
                  groups = [
                    ...groups,
                    { query: "tag:", color: palette[groups.length % palette.length] },
                  ]}
              >
                <Plus size={12} />
                <span>New group</span>
              </button>
            </div>
          </details>

          <details>
            <summary>Display</summary>
            <div class="rn-graph-settings-body">
              <label class="rn-switch-row">
                <span>Arrows</span>
                <Switch bind:checked={arrows}><SwitchThumb /></Switch>
              </label>
              <RangeField label="Text fade threshold" value={textFade} min={0} max={2} step={0.05} onchange={(value) => (textFade = value)} />
              <RangeField label="Node size" value={nodeScale} min={0.4} max={2.5} step={0.05} onchange={(value) => (nodeScale = value)} />
              <RangeField label="Link thickness" value={linkScale} min={0.4} max={3} step={0.05} onchange={(value) => (linkScale = value)} />
              <button type="button" class="rn-sel-btn" onclick={() => (animateNonce += 1)}>
                Animate
              </button>
            </div>
          </details>

          <details>
            <summary>Forces</summary>
            <div class="rn-graph-settings-body">
              <RangeField label="Center force" value={centerForce} min={0} max={0.4} step={0.01} onchange={(value) => (centerForce = value)} />
              <RangeField label="Charge" value={chargeStrength} min={-600} max={-40} step={10} onchange={(value) => (chargeStrength = value)} />
              <RangeField label="Link distance" value={linkDistance} min={30} max={180} step={5} onchange={(value) => (linkDistance = value)} />
            </div>
            </details>
          </div>
        </div>
      {:else}
        <button
          type="button"
          class="rn-icon-btn rn-graph-float-toggle"
          aria-label="Open graph settings"
          title="Open graph settings"
          onclick={() => (settingsOpen = true)}
        >
          <Gear size={15} />
        </button>
      {/if}
    </div>
  </div>

  <div class="rn-graph-legend">
    {#each groups as group (group.query + group.color)}
      <span class="rn-graph-legend-item">
        <span class="rn-graph-dot" style={`background:${group.color}`}></span>
        {group.query || "empty"}
      </span>
    {/each}
  </div>
</div>
