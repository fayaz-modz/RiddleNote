import { exportScene } from "@excalidraw/excalidraw";
import { parseScene } from "./sync";

export async function renderSceneToSvg(
  rawJson: string,
  theme: "light" | "dark"
): Promise<{ kind: "svg"; content: string }> {
  const scene = parseScene(rawJson);
  if (scene.elements.length === 0) {
    return {
      kind: "svg",
      content: `<svg xmlns="http://www.w3.org/2000/svg" width="240" height="80" viewBox="0 0 240 80"><text x="120" y="44" text-anchor="middle" fill="currentColor" font-size="13" opacity="0.6">Empty Excalidraw drawing</text></svg>`,
    };
  }
  const svg = await exportScene({
    type: "svg",
    data: {
      elements: scene.elements as never,
      appState: {
        ...scene.appState,
        exportBackground: false,
        exportWithDarkMode: theme === "dark",
        viewBackgroundColor: "transparent",
      } as never,
      files: scene.files as never,
    },
    config: {
      theme,
      canvasBackgroundColor: false,
    },
  });
  svg.style.maxWidth = "100%";
  svg.style.height = "auto";
  svg.style.background = "transparent";
  return { kind: "svg", content: svg.outerHTML };
}
