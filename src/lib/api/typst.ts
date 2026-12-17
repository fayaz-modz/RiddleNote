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

export interface TypstRenderResult {
  pages: string[];
  pageSizes: TypstPageSize[];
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
