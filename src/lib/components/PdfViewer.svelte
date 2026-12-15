<script lang="ts">
  import { onMount } from "svelte";
  import { Button } from "@ui-sdk/svelte/button";
  import { Input } from "@ui-sdk/svelte/input";
  import { Popover, PopoverContent, PopoverTrigger } from "@ui-sdk/svelte/popover";
  import {
    ArrowDown,
    ArrowUp,
    CaretDown,
    CaretUp,
    Highlighter,
    MagnifyingGlass,
    Minus,
    Plus,
    SidebarSimple,
    Trash,
    X,
  } from "phosphor-svelte";
  import {
    pdfAddHighlight,
    pdfDeleteAnnotation,
    pdfInfo,
    pdfListAnnotations,
    pdfRenderPage,
    pdfSearch,
    type PdfAnnotation,
    type PdfPageImage,
    type PdfTextMatch,
  } from "$lib/api/vault";

  interface Props {
    vaultPath: string;
    relPath: string;
  }

  let { vaultPath, relPath }: Props = $props();

  const HIGHLIGHT_PRESETS: Array<{ name: string; color: [number, number, number] }> = [
    { name: "Yellow", color: [1, 0.85, 0] },
    { name: "Green", color: [0.45, 0.95, 0.45] },
    { name: "Blue", color: [0.45, 0.75, 1] },
    { name: "Pink", color: [1, 0.6, 0.8] },
    { name: "Orange", color: [1, 0.65, 0.3] },
  ];

  let pageCount = $state(0);
  let pageDims = $state<Array<{ w: number; h: number }>>([]);
  let error = $state("");
  let loading = $state(true);
  let sidebarOpen = $state(
    typeof window === "undefined" || window.innerWidth >= 768
  );
  let zoom = $state(1);
  let containerEl = $state<HTMLElement | null>(null);
  let scrollEl = $state<HTMLElement | null>(null);
  let containerWidth = $state(0);
  let currentPage = $state(0);
  let pageText = $state("1");

  let searchQuery = $state("");
  let matches = $state<PdfTextMatch[]>([]);
  let currentMatch = $state(-1);
  let searching = $state(false);

  let annotations = $state<PdfAnnotation[]>([]);
  let selectedAnnotId = $state<string | null>(null);
  let highlightColor = $state<[number, number, number]>([1, 0.85, 0]);

  let pageImages = $state<Record<string, PdfPageImage>>({});
  const requestedImages = new Set<string>();
  const visibleMainPages = new Set<number>();

  let dragState = $state<{
    page: number;
    x0: number;
    y0: number;
    x1: number;
    y1: number;
  } | null>(null);

  const pages = $derived(Array.from({ length: pageCount }, (_, i) => i));

  $effect(() => {
    pageText = String(currentPage + 1);
  });

  // (Re)load document info + annotations when the file changes.
  $effect(() => {
    const vp = vaultPath;
    const rp = relPath;
    let cancelled = false;
    loading = true;
    error = "";
    pageCount = 0;
    pageDims = [];
    pageImages = {};
    requestedImages.clear();
    visibleMainPages.clear();
    annotations = [];
    selectedAnnotId = null;
    matches = [];
    currentMatch = -1;
    currentPage = 0;
    void (async () => {
      try {
        const [info, annots] = await Promise.all([
          pdfInfo(vp, rp),
          pdfListAnnotations(vp, rp).catch(() => [] as PdfAnnotation[]),
        ]);
        if (cancelled) return;
        pageCount = info.pageCount;
        annotations = annots;
        loading = false;
        if (info.pageCount > 0) void loadMainPage(0);
      } catch (err) {
        if (!cancelled) {
          error = String(err);
          loading = false;
        }
      }
    })();
    return () => {
      cancelled = true;
    };
  });

  function dimsFor(page: number): { w: number; h: number } {
    return pageDims[page] ?? { w: 612, h: 792 };
  }

  function mainScaleFor(page: number): number {
    const containerW = containerWidth || 800;
    return Math.min(4, Math.max(0.1, (containerW * zoom) / dimsFor(page).w));
  }

  function pageWidthPx(): number | undefined {
    return containerWidth > 0 ? Math.round(containerWidth * zoom) : undefined;
  }

  // Keep the anchored page point stationary across zoom changes.
  let pendingAnchor: { page: number; rx: number; ry: number } | null = null;
  function setZoom(next: number, anchor?: { page: number; rx: number; ry: number }) {
    const clamped = Math.min(4, Math.max(0.25, Math.round(next * 100) / 100));
    if (clamped === zoom) return;
    if (anchor) pendingAnchor = anchor;
    zoom = clamped;
  }

  function captureAnchorAt(clientX: number, clientY: number) {
    const el = document.elementFromPoint(clientX, clientY)?.closest<HTMLElement>("[data-pdf-page]");
    if (!el) return undefined;
    const rect = el.getBoundingClientRect();
    if (rect.width === 0 || rect.height === 0) return undefined;
    return {
      page: Number(el.dataset.pdfPage),
      rx: Math.min(1, Math.max(0, (clientX - rect.left) / rect.width)),
      ry: Math.min(1, Math.max(0, (clientY - rect.top) / rect.height)),
    };
  }

  $effect(() => {
    void zoom;
    void pendingAnchor;
    if (!pendingAnchor) return;
    const anchor = pendingAnchor;
    pendingAnchor = null;
    requestAnimationFrame(() => {
      const el = scrollEl?.querySelector<HTMLElement>(`[data-pdf-page="${anchor.page}"]`);
      if (!el || !scrollEl) return;
      scrollEl.scrollTo({
        left: el.offsetLeft + anchor.rx * el.offsetWidth - scrollEl.clientWidth / 2,
        top: el.offsetTop + anchor.ry * el.offsetHeight - scrollEl.clientHeight / 2,
      });
    });
  });

  $effect(() => {
    const el = scrollEl;
    if (!el) return;
    containerWidth = el.clientWidth;
    const ro = new ResizeObserver(() => {
      containerWidth = el.clientWidth;
    });
    ro.observe(el);
    return () => ro.disconnect();
  });

  // Ctrl/Cmd+wheel zoom (bridge/pinch gestures from trackpads arrive as
  // ctrl+wheel in browsers); must be non-passive to preventDefault.
  $effect(() => {
    const el = scrollEl;
    if (!el) return;
    const onWheel = (e: WheelEvent) => {
      if (!e.ctrlKey && !e.metaKey) return;
      e.preventDefault();
      const anchor = captureAnchorAt(e.clientX, e.clientY);
      setZoom(zoom + (e.deltaY < 0 ? 0.1 : -0.1), anchor);
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  });

  /* Touch gestures: one finger scrolls, two fingers pinch-zoom (mouse/pen
     drags on pages still create highlights). */
  const activePointers = new Map<number, { x: number; y: number }>();
  let pinchStart: { dist: number; zoom: number } | null = null;
  let touchScrollLast: { x: number; y: number } | null = null;

  function onContainerPointerDown(e: PointerEvent) {
    if (e.pointerType !== "touch") return;
    activePointers.set(e.pointerId, { x: e.clientX, y: e.clientY });
    if (activePointers.size === 1) {
      touchScrollLast = { x: e.clientX, y: e.clientY };
    } else if (activePointers.size === 2) {
      dragState = null;
      const [a, b] = [...activePointers.values()];
      pinchStart = {
        dist: Math.hypot(a.x - b.x, a.y - b.y),
        zoom,
      };
    }
  }

  function onContainerPointerMove(e: PointerEvent) {
    if (e.pointerType !== "touch" || !activePointers.has(e.pointerId) || !scrollEl) return;
    activePointers.set(e.pointerId, { x: e.clientX, y: e.clientY });
    if (activePointers.size === 2 && pinchStart) {
      const [a, b] = [...activePointers.values()];
      const dist = Math.hypot(a.x - b.x, a.y - b.y);
      if (pinchStart.dist > 0) {
        const anchor = captureAnchorAt((a.x + b.x) / 2, (a.y + b.y) / 2);
        setZoom(pinchStart.zoom * (dist / pinchStart.dist), anchor);
      }
      return;
    }
    if (activePointers.size === 1 && touchScrollLast) {
      scrollEl.scrollLeft -= e.clientX - touchScrollLast.x;
      scrollEl.scrollTop -= e.clientY - touchScrollLast.y;
      touchScrollLast = { x: e.clientX, y: e.clientY };
    }
  }

  function onContainerPointerEnd(e: PointerEvent) {
    if (e.pointerType !== "touch") return;
    activePointers.delete(e.pointerId);
    if (activePointers.size < 2) pinchStart = null;
    if (activePointers.size === 0) touchScrollLast = null;
    else if (activePointers.size === 1) {
      const [p] = [...activePointers.values()];
      touchScrollLast = { x: p.x, y: p.y };
    }
  }

  async function loadPageImage(page: number, scale: number): Promise<void> {
    const key = `${page}@${scale.toFixed(2)}`;
    if (requestedImages.has(key) || pageImages[key]) return;
    requestedImages.add(key);
    try {
      const img = await pdfRenderPage(vaultPath, relPath, page, scale);
      pageImages = { ...pageImages, [key]: img };
      if (!pageDims[page]) {
        const next = [...pageDims];
        next[page] = { w: img.widthPts, h: img.heightPts };
        pageDims = next;
      }
    } catch (err) {
      requestedImages.delete(key);
      if (page === 0) error = String(err);
    }
  }

  function loadMainPage(page: number): Promise<void> {
    return loadPageImage(page, mainScaleFor(page));
  }

  function mainImage(page: number): PdfPageImage | undefined {
    return pageImages[`${page}@${mainScaleFor(page).toFixed(2)}`];
  }

  function thumbImage(page: number): PdfPageImage | undefined {
    return pageImages[`${page}@0.25`];
  }

  // Re-render visible main pages at the new zoom / container width.
  $effect(() => {
    void zoom;
    void containerWidth;
    for (const page of [...visibleMainPages]) void loadMainPage(page);
  });

  function lazyMain(node: HTMLElement, page: number) {
    const io = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) {
          if (entry.isIntersecting) {
            visibleMainPages.add(page);
            void loadMainPage(page);
          } else {
            visibleMainPages.delete(page);
          }
        }
      },
      { rootMargin: "400px" }
    );
    io.observe(node);
    return {
      update(newPage: number) {
        page = newPage;
      },
      destroy() {
        io.disconnect();
        visibleMainPages.delete(page);
      },
    };
  }

  function lazyThumb(node: HTMLElement, page: number) {
    const io = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) {
          if (entry.isIntersecting) void loadPageImage(page, 0.25);
        }
      },
      { rootMargin: "300px" }
    );
    io.observe(node);
    return {
      update(newPage: number) {
        page = newPage;
      },
      destroy() {
        io.disconnect();
      },
    };
  }

  // Track current page from the scroll position (center band).
  $effect(() => {
    const root = scrollEl;
    if (!root || pageCount === 0) return;
    const io = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) {
          if (entry.isIntersecting) {
            const idx = Number((entry.target as HTMLElement).dataset.pdfPage);
            if (!Number.isNaN(idx)) currentPage = idx;
          }
        }
      },
      { root, rootMargin: "-40% 0px -55% 0px" }
    );
    root.querySelectorAll("[data-pdf-page]").forEach((el) => io.observe(el));
    return () => io.disconnect();
  });

  function gotoPage(page: number) {
    const idx = Math.min(Math.max(0, page), Math.max(0, pageCount - 1));
    void loadMainPage(idx);
    requestAnimationFrame(() => {
      scrollEl
        ?.querySelector(`[data-pdf-page="${idx}"]`)
        ?.scrollIntoView({ behavior: "smooth", block: "center" });
    });
  }

  function submitPageInput() {
    const n = Number.parseInt(pageText, 10);
    if (!Number.isNaN(n)) gotoPage(n - 1);
    else pageText = String(currentPage + 1);
  }

  /* ---------------- search ---------------- */

  let searchTimer: ReturnType<typeof setTimeout> | null = null;
  $effect(() => {
    const q = searchQuery.trim();
    const vp = vaultPath;
    const rp = relPath;
    if (searchTimer) clearTimeout(searchTimer);
    if (!q) {
      matches = [];
      currentMatch = -1;
      searching = false;
      return;
    }
    searching = true;
    searchTimer = setTimeout(() => {
      void (async () => {
        try {
          const res = await pdfSearch(vp, rp, q);
          matches = res;
          if (res.length > 0) jumpToMatch(0);
          else currentMatch = -1;
        } catch (err) {
          error = String(err);
          matches = [];
        } finally {
          searching = false;
        }
      })();
    }, 250);
    return () => {
      if (searchTimer) clearTimeout(searchTimer);
    };
  });

  function jumpToMatch(idx: number) {
    if (matches.length === 0) return;
    const wrapped = ((idx % matches.length) + matches.length) % matches.length;
    currentMatch = wrapped;
    const match = matches[wrapped];
    void loadMainPage(match.page);
    requestAnimationFrame(() => {
      scrollEl
        ?.querySelector(`[data-pdf-page="${match.page}"]`)
        ?.scrollIntoView({ behavior: "smooth", block: "center" });
    });
  }

  function onSearchKeydown(e: KeyboardEvent) {
    if (e.key === "Enter") {
      e.preventDefault();
      jumpToMatch(currentMatch + (e.shiftKey ? -1 : 1));
    } else if (e.key === "Escape") {
      searchQuery = "";
      (e.currentTarget as HTMLInputElement).blur();
    }
  }

  function focusSearch() {
    const input = containerEl?.querySelector<HTMLInputElement>(".rn-pdf-search-input");
    input?.focus();
    input?.select();
  }

  // Ctrl/Cmd+F focuses search (browser-style) while this viewer is visible;
  // Delete removes the selected highlight when focus is inside the viewer.
  onMount(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!containerEl || containerEl.getClientRects().length === 0) return;
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "f") {
        e.preventDefault();
        focusSearch();
      } else if (
        (e.key === "Delete" || e.key === "Backspace") &&
        selectedAnnotId &&
        containerEl.contains(document.activeElement)
      ) {
        e.preventDefault();
        void deleteAnnotation(selectedAnnotId);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  });

  /* ---------------- highlights ---------------- */

  function colorCss(color: [number, number, number], alpha: number): string {
    return `rgba(${Math.round(color[0] * 255)}, ${Math.round(color[1] * 255)}, ${Math.round(color[2] * 255)}, ${alpha})`;
  }

  function pagePoint(e: PointerEvent, page: number): { x: number; y: number } | null {
    const el = scrollEl?.querySelector<HTMLElement>(`[data-pdf-page="${page}"]`);
    if (!el) return null;
    const rect = el.getBoundingClientRect();
    return {
      x: Math.min(1, Math.max(0, (e.clientX - rect.left) / rect.width)),
      y: Math.min(1, Math.max(0, (e.clientY - rect.top) / rect.height)),
    };
  }

  function onPagePointerDown(e: PointerEvent, page: number) {
    if (e.pointerType === "touch") return; // touch handled by scroll/pinch
    if (e.button !== 0) return;
    if ((e.target as HTMLElement).closest("[data-rn-pdf-annot]")) return;
    const pt = pagePoint(e, page);
    if (!pt) return;
    dragState = { page, x0: pt.x, y0: pt.y, x1: pt.x, y1: pt.y };
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
  }

  function onPagePointerMove(e: PointerEvent) {
    if (!dragState) return;
    const pt = pagePoint(e, dragState.page);
    if (!pt) return;
    dragState = { ...dragState, x1: pt.x, y1: pt.y };
  }

  async function onPagePointerUp() {
    const drag = dragState;
    dragState = null;
    if (!drag) return;
    const x0 = Math.min(drag.x0, drag.x1);
    const x1 = Math.max(drag.x0, drag.x1);
    const y0 = Math.min(drag.y0, drag.y1);
    const y1 = Math.max(drag.y0, drag.y1);
    if (x1 - x0 < 0.005 || y1 - y0 < 0.005) return;
    try {
      const annot = await pdfAddHighlight(vaultPath, relPath, drag.page, [[x0, y0, x1, y1]], highlightColor);
      annotations = [...annotations, annot];
      selectedAnnotId = annot.id;
    } catch (err) {
      error = String(err);
    }
  }

  async function deleteAnnotation(id: string) {
    try {
      await pdfDeleteAnnotation(vaultPath, relPath, id);
      annotations = annotations.filter((a) => a.id !== id);
      if (selectedAnnotId === id) selectedAnnotId = null;
    } catch (err) {
      error = String(err);
    }
  }

  function annotsOnPage(page: number): PdfAnnotation[] {
    return annotations.filter((a) => a.page === page);
  }

  function matchesOnPage(page: number): Array<{ matchIndex: number; rect: [number, number, number, number] }> {
    const out: Array<{ matchIndex: number; rect: [number, number, number, number] }> = [];
    matches.forEach((m, matchIndex) => {
      if (m.page !== page) return;
      for (const rect of m.rects) out.push({ matchIndex, rect });
    });
    return out;
  }

  const matchClasses = $derived.by(() => {
    const set = new Set<number>();
    if (currentMatch >= 0 && matches[currentMatch]) set.add(currentMatch);
    return set;
  });
