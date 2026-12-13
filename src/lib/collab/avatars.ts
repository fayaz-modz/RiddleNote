export interface AvatarDef {
  id: string;
  label: string;
  bg: string;
  skin: string;
  hair: string;
  shirt: string;
  hairStyle:
    | "short"
    | "bob"
    | "curly"
    | "long"
    | "bun"
    | "spiky"
    | "parted"
    | "wavy";
  accessory?: "glasses" | "roundGlasses" | "headphones" | "beanie" | "cap" | "blush";
}

export const AVATARS: AvatarDef[] = [
  { id: "av-01", label: "Mina", bg: "#dbeafe", skin: "#f6d2b6", hair: "#2b2118", shirt: "#e11d48", hairStyle: "bob", accessory: "blush" },
  { id: "av-02", label: "Liam", bg: "#fef3c7", skin: "#ecc1a1", hair: "#5a3825", shirt: "#1e293b", hairStyle: "parted" },
  { id: "av-03", label: "Zara", bg: "#dcfce7", skin: "#8d5524", hair: "#1a1412", shirt: "#ea580c", hairStyle: "curly", accessory: "blush" },
  { id: "av-04", label: "Arjun", bg: "#e2e8f0", skin: "#c68642", hair: "#171717", shirt: "#334155", hairStyle: "short", accessory: "glasses" },
  { id: "av-05", label: "Sora", bg: "#f3e8ff", skin: "#f5cba7", hair: "#111827", shirt: "#6366f1", hairStyle: "long" },
  { id: "av-06", label: "Noah", bg: "#fee2e2", skin: "#f1c27d", hair: "#92400e", shirt: "#0f766e", hairStyle: "spiky", accessory: "headphones" },
  { id: "av-07", label: "Maya", bg: "#ccfbf1", skin: "#d99b66", hair: "#291d18", shirt: "#db2777", hairStyle: "bun", accessory: "roundGlasses" },
  { id: "av-08", label: "Kai", bg: "#fef9c3", skin: "#f4cbb2", hair: "#b45309", shirt: "#2563eb", hairStyle: "wavy", accessory: "beanie" },
  { id: "av-09", label: "Elena", bg: "#fce7f3", skin: "#fce0d2", hair: "#7c2d12", shirt: "#4f46e5", hairStyle: "long", accessory: "glasses" },
  { id: "av-10", label: "Mateo", bg: "#e0e7ff", skin: "#b87a4b", hair: "#1c1917", shirt: "#059669", hairStyle: "short", accessory: "cap" },
  { id: "av-11", label: "Aiko", bg: "#ffedd5", skin: "#f7d5ba", hair: "#0f172a", shirt: "#be123c", hairStyle: "bob", accessory: "roundGlasses" },
  { id: "av-12", label: "Tariq", bg: "#d1fae5", skin: "#a5693d", hair: "#18181b", shirt: "#0284c7", hairStyle: "curly", accessory: "headphones" },
  { id: "av-13", label: "Chloe", bg: "#ede9fe", skin: "#f8d8c4", hair: "#d97706", shirt: "#7c3aed", hairStyle: "wavy", accessory: "blush" },
  { id: "av-14", label: "Dev", bg: "#cffafe", skin: "#9c6137", hair: "#09090b", shirt: "#b45309", hairStyle: "parted", accessory: "glasses" },
  { id: "av-15", label: "Nadia", bg: "#ffe4e6", skin: "#d4986a", hair: "#3b2314", shirt: "#0d9488", hairStyle: "bun" },
  { id: "av-16", label: "Theo", bg: "#f1f5f9", skin: "#f2c6a0", hair: "#451a03", shirt: "#dc2626", hairStyle: "spiky", accessory: "beanie" },
  { id: "av-17", label: "Priya", bg: "#fef3c7", skin: "#b97948", hair: "#171717", shirt: "#9333ea", hairStyle: "long", accessory: "blush" },
  { id: "av-18", label: "Felix", bg: "#dcfce7", skin: "#f5cfb3", hair: "#b91c1c", shirt: "#1d4ed8", hairStyle: "curly", accessory: "roundGlasses" },
  { id: "av-19", label: "Hana", bg: "#e0f2fe", skin: "#f9dec9", hair: "#1e293b", shirt: "#15803d", hairStyle: "short", accessory: "headphones" },
  { id: "av-20", label: "Omar", bg: "#fae8ff", skin: "#844d26", hair: "#0f0f0f", shirt: "#d97706", hairStyle: "parted" },
  { id: "av-21", label: "Ruby", bg: "#fed7aa", skin: "#f1c29b", hair: "#7f1d1d", shirt: "#0f172a", hairStyle: "bob", accessory: "cap" },
  { id: "av-22", label: "Jonas", bg: "#d9f99d", skin: "#eab68e", hair: "#a16207", shirt: "#4338ca", hairStyle: "wavy" },
  { id: "av-23", label: "Yuna", bg: "#fbcfe8", skin: "#f8d5bd", hair: "#312e81", shirt: "#0369a1", hairStyle: "bun", accessory: "glasses" },
  { id: "av-24", label: "Sam", bg: "#cbd5e1", skin: "#734222", hair: "#18181b", shirt: "#be185d", hairStyle: "spiky", accessory: "roundGlasses" },
];

