import {
  mergeDailyNotesSettings,
  normalizeDailyNotePath,
  renderDailyTemplate,
} from "./format";

interface PluginSettingsStorage {
  load: () => Promise<Record<string, unknown>>;
  save: (partial: Record<string, unknown>) => Promise<Record<string, unknown>>;
}

interface PluginContext {
  id: string;
  vaultPath: string;
  settings: PluginSettingsStorage;
  notify: {
    error: (message: string, opts?: { title?: string }) => string;
  };
  nav: {
    openNote: (relPath: string) => void;
  };
}

interface PluginViewContext {
  viewId: string;
  vaultPath: string;
  plugin: PluginContext;
  openFile: (relPath: string) => void;
}

const WEEKDAYS = ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"];
const MONTHS = [
  "January", "February", "March", "April", "May", "June",
  "July", "August", "September", "October", "November", "December",
];

function getTauriInvoke(): ((cmd: string, args?: Record<string, unknown>) => Promise<unknown>) | null {
  const g = window as unknown as {
    __TAURI__?: { core?: { invoke?: (cmd: string, args?: Record<string, unknown>) => Promise<unknown> } };
    __TAURI_INTERNALS__?: { invoke?: (cmd: string, args?: Record<string, unknown>) => Promise<unknown> };
  };
  return g.__TAURI__?.core?.invoke ?? g.__TAURI_INTERNALS__?.invoke ?? null;
}

async function listVaultFiles(vaultPath: string): Promise<Set<string>> {
  const invoke = getTauriInvoke();
  if (!invoke) return new Set();
  const tree = (await invoke("list_vault_tree", { vaultPath })) as Array<{
    relPath: string;
    isDir: boolean;
  }>;
  return new Set(tree.filter((e) => !e.isDir).map((e) => e.relPath));
}

async function readFile(vaultPath: string, relPath: string): Promise<string> {
  const invoke = getTauriInvoke();
  if (!invoke) throw new Error("Tauri invoke unavailable");
  return (await invoke("read_vault_file", { vaultPath, relPath })) as string;
}

async function createEntry(vaultPath: string, relPath: string): Promise<void> {
  const invoke = getTauriInvoke();
  if (!invoke) throw new Error("Tauri invoke unavailable");
  await invoke("create_vault_entry", { vaultPath, relPath, isDir: false });
}

async function writeFile(vaultPath: string, relPath: string, content: string): Promise<void> {
  const invoke = getTauriInvoke();
  if (!invoke) throw new Error("Tauri invoke unavailable");
  await invoke("write_vault_file", { vaultPath, relPath, content });
}

async function openDailyNote(
  ctx: PluginContext,
  date = new Date(),
  openFile?: (relPath: string) => void
): Promise<string | null> {
  const raw = await ctx.settings.load().catch(() => ({}));
  const settings = mergeDailyNotesSettings(raw);
  const relPath = normalizeDailyNotePath(date, settings.format);

  let exists = false;
  try {
    const files = await listVaultFiles(ctx.vaultPath);
    exists = files.has(relPath);
  } catch {
    exists = false;
  }

  if (!exists) {
    let body = settings.template;
    if (settings.templatePath) {
      try {
        body = await readFile(ctx.vaultPath, settings.templatePath);
      } catch {
        body = settings.template;
      }
    }
    const rendered = renderDailyTemplate(body, date, relPath);
    try {
      await createEntry(ctx.vaultPath, relPath);
      if (rendered) {
        await writeFile(ctx.vaultPath, relPath, rendered);
      }
    } catch (err) {
      ctx.notify.error(String(err), { title: "Daily note" });
      return null;
    }
  }

  if (openFile) {
    openFile(relPath);
  } else {
    ctx.nav.openNote(relPath);
  }
  return relPath;
}

function isSameDay(a: Date, b: Date): boolean {
  return (
    a.getFullYear() === b.getFullYear() &&
    a.getMonth() === b.getMonth() &&
    a.getDate() === b.getDate()
  );
}

const calendarRefreshListeners = new Set<() => void>();

