<script lang="ts">
  import { CaretDown, CaretRight, PushPin } from "phosphor-svelte";
  import {
    getPinnedTagList,
    loadPinnedTagsFile,
    savePinnedTagsFile,
    type PinnedTagsFile,
  } from "$lib/api/tagIndex";
  import { noteLabel } from "$lib/markdown/links";
  import type { TagTreeNode } from "$lib/markdown/vaultIndex.svelte";
  import { getDockContext } from "$lib/panels/context";

  const ctx = getDockContext();

  interface Props {
    scope?: "vault" | "file";
  }
  let { scope = "vault" }: Props = $props();

  let expanded = $state<Set<string>>(new Set());
  let orphansOpen = $state(true);
  let pinnedFile = $state<PinnedTagsFile>({ tags: {} });

  const fileTags = $derived(
    scope === "file" ? ctx.index.tags(ctx.activeNotePath) : []
  );
  const tree = $derived(ctx.index.tagTree());
  const orphans = $derived(ctx.index.orphanTags());
  const allGroups = $derived(ctx.index.tagGroups());
  const countMap = $derived(new Map(allGroups.map((g) => [g.tag, g.notes])));

  const pinnedSet = $derived(new Set(getPinnedTagList(pinnedFile)));
  const pinnedTags = $derived(
    getPinnedTagList(pinnedFile)
      .map((tag) => ({ tag, notes: countMap.get(tag) ?? [] }))
      .sort((a, b) => b.notes.length - a.notes.length || a.tag.localeCompare(b.tag))
  );

  $effect(() => {
    const vp = ctx.vaultPath;
    if (!vp) return;
    let cancelled = false;
    void loadPinnedTagsFile(vp).then((file) => {
      if (!cancelled) pinnedFile = file;
    });
    return () => {
      cancelled = true;
    };
  });

  function toggleExpand(key: string) {
    const next = new Set(expanded);
    if (next.has(key)) next.delete(key);
    else next.add(key);
    expanded = next;
  }

  async function togglePin(tag: string, e: MouseEvent) {
    e.stopPropagation();
    const vp = ctx.vaultPath;
    if (!vp) return;
    const isPinned = pinnedSet.has(tag);
    const next: PinnedTagsFile = {
      tags: {
        ...pinnedFile.tags,
        [tag]: { pinned: !isPinned, updatedAt: Math.floor(Date.now() / 1000) },
      },
    };
    pinnedFile = next;
    await savePinnedTagsFile(vp, next);
  }
</script>

