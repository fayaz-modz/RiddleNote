import { extractFrontmatter } from "./frontmatter";
import { getTaskStatus } from "./taskStatus";

export interface BlockRef {
  id: string;
  line: number;
  text: string;
}

export interface HeadingRef {
  level: number;
  text: string;
  line: number;
}

export interface TaskRef {
  text: string;
  /** Raw marker char inside brackets (" " = unchecked). */
  marker: string;
  /** Status label (Todo/Done/In progress/…). */
  status: string;
  /** Whether the status reads as completed. */
  done: boolean;
  checked: boolean;
  line: number;
  /** Text of the enclosing heading, "" if none. */
  heading: string;
}

export interface FileMeta {
  links: string[];
  tags: string[];
  properties: Array<{ key: string; value: string }>;
  headings: HeadingRef[];
  blocks: BlockRef[];
  tasks: TaskRef[];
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
  return tag
    .replace(/^#+/, "")
    .trim()
    .replace(/^\/+|\/+$/g, "")
    .replace(/[.,:;!?]+$/g, "")
    .replace(/\/{2,}/g, "/")
    .toLowerCase();
}

export function expandTagHierarchy(tag: string): string[] {
  const clean = normalizeTag(tag);
  if (!clean) return [];
  const parts = clean.split("/").filter(Boolean);
  const out: string[] = [];
  for (let i = 0; i < parts.length; i++) {
    out.push(parts.slice(0, i + 1).join("/"));
  }
  return out;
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
  const text = stripCode(body)
    .replace(/<!--[\s\S]*?-->/g, " ")
    .replace(/<script\b[^>]*>[\s\S]*?<\/script>/gi, " ")
    .replace(/<style\b[^>]*>[\s\S]*?<\/style>/gi, " ")
    .replace(/<[^>]+>/g, " ");
  const tags = new Set<string>();
  for (const match of text.matchAll(/(?:^|[\s(])#([\w/-]*[A-Za-z][\w/-]*)/g)) {
    const normalized = normalizeTag(match[1]);
    if (normalized) tags.add(normalized);
  }
  return [...tags];
}

export function extractHeadings(body: string): HeadingRef[] {
  const out: HeadingRef[] = [];
  let inFence = false;
  const lines = body.split(/\r?\n/);
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (/^\s*(?:```|~~~)/.test(line)) {
      inFence = !inFence;
      continue;
    }
    if (inFence) continue;
    const m = line.match(/^(#{1,6})\s+(.+?)\s*#*$/);
    if (m) out.push({ level: m[1].length, text: m[2].trim(), line: i + 1 });
  }
  return out;
}

/** Checklist/task items (`- [ ] …`, `1. [/] …`, `> - [x] …`), fenced-code aware. */
export function extractTasks(body: string): TaskRef[] {
  const out: TaskRef[] = [];
  let inFence = false;
  let heading = "";
  const lines = body.split(/\r?\n/);
  for (let i = 0; i < lines.length; i++) {
    let line = lines[i];
    if (/^\s*(?:```|~~~)/.test(line)) {
      inFence = !inFence;
      continue;
    }
    if (inFence) continue;
    const h = line.match(/^#{1,6}\s+(.+?)\s*#*$/);
    if (h) {
      heading = h[1].trim();
      continue;
    }
    // unwrap blockquote prefixes: `> - [ ] task`, `>> - [ ] task`
    line = line.replace(/^(\s*)>\s?/, "$1");
    const m = line.match(/^\s*(?:[-*+]|\d+[.)])\s+\[([^\]]+)\](\s+)(.*)$/);
    if (!m) continue;
    const marker = m[1];
    const status = getTaskStatus(marker);
    if (!status) continue;
    out.push({
      text: m[3].trim(),
      marker: status.marker,
      status: status.label,
      done: status.done,
      checked: status.done,
      line: i + 1,
      heading,
    });
  }
  return out;
}

export function extractBlocks(body: string): BlockRef[] {
  const out: BlockRef[] = [];
  let inFence = false;
  const lines = body.split(/\r?\n/);
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (/^\s*(?:```|~~~)/.test(line)) {
      inFence = !inFence;
      continue;
    }
    if (inFence) continue;
    const m = line.match(/(?:^|\s)\^([a-zA-Z0-9_-]+)\s*$/);
    if (m) {
      const preview = line.slice(0, m.index ?? line.length).trim();
      out.push({ id: m[1], line: i + 1, text: preview });
    }
  }
  return out;
}

export function extractNoteFragment(markdown: string, rawTarget: string): string {
  const hashIdx = rawTarget.indexOf("#");
  if (hashIdx < 0) return markdown;
  const fragment = rawTarget.slice(hashIdx + 1).trim();
  if (!fragment) return markdown;

  const { body } = extractFrontmatter(markdown);
  const lines = body.split(/\r?\n/);

  if (fragment.startsWith("^")) {
    const targetId = fragment.slice(1).trim();
    if (!targetId) return markdown;
    let inFence = false;
    for (let i = 0; i < lines.length; i++) {
      if (/^\s*(?:```|~~~)/.test(lines[i])) inFence = !inFence;
      if (inFence) continue;
      const m = lines[i].match(new RegExp(`(?:^|\\s)\\^${targetId.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}\\s*$`));
      if (m) {
        let start = i;
        while (start > 0 && lines[start - 1].trim() !== "" && !/^#{1,6}\s/.test(lines[start - 1])) {
          start--;
        }
        const slice = lines.slice(start, i + 1);
        slice[slice.length - 1] = slice[slice.length - 1].replace(
          new RegExp(`\\s*\\^${targetId.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}\\s*$`),
          ""
        );
        return slice.join("\n").trim();
      }
    }
    return markdown;
  }

  const targetHeading = fragment.toLowerCase();
  let inFence = false;
  let startIdx = -1;
  let startLevel = 0;
  for (let i = 0; i < lines.length; i++) {
    if (/^\s*(?:```|~~~)/.test(lines[i])) {
      inFence = !inFence;
      continue;
    }
    if (inFence) continue;
    const hm = lines[i].match(/^(#{1,6})\s+(.+?)\s*#*$/);
    if (!hm) continue;
    if (startIdx < 0) {
      if (hm[2].trim().toLowerCase() === targetHeading) {
        startIdx = i;
        startLevel = hm[1].length;
      }
    } else if (hm[1].length <= startLevel) {
      return lines.slice(startIdx, i).join("\n").trim();
    }
  }
  return startIdx >= 0 ? lines.slice(startIdx).join("\n").trim() : markdown;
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

  return {
    links: extractLinks(body),
    tags: [...tags],
    properties,
    headings: extractHeadings(body),
    blocks: extractBlocks(body),
    tasks: extractTasks(body),
  };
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
