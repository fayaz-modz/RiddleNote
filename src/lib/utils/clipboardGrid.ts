/**
 * Clipboard TSV → grid splitting, in the two variants the codebase has
 * always had, preserved verbatim:
 *
 * - `parseClipboardGrid` (markdown table widget): normalises `\r\n` only
 *   (a lone `\r` stays inside a cell) and strips one trailing newline.
 * - `parseDbClipboardGrid` (database grid): normalises `\r\n` and lone
 *   `\r`, then drops one trailing empty line.
 *
 * For ordinary tab/newline clipboard text the two agree; they differ only
 * on lone-`\r` line endings.
 */
export function parseClipboardGrid(text: string): string[][] {
  const normalized = text.replace(/\r\n/g, "\n").replace(/\n$/, "");
  return normalized.split("\n").map((line) => line.split("\t"));
}

export function parseDbClipboardGrid(text: string): string[][] {
  const lines = text.replace(/\r\n?/g, "\n").split("\n");
  if (lines.length > 1 && lines[lines.length - 1] === "") lines.pop();
  return lines.map((l) => l.split("\t"));
}
