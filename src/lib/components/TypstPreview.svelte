<script lang="ts">
  import { onDestroy } from "svelte";
  import {
    typstRenderSvg,
    type TypstDiagnostic,
    type TypstPageSize,
  } from "$lib/api/typst";
  import { getTypstPluginSettings } from "$lib/settings/typstPlugin";

  interface Props {
    vaultPath: string;
    relPath: string;
    source: string;
    onJumpToLine?: (line: number, column: number) => void;
    onDiagnostics?: (diags: TypstDiagnostic[]) => void;
  }

  let {
    vaultPath,
    relPath,
    source,
    onJumpToLine,
    onDiagnostics,
  }: Props = $props();

  let pages = $state<string[]>([]);
  let pageSizes = $state<TypstPageSize[]>([]);
  let diagnostics = $state<TypstDiagnostic[]>([]);
  let compileMs = $state(0);
  let compiling = $state(false);
  let compileError = $state<string | null>(null);
  let zoom = $state(100);
  let mountedPages = $state<Set<number>>(new Set([0, 1, 2]));
  let scrollerEl = $state<HTMLElement | null>(null);

  let compileTimer: ReturnType<typeof setTimeout> | null = null;
  let compileSeq = 0;
  let hasInitialCompile = false;

  async function runCompile(vp: string, rp: string, src: string) {
    const seq = ++compileSeq;
    compiling = true;
    compileError = null;
    try {
      const settings = await getTypstPluginSettings(vp);
      const res = await typstRenderSvg(vp, rp, src, settings.autoFetchPackages);
      if (seq !== compileSeq) return;
      diagnostics = res.diagnostics;
      compileMs = res.compileMs;
      onDiagnostics?.(res.diagnostics);
      if (res.pages.length > 0) {
        pages = res.pages;
        pageSizes = res.pageSizes;
      } else if (pages.length === 0) {
        pageSizes = [];
      }
    } catch (err) {
      if (seq !== compileSeq) return;
      compileError = String(err);
    } finally {
      if (seq === compileSeq) {
        compiling = false;
      }
    }
  }

  $effect(() => {
    const vp = vaultPath;
    const rp = relPath;
    const src = source;
    if (!vp || !rp) return;
    if (compileTimer) clearTimeout(compileTimer);
    if (!hasInitialCompile) {
      hasInitialCompile = true;
      void runCompile(vp, rp, src);
      return;
    }
    compileTimer = setTimeout(() => {
      compileTimer = null;
      void runCompile(vp, rp, src);
    }, 240);
  });

  $effect(() => {
    const root = scrollerEl;
    const count = pages.length;
    if (!root || count === 0) return;
    const observer = new IntersectionObserver(
      (entries) => {
        const next = new Set(mountedPages);
        let changed = false;
        for (const entry of entries) {
          const idx = Number((entry.target as HTMLElement).dataset.pageIdx);
          if (!Number.isFinite(idx)) continue;
          if (entry.isIntersecting) {
            for (let b = Math.max(0, idx - 2); b <= Math.min(count - 1, idx + 2); b++) {
              if (!next.has(b)) {
                next.add(b);
                changed = true;
              }
            }
          }
        }
        if (changed) mountedPages = next;
      },
      { root, rootMargin: "600px 0px" }
    );
    for (const el of root.querySelectorAll<HTMLElement>("[data-page-idx]")) {
      observer.observe(el);
    }
    return () => observer.disconnect();
  });

  onDestroy(() => {
    if (compileTimer) clearTimeout(compileTimer);
  });

  let errorCount = $derived(
    diagnostics.filter((d) => d.severity === "error").length
  );
</script>

<div class="rn-typst-preview">
  <div class="rn-typst-toolbar">
    <span class="rn-typst-meta">
      {#if compiling}
        Compiling…
      {:else if pages.length > 0}
        {pages.length} {pages.length === 1 ? "page" : "pages"} · {compileMs} ms
      {:else}
        Typst preview
      {/if}
    </span>
    {#if errorCount > 0}
      <span class="rn-typst-diag-badge">{errorCount} {errorCount === 1 ? "error" : "errors"}</span>
    {/if}
    <div class="rn-typst-zoom">
      <button
        type="button"
        class="rn-icon-btn"
        title="Zoom out"
        onclick={() => (zoom = Math.max(50, zoom - 15))}
      >−</button>
      <button
        type="button"
        class="rn-typst-zoom-val"
        title="Reset zoom"
        onclick={() => (zoom = 100)}
      >{zoom}%</button>
      <button
        type="button"
        class="rn-icon-btn"
        title="Zoom in"
        onclick={() => (zoom = Math.min(200, zoom + 15))}
      >+</button>
    </div>
  </div>

  <div class="rn-typst-scroller" bind:this={scrollerEl}>
    {#if pages.length === 0 && !compiling}
      <div class="rn-typst-empty">
        {errorCount > 0 ? "Fix errors in the terminal below to render Typst preview." : "Empty Typst document."}
      </div>
    {:else}
      <div class="rn-typst-pages" style={`--rn-typst-zoom: ${zoom / 100};`}>
        {#each pages as svg, idx (idx)}
          {@const sz = pageSizes[idx]}
          {@const ratio = sz && sz.height > 0 ? `${sz.width} / ${sz.height}` : "595 / 842"}
          <div
            class="rn-typst-page"
            data-page-idx={idx}
            style={`aspect-ratio: ${ratio};`}
          >
            {#if mountedPages.has(idx)}
              {@html svg}
            {:else}
              <div class="rn-typst-page-placeholder">Page {idx + 1}</div>
            {/if}
          </div>
        {/each}
      </div>
    {/if}
  </div>

  {#if compileError || diagnostics.length > 0}
    <div class="rn-typst-terminal">
      <div class="rn-typst-terminal-head">
        <span>Output</span>
        {#if errorCount > 0}
          <span class="rn-typst-diag-badge">{errorCount} {errorCount === 1 ? "error" : "errors"}</span>
        {/if}
      </div>
      {#if compileError}
        <div class="rn-typst-diag-banner is-error">{compileError}</div>
      {:else}
        <div class="rn-typst-diag-list">
          {#each diagnostics as diag, i (i)}
            <button
              type="button"
              class="rn-typst-diag-item"
              class:is-warning={diag.severity === "warning"}
              onclick={() => onJumpToLine?.(diag.line, diag.column)}
            >
              <span class="rn-typst-diag-loc">{diag.severity === "warning" ? "warn" : "err"} L{diag.line}:{diag.column}</span>
              <span class="rn-typst-diag-msg">{diag.message}</span>
            </button>
          {/each}
        </div>
      {/if}
    </div>
  {/if}
</div>
