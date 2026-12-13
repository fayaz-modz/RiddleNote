import type { EditorView } from "@codemirror/view";

export interface EditorMenuContext {
  view: EditorView;
  vaultPath: string;
  relPath: string;
  hasSelection: boolean;
}

export interface EditorMenuItem {
  id: string;
  label: string;
  /** Raw SVG/HTML for the leading icon. */
  icon?: string;
  /** Optional group heading rendered before the item. */
  section?: string;
  onSelect: (context: EditorMenuContext) => void;
}

type Provider = (context: EditorMenuContext) => EditorMenuItem[];

const providers = new Set<Provider>();

/** Register plugin-provided editor context menu items. Returns an unsubscribe. */
export function registerEditorMenuProvider(provider: Provider): () => void {
  providers.add(provider);
  return () => providers.delete(provider);
}

export function collectEditorMenuItems(context: EditorMenuContext): EditorMenuItem[] {
  const items: EditorMenuItem[] = [];
  for (const provider of providers) {
    try {
      items.push(...provider(context));
    } catch {
      // A broken plugin must not take the whole menu down.
    }
  }
  return items;
}