{#snippet renderTreeNode(node: TagTreeNode, depth: number)}
  {@const isOpen = expanded.has(node.fullPath)}
  {@const isPinned = pinnedSet.has(node.fullPath)}
  <div class="rn-tag-group" style={`--rn-tag-depth: ${depth};`}>
    <div class="rn-tag-row-wrap">
      <button
        type="button"
        class="rn-tag-row"
        aria-expanded={isOpen}
        onclick={() => toggleExpand(node.fullPath)}
      >
        {#if isOpen}
          <CaretDown size={11} />
        {:else}
          <CaretRight size={11} />
        {/if}
        <span class="rn-tag-name">#{node.name}</span>
        <span class="rn-side-count">{node.totalCount}</span>
      </button>
      <button
        type="button"
        class="rn-tag-pin-btn"
        class:is-pinned={isPinned}
        title={isPinned ? "Unpin tag" : "Pin tag"}
        onclick={(e) => void togglePin(node.fullPath, e)}
      >
        <PushPin size={11} weight={isPinned ? "fill" : "regular"} />
      </button>
    </div>
    {#if isOpen}
      <div class="rn-tag-children">
        {#each node.children as child (child.fullPath)}
          {@render renderTreeNode(child, depth + 1)}
        {/each}
        {#each node.directNotes as note (note)}
          <button type="button" class="rn-link-row" onclick={() => ctx.openNote(note)}>
            <span class="rn-link-name">{noteLabel(note)}</span>
            <span class="rn-link-path">{note}</span>
          </button>
        {/each}
      </div>
    {/if}
  </div>
{/snippet}

<div class="rn-side-panel">
  <header class="rn-side-header">
    <span>{scope === "file" ? "File Tags" : "Tags"}</span>
    <span class="rn-side-count">{scope === "file" ? fileTags.length : allGroups.length}</span>
  </header>
  <div class="rn-side-scroll">
    {#if scope === "file"}
      {#if !ctx.activeNotePath}
        <p class="rn-side-muted">Open a note to see its tags.</p>
      {:else if fileTags.length === 0}
        <p class="rn-side-muted">No tags in this note.</p>
      {:else}
        {#each fileTags as tag (tag)}
          {@const notes = countMap.get(tag) ?? []}
          {@const isOpen = expanded.has(`file:${tag}`)}
          {@const isPinned = pinnedSet.has(tag)}
          <div class="rn-tag-group">
            <div class="rn-tag-row-wrap">
              <button
                type="button"
                class="rn-tag-row"
                aria-expanded={isOpen}
                onclick={() => toggleExpand(`file:${tag}`)}
              >
                {#if isOpen}
                  <CaretDown size={11} />
                {:else}
                  <CaretRight size={11} />
                {/if}
                <span class="rn-tag-name">#{tag}</span>
                <span class="rn-side-count">{notes.length}</span>
              </button>
              <button
                type="button"
                class="rn-tag-pin-btn"
                class:is-pinned={isPinned}
                title={isPinned ? "Unpin tag" : "Pin tag"}
                onclick={(e) => void togglePin(tag, e)}
              >
                <PushPin size={11} weight={isPinned ? "fill" : "regular"} />
              </button>
            </div>
            {#if isOpen}
              <div class="rn-tag-notes">
                {#each notes as note (note)}
                  <button type="button" class="rn-link-row" onclick={() => ctx.openNote(note)}>
                    <span class="rn-link-name">{noteLabel(note)}</span>
                    <span class="rn-link-path">{note}</span>
                  </button>
                {/each}
              </div>
            {/if}
          </div>
        {/each}
      {/if}
    {:else if allGroups.length === 0}
      <p class="rn-side-muted">No tags in this vault yet.</p>
    {/if}

    {#if scope === "vault" && pinnedTags.length > 0}
      <div class="rn-tag-section-label">Pinned</div>
      {#each pinnedTags as item (item.tag)}
        {@const isOpen = expanded.has(`pin:${item.tag}`)}
        <div class="rn-tag-group">
          <div class="rn-tag-row-wrap">
            <button
              type="button"
              class="rn-tag-row"
              aria-expanded={isOpen}
              onclick={() => toggleExpand(`pin:${item.tag}`)}
            >
              {#if isOpen}
                <CaretDown size={11} />
              {:else}
                <CaretRight size={11} />
              {/if}
              <span class="rn-tag-name">#{item.tag}</span>
              <span class="rn-side-count">{item.notes.length}</span>
            </button>
            <button
              type="button"
              class="rn-tag-pin-btn is-pinned"
              title="Unpin tag"
              onclick={(e) => void togglePin(item.tag, e)}
            >
              <PushPin size={11} weight="fill" />
            </button>
          </div>
          {#if isOpen}
            <div class="rn-tag-notes">
              {#each item.notes as note (note)}
                <button type="button" class="rn-link-row" onclick={() => ctx.openNote(note)}>
                  <span class="rn-link-name">{noteLabel(note)}</span>
                  <span class="rn-link-path">{note}</span>
                </button>
              {/each}
            </div>
          {/if}
        </div>
      {/each}
    {/if}

    {#if scope === "vault" && tree.length > 0}
      <div class="rn-tag-section-label">Folders</div>
      {#each tree as root (root.fullPath)}
        {@render renderTreeNode(root, 0)}
      {/each}
    {/if}

    {#if scope === "vault" && orphans.length > 0}
      <button
        type="button"
        class="rn-tag-section-label is-toggle"
        aria-expanded={orphansOpen}
        onclick={() => (orphansOpen = !orphansOpen)}
      >
        {#if orphansOpen}
          <CaretDown size={10} />
        {:else}
          <CaretRight size={10} />
        {/if}
        <span>Orphans</span>
        <span class="rn-side-count">{orphans.length}</span>
      </button>
      {#if orphansOpen}
        {#each orphans as group (group.tag)}
          {@const isOpen = expanded.has(`orphan:${group.tag}`)}
          {@const isPinned = pinnedSet.has(group.tag)}
          <div class="rn-tag-group">
            <div class="rn-tag-row-wrap">
              <button
                type="button"
                class="rn-tag-row"
                aria-expanded={isOpen}
                onclick={() => toggleExpand(`orphan:${group.tag}`)}
              >
                {#if isOpen}
                  <CaretDown size={11} />
                {:else}
                  <CaretRight size={11} />
                {/if}
                <span class="rn-tag-name">#{group.tag}</span>
                <span class="rn-side-count">{group.notes.length}</span>
              </button>
              <button
                type="button"
                class="rn-tag-pin-btn"
                class:is-pinned={isPinned}
                title={isPinned ? "Unpin tag" : "Pin tag"}
                onclick={(e) => void togglePin(group.tag, e)}
              >
                <PushPin size={11} weight={isPinned ? "fill" : "regular"} />
              </button>
            </div>
            {#if isOpen}
              <div class="rn-tag-notes">
                {#each group.notes as note (note)}
                  <button type="button" class="rn-link-row" onclick={() => ctx.openNote(note)}>
                    <span class="rn-link-name">{noteLabel(note)}</span>
                    <span class="rn-link-path">{note}</span>
                  </button>
                {/each}
              </div>
            {/if}
          </div>
        {/each}
      {/if}
    {/if}
  </div>
</div>
