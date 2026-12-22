import { pluginManager } from "./manager.svelte";
import type { PluginScheduleManifest } from "./types";

const activeTimers = new Map<string, ReturnType<typeof setInterval>>();

function parseScheduleMs(schedule: PluginScheduleManifest): number | null {
  if (typeof schedule.intervalMs === "number" && schedule.intervalMs >= 1000) {
    return schedule.intervalMs;
  }
  const cron = schedule.cron?.trim();
  if (!cron) return null;
  const parts = cron.split(/\s+/);
  if (parts.length !== 5) return null;
  const [min, hour] = parts;
  const minStep = /^\*\/(\d+)$/.exec(min);
  if (minStep && hour === "*") {
    const n = Number(minStep[1]);
    if (n > 0) return n * 60_000;
  }
  const hourStep = /^\*\/(\d+)$/.exec(hour);
  if (min === "0" && hourStep) {
    const n = Number(hourStep[1]);
    if (n > 0) return n * 3_600_000;
  }
  if (min === "0" && hour === "*") return 3_600_000;
  return null;
}

async function runSchedule(pluginId: string, jobId: string): Promise<void> {
  if (!pluginManager.isEnabled(pluginId)) return;
  const lease = await pluginManager.acquire(pluginId);
  if (!lease) return;
  try {
    await lease.module.onSchedule?.(jobId, lease.ctx);
  } catch {
    // Isolate background schedule failures
  } finally {
    lease.release();
  }
}

export function stopPluginSchedules(): void {
  for (const timer of activeTimers.values()) {
    clearInterval(timer);
  }
  activeTimers.clear();
}

export function syncPluginSchedules(): void {
  const desired = new Map<string, { pluginId: string; jobId: string; ms: number; runOnWake?: boolean }>();
  for (const manifest of pluginManager.getEnabledManifests()) {
    for (const schedule of manifest.schedules ?? []) {
      const ms = parseScheduleMs(schedule);
      if (!ms) continue;
      desired.set(`${manifest.id}:${schedule.id}`, {
        pluginId: manifest.id,
        jobId: schedule.id,
        ms,
        runOnWake: schedule.runOnWake,
      });
    }
  }

  for (const [key, timer] of activeTimers.entries()) {
    if (!desired.has(key)) {
      clearInterval(timer);
      activeTimers.delete(key);
    }
  }

  for (const [key, job] of desired.entries()) {
    if (activeTimers.has(key)) continue;
    const timer = setInterval(() => {
      void runSchedule(job.pluginId, job.jobId);
    }, job.ms);
    activeTimers.set(key, timer);
    if (job.runOnWake) {
      void runSchedule(job.pluginId, job.jobId);
    }
  }
}
