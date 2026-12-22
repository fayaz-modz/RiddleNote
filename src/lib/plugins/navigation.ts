import type { PluginNavApi } from "./types";

let registeredNav: PluginNavApi | null = null;

export function registerPluginNavigator(nav: PluginNavApi): () => void {
  registeredNav = nav;
  return () => {
    if (registeredNav === nav) registeredNav = null;
  };
}

export const pluginNav: PluginNavApi = {
  openNote: (relPath) => registeredNav?.openNote(relPath),
  openPluginView: (pluginId, viewId) => registeredNav?.openPluginView(pluginId, viewId),
  openSettings: (sectionId) => registeredNav?.openSettings(sectionId),
  openPluginSettings: (pluginId) => registeredNav?.openPluginSettings(pluginId),
};
