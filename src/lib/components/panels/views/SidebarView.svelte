<script lang="ts">
  import type { DockViewKind } from "$lib/panels/types";
  import AllProperties from "./AllProperties.svelte";
  import CollabPanel from "./CollabPanel.svelte";
  import FilePermissions from "./FilePermissions.svelte";
  import FileProperties from "./FileProperties.svelte";
  import GlobalGraph from "./GlobalGraph.svelte";
  import LinksPanel from "./LinksPanel.svelte";
  import LocalGraph from "./LocalGraph.svelte";
  import TagsPanel from "./TagsPanel.svelte";

  interface Props {
    view: DockViewKind;
  }

  let { view }: Props = $props();
</script>

{#if view === "graph"}
  <LocalGraph />
{:else if view === "global-graph"}
  <GlobalGraph />
{:else if view === "all-properties"}
  <AllProperties />
{:else if view === "file-properties"}
  <FileProperties />
{:else if view === "file-permissions"}
  <FilePermissions />
{:else if view === "collab"}
  <CollabPanel />
{:else if view === "tags"}
  <TagsPanel scope="file" />
{:else if view === "links"}
  <LinksPanel />
{/if}
