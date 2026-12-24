export interface DailyNotesSettings {
  format: string;
  templatePath: string;
  template: string;
}

export const DEFAULT_DAILY_NOTES_SETTINGS: DailyNotesSettings = {
  format: "Daily/YYYY-MM-DD",
  templatePath: "",
  template: "# {{title}}\n\n",
};

const SHORT_DAYS = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const LONG_DAYS = [
  "Sunday",
  "Monday",
  "Tuesday",
  "Wednesday",
  "Thursday",
  "Friday",
  "Saturday",
];
const SHORT_MONTHS = [
  "Jan", "Feb", "Mar", "Apr", "May", "Jun",
  "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
const LONG_MONTHS = [
  "January", "February", "March", "April", "May", "June",
  "July", "August", "September", "October", "November", "December",
];

function pad2(n: number): string {
  return String(n).padStart(2, "0");
}

export function formatDailyDate(date: Date, pattern: string): string {
  const yyyy = String(date.getFullYear());
  const yy = yyyy.slice(-2);
  const mm = pad2(date.getMonth() + 1);
  const dd = pad2(date.getDate());
  const hh = pad2(date.getHours());
  const min = pad2(date.getMinutes());
  const ss = pad2(date.getSeconds());
  const dow = date.getDay();
  const mon = date.getMonth();

  return pattern.replace(/YYYY|YY|MMMM|MMM|MM|DD|dddd|ddd|HH|mm|ss/g, (tok) => {
    switch (tok) {
      case "YYYY": return yyyy;
      case "YY": return yy;
      case "MMMM": return LONG_MONTHS[mon];
      case "MMM": return SHORT_MONTHS[mon];
      case "MM": return mm;
      case "DD": return dd;
      case "dddd": return LONG_DAYS[dow];
      case "ddd": return SHORT_DAYS[dow];
      case "HH": return hh;
      case "mm": return min;
      case "ss": return ss;
      default: return tok;
    }
  });
}

export function normalizeDailyNotePath(date: Date, format: string): string {
  const clean = (format || DEFAULT_DAILY_NOTES_SETTINGS.format)
    .trim()
    .replace(/^\/+/, "")
    .replace(/\/+$/, "");
  const formatted = formatDailyDate(date, clean || DEFAULT_DAILY_NOTES_SETTINGS.format);
  return formatted.endsWith(".md") ? formatted : `${formatted}.md`;
}

export function dailyNoteTitleFromPath(relPath: string): string {
  const base = relPath.split("/").pop() ?? relPath;
  return base.endsWith(".md") ? base.slice(0, -3) : base;
}

export function renderDailyTemplate(template: string, date: Date, relPath: string): string {
  const title = dailyNoteTitleFromPath(relPath);
  const defaultDate = formatDailyDate(date, "YYYY-MM-DD");
  const defaultTime = formatDailyDate(date, "HH:mm");

  return template
    .replace(/\{\{date:([^}]+)\}\}/g, (_, fmt: string) => formatDailyDate(date, fmt.trim()))
    .replace(/\{\{time:([^}]+)\}\}/g, (_, fmt: string) => formatDailyDate(date, fmt.trim()))
    .replace(/\{\{date\}\}/g, defaultDate)
    .replace(/\{\{time\}\}/g, defaultTime)
    .replace(/\{\{title\}\}/g, title);
}

export function mergeDailyNotesSettings(
  raw: Record<string, unknown> | null | undefined
): DailyNotesSettings {
  const format =
    typeof raw?.format === "string" && raw.format.trim()
      ? raw.format.trim()
      : DEFAULT_DAILY_NOTES_SETTINGS.format;
  const templatePath = typeof raw?.templatePath === "string" ? raw.templatePath.trim() : "";
  const template =
    typeof raw?.template === "string" ? raw.template : DEFAULT_DAILY_NOTES_SETTINGS.template;
  return { format, templatePath, template };
}
