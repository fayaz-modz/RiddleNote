let mermaidSeq = 0;
let initializedTheme: string | null = null;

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
