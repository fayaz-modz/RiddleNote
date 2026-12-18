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