function hashString(input: string): number {
  let h = 2166136261;
  for (let i = 0; i < input.length; i += 1) {
    h ^= input.charCodeAt(i);
    h = Math.imul(h, 16777619);
  }
  return h >>> 0;
}

export function resolveAvatar(avatarId?: string, fallbackSeed = ""): AvatarDef {
  if (avatarId) {
    const found = AVATARS.find((a) => a.id === avatarId);
    if (found) return found;
  }
  const idx = hashString(fallbackSeed || "riddlenote") % AVATARS.length;
  return AVATARS[idx];
}

function hairPath(style: AvatarDef["hairStyle"], color: string): string {
  switch (style) {
    case "bob":
      return `<path d="M16 32 C16 14, 48 14, 48 32 L49 44 C46 43, 44 39, 44 33 C40 24, 24 24, 20 33 C20 39, 18 43, 15 44 Z" fill="${color}"/>`;
    case "long":
      return `<path d="M15 32 C15 13, 49 13, 49 32 L51 54 C46 53, 44 48, 44 35 C41 24, 23 24, 20 35 C20 48, 18 53, 13 54 Z" fill="${color}"/>`;
    case "curly":
      return `<g fill="${color}"><circle cx="20" cy="24" r="7"/><circle cx="32" cy="18" r="8"/><circle cx="44" cy="24" r="7"/><circle cx="17" cy="32" r="5"/><circle cx="47" cy="32" r="5"/></g>`;
    case "bun":
      return `<circle cx="32" cy="12" r="7" fill="${color}"/><path d="M17 31 C17 16, 47 16, 47 31 C43 24, 21 24, 17 31 Z" fill="${color}"/>`;
    case "spiky":
      return `<path d="M17 31 L18 19 L25 22 L31 12 L38 21 L45 16 L47 31 C42 25, 22 25, 17 31 Z" fill="${color}"/>`;
    case "parted":
      return `<path d="M17 31 C17 15, 47 15, 47 31 C42 25, 34 22, 27 27 C23 24, 19 27, 17 31 Z" fill="${color}"/>`;
    case "wavy":
      return `<path d="M16 33 C16 15, 48 15, 48 33 C45 27, 39 24, 32 26 C25 24, 19 27, 16 33 Z" fill="${color}"/>`;
    case "short":
    default:
      return `<path d="M18 30 C18 15, 46 15, 46 30 C42 23, 22 23, 18 30 Z" fill="${color}"/>`;
  }
}

function accessoryMarkup(acc?: AvatarDef["accessory"]): string {
  switch (acc) {
    case "glasses":
      return `<g fill="none" stroke="#1e293b" stroke-width="1.8"><rect x="20" y="29" width="10" height="7" rx="2"/><rect x="34" y="29" width="10" height="7" rx="2"/><line x1="30" y1="32" x2="34" y2="32"/></g>`;
    case "roundGlasses":
      return `<g fill="none" stroke="#334155" stroke-width="1.8"><circle cx="25" cy="33" r="4.5"/><circle cx="39" cy="33" r="4.5"/><line x1="29.5" y1="33" x2="34.5" y2="33"/></g>`;
    case "headphones":
      return `<g><path d="M15 33 C15 17, 49 17, 49 33" fill="none" stroke="#334155" stroke-width="3" stroke-linecap="round"/><rect x="12" y="29" width="5" height="10" rx="2.5" fill="#1e293b"/><rect x="47" y="29" width="5" height="10" rx="2.5" fill="#1e293b"/></g>`;
    case "beanie":
      return `<path d="M16 25 C18 13, 46 13, 48 25 Z" fill="#dc2626"/><rect x="15" y="22" width="34" height="5" rx="2.5" fill="#b91c1c"/>`;
    case "cap":
      return `<path d="M17 24 C18 14, 46 14, 47 24 Z" fill="#1d4ed8"/><path d="M16 23 L52 24 C49 27, 38 26, 16 25 Z" fill="#1e40af"/>`;
    case "blush":
      return `<g fill="#f43f5e" opacity="0.28"><circle cx="22" cy="37" r="2.4"/><circle cx="42" cy="37" r="2.4"/></g>`;
    default:
      return "";
  }
}

export function avatarSvgString(avatar: AvatarDef): string {
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64" width="64" height="64"><rect width="64" height="64" rx="32" fill="${avatar.bg}"/><path d="M12 64 C13 48, 22 44, 32 44 C42 44, 51 48, 52 64 Z" fill="${avatar.shirt}"/><rect x="28" y="39" width="8" height="8" rx="3" fill="${avatar.skin}"/><circle cx="32" cy="32" r="13" fill="${avatar.skin}"/><circle cx="26.5" cy="32.5" r="1.7" fill="#1e293b"/><circle cx="37.5" cy="32.5" r="1.7" fill="#1e293b"/><path d="M27.5 38.5 Q32 41.8 36.5 38.5" fill="none" stroke="#7c2d12" stroke-width="1.7" stroke-linecap="round"/>${hairPath(avatar.hairStyle, avatar.hair)}${accessoryMarkup(avatar.accessory)}</svg>`;
}

export function avatarDataUrl(avatarId?: string, fallbackSeed = ""): string {
  const av = resolveAvatar(avatarId, fallbackSeed);
  return `data:image/svg+xml;utf8,${encodeURIComponent(avatarSvgString(av))}`;
}