</script>

<div class="rn-pdf-viewer" bind:this={containerEl} role="region" aria-label="PDF viewer">
  <div class="rn-pdf-toolbar" role="toolbar" aria-label="PDF toolbar">
    <div class="rn-pdf-toolbar-group">
      <Button
        class="rn-icon-btn"
        aria-label={sidebarOpen ? "Hide page thumbnails" : "Show page thumbnails"}
        title="Thumbnails"
        aria-pressed={sidebarOpen}
        onclick={() => (sidebarOpen = !sidebarOpen)}
      >
        <SidebarSimple size={15} />
      </Button>
      <Button class="rn-icon-btn" aria-label="Previous page" title="Previous page" onclick={() => gotoPage(currentPage - 1)}>
        <ArrowUp size={14} />
      </Button>
      <Input
        class="rn-pdf-page-input"
        aria-label="Current page"
        value={pageText}
        onchange={(e) => {
          pageText = (e.currentTarget as HTMLInputElement).value;
        }}
        onkeydown={(e) => {
          if (e.key === "Enter") submitPageInput();
        }}
      />
      <span class="rn-note-path">/ {pageCount}</span>
      <Button class="rn-icon-btn" aria-label="Next page" title="Next page" onclick={() => gotoPage(currentPage + 1)}>
        <ArrowDown size={14} />
      </Button>
    </div>

    <div class="rn-pdf-search">
      <MagnifyingGlass size={14} class="rn-pdf-search-icon" />
      <Input
        class="rn-pdf-search-input"
        aria-label="Search in PDF"
        placeholder={searching ? "Searching…" : "Search in PDF (Ctrl+F)"}
        bind:value={searchQuery}
        onkeydown={onSearchKeydown}
      />
      {#if searchQuery}
        <button
          type="button"
          class="rn-icon-btn rn-pdf-search-clear"
          aria-label="Clear search"
          onclick={() => (searchQuery = "")}
        >
          <X size={13} />
        </button>
      {/if}
    </div>

    {#if searchQuery.trim()}
      <div class="rn-pdf-toolbar-group" aria-live="polite">
        <span class="rn-note-path">
          {matches.length === 0 ? (searching ? "…" : "No results") : `${currentMatch + 1} / ${matches.length}`}
        </span>
        <Button class="rn-icon-btn" aria-label="Previous match" title="Previous match (Shift+Enter)" onclick={() => jumpToMatch(currentMatch - 1)}>
          <CaretUp size={14} />
        </Button>
        <Button class="rn-icon-btn" aria-label="Next match" title="Next match (Enter)" onclick={() => jumpToMatch(currentMatch + 1)}>
          <CaretDown size={14} />
        </Button>
      </div>
    {/if}

    <div class="rn-pdf-toolbar-group rn-pdf-toolbar-end">
      <Popover>
        <PopoverTrigger
          class="rn-icon-btn rn-pdf-highlight-trigger"
          aria-label="Highlight color"
          title="Highlight color"
        >
          <Highlighter size={15} />
          <span class="rn-pdf-highlight-dot" style={`background: ${colorCss(highlightColor, 0.9)}`}></span>
        </PopoverTrigger>
        <PopoverContent class="rn-pdf-highlight-popover">
          <span class="rn-note-path">Highlight color</span>
          <div class="rn-pdf-highlight-presets">
            {#each HIGHLIGHT_PRESETS as preset (preset.name)}
              <button
                type="button"
                class="rn-pdf-highlight-preset"
                class:is-active={highlightColor[0] === preset.color[0] && highlightColor[1] === preset.color[1] && highlightColor[2] === preset.color[2]}
                style={`background: ${colorCss(preset.color, 0.85)}`}
                aria-label={`Highlight ${preset.name}`}
                title={preset.name}
                onclick={() => (highlightColor = preset.color)}
              ></button>
            {/each}
          </div>
          <span class="rn-note-path">Drag on a page to highlight. Saved into the PDF.</span>
        </PopoverContent>
      </Popover>
      <Button class="rn-icon-btn" aria-label="Zoom out" title="Zoom out" onclick={() => setZoom(zoom - 0.25)}>
        <Minus size={14} />
      </Button>
      <button type="button" class="rn-pdf-zoom-label" aria-label="Reset zoom to fit width" title="Fit width" onclick={() => setZoom(1)}>
        {Math.round(zoom * 100)}%
      </button>
      <Button class="rn-icon-btn" aria-label="Zoom in" title="Zoom in" onclick={() => setZoom(zoom + 0.25)}>
        <Plus size={14} />
      </Button>
    </div>
  </div>

  <div class="rn-pdf-main">
    {#if sidebarOpen && pageCount > 0}
      <div class="rn-pdf-thumbs" aria-label="Page thumbnails">
        {#each pages as page (page)}
          <button
            type="button"
            class="rn-pdf-thumb"
            class:is-current={page === currentPage}
            data-pdf-thumb={page}
            aria-label={`Go to page ${page + 1}`}
            aria-current={page === currentPage ? "page" : undefined}
            onclick={() => gotoPage(page)}
            use:lazyThumb={page}
          >
            {#if thumbImage(page)}
              <img src={`data:image/png;base64,${thumbImage(page)!.pngBase64}`} alt="" />
            {:else}
              <span class="rn-pdf-thumb-placeholder">{page + 1}</span>
            {/if}
            <span class="rn-pdf-thumb-label">{page + 1}</span>
          </button>
        {/each}
      </div>
    {/if}

    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div
      class="rn-pdf-scroll"
      bind:this={scrollEl}
      onpointerdown={onContainerPointerDown}
      onpointermove={onContainerPointerMove}
      onpointerup={onContainerPointerEnd}
      onpointercancel={onContainerPointerEnd}
    >
      {#if error && pageCount === 0}
        <div class="rn-collab-alert is-error" style="margin: 1rem;">{error}</div>
      {:else if loading}
        <div class="rn-note-path" style="padding: 1rem;">Loading PDF…</div>
      {:else}
        {#each pages as page (page)}
          {@const dims = dimsFor(page)}
          {@const img = mainImage(page)}
          <!-- svelte-ignore a11y_no_static_element_interactions -->
          <div
            class="rn-pdf-page"
            data-pdf-page={page}
            style={`width: ${pageWidthPx() ?? zoom * 100}${pageWidthPx() ? "px" : "%"}; aspect-ratio: ${dims.w} / ${dims.h};`}
            use:lazyMain={page}
            onpointerdown={(e) => onPagePointerDown(e, page)}
            onpointermove={onPagePointerMove}
            onpointerup={onPagePointerUp}
            onpointercancel={() => (dragState = null)}
          >
            {#if img}
              <img class="rn-pdf-page-img" src={`data:image/png;base64,${img.pngBase64}`} alt={`Page ${page + 1}`} />
            {:else}
              <div class="rn-pdf-page-loading"><span class="rn-note-path">Rendering page {page + 1}…</span></div>
            {/if}

            {#each matchesOnPage(page) as { matchIndex, rect } (matchIndex)}
              <div
                class="rn-pdf-match"
                class:is-current={matchClasses.has(matchIndex)}
                style={`left: ${rect[0] * 100}%; top: ${rect[1] * 100}%; width: ${(rect[2] - rect[0]) * 100}%; height: ${(rect[3] - rect[1]) * 100}%;`}
              ></div>
            {/each}

            {#each annotsOnPage(page) as annot (annot.id)}
              {#each annot.rects as rect, ri (ri)}
                <div
                  class="rn-pdf-annot"
                  data-rn-pdf-annot={annot.id}
                  class:is-selected={selectedAnnotId === annot.id}
                  style={`left: ${rect[0] * 100}%; top: ${rect[1] * 100}%; width: ${(rect[2] - rect[0]) * 100}%; height: ${(rect[3] - rect[1]) * 100}%; background: ${colorCss(annot.color, 0.38)};`}
                  role="button"
                  tabindex="-1"
                  aria-label={`Highlight on page ${page + 1}`}
                  onpointerdown={(e) => {
                    e.stopPropagation();
                    selectedAnnotId = annot.id;
                  }}
                >
                  {#if selectedAnnotId === annot.id && ri === 0 && !annot.id.startsWith("inline-")}
                    <button
                      type="button"
                      class="rn-pdf-annot-delete"
                      aria-label="Delete highlight"
                      title="Delete highlight"
                      onpointerdown={(e) => e.stopPropagation()}
                      onclick={(e) => {
                        e.stopPropagation();
                        void deleteAnnotation(annot.id);
                      }}
                    >
                      <Trash size={12} />
                    </button>
                  {/if}
                </div>
              {/each}
            {/each}

            {#if dragState && dragState.page === page}
              <div
                class="rn-pdf-dragrect"
                style={`left: ${Math.min(dragState.x0, dragState.x1) * 100}%; top: ${Math.min(dragState.y0, dragState.y1) * 100}%; width: ${Math.abs(dragState.x1 - dragState.x0) * 100}%; height: ${Math.abs(dragState.y1 - dragState.y0) * 100}%; background: ${colorCss(highlightColor, 0.35)};`}
              ></div>
            {/if}
          </div>
        {/each}
      {/if}
    </div>
  </div>
</div>
