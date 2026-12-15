export interface CalloutSpec {
  canonical: string;
  color: string;
  icon: string;
}

const ICONS = {
  note: '<path fill="currentColor" d="M227.31,73.37,182.63,28.68a16,16,0,0,0-22.63,0L36.69,152A15.86,15.86,0,0,0,32,163.31V208a16,16,0,0,0,16,16H92.69A15.86,15.86,0,0,0,104,219.31L227.31,96a16,16,0,0,0,0-22.63ZM92.69,208H48V163.31l88-88L180.69,120ZM192,108.68,147.31,64l24-24L216,84.68Z"/>',
  abstract: '<path fill="currentColor" d="M200,32H163.74a47.92,47.92,0,0,0-71.48,0H56A16,16,0,0,0,40,48V216a16,16,0,0,0,16,16H200a16,16,0,0,0,16-16V48A16,16,0,0,0,200,32Zm-72,0a32,32,0,0,1,32,32H96A32,32,0,0,1,128,32Zm72,184H56V48H82.75A47.93,47.93,0,0,0,80,64v8a8,8,0,0,0,8,8h80a8,8,0,0,0,8-8V64a47.93,47.93,0,0,0-2.75-16H200ZM88,120a8,8,0,0,1,8-8h64a8,8,0,0,1,0,16H96A8,8,0,0,1,88,120Zm0,32a8,8,0,0,1,8-8h64a8,8,0,0,1,0,16H96A8,8,0,0,1,88,152Z"/>',
  info: '<path fill="currentColor" d="M128,24A104,104,0,1,0,232,128,104.11,104.11,0,0,0,128,24Zm0,192a88,88,0,1,1,88-88A88.1,88.1,0,0,1,128,216Zm16-40a8,8,0,0,1-8,8,16,16,0,0,1-16-16V128a8,8,0,0,1,0-16,16,16,0,0,1,16,16v40A8,8,0,0,1,144,176ZM112,84a12,12,0,1,1,12,12A12,12,0,0,1,112,84Z"/>',
  tip: '<path fill="currentColor" d="M173.79,51.48a221.25,221.25,0,0,0-41.67-34.34,8,8,0,0,0-8.24,0A221.25,221.25,0,0,0,82.21,51.48C54.59,80.48,40,112.47,40,144a88,88,0,0,0,176,0C216,112.47,201.41,80.48,173.79,51.48ZM128,216a72.08,72.08,0,0,1-72-72c0-57.23,55.47-100.5,72-112.23,16.53,11.73,72,55,72,112.23A72.08,72.08,0,0,1,128,216Zm31.78-69.92a8,8,0,0,1-3.85,10.64,29.55,29.55,0,0,1-12.56,2.87c-13.86,0-24.22-8.75-24.22-24.59,0-11,4.63-19.56,7.13-23.38a8,8,0,0,1,13.66,8.32c-1.85,3-4.79,8.78-4.79,15.06,0,6.65,3.25,8.59,8.22,8.59a13.73,13.73,0,0,0,5.87-1.36A8,8,0,0,1,159.78,146.08Z"/>',
  success: '<path fill="currentColor" d="M173.66,98.34a8,8,0,0,1,0,11.32l-56,56a8,8,0,0,1-11.32,0l-24-24a8,8,0,0,1,11.32-11.32L112,148.69l50.34-50.35A8,8,0,0,1,173.66,98.34ZM232,128A104,104,0,1,1,128,24,104.11,104.11,0,0,1,232,128Zm-16,0a88,88,0,1,0-88,88A88.1,88.1,0,0,0,216,128Z"/>',
  question: '<path fill="currentColor" d="M140,180a12,12,0,1,1-12-12A12,12,0,0,1,140,180ZM128,72c-22.06,0-40,16.15-40,36v4a8,8,0,0,0,16,0v-4c0-11,10.77-20,24-20s24,9,24,20-10.77,20-24,20a8,8,0,0,0-8,8v8a8,8,0,0,0,16,0v-.72c18.24-3.35,32-17.9,32-35.28C168,88.15,150.06,72,128,72Zm104,56A104,104,0,1,1,128,24,104.11,104.11,0,0,1,232,128Zm-16,0a88,88,0,1,0-88,88A88.1,88.1,0,0,0,216,128Z"/>',
  warning: '<path fill="currentColor" d="M236.8,188.09,149.35,36.22h0a24.76,24.76,0,0,0-42.7,0L19.2,188.09a23.51,23.51,0,0,0,0,23.72A24.35,24.35,0,0,0,40.55,224h174.9a24.35,24.35,0,0,0,21.33-12.19A23.51,23.51,0,0,0,236.8,188.09ZM222.93,203.8a8.5,8.5,0,0,1-7.48,4.2H40.55a8.5,8.5,0,0,1-7.48-4.2,7.59,7.59,0,0,1,0-7.72L120.52,44.21a8.75,8.75,0,0,1,15,0l87.45,151.87A7.59,7.59,0,0,1,222.93,203.8ZM120,144V104a8,8,0,0,1,16,0v40a8,8,0,0,1-16,0Zm20,36a12,12,0,1,1-12-12A12,12,0,0,1,140,180Z"/>',
  failure: '<path fill="currentColor" d="M165.66,101.66,139.31,128l26.35,26.34a8,8,0,0,1-11.32,11.32L128,139.31l-26.34,26.35a8,8,0,0,1-11.32-11.32L116.69,128,90.34,101.66a8,8,0,0,1,11.32-11.32L128,116.69l26.34-26.35a8,8,0,0,1,11.32,11.32ZM232,128A104,104,0,1,1,128,24,104.11,104.11,0,0,1,232,128Zm-16,0a88,88,0,1,0-88,88A88.1,88.1,0,0,0,216,128Z"/>',
  danger: '<path fill="currentColor" d="M215.79,118.17a8,8,0,0,0-5-5.66L153.18,90.9l14.66-73.33a8,8,0,0,0-13.69-7l-112,120a8,8,0,0,0,3,13l57.63,21.61L88.16,238.43a8,8,0,0,0,13.69,7l112-120A8,8,0,0,0,215.79,118.17ZM109.37,214l10.47-52.38a8,8,0,0,0-5-9.06L62,132.71l84.62-90.66L136.16,94.43a8,8,0,0,0,5,9.06l52.8,19.8Z"/>',
  bug: '<path fill="currentColor" d="M224,120H200V104a71.65,71.65,0,0,0-2.55-19l21.21-21.21a8,8,0,0,0-11.32-11.32L190,69.8A72.07,72.07,0,0,0,165.41,47l10.25-18.35a8,8,0,0,0-13.92-7.78L150.56,40.86a71.79,71.79,0,0,0-45.12,0L94.26,20.89a8,8,0,0,0-13.92,7.78L90.59,47A72.07,72.07,0,0,0,66,69.8L48.66,52.49A8,8,0,0,0,37.34,63.81L58.55,85A71.65,71.65,0,0,0,56,104v16H32a8,8,0,0,0,0,16H56v16a72,72,0,0,0,144,0V136h24a8,8,0,0,0,0-16Zm-40,32a56,56,0,0,1-48,55.42V136a8,8,0,0,0-16,0v71.42A56,56,0,0,1,72,152V104a56,56,0,0,1,112,0Z"/>',
  example: '<path fill="currentColor" d="M80,64a8,8,0,0,1,8-8H216a8,8,0,0,1,0,16H88A8,8,0,0,1,80,64Zm136,56H88a8,8,0,0,0,0,16H216a8,8,0,0,0,0-16Zm0,64H88a8,8,0,0,0,0,16H216a8,8,0,0,0,0-16ZM44,52A12,12,0,1,0,56,64,12,12,0,0,0,44,52Zm0,64a12,12,0,1,0,12,12A12,12,0,0,0,44,116Zm0,64a12,12,0,1,0,12,12A12,12,0,0,0,44,180Z"/>',
  quote: '<path fill="currentColor" d="M100,56H40A16,16,0,0,0,24,72v64a16,16,0,0,0,16,16h60v8a32,32,0,0,1-32,32,8,8,0,0,0,0,16,48.05,48.05,0,0,0,48-48V72A16,16,0,0,0,100,56Zm0,80H40V72h60Zm116-80H156a16,16,0,0,0-16,16v64a16,16,0,0,0,16,16h60v8a32,32,0,0,1-32,32,8,8,0,0,0,0,16,48.05,48.05,0,0,0,48-48V72A16,16,0,0,0,216,56Zm0,80H156V72h60Z"/>',
};

