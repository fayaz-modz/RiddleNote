import { openSvgLightbox } from "$lib/editor/imageLightbox.svelte";

let mermaidSeq = 0;
let initializedTheme: string | null = null;

/**
 * Open a rendered mermaid `<svg>` in the fullscreen image lightbox. The inline
 * DOM node is cloned so its embedded mermaid `<style>` (scoped to the diagram
 * id) and foreignObject labels keep rendering exactly as in the note.
 */
export function openMermaidLightbox(svg: SVGSVGElement, label = "Mermaid diagram") {
  const clone = svg.cloneNode(true) as SVGSVGElement;
  // Mermaid sizes the inline diagram responsively (`width="100%"` +
  // `style="max-width: …"`). Give the clone an explicit intrinsic size from
  // its viewBox so the lightbox viewport can measure and center it.
  const vb = svg.viewBox?.baseVal;
  const rect = svg.getBoundingClientRect();
  const width = Math.round(vb && vb.width > 0 ? vb.width : rect.width);
  const height = Math.round(vb && vb.height > 0 ? vb.height : rect.height);
  if (width > 0 && height > 0) {
    clone.setAttribute("width", String(width));
    clone.setAttribute("height", String(height));
    clone.style.removeProperty("max-width");
    clone.classList.add("rn-lightbox-svg");
  }
  openSvgLightbox(clone.outerHTML, label);
}

export async function renderMermaidInto(
  container: HTMLElement,
  code: string,
  onOpenWikilink?: (target: string) => void
): Promise<void> {
  const scheme =
    typeof document !== "undefined"
      ? document.documentElement.getAttribute("data-color-scheme") ?? "light"
      : "light";
  const theme = scheme === "dark" ? "dark" : "default";

  const mod = await import("mermaid");
  const mermaid = mod.default;
  if (initializedTheme !== theme) {
    mermaid.initialize({
      startOnLoad: false,
      theme,
      securityLevel: "loose",
    });
    initializedTheme = theme;
  }

  const id = `rn-mermaid-${++mermaidSeq}`;
  try {
    const { svg } = await mermaid.render(id, code.trim());
    if (!container.isConnected) return;
    container.innerHTML = svg;
    if (onOpenWikilink) {
      for (const node of container.querySelectorAll<SVGGElement>(".node.internal-link")) {
        node.style.cursor = "pointer";
        node.addEventListener("click", (e) => {
          e.preventDefault();
          e.stopPropagation();
          const label = node.textContent?.trim();
          if (label) onOpenWikilink(label);
        });
      }
    }
  } catch (err) {
    if (!container.isConnected) return;
    const pre = document.createElement("pre");
    pre.className = "rn-mermaid-error";
    pre.textContent = `Mermaid error: ${String(err)}`;
    container.replaceChildren(pre);
  }
}
