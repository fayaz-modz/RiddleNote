export const imageLightbox = $state<{
  open: boolean;
  src: string;
  alt: string;
  /** Inline SVG markup rendered instead of `src` (mermaid diagrams). */
  svg: string;
}>({
  open: false,
  src: "",
  alt: "",
  svg: "",
});

export function openImageLightbox(src: string, alt = "") {
  imageLightbox.src = src;
  imageLightbox.alt = alt;
  imageLightbox.svg = "";
  imageLightbox.open = true;
}

export function openSvgLightbox(svg: string, alt = "Diagram preview") {
  imageLightbox.src = "";
  imageLightbox.alt = alt;
  imageLightbox.svg = svg;
  imageLightbox.open = true;
}

export function closeImageLightbox() {
  imageLightbox.open = false;
}
