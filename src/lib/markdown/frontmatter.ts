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