const dailyNotesPlugin = {
  onCommand: async (commandId: string, ctx: PluginContext) => {
    if (commandId === "open-today") {
      await openDailyNote(ctx, new Date());
    }
  },

  onEvent: (event: string) => {
    if (event === "file:created" || event === "file:deleted" || event === "file:renamed") {
      for (const cb of calendarRefreshListeners) cb();
    }
  },

  mountView(container: HTMLElement, viewCtx: PluginViewContext) {
    const now = new Date();
    let viewYear = now.getFullYear();
    let viewMonth = now.getMonth();
    let format = "Daily/YYYY-MM-DD";
    let existingFiles = new Set<string>();
    let disposed = false;

    const root = document.createElement("div");
    root.className = "rn-daily-cal";
    container.appendChild(root);

    function render() {
      if (disposed) return;
      root.replaceChildren();

      const header = document.createElement("div");
      header.className = "rn-daily-cal-header";

      const prevBtn = document.createElement("button");
      prevBtn.type = "button";
      prevBtn.className = "rn-daily-cal-nav";
      prevBtn.setAttribute("aria-label", "Previous month");
      prevBtn.textContent = "‹";
      prevBtn.onclick = () => {
        if (viewMonth === 0) {
          viewMonth = 11;
          viewYear -= 1;
        } else {
          viewMonth -= 1;
        }
        render();
      };

      const title = document.createElement("span");
      title.className = "rn-daily-cal-title";
      title.textContent = `${MONTHS[viewMonth]} ${viewYear}`;

      const nextBtn = document.createElement("button");
      nextBtn.type = "button";
      nextBtn.className = "rn-daily-cal-nav";
      nextBtn.setAttribute("aria-label", "Next month");
      nextBtn.textContent = "›";
      nextBtn.onclick = () => {
        if (viewMonth === 11) {
          viewMonth = 0;
          viewYear += 1;
        } else {
          viewMonth += 1;
        }
        render();
      };

      const todayBtn = document.createElement("button");
      todayBtn.type = "button";
      todayBtn.className = "rn-daily-cal-today";
      todayBtn.textContent = "Today";
      todayBtn.onclick = () => {
        const d = new Date();
        viewYear = d.getFullYear();
        viewMonth = d.getMonth();
        void openDailyNote(viewCtx.plugin, d, viewCtx.openFile).then((p) => {
          if (p) {
            existingFiles.add(p);
            render();
          }
        });
      };

      header.append(prevBtn, title, nextBtn, todayBtn);

      const weekdays = document.createElement("div");
      weekdays.className = "rn-daily-cal-weekdays";
      for (const wd of WEEKDAYS) {
        const s = document.createElement("span");
        s.textContent = wd;
        weekdays.appendChild(s);
      }

      const grid = document.createElement("div");
      grid.className = "rn-daily-cal-grid";
      const startOffset = new Date(viewYear, viewMonth, 1).getDay();
      const daysInMonth = new Date(viewYear, viewMonth + 1, 0).getDate();

      for (let i = 0; i < 42; i += 1) {
        const dayNum = i - startOffset + 1;
        const date = new Date(viewYear, viewMonth, dayNum);
        const relPath = normalizeDailyNotePath(date, format);
        const exists = existingFiles.has(relPath);

        const btn = document.createElement("button");
        btn.type = "button";
        btn.className = "rn-daily-cal-day";
        if (dayNum < 1 || dayNum > daysInMonth) btn.classList.add("is-outside");
        if (isSameDay(date, now)) btn.classList.add("is-today");
        if (exists) btn.classList.add("has-note");
        btn.title = relPath;
        btn.textContent = String(date.getDate());
        btn.onclick = () => {
          void openDailyNote(viewCtx.plugin, date, viewCtx.openFile).then((p) => {
            if (p) {
              existingFiles.add(p);
              render();
            }
          });
        };

        if (exists) {
          const dot = document.createElement("span");
          dot.className = "rn-daily-cal-dot";
          btn.appendChild(dot);
        }
        grid.appendChild(btn);
      }

      root.append(header, weekdays, grid);
    }

    render();

    function refreshFiles() {
      void Promise.all([
        viewCtx.plugin.settings.load().catch(() => ({})),
        listVaultFiles(viewCtx.vaultPath).catch(() => new Set<string>()),
      ]).then(([raw, files]) => {
        if (disposed) return;
        const s = mergeDailyNotesSettings(raw);
        format = s.format;
        existingFiles = files;
        render();
      });
    }

    refreshFiles();
    calendarRefreshListeners.add(refreshFiles);

    return () => {
      disposed = true;
      calendarRefreshListeners.delete(refreshFiles);
      root.remove();
    };
  },

  mountSettings(container: HTMLElement, ctx: PluginContext) {
    const storage = ctx.settings;
    const group = document.createElement("div");
    group.className = "rn-settings-group";
    container.appendChild(group);

    let format = "Daily/YYYY-MM-DD";
    let templatePath = "";
    let template = "# {{title}}\n\n";

    const fmtRow = document.createElement("div");
    fmtRow.className = "rn-setting-row";
    const fmtInfo = document.createElement("div");
    const fmtTitle = document.createElement("div");
    fmtTitle.className = "rn-setting-title";
    fmtTitle.textContent = "Daily note path format";
    const fmtDesc = document.createElement("div");
    fmtDesc.className = "rn-setting-desc";
    const previewCode = document.createElement("code");
    fmtDesc.append(
      "Use slashes for folders: YY/MM/DD, YY-MM-DD, YYMMDD, or Daily/YYYY-MM-DD. Preview: ",
      previewCode
    );
    fmtInfo.append(fmtTitle, fmtDesc);
    const fmtInput = document.createElement("input");
    fmtInput.type = "text";
    fmtInput.className = "rn-dn-settings-input";
    fmtInput.placeholder = "Daily/YYYY-MM-DD";
    fmtInput.oninput = () => {
      format = fmtInput.value;
      previewCode.textContent = normalizeDailyNotePath(new Date(), format);
    };
    fmtInput.onchange = () => void storage.save({ format });
    fmtRow.append(fmtInfo, fmtInput);

    const tpRow = document.createElement("div");
    tpRow.className = "rn-setting-row";
    const tpInfo = document.createElement("div");
    const tpTitle = document.createElement("div");
    tpTitle.className = "rn-setting-title";
    tpTitle.textContent = "Template file path";
    const tpDesc = document.createElement("div");
    tpDesc.className = "rn-setting-desc";
    tpDesc.textContent = "Optional vault path (e.g. Templates/Daily.md). Supports {{date}}, {{date:FORMAT}}, {{time}}, {{title}}.";
    tpInfo.append(tpTitle, tpDesc);
    const tpInput = document.createElement("input");
    tpInput.type = "text";
    tpInput.className = "rn-dn-settings-input";
    tpInput.placeholder = "Templates/Daily.md";
    tpInput.oninput = () => {
      templatePath = tpInput.value;
    };
    tpInput.onchange = () => void storage.save({ templatePath });
    tpRow.append(tpInfo, tpInput);

    const tplRow = document.createElement("div");
    tplRow.className = "rn-setting-row rn-dn-settings-stack";
    const tplInfo = document.createElement("div");
    const tplTitle = document.createElement("div");
    tplTitle.className = "rn-setting-title";
    tplTitle.textContent = "Inline template";
    const tplDesc = document.createElement("div");
    tplDesc.className = "rn-setting-desc";
    tplDesc.textContent = "Used when no template file path is set (or if the file does not exist).";
    tplInfo.append(tplTitle, tplDesc);
    const tplArea = document.createElement("textarea");
    tplArea.className = "rn-dn-settings-textarea";
    tplArea.rows = 5;
    tplArea.oninput = () => {
      template = tplArea.value;
    };
    tplArea.onchange = () => void storage.save({ template });
    tplRow.append(tplInfo, tplArea);

    group.append(fmtRow, tpRow, tplRow);

    void storage.load().then((raw) => {
      const s = mergeDailyNotesSettings(raw);
      format = s.format;
      templatePath = s.templatePath;
      template = s.template;
      fmtInput.value = format;
      previewCode.textContent = normalizeDailyNotePath(new Date(), format);
      tpInput.value = templatePath;
      tplArea.value = template;
    });

    return () => {
      group.remove();
    };
  },
};

export default dailyNotesPlugin;
