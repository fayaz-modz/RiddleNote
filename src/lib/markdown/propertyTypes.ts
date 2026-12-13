export type PropertyType =
  | "text"
  | "list"
  | "number"
  | "checkbox"
  | "date"
  | "datetime"
  | "tags";

export interface PropertyTypeOption {
  type: PropertyType;
  label: string;
}

export const PROPERTY_TYPE_OPTIONS: PropertyTypeOption[] = [
  { type: "checkbox", label: "Checkbox" },
  { type: "date", label: "Date" },
  { type: "datetime", label: "Date & time" },
  { type: "list", label: "List" },
  { type: "number", label: "Number" },
  { type: "tags", label: "Tags" },
  { type: "text", label: "Text" },
];

export const BUILTIN_PROPERTY_SUGGESTIONS: Array<{
  key: string;
  defaultType: PropertyType;
}> = [
  { key: "tags", defaultType: "tags" },
  { key: "aliases", defaultType: "list" },
  { key: "cssclasses", defaultType: "list" },
];

export function isListValue(value: string): boolean {
  return /^\[[^\]]*\]$/.test(value.trim());
}

export function parseListValue(value: string): string[] {
  const trimmed = value.trim();
  if (!trimmed) return [];
  if (isListValue(trimmed)) {
    return trimmed
      .replace(/^\[|\]$/g, "")
      .split(",")
      .map((s) => s.trim())
      .filter(Boolean);
  }
  return trimmed
    .split(",")
    .map((s) => s.trim())
    .filter(Boolean);
}

export function formatListValue(items: string[]): string {
  return `[${items.join(", ")}]`;
}

export function extractNoteCssClasses(
  entries: Array<{ key: string; value: string }>
): string {
  const classes: string[] = [];
  for (const entry of entries) {
    const k = entry.key.trim().toLowerCase();
    if (k !== "cssclasses" && k !== "cssclass") continue;
    for (const item of parseListValue(entry.value)) {
      for (const token of item.split(/\s+/)) {
        const clean = token.trim();
        if (clean && /^[a-zA-Z_-][a-zA-Z0-9_-]*$/.test(clean) && !classes.includes(clean)) {
          classes.push(clean);
        }
      }
    }
  }
  return classes.join(" ");
}

export function inferPropertyType(key: string, value: string): PropertyType {
  const lower = key.trim().toLowerCase();
  if (lower === "tags" || lower === "tag") return "tags";
  if (lower === "cssclasses" || lower === "aliases") return "list";

  const trimmed = value.trim();
  if (isListValue(trimmed)) return "list";
  if (trimmed === "true" || trimmed === "false") return "checkbox";
  if (/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}/.test(trimmed)) return "datetime";
  if (/^\d{4}-\d{2}-\d{2}$/.test(trimmed)) return "date";
  if (/^-?\d+(\.\d+)?$/.test(trimmed)) return "number";
  return "text";
}

export function loadVaultPropertyTypes(
  vaultPath: string
): Record<string, PropertyType> {
  if (typeof localStorage === "undefined" || !vaultPath) return {};
  try {
    const raw = localStorage.getItem(`rn:prop-types:${vaultPath}`);
    return raw ? (JSON.parse(raw) as Record<string, PropertyType>) : {};
  } catch {
    return {};
  }
}

export function saveVaultPropertyTypes(
  vaultPath: string,
  types: Record<string, PropertyType>
): void {
  if (typeof localStorage === "undefined" || !vaultPath) return;
  try {
    localStorage.setItem(`rn:prop-types:${vaultPath}`, JSON.stringify(types));
  } catch {
    // ignore storage quota errors
  }
}

export function convertValueForType(
  value: string,
  targetType: PropertyType
): string {
  const trimmed = value.trim();
  switch (targetType) {
    case "tags":
    case "list": {
      if (!trimmed) return "[]";
      if (isListValue(trimmed)) return trimmed;
      return formatListValue(parseListValue(trimmed));
    }
    case "checkbox": {
      if (trimmed.toLowerCase() === "true" || trimmed === "1") return "true";
      return "false";
    }
    case "number": {
      const num = Number(trimmed);
      return trimmed && !Number.isNaN(num) ? String(num) : "";
    }
    case "date": {
      if (/^\d{4}-\d{2}-\d{2}/.test(trimmed)) return trimmed.slice(0, 10);
      return "";
    }
    case "datetime": {
      if (/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}/.test(trimmed)) {
        return trimmed.slice(0, 16);
      }
      if (/^\d{4}-\d{2}-\d{2}$/.test(trimmed)) {
        return `${trimmed}T00:00`;
      }
      return "";
    }
    case "text": {
      if (isListValue(trimmed)) return parseListValue(trimmed).join(", ");
      return value;
    }
  }
}
