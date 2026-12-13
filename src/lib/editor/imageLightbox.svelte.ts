export const imageLightbox = $state<{
  open: boolean;
  src: string;
  alt: string;
}>({
  open: false,
  src: "",
  alt: "",
});

export function openImageLightbox(src: string, alt = "") {
  imageLightbox.src = src;
  imageLightbox.alt = alt;
  imageLightbox.open = true;
}

export function closeImageLightbox() {
  imageLightbox.open = false;
}
