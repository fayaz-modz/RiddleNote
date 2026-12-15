<script lang="ts">
  import { readVaultFile } from "$lib/api/vault";
  import { highlightCodeBlocks } from "$lib/markdown/codeHighlight";
  import {
    MAX_EMBED_DEPTH,
    embedPathKey,
    embedTitle,
    hydrateEmbeds,
    subscribePreviewInvalidation,
  } from "$lib/markdown/embeds";
  import {
    attachCodeCopyButtons,
    resolveDomVaultAssets,
    resolveVaultRelPath,
  } from "$lib/markdown/htmlUtils";
  import { extractNoteFragment, resolveLink } from "$lib/markdown/links";
  import { renderMermaidInto } from "$lib/markdown/mermaidUtils";
  import { renderMarkdownToHtml } from "$lib/markdown/renderer";
  import {
    getActiveVaultIndex,
    subscribeVaultContentChanges,
  } from "$lib/markdown/vaultIndex.svelte";

  /**
   * Reusable live note preview: renders a target note (optionally a
   * `#heading` / `#^block` fragment) with bold embed title, nested-embed
   * hydration (cycle/depth bounded via ancestors/depth), code highlighting,
   * mermaid, copy buttons and vault asset resolution.
   *
   * Content stays in sync with the note being edited in any other pane
   * (open-buffer override via VaultIndex) and with on-disk changes
   * (vault-fs-changed forwarded through subscribePreviewInvalidation).
   *
   * Usage: in reading preview it's mounted into embed placeholders
   * (MarkdownPreview); hover-link previews and plugins can mount it
   * directly. Wrap it in an element with class `rn-embed rn-embed-note`
   * for the flush Obsidian-style embed framing when used standalone.
   */
  interface Props {
    vaultPath: string;
    /** Containing note, base for relative target resolution. */
    relPath: string;
    /** Raw embed target, e.g. `Folder/Note` or `Note#Heading`. */
    target: string;
    vaultFiles?: string[];
    allowInlineJs?: boolean;
    ancestors?: string[];
    depth?: number;
    showTitle?: boolean;
    onOpenWikilink?: (target: string) => void;
  }

  let {
    vaultPath,
    relPath,
    target,
    vaultFiles = [],
    allowInlineJs = false,
    ancestors = [],
    depth = 0,
    showTitle = true,
    onOpenWikilink,
  }: Props = $props();

  const src = $derived(
    (vaultFiles.length > 0 ? resolveLink(target, vaultFiles) : null) ??
      resolveVaultRelPath(relPath, target) ??
      target
  );
  const notePath = $derived(/\.md$/i.test(src) ? src : `${src}.md`);
  const key = $derived(embedPathKey(notePath));
  const title = $derived(embedTitle("note", target, src));
  const isCycle = $derived(ancestors.includes(key));
  const isTooDeep = $derived(depth >= MAX_EMBED_DEPTH);

  let content = $state<string | null>(null);
  let error = $state("");
  let version = $state(0);
  let contentEl = $state<HTMLElement | null>(null);

  // Re-render when the note is edited in another pane or changes on disk.
  $effect(() => {
    const unsubBuffer = subscribeVaultContentChanges((changed) => {
      if (embedPathKey(changed) === key) version++;
    });
    const unsubDisk = subscribePreviewInvalidation((changedPaths) => {
      const abs = `${vaultPath.replace(/\/+$/, "")}/${notePath}`;
      if (changedPaths.some((p) => p === abs || p.endsWith(`/${notePath}`))) {
        version++;
      }
    });
    return () => {
      unsubBuffer();
      unsubDisk();
    };
  });

  // Load content: live open buffer wins over disk.
  $effect(() => {
    const vp = vaultPath;
    const path = notePath;
    void version;
    const buffered = getActiveVaultIndex()?.getContent(path);
    if (buffered !== undefined) {
      content = buffered;
      error = "";
      return;
    }
    let cancelled = false;
    void readVaultFile(vp, path)
      .then((md) => {
        if (!cancelled) {
          content = md;
          error = "";
        }
      })
      .catch((err) => {
        if (!cancelled) {
          content = null;
          error = String(err);
        }
      });
    return () => {
      cancelled = true;
    };
  });

  const sub = $derived(
    content === null
      ? null
      : renderMarkdownToHtml(extractNoteFragment(content, target), {
          allowInlineJs,
        })
  );

  // Suppress the title header when content starts with that heading.
  const showTitleHeader = $derived.by(() => {
    if (!showTitle || !sub) return false;
    const m = sub.html.match(/<h[1-6][^>]*>([\s\S]*?)<\/h[1-6]>/i);
    if (!m) return true;
    const headingText = m[1]
      .replace(/<[^>]*>/g, "")
      .replace(/&amp;/g, "&")
      .replace(/&lt;/g, "<")
      .replace(/&gt;/g, ">")
      .replace(/&quot;/g, '"')
      .replace(/&#39;/g, "'")
      .trim();
    return headingText.toLowerCase() !== title.trim().toLowerCase();
  });

  // Post-process rendered HTML: nested embeds, assets, highlighting, mermaid.
  $effect(() => {
    const html = sub?.html;
    const el = contentEl;
    if (!html || !el) return;
    attachCodeCopyButtons(el);
    resolveDomVaultAssets(el, vaultPath, notePath);
    void highlightCodeBlocks(el);
    for (const mermaidEl of el.querySelectorAll<HTMLElement>("[data-rn-mermaid]")) {
      const code = mermaidEl.querySelector(".rn-mermaid-src")?.textContent ?? "";
      if (code.trim()) void renderMermaidInto(mermaidEl, code, onOpenWikilink);
    }
    void hydrateEmbeds(el, {
      vaultPath,
      relPath: notePath,
      vaultFiles,
      allowJs: allowInlineJs,
      ancestors: [...ancestors, key],
      depth: depth + 1,
      onOpenWikilink,
    });
  });
</script>

{#if isCycle}
  <div class="rn-embed-notice">Circular embed: {target}</div>
{:else if isTooDeep}
  <div class="rn-embed-notice">Embed nesting limit reached: {target}</div>
{:else}
  {#if showTitleHeader}
    <div class="rn-embed-title">{title}</div>
  {/if}
  {#if error}
    <div class="rn-embed-notice">Could not load "{notePath}": {error}</div>
  {:else if sub}
    <div class="rn-prose rn-embed-content" bind:this={contentEl}>
      {@html sub.html}
    </div>
  {:else}
    <div class="rn-embed-notice">Loading {target}…</div>
  {/if}
{/if}
