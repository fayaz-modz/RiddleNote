/**
 * HTML escaping, in the two variants the codebase has always had:
 *
 * - `escapeHtml` also escapes `"` — the full variant, used by the markdown
 *   renderer, whose output places escaped values inside attributes.
 * - `escapeHtmlText` escapes only `&`, `<`, `>` — the text-node variant
 *   used by the table widget and code highlighting, preserved verbatim so
 *   their generated HTML is byte-identical to before consolidation.
 */
export function escapeHtml(value: string): string {
  return value
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

export function escapeHtmlText(text: string): string {
  return text.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
}
