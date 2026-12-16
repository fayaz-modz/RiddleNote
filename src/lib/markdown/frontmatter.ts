function splitFrontmatter(content: string): {
  entries: Array<[string, string]>;
  body: string;
} {
  const match = content.match(/^---\r?\n([\s\S]*?)\r?\n---\r?\n?/);
  if (!match) return { entries: [], body: content };
  const entries: Array<[string, string]> = [];
  for (const line of match[1].split(/\r?\n/)) {
    const index = line.indexOf(":");
    if (index > 0) {
      entries.push([line.slice(0, index).trim(), line.slice(index + 1).trim()]);
    }
  }
  return { entries, body: content.slice(match[0].length) };
}

function joinFrontmatter(entries: Array<[string, string]>, body: string): string {
  if (entries.length === 0) return body;
  const block = entries.map(([key, value]) => `${key}: ${value}`).join("\n");
  return `---\n${block}\n---\n${body.replace(/^\n+/, "")}`;
}

export function readFrontmatter(content: string): Array<[string, string]> {
  return splitFrontmatter(content).entries;
}

export function updateFrontmatter(
  content: string,
  mutate: (entries: Array<[string, string]>) => Array<[string, string]>
): string {
  const { entries, body } = splitFrontmatter(content);
  return joinFrontmatter(mutate(entries), body);
}

export function setFrontmatterValue(content: string, key: string, value: string): string {
  return updateFrontmatter(content, (entries) => {
    const index = entries.findIndex(([entryKey]) => entryKey === key);
    if (index >= 0) entries[index] = [key, value];
    else entries.push([key, value]);
    return entries;
  });
}

export function removeFrontmatterKey(content: string, key: string): string {
  return updateFrontmatter(content, (entries) =>
    entries.filter(([entryKey]) => entryKey !== key)
  );
}

/**
 * Frontmatter handling for reading/rendering. This module intentionally
 * keeps three subtly different splitting semantics, one per caller family,
 * preserved verbatim from before consolidation:
 *
 * - `splitFrontmatter`/`joinFrontmatter` above (Properties panel edits):
 *   the closing delimiter consumes at most one trailing newline, and
 *   joining strips leading blank lines from the body.
 * - `extractFrontmatter` below (renderer, link extraction, properties
 *   display): the closing delimiter consumes *all* trailing newlines, so
 *   the body starts at the first non-blank line.
 * - `frontmatterBlock`/`buildFrontmatterDoc` below (editor): spacing after
 *   the closing delimiter is user content and is preserved exactly.
 */
export interface ParsedFrontmatter {
  entries: Array<{ key: string; value: string }>;
  body: string;
}

export function extractFrontmatter(markdown: string): ParsedFrontmatter {
  const match = markdown.match(/^---\r?\n([\s\S]*?)\r?\n---\r?\n*/);
  if (!match) {
    return { entries: [], body: markdown };
  }
  const entries: Array<{ key: string; value: string }> = [];
  for (const line of match[1].split(/\r?\n/)) {
    const idx = line.indexOf(":");
    if (idx > 0) {
      const key = line.slice(0, idx).trim();
      const value = line.slice(idx + 1).trim();
      if (key) entries.push({ key, value });
    }
  }
  return {
    entries,
    body: markdown.slice(match[0].length),
  };
}

/**
 * The leading YAML block exactly as the editor delimits it: from the
 * opening `---` through the closing `---` plus one trailing newline (or
 * end of input). Returns the block text, or null when there is none.
 */
export function frontmatterBlock(text: string): string | null {
  const match = text.match(/^---\r?\n[\s\S]*?\r?\n---(?:\r?\n|$)/);
  return match ? match[0] : null;
}

export function buildFrontmatterDoc(
  docText: string,
  entries: Array<{ key: string; value: string }>
): { text: string; prevHeader: string; nextHeader: string } {
  const nextHeader =
    entries.length === 0
      ? ""
      : `---\n${entries
          .map((e) => (e.value ? `${e.key}: ${e.value}` : `${e.key}:`))
          .join("\n")}\n---`;
  const prevMatch = docText.match(/^---\r?\n[\s\S]*?\r?\n---/);
  if (prevMatch) {
    const prevHeader = prevMatch[0];
    const rest = docText.slice(prevMatch[0].length);
    if (!nextHeader) {
      // Removing the last property also drops the blank line(s) that
      // separated the YAML block from the note body.
      return {
        text: rest.replace(/^(?:\r?\n)+/, ""),
        prevHeader,
        nextHeader,
      };
    }
    // Preserve the exact newline spacing between the closing delimiter and
    // the note body (users may leave multiple empty lines there).
    return { text: `${nextHeader}${rest}`, prevHeader, nextHeader };
  }
  if (!nextHeader) return { text: docText, prevHeader: "", nextHeader: "" };
  return {
    text: `${nextHeader}\n\n${docText}`,
    prevHeader: "",
    nextHeader,
  };
}
