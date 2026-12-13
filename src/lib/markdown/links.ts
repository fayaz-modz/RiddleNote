import { extractFrontmatter } from "./renderer";

export interface FileMeta {
  links: string[];
  tags: string[];
  properties: Array<{ key: string; value: string }>;
}

export interface LinkRef {
  target: string;
  resolved: string | null;
}

function stripCode(body: string): string {
  return body
    .replace(/^(`{3,}|~{3,})[^\n]*\n[\s\S]*?^\1[^\n]*$/gm, "")
    .replace(/`[^`\n]*`/g, "");
}

export function normalizeTag(tag: string): string {
  return tag.replace(/^#+/, "").trim().toLowerCase();
}

export function extractLinks(body: string): string[] {
  const text = stripCode(body);
  const links: string[] = [];
  for (const match of text.matchAll(/!?\[\[([^\]]+)\]\]/g)) {
    const raw = match[1].split("|")[0].trim();
    if (raw) links.push(raw);
  }
  for (const match of text.matchAll(/!?\[[^\]]*\]\(\s*<?([^)\s>]+)>?(?:\s+["'][^"']*["'])?\s*\)/g)) {
    const raw = match[1].trim();
    if (!raw || /^[a-z][a-z0-9+.-]*:/i.test(raw) || raw.startsWith("#")) continue;
    links.push(decodeURIComponent(raw));
  }
  return links;
}

export function extractTags(body: string): string[] {
  const text = stripCode(body);
  const tags = new Set<string>();
  for (const match of text.matchAll(/(?:^|[\s(])#([\w/-]*[A-Za-z][\w/-]*)/g)) {
    tags.add(normalizeTag(match[1]));
  }
  return [...tags];
}

export function parseFile(content: string): FileMeta {
  const { entries, body } = extractFrontmatter(content);
  const tags = new Set(extractTags(body));
  const properties: Array<{ key: string; value: string }> = [];

  for (const entry of entries) {
    properties.push({ key: entry.key, value: entry.value });
    const key = entry.key.toLowerCase();
    if (key === "tag" || key === "tags") {
      for (const tag of entry.value.replace(/^\[|\]$/g, "").split(/[,\s]+/)) {
        if (tag.trim()) tags.add(normalizeTag(tag));
      }
    }
  }

  for (const match of body.matchAll(/^([A-Za-z][\w-]*)::\s*(.+)$/gm)) {
    properties.push({ key: match[1], value: match[2].trim() });
  }

  return { links: extractLinks(body), tags: [...tags], properties };
}

export function resolveLink(raw: string, files: string[]): string | null {
  let target = raw.split("|")[0].split("#")[0].trim();
  if (!target) return null;
  target = target.replace(/^\.\//, "").replace(/^\/+/, "");
  if (!target) return null;
  const lower = target.toLowerCase();

  const exact = files.find((file) => file.toLowerCase() === lower);
  if (exact) return exact;

  const withMd = lower.endsWith(".md") ? lower : `${lower}.md`;
  const exactMd = files.find((file) => file.toLowerCase() === withMd);
  if (exactMd) return exactMd;

  const base = withMd.split("/").pop() ?? withMd;
  const byBase = files
    .filter((file) => (file.split("/").pop() ?? "").toLowerCase() === base)
    .sort((a, b) => a.length - b.length);
  if (byBase.length > 0) return byBase[0];

  const bySuffix = files
    .filter((file) => file.toLowerCase().endsWith(`/${withMd}`))
    .sort((a, b) => a.length - b.length);
  return bySuffix[0] ?? null;
}

export function displayLinkTarget(target: string): string {
  const clean = target.split("|")[0].split("#")[0].trim();
  const name = clean.split("/").pop() ?? clean;
  return name.replace(/\.md$/i, "");
}

export function noteLabel(relPath: string): string {
  return (relPath.split("/").pop() ?? relPath).replace(/\.md$/i, "");
}
