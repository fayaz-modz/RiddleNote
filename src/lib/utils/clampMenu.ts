/** Clamp a `position: fixed` menu inside the viewport with a small margin. */
export function clampFixedMenu(node: HTMLElement, _trigger?: unknown) {
  const margin = 8;

  const update = () => {
    if (node.classList.contains("rn-ctx-bottom-sheet")) return;
    node.style.maxHeight = "";
    const rect = node.getBoundingClientRect();
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    const left = Math.max(margin, Math.min(rect.left, vw - rect.width - margin));
    const maxHeight = Math.max(120, vh - margin * 2);
    const clampedHeight = Math.min(rect.height, maxHeight);
    const top = Math.max(margin, Math.min(rect.top, vh - clampedHeight - margin));
    node.style.left = `${left}px`;
    node.style.top = `${top}px`;
    node.style.maxHeight = `${maxHeight}px`;
    node.style.overflowY = "auto";
  };

  requestAnimationFrame(update);

  return {
    update() {
      requestAnimationFrame(update);
    },
  };
}

/** Shift an `position: absolute` menu so it stays inside the viewport. */
export function clampAbsoluteMenu(node: HTMLElement, _trigger?: unknown) {
  const margin = 8;

  const update = () => {
    node.style.transform = "";
    const rect = node.getBoundingClientRect();
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    let dx = 0;
    let dy = 0;
    if (rect.right > vw - margin) {
      dx = vw - margin - rect.right;
    }
    if (rect.left + dx < margin) {
      dx = margin - rect.left;
    }
    if (rect.bottom > vh - margin) {
      dy = vh - margin - rect.bottom;
    }
    if (rect.top + dy < margin) {
      dy = margin - rect.top;
    }
    if (dx !== 0 || dy !== 0) {
      node.style.transform = `translate(${Math.round(dx)}px, ${Math.round(dy)}px)`;
    }
  };

  requestAnimationFrame(update);

  return {
    update() {
      requestAnimationFrame(update);
    },
  };
}
