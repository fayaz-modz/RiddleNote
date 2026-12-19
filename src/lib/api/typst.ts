import { invoke } from "@tauri-apps/api/core";

export interface TypstPageSize {
  width: number;
  height: number;
}

export interface TypstDiagnostic {
  severity: "error" | "warning";
  message: string;
  line: number;
  column: number;
  endLine: number;
  endColumn: number;
  file: string | null;
}

export interface TypstTextSpan {
  x: number;
  y: number;
  width: number;
  size: number;
  text: string;
}

export interface TypstLink {
  x: number;
  y: number;
  width: number;
  height: number;
  url: string | null;
  targetPage: number | null;
  targetX: number | null;
  targetY: number | null;
}

export interface TypstRenderResult {
  pages: string[];
  pageSizes: TypstPageSize[];
  pageText: TypstTextSpan[][];
  pageLinks: TypstLink[][];
  diagnostics: TypstDiagnostic[];
  compileMs: number;
}

export interface TypstExportResult {
  files: string[];
  pageCount: number;
}

export async function typstRenderSvg(
  vaultPath: string,
  relPath: string,
  sourceOverride: string | null,
  autoFetchPackages = true
): Promise<TypstRenderResult> {
  return invoke<TypstRenderResult>("typst_render_svg", {
    vaultPath,
    relPath,
    sourceOverride,
    autoFetchPackages,
  });
}

export async function typstExportPdf(
  vaultPath: string,
  relPath: string,
  sourceOverride: string | null,
  outPath: string,
  autoFetchPackages = true
): Promise<TypstExportResult> {
  return invoke<TypstExportResult>("typst_export_pdf", {
    vaultPath,
    relPath,
    sourceOverride,
    outPath,
    autoFetchPackages,
  });
}

export async function typstExportSvg(
  vaultPath: string,
  relPath: string,
  sourceOverride: string | null,
  outPath: string,
  autoFetchPackages = true
): Promise<TypstExportResult> {
  return invoke<TypstExportResult>("typst_export_svg", {
    vaultPath,
    relPath,
    sourceOverride,
    outPath,
    autoFetchPackages,
  });
}

export interface TypstCompletionItem {
  label: string;
  kind: string;
  apply: string | null;
  detail: string | null;
}

export interface TypstCompletionResult {
  from: number;
  items: TypstCompletionItem[];
}

export interface TypstHoverResult {
  kind: "text" | "code";
  content: string;
}

export interface TypstDefinitionResult {
  relPath: string;
  line: number;
  column: number;
}

export async function typstComplete(
  vaultPath: string,
  relPath: string,
  sourceOverride: string | null,
  cursor: number,
  explicit: boolean
): Promise<TypstCompletionResult | null> {
  return invoke<TypstCompletionResult | null>("typst_complete", {
    vaultPath,
    relPath,
    sourceOverride,
    cursor,
    explicit,
    autoFetchPackages: false,
  });
}

export async function typstHover(
  vaultPath: string,
  relPath: string,
  sourceOverride: string | null,
  cursor: number
): Promise<TypstHoverResult | null> {
  return invoke<TypstHoverResult | null>("typst_hover", {
    vaultPath,
    relPath,
    sourceOverride,
    cursor,
    autoFetchPackages: false,
  });
}

export async function typstDefinition(
  vaultPath: string,
  relPath: string,
  sourceOverride: string | null,
  cursor: number
): Promise<TypstDefinitionResult | null> {
  return invoke<TypstDefinitionResult | null>("typst_definition", {
    vaultPath,
    relPath,
    sourceOverride,
    cursor,
    autoFetchPackages: false,
  });
}

export async function typstFormat(source: string): Promise<string> {
  return invoke<string>("typst_format", { source });
}

export interface TypstInitResult {
  dir: string;
  entrypoint: string;
}

export function renderTypstPagesWithText(
  container: HTMLElement,
  res: TypstRenderResult,
  options?: { inline?: boolean }
): void {
  const inline = options?.inline ?? false;
  container.innerHTML = "";
  const count = inline ? Math.min(1, res.pages.length) : res.pages.length;
  for (let i = 0; i < count; i++) {
    const pageDiv = document.createElement("div");
    pageDiv.className = "rn-typst-embed-page";
    pageDiv.innerHTML = res.pages[i];
    const sz = res.pageSizes[i];
    const spans = res.pageText?.[i] ?? [];
    if (sz && sz.width > 0 && sz.height > 0 && spans.length > 0) {
      const layer = document.createElement("div");
      layer.className = "rn-typst-text-layer";
      for (const s of spans) {
        const el = document.createElement("span");
        el.textContent = s.text;
        el.style.left = `${(s.x / sz.width) * 100}%`;
        el.style.top = `${((s.y - s.size * 0.82) / sz.height) * 100}%`;
        el.style.width = `${(s.width / sz.width) * 100}%`;
        el.style.fontSize = `${s.size}pt`;
        layer.appendChild(el);
      }
      pageDiv.appendChild(layer);
    }
    container.appendChild(pageDiv);
  }
}

export async function typstInitTemplate(
  vaultPath: string,
  spec: string,
  targetDir?: string
): Promise<TypstInitResult> {
  return invoke<TypstInitResult>("typst_init_template", {
    vaultPath,
    spec,
    targetDir: targetDir ?? null,
  });
}