const CALLOUT_SPECS: Record<string, CalloutSpec> = {
  note: { canonical: "note", color: "var(--rn-callout-note)", icon: ICONS.note },
  abstract: { canonical: "abstract", color: "var(--rn-callout-abstract)", icon: ICONS.abstract },
  summary: { canonical: "abstract", color: "var(--rn-callout-abstract)", icon: ICONS.abstract },
  tldr: { canonical: "abstract", color: "var(--rn-callout-abstract)", icon: ICONS.abstract },
  info: { canonical: "info", color: "var(--rn-callout-info)", icon: ICONS.info },
  todo: { canonical: "info", color: "var(--rn-callout-info)", icon: ICONS.info },
  tip: { canonical: "tip", color: "var(--rn-callout-tip)", icon: ICONS.tip },
  hint: { canonical: "tip", color: "var(--rn-callout-tip)", icon: ICONS.tip },
  important: { canonical: "tip", color: "var(--rn-callout-tip)", icon: ICONS.tip },
  success: { canonical: "success", color: "var(--rn-callout-success)", icon: ICONS.success },
  check: { canonical: "success", color: "var(--rn-callout-success)", icon: ICONS.success },
  done: { canonical: "success", color: "var(--rn-callout-success)", icon: ICONS.success },
  question: { canonical: "question", color: "var(--rn-callout-question)", icon: ICONS.question },
  help: { canonical: "question", color: "var(--rn-callout-question)", icon: ICONS.question },
  faq: { canonical: "question", color: "var(--rn-callout-question)", icon: ICONS.question },
  warning: { canonical: "warning", color: "var(--rn-callout-warning)", icon: ICONS.warning },
  caution: { canonical: "warning", color: "var(--rn-callout-warning)", icon: ICONS.warning },
  attention: { canonical: "warning", color: "var(--rn-callout-warning)", icon: ICONS.warning },
  failure: { canonical: "failure", color: "var(--rn-callout-failure)", icon: ICONS.failure },
  fail: { canonical: "failure", color: "var(--rn-callout-failure)", icon: ICONS.failure },
  missing: { canonical: "failure", color: "var(--rn-callout-failure)", icon: ICONS.failure },
  danger: { canonical: "danger", color: "var(--rn-callout-danger)", icon: ICONS.danger },
  error: { canonical: "danger", color: "var(--rn-callout-danger)", icon: ICONS.danger },
  bug: { canonical: "bug", color: "var(--rn-callout-bug)", icon: ICONS.bug },
  example: { canonical: "example", color: "var(--rn-callout-example)", icon: ICONS.example },
  quote: { canonical: "quote", color: "var(--rn-callout-quote)", icon: ICONS.quote },
  cite: { canonical: "quote", color: "var(--rn-callout-quote)", icon: ICONS.quote },
};

export function resolveCalloutSpec(kind: string): CalloutSpec {
  return CALLOUT_SPECS[kind.toLowerCase()] ?? CALLOUT_SPECS.note;
}

export function calloutIconSvg(kind: string): string {
  const spec = resolveCalloutSpec(kind);
  return `<svg class="rn-callout-icon" viewBox="0 0 256 256" width="16" height="16" aria-hidden="true">${spec.icon}</svg>`;
}

export const CALLOUT_FOLD_SVG =
  '<svg class="rn-callout-fold" viewBox="0 0 256 256" width="14" height="14" aria-hidden="true"><path fill="currentColor" d="M213.66,101.66l-80,80a8,8,0,0,1-11.32,0l-80-80A8,8,0,0,1,53.66,90.34L128,164.69l74.34-74.35a8,8,0,0,1,11.32,11.32Z"/></svg>';

export function defaultCalloutTitle(kind: string): string {
  const clean = kind.trim();
  if (!clean) return "Note";
  return clean.charAt(0).toUpperCase() + clean.slice(1).toLowerCase();
}
