<script lang="ts">
  import "@ui-sdk/core/web.css";
  import "katex/dist/katex.min.css";
  import "$lib/styles/riddlenote.css";
  import { isExternalUrl, openExternalUrl } from "$lib/utils/openExternal";
  import ImageLightbox from "$lib/components/ImageLightbox.svelte";

  let { children } = $props();

  $effect(() => {
    const nativeOpen = window.open.bind(window);
    window.open = (url?: string | URL, target?: string, features?: string) => {
      const str = url ? String(url) : "";
      if (str && isExternalUrl(str)) {
        void openExternalUrl(str);
        return null;
      }
      return nativeOpen(url, target, features);
    };
    const onClick = (e: MouseEvent) => {
      if (e.defaultPrevented) return;
      const target = e.target as Element | null;
      const anchor = target?.closest?.("a[href]") as HTMLAnchorElement | null;
      if (!anchor) return;
      const rawHref = anchor.getAttribute("href") ?? "";
      if (!rawHref || rawHref.startsWith("#")) return;
      if (isExternalUrl(rawHref)) {
        e.preventDefault();
        e.stopPropagation();
        void openExternalUrl(rawHref);
      }
    };
    document.addEventListener("click", onClick, true);
    return () => {
      window.open = nativeOpen;
      document.removeEventListener("click", onClick, true);
    };
  });
</script>

{@render children()}
<ImageLightbox />
