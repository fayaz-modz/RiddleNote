<script lang="ts">
  import { Button } from "@ui-sdk/svelte/button";
  import { Input } from "@ui-sdk/svelte/input";
  import { Plus, Trash, X } from "phosphor-svelte";
  import {
    readFrontmatter,
    removeFrontmatterKey,
    setFrontmatterValue,
  } from "$lib/markdown/frontmatter";
  import { getDockContext } from "$lib/panels/context";

  const ctx = getDockContext();
  const activePath = $derived(ctx.activeNotePath);
  const doc = $derived(
    ctx.documents.find((entry) => entry.relPath === activePath) ?? null
  );
  const entries = $derived(doc ? readFrontmatter(doc.content) : []);

  let editing = $state<string | null>(null);
  let editValue = $state("");
  let adding = $state(false);
  let newKey = $state("");
  let newValue = $state("");

  function startEdit(key: string, value: string) {
    editing = key;
    editValue = value;
  }

  function commitEdit(key: string) {
    if (!doc || editing !== key) return;
    ctx.updateContent(doc.relPath, setFrontmatterValue(doc.content, key, editValue));
    editing = null;
  }

  function removeKey(key: string) {
    if (!doc) return;
    ctx.updateContent(doc.relPath, removeFrontmatterKey(doc.content, key));
  }

  function addProperty() {
    if (!doc || !newKey.trim()) return;
    ctx.updateContent(
      doc.relPath,
      setFrontmatterValue(doc.content, newKey.trim(), newValue.trim())
    );
    newKey = "";
    newValue = "";
    adding = false;
  }
</script>

<div class="rn-side-panel">
  <header class="rn-side-header">
    <span>File properties</span>
    <button
      type="button"
      class="rn-icon-btn"
      title="Add property"
      aria-label="Add property"
      onclick={() => (adding = !adding)}
    >
      {#if adding}
        <X size={13} />
      {:else}
        <Plus size={13} />
      {/if}
    </button>
  </header>

  {#if !activePath || !doc}
    <div class="rn-side-empty"><p>Open a note to see its properties.</p></div>
  {:else}
    <div class="rn-side-scroll">
      {#if adding}
        <form
          class="rn-prop-add"
          onsubmit={(event) => {
            event.preventDefault();
            addProperty();
          }}
        >
          <Input bind:value={newKey} placeholder="key" aria-label="Property key" />
          <Input bind:value={newValue} placeholder="value" aria-label="Property value" />
          <Button type="submit" class="rn-btn-done" data-rn-variant="neutral">Add</Button>
        </form>
      {/if}

      {#each entries as [key, value] (key)}
        <div class="rn-file-prop">
          <span class="rn-file-prop-key">{key}</span>
          {#if editing === key}
            <!-- svelte-ignore a11y_autofocus -->
            <input
              class="rn-inline-input"
              bind:value={editValue}
              autofocus
              onblur={() => commitEdit(key)}
              onkeydown={(event) => {
                if (event.key === "Enter") commitEdit(key);
                if (event.key === "Escape") editing = null;
              }}
            />
          {:else}
            <button
              type="button"
              class="rn-file-prop-value"
              title="Edit value"
              onclick={() => startEdit(key, value)}
            >
              {value || "—"}
            </button>
          {/if}
          <button
            type="button"
            class="rn-icon-btn rn-prop-remove"
            title={`Remove ${key}`}
            aria-label={`Remove ${key}`}
            onclick={() => removeKey(key)}
          >
            <Trash size={12} />
          </button>
        </div>
      {:else}
        <p class="rn-side-muted">No properties on this note.</p>
      {/each}
      <p class="rn-note-path">{activePath}</p>
    </div>
  {/if}
</div>
