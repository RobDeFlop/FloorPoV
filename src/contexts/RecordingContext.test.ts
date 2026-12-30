import { afterEach, beforeEach, expect, test } from "bun:test";
import { emit } from "@tauri-apps/api/event";
import { mockIPC } from "@tauri-apps/api/mocks";
import { EventTarget as DomEventTarget } from "happy-dom";
import { MotionConfig, processFrame } from "motion/react";
import { act, createElement, Profiler } from "react";
import { createTestDom, settingsBootstrap } from "../../tests/react-dom";
import { Sidebar } from "../components/app/Sidebar";
import { GpuCaptureDiagnostics } from "../components/settings/GpuCaptureDiagnostics";
import { KeyCode } from "../types/key-code";
import type { RecordingSettings } from "../types/settings";
import { MarkerProvider } from "./MarkerContext";
import { RecordingProvider, useRecording } from "./RecordingContext";
import { SettingsProvider, useSettings } from "./SettingsContext";
import { VideoProvider } from "./VideoContext";
import { WclUploadProvider } from "./WclUploadContext";

let fixture: ReturnType<typeof createTestDom>;
let recording: ReturnType<typeof useRecording>;
let preferences: ReturnType<typeof useSettings>;
const fallback = "Enhanced recording is unavailable. Using the previous recorder.";
const started = { output_path: "clip.mp4", elapsed_ms: 0, width: 640, height: 360 };

beforeEach(() => { fixture = createTestDom(); });
afterEach(() => fixture.dispose());

function Diagnostics() {
  recording = useRecording();
  preferences = useSettings();
  return createElement(GpuCaptureDiagnostics, {
    ...preferences.settings, expanded: true, saving: false, modalOpen: false,
    recordingBusy: recording.isStarting || recording.isRecording || recording.isFinalizing,
  });
}

function LoadedSession({ onSidebarRender, gestures }: SessionCommands) {
  if (useSettings().isLoading) return null;
  return createElement(RecordingProvider, null, createElement(Diagnostics),
    onSidebarRender && createElement(WclUploadProvider, null,
      createElement(Profiler, { id: "sidebar", onRender: onSidebarRender },
        createElement(MotionConfig, { isStatic: !gestures, skipAnimations: true },
          createElement(Sidebar, { currentView: "main", isDebugMode: true, onNavigate: () => {} }),
        ),
      ),
    ),
  );
}

function testButton() {
  return document.querySelector("button")!;
}

interface SessionCommands {
  settings?: Partial<RecordingSettings>;
  onSidebarRender?: () => void;
  gestures?: boolean;
  listWindows?: () => unknown;
  start?: (index: number) => Promise<unknown> | undefined;
  stop?: () => Promise<string> | string;
  pending?: () => unknown;
  startWatch?: () => Promise<void>;
  bindWatch?: () => Promise<void>;
  stopWatch?: () => Promise<void>;
}

async function mountSession({
  settings, start, stop, pending, startWatch, bindWatch, stopWatch, onSidebarRender, listWindows, gestures,
}: SessionCommands = {}) {
  const sessionIds: string[] = [];
  const stopIds: string[] = [];
  const watchFolders: string[] = [];
  const bindings: string[] = [];
  const watchCommands: string[] = [];
  const deletions: string[] = [];
  mockIPC((command, args) => {
    switch (command) {
      case "plugin:app|version": return "0.2.4";
      case "get_wcl_live_upload_state": return { isRunning: true, reportUrl: null };
      case "list_capture_windows": return listWindows?.() ?? [];
      case "plugin:store|set":
      case "plugin:store|save":
        return;
      case "start_combat_watch":
        watchCommands.push("start");
        watchFolders.push((args as { wowFolder: string }).wowFolder);
        return startWatch?.();
      case "stop_combat_watch": watchCommands.push("stop"); return stopWatch?.();
      case "set_combat_watch_recording_output":
        watchCommands.push("bind");
        bindings.push((args as { recordingOutputPath: string }).recordingOutputPath);
        return bindWatch?.();
      case "validate_wow_folder":
      case "is_wow_process_running": return true;
      case "gpu_capture_cleanup_pending": return false;
      case "start_recording": {
        sessionIds.push((args as { sessionId: string }).sessionId);
        return start?.(sessionIds.length - 1) ?? started;
      }
      case "stop_recording":
        stopIds.push((args as { sessionId: string }).sessionId);
        return stop?.() ?? "clip.mp4";
      case "recording_session_pending": return pending ? pending() : true;
      case "delete_recording": deletions.push((args as { filePath: string }).filePath); return;
      default: return settingsBootstrap(command, args, { enableDirectGpuCapture: true, ...settings });
    }
  }, { shouldMockEvents: true });
  await act(async () => fixture.root.render(createElement(VideoProvider, null,
    createElement(SettingsProvider, null, createElement(MarkerProvider, null,
      createElement(LoadedSession, { onSidebarRender, gestures }),
    )),
  )));
  return { sessionIds, stopIds, deletions, watchCommands, watchFolders, bindings };
}

test("legacy status expires on stop without erasing a later save warning", async () => {
  await mountSession({ settings: { enableAutoRecording: true } });
  await act(async () => recording.startRecording());
  await act(async () => emit("recording-warning", fallback));
  expect(recording.recordingWarning).toBe(fallback);
  await act(async () => emit("recording-stopped"));
  expect(recording.recordingWarning).toBeNull();
  await act(async () => emit("recording-warning", "Only part of the recording was saved."));
  await act(async () => emit("recording-warning", fallback));
  await act(async () => emit("recording-warning-cleared"));
  expect(recording.recordingWarning).toBe("Only part of the recording was saved.");
  await act(async () => emit("combat-trigger", { triggerType: "start", mode: "raid" }));
  expect(recording.recordingWarning).toBeNull();
});

test("a confirmed status can precede the start reply and expires on accepted stop", async () => {
  const pending = Promise.withResolvers<unknown>();
  await mountSession({ start: () => pending.promise });
  let start!: Promise<void>;
  await act(async () => { start = recording.startRecording(); });
  await act(async () => emit("recording-warning", fallback));
  expect(recording.recordingWarning).toBeNull();
  await act(async () => {
    pending.resolve({ output_path: "clip.mp4", elapsed_ms: 0, width: 640, height: 360 });
    await start;
  });
  expect(recording.recordingWarning).toBe(fallback);
  const minimized = "Recording black video while the window is minimized.";
  await act(async () => emit("recording-warning", minimized));
  expect(recording.recordingWarning).toBe(minimized);
  await act(async () => emit("recording-warning", fallback));
  expect(recording.recordingWarning).toBe(fallback);
  let stop!: Promise<void>;
  await act(async () => { stop = recording.stopRecording(); });
  expect(recording.recordingWarning).toBeNull();
  await act(async () => emit("recording-warning", fallback));
  expect(recording.recordingWarning).toBeNull();
  await act(async () => {
    await emit("recording-finalized", "clip.mp4");
    await emit("recording-stopped");
    await stop;
  });
});

for (const cancel of [false, true]) {
  test(`a ${cancel ? "canceled" : "failed"} start does not leave a player status`, async () => {
    const pending = Promise.withResolvers<unknown>();
    await mountSession({ start: () => pending.promise });
    let start!: Promise<void>;
    await act(async () => { start = recording.startRecording(); });
    await act(async () => emit("recording-warning", fallback));
    expect(recording.recordingWarning).toBeNull();
    if (cancel) await act(async () => recording.stopRecording());
    await act(async () => {
      pending.reject("Recording start failed.");
      if (cancel) await start;
      else await expect(start).rejects.toBe("Recording start failed.");
    });
    await act(async () => emit("recording-warning", fallback));
    expect(recording.recordingWarning).toBeNull();
    expect(recording.lastError).toBe(cancel ? null : "Recording start failed.");
    expect(recording.stopAction).toBeNull();
    expect(testButton().disabled).toBe(false);
  });
}

async function sessionEvent(sessionId: string, kind: string, message?: string) {
  await act(async () => emit("recording-session", { sessionId, kind, message }));
}

for (const saveError of [
  "Only part of the recording was saved. The original segments were kept.",
  "The recording was saved, but some combat markers may be missing.",
]) {
  test(`queued restart keeps the previous save warning until idle: ${saveError}`, async () => {
    const next = Promise.withResolvers<unknown>();
    const { sessionIds, deletions } = await mountSession({
      settings: { enableAutoRecording: true, minAutoRaidRecordingSeconds: 30 },
      start: (index) => index === 1 ? next.promise : undefined,
    });
    await act(async () => emit("combat-trigger", { triggerType: "start", mode: "raid" }));
    const first = sessionIds[0];
    expect(first).toBeTruthy();
    await sessionEvent(first, "warning", fallback);
    await act(async () => emit("combat-trigger", { triggerType: "start", mode: "mythicPlus" }));
    await sessionEvent("stale", "finalized", "older.mp4");
    await act(async () => emit("recording-finalized", "older.mp4"));
    await sessionEvent("stale", "stopped");
    expect(sessionIds).toHaveLength(1);
    await sessionEvent(first, "stopped");
    expect(deletions).toEqual([]);
    expect(sessionIds).toHaveLength(2);
    const second = sessionIds[1];
    expect(second).not.toBe(first);
    await act(async () => emit("recording-stopped"));
    await sessionEvent(first, "saveWarning", saveError);
    await act(async () => emit("recording-warning", saveError));
    await sessionEvent(second, "warning", fallback);
    await sessionEvent(first, "stopped");
    expect(recording.recordingWarning).toBeNull();
    await act(async () => next.resolve({ output_path: "next.mp4", elapsed_ms: 0, width: 640, height: 360 }));
    expect(recording.recordingWarning).toBe(fallback);
    await sessionEvent(second, "warning", "Current minimized status");
    await sessionEvent(first, "warning", "Old status");
    await sessionEvent(first, "clearWarning");
    await act(async () => emit("recording-warning-cleared"));
    expect(recording.recordingWarning).toBe("Current minimized status");
    await sessionEvent(second, "clearWarning");
    expect(recording.recordingWarning).toBeNull();
    await sessionEvent(second, "stopped");
    expect(recording.recordingWarning).toBe(saveError);
    expect(recording.lastError).toBeNull();
    await act(async () => recording.startRecording());
    await sessionEvent(sessionIds[2], "stopped");
    expect(recording.recordingWarning).toBeNull();
  });
}

test("a queued restart also retains a save warning delivered before the stop reply", async () => {
  const stop = Promise.withResolvers<string>();
  const { sessionIds } = await mountSession({
    settings: { enableAutoRecording: true }, stop: () => stop.promise,
  });
  await act(async () => emit("combat-trigger", { triggerType: "start", mode: "raid" }));
  await act(async () => emit("combat-trigger", { triggerType: "start", mode: "pvp" }));
  await sessionEvent(sessionIds[0], "stopped");
  await sessionEvent(sessionIds[0], "saveWarning", "Save failed");
  expect(recording.recordingWarning).toBe("Save failed");
  await act(async () => stop.resolve("clip.mp4"));
  expect(sessionIds).toHaveLength(2);
  expect(recording.recordingWarning).toBeNull();
  await sessionEvent(sessionIds[1], "stopped");
  expect(recording.recordingWarning).toBe("Save failed");
});

test("a canceled start's late stop reply and status cannot clear the next player status", async () => {
  const first = Promise.withResolvers<unknown>();
  const cancel = Promise.withResolvers<string>();
  const { sessionIds, stopIds } = await mountSession({
    start: (index) => index === 0 ? first.promise : undefined, stop: () => cancel.promise,
  });
  let starting!: Promise<void>;
  let stopping!: Promise<void>;
  await act(async () => { starting = recording.startRecording(); });
  await act(async () => { stopping = recording.stopRecording(); });
  await act(async () => { first.reject("Canceled"); await starting; });
  await act(async () => recording.startRecording());
  await sessionEvent(sessionIds[1], "warning", fallback);
  await act(async () => { cancel.resolve(""); await stopping; });
  expect(stopIds).toEqual([sessionIds[0]]);
  await sessionEvent(sessionIds[0], "warning", "Late status");
  await sessionEvent(sessionIds[0], "stopped");
  expect(recording.recordingWarning).toBe(fallback);
});

test("only a matching finalization before stop can authorize short-pull deletion", async () => {
  const { sessionIds, deletions } = await mountSession({
    settings: { enableAutoRecording: true, minAutoRaidRecordingSeconds: 30 },
  });
  await act(async () => emit("combat-trigger", { triggerType: "start", mode: "raid" }));
  await act(async () => emit("combat-trigger", { triggerType: "start", mode: "pvp" }));
  await sessionEvent(sessionIds[0], "finalized", "clip.mp4");
  await act(async () => emit("recording-finalized", "clip.mp4"));
  await sessionEvent(sessionIds[0], "stopped");
  expect(deletions).toEqual(["clip.mp4"]);
  expect(sessionIds).toHaveLength(2);
});

function completionClock() {
  const schedule = window.setTimeout.bind(window);
  const clear = window.clearTimeout.bind(window);
  const checks = new Map<number, () => void>();
  const grace = new Map<number, () => void>();
  const deadlines = new Map<number, () => void>();
  let id = -1;
  window.setTimeout = ((callback: () => void, delay: number) => {
    if (delay === 15000) deadlines.set(--id, callback);
    else if (delay === 5000) grace.set(--id, callback);
    else if (delay === 1000) checks.set(--id, callback);
    else return schedule(callback, delay);
    return id;
  }) as typeof window.setTimeout;
  window.clearTimeout = ((timer: number) => {
    if (!checks.delete(timer) && !grace.delete(timer) && !deadlines.delete(timer)) clear(timer);
  }) as typeof window.clearTimeout;
  async function expireDeadlines() {
    expect(deadlines.size).toBeGreaterThan(0);
    await act(async () => {
      for (const [timer, expire] of deadlines) {
        deadlines.delete(timer);
        expire();
      }
    });
  }
  return {
    checks, deadlines, expireDeadlines,
    async stopWithoutEvents() {
      let stop!: Promise<void>;
      await act(async () => { stop = recording.stopRecording(); });
      await expireDeadlines();
      await stop;
    },
    async tick(delay = 1000) {
      const timers = delay === 5000 ? grace : checks;
      expect(timers.size).toBe(1);
      const [timer, check] = timers.entries().next().value!;
      timers.delete(timer);
      await act(async () => { check(); });
    },
  };
}

test("a missed stop keeps diagnostics busy until the native session is actually idle", async () => {
  const clock = completionClock();
  let reads = 0;
  await mountSession({ pending: () => ++reads === 1 });
  await act(async () => recording.startRecording());
  expect(reads).toBe(0);
  await clock.stopWithoutEvents();
  expect(reads).toBe(1);
  expect(testButton().disabled).toBe(true);
  await clock.tick();
  expect(reads).toBe(2);
  expect(testButton().disabled).toBe(false);
  expect(clock.checks.size).toBe(0);
});

test("a missed stop still drains a queued restart without carrying over the old wait", async () => {
  const clock = completionClock();
  const ack = Promise.withResolvers<string>();
  const { sessionIds } = await mountSession({
    settings: { enableAutoRecording: true }, stop: () => ack.promise,
  });
  await act(async () => recording.startRecording());
  await sessionEvent(sessionIds[0], "clearWarning");
  let stop!: Promise<void>;
  await act(async () => { stop = recording.stopRecording(); });
  await act(async () => emit("combat-trigger", { triggerType: "start", mode: "pvp" }));
  await act(async () => ack.resolve("clip.mp4"));
  await clock.expireDeadlines();
  await stop;
  expect(sessionIds).toHaveLength(2);
  await sessionEvent(sessionIds[0], "stopped");
  expect(recording.isRecording).toBe(true);
  expect(recording.isFinalizing).toBe(false);
  expect(clock.checks.size).toBe(1);
  await sessionEvent(sessionIds[1], "stopped");
  expect(clock.checks.size).toBe(0);
});

test("unexpected termination with only a legacy stop reconciles against native idle", async () => {
  let reads = 0;
  const { sessionIds, deletions } = await mountSession({
    settings: { enableAutoRecording: true },
    pending: () => { reads++; return false; },
  });
  await act(async () => emit("combat-trigger", { triggerType: "start", mode: "raid" }));
  await sessionEvent(sessionIds[0], "clearWarning");
  await act(async () => emit("recording-warning-cleared"));
  expect(testButton().disabled).toBe(true);
  await act(async () => emit("recording-stopped"));
  expect(reads).toBe(1);
  expect(recording.isRecording).toBe(false);
  expect(testButton().disabled).toBe(false);
  expect(deletions).toEqual([]);
});

test("missing all terminal events retries unknown and pending reads until confirmed idle", async () => {
  const clock = completionClock();
  const results = [undefined, true, false];
  let reads = 0;
  await mountSession({ pending: () => {
    if (++reads === 1) throw new Error("offline");
    return results.shift();
  } });
  await act(async () => recording.startRecording());
  for (let count = 1; count <= 4; count++) {
    await clock.tick();
    expect(reads).toBe(count);
    expect(testButton().disabled).toBe(count < 4);
  }
  expect(clock.checks.size).toBe(0);
});

test("neither stale idle nor a legacy stop can end a newer live session", async () => {
  const clock = completionClock();
  const old = Promise.withResolvers<boolean>();
  let reads = 0;
  const { sessionIds } = await mountSession({ pending: () => ++reads === 1 ? old.promise : true });
  await act(async () => recording.startRecording());
  await clock.tick();
  await sessionEvent(sessionIds[0], "stopped");
  await act(async () => recording.startRecording());
  await sessionEvent(sessionIds[1], "warning", fallback);
  await act(async () => emit("recording-stopped"));
  await act(async () => old.resolve(false));
  expect(reads).toBe(2);
  expect(recording.recordingWarning).toBe(fallback);
  expect(testButton().disabled).toBe(true);
  expect(clock.checks.size).toBe(1);
  await sessionEvent(sessionIds[1], "stopped");
  expect(clock.checks.size).toBe(0);
});

test("after idle recovery without scoped events, legacy copies cannot stop or delete the next pull", async () => {
  const clock = completionClock();
  const next = Promise.withResolvers<unknown>();
  const ack = Promise.withResolvers<string>();
  let reads = 0;
  const { sessionIds, deletions } = await mountSession({
    settings: { enableAutoRecording: true, minAutoRaidRecordingSeconds: 30 },
    start: (index) => index === 1 ? next.promise : undefined,
    stop: () => ack.promise,
    pending: () => ++reads > 1,
  });
  await act(async () => recording.startRecording());
  await clock.tick();
  expect(testButton().disabled).toBe(false);
  await act(async () => emit("combat-trigger", { triggerType: "start", mode: "raid" }));
  await act(async () => emit("recording-stopped"));
  expect(recording.isStarting).toBe(true);
  expect(reads).toBe(1);
  await act(async () => next.resolve({ ...started, output_path: "next.mp4" }));
  await act(async () => emit("recording-stopped"));
  expect(recording.isRecording).toBe(true);
  expect(testButton().disabled).toBe(true);
  expect(reads).toBe(2);
  await act(async () => emit("recording-warning", fallback));
  expect(recording.recordingWarning).toBeNull();
  await act(async () => emit("recording-warning", "Only part of the recording was saved."));
  await act(async () => emit("recording-warning-cleared"));
  expect(recording.recordingWarning).toBeNull();
  await act(async () => emit("combat-trigger", { triggerType: "start", mode: "pvp" }));
  await act(async () => emit("recording-finalized", "clip.mp4"));
  await act(async () => emit("recording-stopped"));
  expect(recording.isRecording).toBe(true);
  await sessionEvent(sessionIds[1], "stopped");
  expect(recording.recordingWarning).toBe("Only part of the recording was saved.");
  await act(async () => ack.resolve("next.mp4"));
  expect(deletions).toEqual([]);
  expect(sessionIds).toHaveLength(3);
});

test("an accepted canceled start stays busy through publication without a stopped event", async () => {
  const clock = completionClock();
  const start = Promise.withResolvers<unknown>();
  let reads = 0;
  let stops = 0;
  const { sessionIds } = await mountSession({
    settings: { enableAutoRecording: true },
    start: () => start.promise,
    stop: () => ++stops === 1 ? "" : "clip.mp4",
    pending: () => ++reads === 1,
  });
  let starting!: Promise<void>;
  await act(async () => { starting = recording.startRecording(); });
  await act(async () => recording.stopRecording());
  await act(async () => recording.stopRecording());
  expect(stops).toBe(1);
  expect(reads).toBe(0);
  expect(testButton().disabled).toBe(true);
  await act(async () => { start.resolve(started); await starting; });
  expect(reads).toBe(1);
  expect(stops).toBe(2);
  expect(testButton().disabled).toBe(true);
  await act(async () => recording.stopRecording());
  await act(async () => recording.startRecording());
  await act(async () => emit("combat-trigger", { triggerType: "start", mode: "pvp" }));
  expect(stops).toBe(2);
  expect(sessionIds).toHaveLength(1);
  await clock.tick();
  expect(reads).toBe(2);
  expect(testButton().disabled).toBe(false);
  await act(async () => recording.startRecording());
  expect(sessionIds).toHaveLength(2);
});

test("an unanswered Stop can be retried and its late reply cannot affect the next session", async () => {
  const clock = completionClock();
  const delayed = Promise.withResolvers<string>();
  let calls = 0;
  const { sessionIds, stopIds } = await mountSession({
    stop: () => ++calls === 1 ? delayed.promise : "clip.mp4",
  });
  await act(async () => recording.startRecording());
  let rejected!: Promise<unknown>;
  await act(async () => { rejected = recording.stopRecording().catch((error) => error); });
  await clock.expireDeadlines();
  expect(await rejected).toBeInstanceOf(Error);
  expect(recording.isRecording).toBe(true);
  expect(testButton().disabled).toBe(true);
  let retry!: Promise<void>;
  await act(async () => { retry = recording.stopRecording(); });
  await sessionEvent(sessionIds[0], "stopped");
  await retry;
  expect(clock.deadlines.size).toBe(0);
  expect(stopIds).toEqual([sessionIds[0], sessionIds[0]]);
  await act(async () => recording.startRecording());
  await sessionEvent(sessionIds[1], "warning", fallback);
  await act(async () => delayed.resolve("clip.mp4"));
  expect(recording.recordingWarning).toBe(fallback);
  expect(recording.lastError).toBeNull();
});

for (const failure of ["timeout", "rejection"]) {
  for (const ending of ["stopped first", "stopped later", "native idle"]) {
    test(`a Stop ${failure} cannot restart another raid after ${ending}`, async () => {
      const clock = completionClock();
      const reply = Promise.withResolvers<string>();
      let calls = 0;
      const { sessionIds, stopIds, deletions } = await mountSession({
        settings: { enableAutoRecording: true },
        stop: () => ++calls === 1 ? reply.promise : "clip.mp4",
        pending: () => false,
      });
      const trigger = (triggerType: string, mode: string) =>
        act(async () => emit("combat-trigger", { triggerType, mode }));
      await trigger("start", "raid");
      await trigger("start", "pvp");
      if (ending === "stopped first") await sessionEvent(sessionIds[0], "stopped");
      if (failure === "timeout") await clock.expireDeadlines();
      else await act(async () => reply.reject("Stop rejected"));
      expect(recording.lastError).toBeTruthy();
      if (ending === "stopped later") await sessionEvent(sessionIds[0], "stopped");
      if (ending === "native idle") await clock.tick();
      expect(recording.isRecording).toBe(false);
      expect(sessionIds).toHaveLength(1);

      await trigger("start", "raid");
      expect(sessionIds).toHaveLength(2);
      await act(async () => reply.resolve("clip.mp4"));
      await trigger("end", "raid");
      await clock.tick(5000);
      expect(stopIds).toEqual(sessionIds);
      await sessionEvent(sessionIds[1], "stopped");
      expect(sessionIds).toHaveLength(2);
      expect(deletions).toEqual([]);
      expect(testButton().disabled).toBe(false);
    });
  }
}

test("a timed-out automatic Stop keeps only the latest mode for the same raid's retry", async () => {
  const clock = completionClock();
  const reply = Promise.withResolvers<string>();
  let calls = 0;
  const { sessionIds, stopIds } = await mountSession({
    settings: { enableAutoRecording: true },
    stop: () => ++calls === 1 ? reply.promise : "clip.mp4",
  });
  const trigger = (triggerType: string, mode: string) =>
    act(async () => emit("combat-trigger", { triggerType, mode }));
  await trigger("start", "raid");
  await trigger("start", "pvp");
  await trigger("start", "mythicPlus");
  await clock.expireDeadlines();
  expect(recording.isRecording).toBe(true);
  await trigger("end", "raid");
  await clock.tick(5000);
  await sessionEvent(sessionIds[0], "stopped");
  expect(sessionIds).toHaveLength(2);
  await act(async () => reply.resolve("clip.mp4"));
  await trigger("end", "mythicPlus");
  await clock.tick(5000);
  expect(stopIds).toEqual([sessionIds[0], sessionIds[0], sessionIds[1]]);
  await sessionEvent(sessionIds[1], "stopped");
  expect(sessionIds).toHaveLength(2);
});

test("an automatic Stop rejection keeps the queued mode for a successful retry", async () => {
  const clock = completionClock();
  let calls = 0;
  const { sessionIds, stopIds } = await mountSession({
    settings: { enableAutoRecording: true },
    stop: () => ++calls === 1 ? Promise.reject("Stop rejected") : "clip.mp4",
  });
  const trigger = (triggerType: string, mode: string) =>
    act(async () => emit("combat-trigger", { triggerType, mode }));
  await trigger("start", "raid");
  await trigger("start", "pvp");
  expect(recording.lastError).toBe("Stop rejected");
  expect(recording.isRecording).toBe(true);
  expect(sessionIds).toHaveLength(1);
  expect(clock.deadlines.size).toBe(0);
  await trigger("end", "raid");
  await clock.tick(5000);
  await sessionEvent(sessionIds[0], "stopped");
  expect(stopIds).toEqual([sessionIds[0], sessionIds[0]]);
  expect(sessionIds).toHaveLength(2);
  expect(recording.lastError).toBeNull();
  await trigger("end", "pvp");
  await clock.tick(5000);
  expect(stopIds.at(-1)).toBe(sessionIds[1]);
  await sessionEvent(sessionIds[1], "stopped");
  expect(testButton().disabled).toBe(false);
});

test("a nonempty Stop path from a timed-out pull cannot acknowledge cancellation of its successor", async () => {
  const clock = completionClock();
  const next = Promise.withResolvers<unknown>();
  let pending = true;
  const { sessionIds, stopIds } = await mountSession({
    start: (index) => index === 1 ? next.promise : undefined,
    stop: () => "old.mp4",
    pending: () => pending,
  });
  await act(async () => recording.startRecording());
  await clock.stopWithoutEvents();
  expect(recording.isFinalizing).toBe(true);
  let starting!: Promise<void>;
  await act(async () => { starting = recording.startRecording(); });
  await act(async () => recording.stopRecording());
  expect(stopIds).toEqual(sessionIds);
  await sessionEvent(sessionIds[0], "stopped");
  expect(recording.isStarting).toBe(true);
  await act(async () => { next.resolve({ ...started, output_path: "next.mp4" }); await starting; });
  expect(stopIds).toEqual([sessionIds[0], sessionIds[1], sessionIds[1]]);
  expect(recording.isRecording).toBe(false);
  expect(testButton().disabled).toBe(true);
  pending = false;
  await clock.tick();
  expect(testButton().disabled).toBe(false);
  expect(clock.checks.size).toBe(0);
});

test("acceptance re-signals without waiting for the early Stop or applying its late failure", async () => {
  const start = Promise.withResolvers<unknown>();
  const early = Promise.withResolvers<string>();
  let stops = 0;
  const { sessionIds, stopIds } = await mountSession({
    start: (index) => index === 0 ? start.promise : undefined,
    stop: () => ++stops === 1 ? early.promise : "clip.mp4",
  });
  let starting!: Promise<void>;
  let stopping!: Promise<void>;
  await act(async () => { starting = recording.startRecording(); });
  await act(async () => { stopping = recording.stopRecording(); });
  await act(async () => { start.resolve(started); await starting; });
  expect(stopIds).toEqual([sessionIds[0], sessionIds[0]]);
  expect(recording.isFinalizing).toBe(true);
  await sessionEvent(sessionIds[0], "stopped");
  await act(async () => recording.startRecording());
  await sessionEvent(sessionIds[1], "warning", fallback);
  await act(async () => { early.reject("Stale cancellation error"); await stopping; });
  expect(recording.lastError).toBeNull();
  expect(recording.recordingWarning).toBe(fallback);
  expect(recording.isRecording).toBe(true);
});

test("failed early and accepted cancellation leave the current recording stoppable", async () => {
  const start = Promise.withResolvers<unknown>();
  let stops = 0;
  const { sessionIds, stopIds } = await mountSession({
    start: () => start.promise,
    stop: () => ++stops < 3 ? Promise.reject(`Stop failed ${stops}`) : "clip.mp4",
  });
  let starting!: Promise<void>;
  await act(async () => { starting = recording.startRecording(); });
  await act(async () => recording.stopRecording());
  await sessionEvent(sessionIds[0], "warning", fallback);
  await act(async () => { start.resolve(started); await starting; });
  expect(recording.recordingWarning).toBe(fallback);
  expect(recording.lastError).toBe("Stop failed 2");
  expect(recording.isRecording).toBe(true);
  expect(testButton().disabled).toBe(true);
  let retry!: Promise<void>;
  await act(async () => { retry = recording.stopRecording(); });
  await sessionEvent(sessionIds[0], "stopped");
  await retry;
  expect(stopIds).toEqual(Array(3).fill(sessionIds[0]));
  expect(recording.lastError).toBeNull();
  expect(testButton().disabled).toBe(false);
});

test("a scoped stop before the canceled start reply prevents another Stop", async () => {
  const start = Promise.withResolvers<unknown>();
  let stops = 0;
  const { sessionIds } = await mountSession({
    start: (index) => index === 0 ? start.promise : undefined,
    stop: () => { stops++; return ""; },
  });
  let starting!: Promise<void>;
  await act(async () => { starting = recording.startRecording(); });
  await act(async () => recording.stopRecording());
  await sessionEvent(sessionIds[0], "stopped");
  await act(async () => recording.startRecording());
  await sessionEvent(sessionIds[1], "warning", fallback);
  await act(async () => { start.resolve(started); await starting; });
  expect(stops).toBe(1);
  expect(recording.recordingWarning).toBe(fallback);
  expect(testButton().disabled).toBe(true);
});

test("a late watch start remains owned when the next recording is rejected with auto off", async () => {
  const watch = Promise.withResolvers<void>();
  const next = Promise.withResolvers<unknown>();
  const { sessionIds, watchCommands, watchFolders, bindings } = await mountSession({
    settings: { wowFolder: "original", enableAutoRecording: false },
    startWatch: () => watch.promise,
    start: (index) => index === 1 ? next.promise : undefined,
  });
  let first!: Promise<void>;
  let second!: Promise<void>;
  await act(async () => { first = recording.startRecording(); });
  expect(watchCommands).toEqual(["start"]);
  await sessionEvent(sessionIds[0], "stopped");
  await act(async () => { second = recording.startRecording(); });
  expect(sessionIds).toHaveLength(2);
  await act(async () => { watch.resolve(); await first; });
  expect(watchCommands).toEqual(["start"]);
  expect(recording.isStarting).toBe(true);
  await act(async () => {
    next.reject("Start failed");
    await expect(second).rejects.toBe("Start failed");
  });
  expect(watchCommands).toEqual(["start", "stop"]);
  expect(testButton().disabled).toBe(false);
  await act(async () => preferences.updateSettings({ ...preferences.settings, wowFolder: "new" }));
  await act(async () => recording.startRecording());
  expect(watchFolders).toEqual(["original", "new"]);
  expect(bindings).toEqual(["clip.mp4"]);
  await sessionEvent(sessionIds[2], "stopped");
  expect(watchCommands).toEqual(["start", "stop", "start", "bind", "stop"]);
});

test("cancel during native watch startup signals the accepted recording and defers teardown", async () => {
  const clock = completionClock();
  const watch = Promise.withResolvers<void>();
  let pending = true;
  const { sessionIds, stopIds, watchCommands } = await mountSession({
    settings: { wowFolder: "fixture", enableAutoRecording: false },
    startWatch: () => watch.promise,
    pending: () => pending,
  });
  let starting!: Promise<void>;
  await act(async () => { starting = recording.startRecording(); });
  await act(async () => recording.stopRecording());
  expect(stopIds).toEqual([sessionIds[0]]);
  await act(async () => { watch.resolve(); await starting; });
  await clock.tick();
  expect(testButton().disabled).toBe(true);
  expect(watchCommands).toEqual(["start"]);
  pending = false;
  await clock.tick();
  expect(watchCommands).toEqual(["start", "stop"]);
  expect(testButton().disabled).toBe(false);
});

test("only the accepted successor binds a shared pending watch, even with missing stop events", async () => {
  const clock = completionClock();
  const watch = Promise.withResolvers<void>();
  let pending = false;
  const { sessionIds, watchCommands, bindings } = await mountSession({
    settings: { wowFolder: "fixture", enableAutoRecording: false },
    startWatch: () => watch.promise,
    start: (index) => index === 1 ? Promise.resolve({ ...started, output_path: "next.mp4" }) : undefined,
    pending: () => pending,
  });
  let first!: Promise<void>;
  let second!: Promise<void>;
  await act(async () => { first = recording.startRecording(); });
  await clock.tick();
  expect(testButton().disabled).toBe(false);
  pending = true;
  await act(async () => { second = recording.startRecording(); });
  expect(sessionIds).toHaveLength(2);
  await act(async () => { watch.resolve(); await Promise.all([first, second]); });
  expect(bindings).toEqual(["next.mp4"]);
  await clock.stopWithoutEvents();
  await clock.tick();
  expect(watchCommands).toEqual(["start", "bind"]);
  pending = false;
  await clock.tick();
  expect(watchCommands).toEqual(["start", "bind", "stop"]);
  expect(testButton().disabled).toBe(false);
});

test("a failed watch start from the last pull does not stop its successor", async () => {
  const watch = Promise.withResolvers<void>();
  let attempts = 0;
  const { sessionIds, stopIds, watchCommands } = await mountSession({
    settings: { wowFolder: "fixture", enableAutoRecording: false },
    startWatch: () => ++attempts === 1 ? watch.promise : Promise.resolve(),
  });
  let first!: Promise<void>;
  let second!: Promise<void>;
  await act(async () => { first = recording.startRecording(); });
  await sessionEvent(sessionIds[0], "stopped");
  await act(async () => { second = recording.startRecording(); });
  await act(async () => { watch.reject("Old watch failed"); await Promise.all([first, second]); });
  expect(watchCommands).toEqual(["start", "start", "bind"]);
  expect(stopIds).toEqual([]);
  expect(recording.lastError).toBeNull();
  expect(recording.isRecording).toBe(true);
});

test("a folder switch waits for both old watch commands before sending another native start", async () => {
  const watch = Promise.withResolvers<void>();
  const teardown = Promise.withResolvers<void>();
  const { sessionIds, stopIds, watchCommands, watchFolders } = await mountSession({
    settings: { wowFolder: "original", enableAutoRecording: false },
    startWatch: () => watch.promise,
    stopWatch: () => teardown.promise,
  });
  let first!: Promise<void>;
  let second!: Promise<void>;
  await act(async () => { first = recording.startRecording(); });
  await sessionEvent(sessionIds[0], "stopped");
  await act(async () => preferences.updateSettings({ ...preferences.settings, wowFolder: "new" }));
  await act(async () => { second = recording.startRecording(); });
  expect(recording.isStarting).toBe(true);
  expect(watchCommands).toEqual(["start"]);
  await act(async () => { watch.resolve(); await first; });
  expect(watchCommands).toEqual(["start", "stop"]);
  expect(sessionIds).toHaveLength(1);
  await act(async () => { teardown.resolve(); await second; });
  expect(sessionIds).toHaveLength(2);
  expect(stopIds).toEqual([]);
  expect(watchFolders).toEqual(["original", "new"]);
  expect(watchCommands).toEqual(["start", "stop", "start", "bind"]);
});

test("a failed stop after watch setup fails keeps the live session warning", async () => {
  const binding = Promise.withResolvers<void>();
  const { sessionIds } = await mountSession({
    settings: { wowFolder: "fixture", enableAutoRecording: false },
    bindWatch: () => binding.promise,
    stop: () => Promise.reject("Stop failed"),
  });
  let starting!: Promise<void>;
  await act(async () => { starting = recording.startRecording(); });
  await sessionEvent(sessionIds[0], "warning", fallback);
  await act(async () => {
    binding.reject("Watch failed");
    await expect(starting).rejects.toBe("Watch failed");
  });
  expect(recording.isRecording).toBe(true);
  expect(recording.lastError).toBe("Watch failed");
  expect(recording.recordingWarning).toBe(fallback);
});

for (const cancel of [true, false]) {
  test(`${cancel ? "cancel during" : "failure of"} watch setup waits for native completion`, async () => {
    const clock = completionClock();
    const binding = Promise.withResolvers<void>();
    let stops = 0;
    let reads = 0;
    const { sessionIds, watchCommands } = await mountSession({
      settings: { wowFolder: "fixture", enableAutoRecording: false },
      bindWatch: () => binding.promise,
      stop: () => { stops++; return "clip.mp4"; },
      pending: () => ++reads === 1,
    });
    let starting!: Promise<void>;
    await act(async () => { starting = recording.startRecording(); });
    expect(recording.isRecording).toBe(true);
    if (cancel) await act(async () => recording.stopRecording());
    else await act(async () => {
      binding.reject("Watch failed");
      await expect(starting).rejects.toBe("Watch failed");
    });
    expect(stops).toBe(1);
    expect(reads).toBe(1);
    expect(testButton().disabled).toBe(true);
    expect(watchCommands).toEqual(["start", "bind"]);
    await clock.tick();
    expect(testButton().disabled).toBe(false);
    expect(watchCommands).toEqual(["start", "bind", "stop"]);
    if (cancel) {
      await act(async () => { void recording.startRecording(); });
      expect(sessionIds).toHaveLength(2);
      await act(async () => { binding.resolve(); await starting; });
      expect(watchCommands).toEqual(["start", "bind", "stop", "start", "bind"]);
      expect(recording.isRecording).toBe(true);
      expect(stops).toBe(1);
    }
  });
}

test("a trigger after canceled watch binding settles cannot restart a later pull", async () => {
  const clock = completionClock();
  const binding = Promise.withResolvers<void>();
  const ack = Promise.withResolvers<string>();
  let stops = 0;
  const { sessionIds } = await mountSession({
    settings: { wowFolder: "fixture", enableAutoRecording: true },
    bindWatch: () => binding.promise,
    stop: () => ++stops === 1 ? ack.promise : "clip.mp4",
  });
  const trigger = (triggerType: string, mode: string) =>
    act(async () => emit("combat-trigger", { triggerType, mode }));
  await trigger("start", "raid");
  await trigger("end", "raid");
  expect(stops).toBe(1);
  await act(async () => binding.resolve());
  expect(recording.isRecording).toBe(true);
  await trigger("start", "pvp");
  await act(async () => ack.resolve("clip.mp4"));
  await sessionEvent(sessionIds[0], "stopped");
  await trigger("start", "raid");
  await trigger("end", "raid");
  await clock.tick(5000);
  expect(stops).toBe(2);
  await sessionEvent(sessionIds[1], "stopped");
  expect(sessionIds).toHaveLength(2);
  expect(testButton().disabled).toBe(false);
});

test("a manual stop timeout leaves the watch bound through native metadata finalization", async () => {
  const clock = completionClock();
  const cleanup = Promise.withResolvers<void>();
  const { sessionIds, watchCommands } = await mountSession({
    settings: { wowFolder: "fixture", enableAutoRecording: false },
    stopWatch: () => cleanup.promise,
  });
  await act(async () => recording.startRecording());
  await clock.stopWithoutEvents();
  await clock.tick();
  expect(recording.isFinalizing).toBe(true);
  expect(watchCommands).toEqual(["start", "bind"]);
  await sessionEvent(sessionIds[0], "stopped");
  expect(watchCommands).toEqual(["start", "bind", "stop"]);
  await sessionEvent(sessionIds[0], "saveWarning", "Some combat markers may be missing.");
  expect(recording.recordingWarning).toBe("Some combat markers may be missing.");
  let next!: Promise<void>;
  await act(async () => { next = recording.startRecording(); });
  expect(sessionIds).toHaveLength(1);
  expect(testButton().disabled).toBe(true);
  await act(async () => { cleanup.resolve(); await next; });
  expect(watchCommands).toEqual(["start", "bind", "stop", "start", "bind"]);
  await sessionEvent(sessionIds[1], "stopped");
  expect(watchCommands.at(-1)).toBe("stop");
});

test("a rejected queued restart cannot reconfigure the previous watch while publication is pending", async () => {
  const clock = completionClock();
  const ack = Promise.withResolvers<string>();
  let pending = true;
  const { sessionIds, watchCommands } = await mountSession({
    settings: { wowFolder: "original", enableAutoRecording: true },
    start: (index) => index === 1 ? Promise.reject("Still saving") : undefined,
    stop: () => ack.promise,
    pending: () => pending,
  });
  await act(async () => recording.startRecording());
  const beforeStop = [...watchCommands];
  expect(beforeStop.at(-1)).toBe("bind");
  let stop!: Promise<void>;
  await act(async () => { stop = recording.stopRecording(); });
  await act(async () => emit("combat-trigger", { triggerType: "start", mode: "pvp" }));
  await act(async () => ack.resolve("clip.mp4"));
  await clock.expireDeadlines();
  await stop;
  expect(sessionIds).toHaveLength(2);
  expect(recording.isFinalizing).toBe(true);
  await act(async () => {
    await preferences.updateSettings({ ...preferences.settings, wowFolder: "replacement" });
  });
  await act(async () => {
    await expect(recording.startRecording()).rejects.toThrow("Recording already in progress");
  });
  expect(sessionIds).toHaveLength(2);
  await clock.tick();
  expect(watchCommands).toEqual(beforeStop);
  pending = false;
  await clock.tick();
  expect(watchCommands).toEqual([...beforeStop, "stop", "start"]);
  expect(testButton().disabled).toBe(false);
});

test("canceling a start behind watch teardown never signals a different session", async () => {
  const cleanup = Promise.withResolvers<void>();
  let stops = 0;
  const { sessionIds, watchCommands } = await mountSession({
    settings: { wowFolder: "fixture", enableAutoRecording: false },
    stop: () => { stops++; return ""; },
    stopWatch: () => cleanup.promise,
  });
  await act(async () => recording.startRecording());
  await sessionEvent(sessionIds[0], "stopped");
  expect(watchCommands).toEqual(["start", "bind", "stop"]);
  let starting!: Promise<void>;
  await act(async () => { starting = recording.startRecording(); });
  await act(async () => recording.stopRecording());
  await act(async () => recording.stopRecording());
  await starting;
  expect(testButton().disabled).toBe(false);
  await act(async () => cleanup.resolve());
  expect(stops).toBe(0);
  expect(sessionIds).toHaveLength(1);
  expect(recording.stopAction).toBeNull();
  expect(testButton().disabled).toBe(false);
  await act(async () => recording.startRecording());
  expect(sessionIds).toHaveLength(2);
  expect(watchCommands).toEqual(["start", "bind", "stop", "start", "bind"]);
});

async function mountSidebar(commands: SessionCommands = {}) {
  const labels: string[] = [];
  const action = () => document.querySelector<HTMLButtonElement>("aside button[aria-pressed]")!;
  const session = await mountSession({
    ...commands,
    onSidebarRender: () => { labels.push(action().textContent ?? ""); },
  });
  return { ...session, button: action(), labels };
}

function expectStopping(button: HTMLButtonElement, pressed = false) {
  expect(button.disabled).toBe(true);
  expect(button.hasAttribute("role")).toBe(false);
  expect(button.classList.contains("disabled:cursor-not-allowed")).toBe(true);
  expect(button.getAttribute("aria-label")).toBe("Stopping recording");
  expect(button.title).toBe("Stopping recording");
  expect(button.getAttribute("aria-pressed")).toBe(String(pressed));
  expect(button.textContent).toStartWith("Stopping…");
  const loader = button.querySelector("svg.lucide-loader-circle")!;
  expect(loader.classList.contains("motion-safe:animate-spin")).toBe(true);
  expect(loader.classList.contains("animate-spin")).toBe(false);
}

test("Sidebar clears hover and press released during recovery or reduced motion", async () => {
  // Use Motion's DOM gestures and flush final transforms, not animation timing or browser styles.
  const globals = {
    EventTarget: DomEventTarget, HTMLButtonElement: window.HTMLButtonElement, Element: window.Element,
  };
  const previous = Object.getOwnPropertyDescriptors(globalThis);
  Object.assign(globalThis, globals);
  try {
    const start = Promise.withResolvers<unknown>();
    const { button } = await mountSidebar({ gestures: true, start: () => start.promise });
    const pointer = (type: string) => button.dispatchEvent(new window.PointerEvent(type, {
      pointerType: "mouse", isPrimary: true, bubbles: true,
    }));
    const setMotionPreference = (preference: string) => {
      fixture.dom.happyDOM.settings.device.prefersReducedMotion = preference;
      window.dispatchEvent(new window.Event("resize"));
    };
    const transform = () => {
      processFrame();
      return button.style.transform;
    };
    await act(async () => button.click());
    for (const block of ["recovery", "reduced motion"]) {
      await act(async () => { pointer("pointerenter"); pointer("pointerdown"); });
      const pressed = transform();
      expect(pressed).toContain("translateY(-1px)");
      expect(pressed).toContain("scale(0.98)");
      if (block === "recovery") await act(async () => recording.stopRecording());
      else await act(async () => setMotionPreference("reduce"));
      expect(button.disabled).toBe(block === "recovery");
      expect(transform()).toBe("none");
      await act(async () => { pointer("pointerleave"); pointer("pointerup"); });
      if (block === "recovery") await act(async () => start.reject("Cancelled"));
      else await act(async () => setMotionPreference("no-preference"));
      expect(button.disabled).toBe(false);
      expect(transform()).toBe("none");
    }
  } finally {
    for (const name of Object.keys(globals)) {
      if (previous[name]) Object.defineProperty(globalThis, name, previous[name]);
      else Reflect.deleteProperty(globalThis, name);
    }
  }
});

test("Sidebar keeps a cancelled start disabled from the first click through confirmed idle", async () => {
  const clock = completionClock();
  const start = Promise.withResolvers<unknown>();
  const check = Promise.withResolvers<boolean>();
  let reads = 0;
  const { button, labels, sessionIds, stopIds } = await mountSidebar({
    start: () => start.promise,
    pending: () => {
      switch (++reads) {
        case 1: return true;
        case 2: throw new Error("offline");
        case 3: return check.promise;
        default: return false;
      }
    },
  });
  expect(button.textContent).toBe("Ready to record.");
  expect(button.getAttribute("aria-label")).toBe("Start recording");
  expect(button.disabled).toBe(false);
  for (const key of [KeyCode.Enter, KeyCode.Space]) {
    for (const repeat of [false, true]) {
      const event = new window.KeyboardEvent("keydown", { key, repeat, bubbles: true, cancelable: true });
      button.dispatchEvent(event);
      expect(event.defaultPrevented).toBe(repeat);
    }
  }
  await act(async () => { button.click(); button.click(); });
  expect(sessionIds).toHaveLength(1);
  expect(button.getAttribute("aria-label")).toBe("Cancel recording start");
  expect(button.textContent).toBe("Starting… Cancel");
  expect(button.disabled).toBe(false);
  labels.length = 0;
  await act(async () => { button.click(); button.click(); });
  expectStopping(button);
  expect(stopIds).toEqual(sessionIds);
  expect(reads).toBe(0);
  const focusOrder = [...document.querySelectorAll("aside button:not(:disabled), aside a[href]")];
  expect(focusOrder.slice(-4).map((item) => item.textContent)).toEqual([
    "Upload", "Live log activeStop", "Debug", "GitHub",
  ]);
  const github = document.querySelector<HTMLAnchorElement>("aside footer a")!;
  github.focus();
  await act(async () => start.resolve(started));
  expectStopping(button);
  expect(reads).toBe(1);
  await sessionEvent("old", "stopped");
  await sessionEvent(sessionIds[0], "finalized", "clip.mp4");
  await sessionEvent(sessionIds[0], "saveWarning", "Save failed");
  await act(async () => emit("recording-stopped"));
  expect(reads).toBe(2);
  await clock.tick();
  await clock.expireDeadlines();
  expectStopping(button);
  await act(async () => button.click());
  expect(sessionIds).toHaveLength(1);
  expect(stopIds).toEqual([sessionIds[0], sessionIds[0]]);
  expect(labels.every((label) => label === "Stopping…")).toBe(true);
  expect(testButton().disabled).toBe(true);
  await clock.tick();
  expect(reads).toBe(4);
  expect(button.disabled).toBe(false);
  expect(button.textContent).toBe("Ready to record.");
  expect(document.activeElement).toBe(github);
  const enabled = document.querySelectorAll("aside button:not(:disabled), aside a[href]");
  expect(enabled[enabled.length - 2]).toBe(button);
  expect(testButton().disabled).toBe(false);
});

test("Sidebar accepts Start again after an ignored activation during automatic Stop", async () => {
  const clock = completionClock();
  const reply = Promise.withResolvers<string>();
  const { button, labels, sessionIds, stopIds } = await mountSidebar({
    settings: { enableAutoRecording: true, minAutoRaidRecordingSeconds: 0 },
    stop: () => reply.promise,
  });
  await act(async () => emit("combat-trigger", { triggerType: "start", mode: "raid" }));
  await act(async () => emit("combat-trigger", { triggerType: "end", mode: "raid" }));
  await clock.tick(5000);
  expect(stopIds).toEqual([sessionIds[0]]);
  await sessionEvent(sessionIds[0], "finalized", "clip.mp4");
  await sessionEvent(sessionIds[0], "stopped");
  expect(button.disabled).toBe(false);
  expect(button.getAttribute("aria-label")).toBe("Start recording");

  // Like Space activation, click without pointer gestures that could cause another render.
  button.focus();
  labels.length = 0;
  await act(async () => button.click());
  expect(sessionIds).toHaveLength(1);
  await act(async () => reply.resolve("clip.mp4"));
  expect(labels).toEqual([]);
  await act(async () => button.click());
  expect(sessionIds).toHaveLength(2);
  expect(button.getAttribute("aria-pressed")).toBe("true");
});

test("Sidebar releases a cancelled watch binding on its stopped event before the Stop reply", async () => {
  const binding = Promise.withResolvers<void>();
  const reply = Promise.withResolvers<string>();
  const { button, labels, sessionIds, stopIds } = await mountSidebar({
    settings: { wowFolder: "fixture" },
    bindWatch: () => binding.promise,
    stop: () => reply.promise,
  });
  await act(async () => button.click());
  expect(button.getAttribute("aria-label")).toBe("Stop recording (0:00)");
  labels.length = 0;
  await act(async () => button.click());
  expectStopping(button, true);
  await act(async () => binding.resolve());
  await sessionEvent("old", "stopped");
  expectStopping(button, true);
  expect(labels.every((label) => label === "Stopping…")).toBe(true);
  await sessionEvent(sessionIds[0], "stopped");
  expect(button.disabled).toBe(false);
  expect(button.textContent).toBe("Ready to record.");
  await act(async () => button.click());
  await act(async () => reply.reject("Old cancellation failed"));
  expect(stopIds).toEqual([sessionIds[0]]);
  expect(sessionIds).toHaveLength(2);
  expect(button.disabled).toBe(false);
  expect(button.getAttribute("aria-pressed")).toBe("true");
  expect(recording.lastError).toBeNull();
});

for (const watchFails of [false, true]) {
  const reason = watchFails ? "watch failure" : "binding cancellation";
  test(`Sidebar tracks target loss before the Stop reply after ${reason}`, async () => {
    const binding = Promise.withResolvers<void>();
    const reply = Promise.withResolvers<string>();
    const target = { hwnd: "1", title: "WoW", identity: "game" };
    const schedule = window.setInterval.bind(window);
    let poll!: () => void;
    window.setInterval = ((callback: () => void, delay: number) => {
      if (delay === 3000) poll = callback;
      return schedule(callback, delay);
    }) as typeof window.setInterval;
    const idleCheck = Promise.withResolvers<typeof target[]>();
    const staleCheck = Promise.withResolvers<typeof target[]>();
    const missingCheck = Promise.withResolvers<typeof target[]>();
    const nextCheck = Promise.withResolvers<typeof target[]>();
    const replies = [
      [target], idleCheck.promise, staleCheck.promise, missingCheck.promise, nextCheck.promise,
    ];
    let checks = 0;
    const { button, sessionIds, stopIds } = await mountSidebar({
      settings: {
        wowFolder: "fixture", captureSource: "window", captureWindowHwnd: target.hwnd,
        captureWindowTitle: target.title, captureWindowIdentity: target.identity,
      },
      listWindows: () => replies[checks++] ?? [target],
      bindWatch: () => binding.promise,
      stop: () => reply.promise,
    });
    await act(async () => { poll(); });
    await act(async () => button.click());
    expect(checks).toBe(2);
    if (watchFails) {
      await act(async () => binding.reject("Watch failed"));
    } else {
      await act(async () => button.click());
      await act(async () => binding.resolve());
    }
    expect(stopIds).toEqual(sessionIds);
    expectStopping(button, true);
    expect(button.classList.contains("bg-emerald-500/12")).toBe(true);
    await act(async () => emit("combat-watch-status", { message: "Watching combat log" }));
    // A check can take longer than one interval without blocking or losing its result.
    await act(async () => { poll(); });
    await act(async () => { poll(); });
    expect(checks).toBe(5);
    await act(async () => missingCheck.resolve([]));
    expect(button.classList.contains("bg-amber-500/15")).toBe(true);
    await act(async () => staleCheck.resolve([target]));
    await act(async () => idleCheck.resolve([target]));
    expect(recording.isRecording).toBe(true);
    expectStopping(button, true);
    expect(button.classList.contains("bg-amber-500/15")).toBe(true);
    expect(button.classList.contains("hover:bg-amber-500/20")).toBe(true);
    expect(button.querySelector("p")?.title).toBe("Choose the recording window again in Settings.");
    expect(document.querySelector("aside [role=alert]")?.textContent).toBe(
      watchFails ? "Watch failed" : undefined,
    );
    await act(async () => nextCheck.resolve([]));
    const checksBeforeReply = checks;
    await act(async () => reply.resolve("clip.mp4"));
    expectStopping(button);
    expect(button.classList.contains("bg-amber-500/15")).toBe(true);
    await sessionEvent(sessionIds[0], "stopped");
    expect(button.textContent).toStartWith("Window unavailable");
    expect(button.disabled).toBe(true);
    expect(checks).toBe(checksBeforeReply);
    await act(async () => poll());
    expect(button.disabled).toBe(false);
    expect(button.textContent).toStartWith("Ready to record.");
    expect(button.querySelector("p")?.title).toBe("Watching combat log");
  });
}

test("Sidebar shows one complete warning only while idle and clears it on restart", async () => {
  const { button, sessionIds } = await mountSidebar();
  const alerts = () => document.querySelectorAll("aside [role=alert]");
  const github = document.querySelector<HTMLAnchorElement>("aside footer a")!;
  github.focus();
  await act(async () => button.click());
  await sessionEvent(sessionIds[0], "warning", fallback);
  expect(recording.recordingWarning).toBe(fallback);
  expect(alerts()).toHaveLength(0);

  await sessionEvent(sessionIds[0], "stopped");
  const prose = "Only part of the recording was saved.";
  await sessionEvent(sessionIds[0], "saveWarning", prose);
  const alert = alerts()[0];
  expect(alert.textContent).toBe(prose);
  const warning = `Could not save D:\\Recordings\\${"A".repeat(200)}.mp4 (os error 183)`;
  await sessionEvent(sessionIds[0], "saveWarning", warning);
  expect(alerts()).toHaveLength(1);
  expect(alerts()[0]).toBe(alert);
  expect(alert.textContent).toBe(warning);
  expect(alert.querySelector(".wrap-anywhere")?.textContent).toBe(warning);
  expect(document.activeElement).toBe(github);

  await act(async () => button.click());
  expect(recording.recordingWarning).toBeNull();
  expect(alerts()).toHaveLength(0);
});

test("Sidebar keeps recovery above window loss and one watch error above a save warning", async () => {
  const binding = Promise.withResolvers<void>();
  const { button, labels, sessionIds } = await mountSidebar({
    settings: { wowFolder: "fixture", captureSource: "window", captureWindowHwnd: "1",
      captureWindowTitle: "WoW" },
    listWindows: () => [{ hwnd: "1", title: "WoW" }],
    bindWatch: () => binding.promise,
  });
  await act(async () => button.click());
  labels.length = 0;
  await act(async () => binding.reject("Watch failed"));
  expectStopping(button);
  const message = "Watching combat log";
  const watchedLogPath = "D:\\WoW\\Logs\\WoWCombatLog-2026-04-04.txt";
  await act(async () => emit("combat-watch-status", { message, watchedLogPath }));
  expect(button.querySelector("p")?.title).toBe(`${message} (${watchedLogPath})`);
  await act(async () => preferences.updateSettings({ ...preferences.settings, captureWindowHwnd: "2" }));
  await sessionEvent(sessionIds[0], "saveWarning", "Save failed");
  expectStopping(button);
  expect(button.classList.contains("bg-amber-500/15")).toBe(true);
  expect(button.querySelector("p")?.title).toBe("Choose the recording window again in Settings.");
  expect(labels.every((label) => label.startsWith("Stopping…"))).toBe(true);
  const alerts = document.querySelectorAll("aside [role=alert]");
  expect(alerts).toHaveLength(1);
  expect(alerts[0].textContent).toBe("Watch failed");
  await sessionEvent(sessionIds[0], "stopped");
  expect(button.disabled).toBe(true);
  expect(button.textContent).toStartWith("Window unavailable");
  expect(button.getAttribute("aria-label")).toBe("Selected window is not running");
});

test("Sidebar offers live Stop after cancellation fails and restart after acknowledged Stop times out", async () => {
  const clock = completionClock();
  const start = Promise.withResolvers<unknown>();
  let calls = 0;
  const { button, sessionIds, stopIds } = await mountSidebar({
    start: (index) => index === 0 ? start.promise : undefined,
    stop: () => ++calls === 2 ? Promise.reject("Stop failed") : "clip.mp4",
  });
  await act(async () => button.click());
  await act(async () => button.click());
  expectStopping(button);
  await act(async () => start.resolve({ ...started, elapsed_ms: 684000 }));
  expect(button.disabled).toBe(false);
  expect(button.getAttribute("aria-label")).toBe("Stop recording (11:24)");
  expect(button.getAttribute("aria-pressed")).toBe("true");
  expect(button.textContent).toBe("Recording 11:24");
  expect(document.querySelector("aside [role=alert]")?.textContent).toBe("Stop failed");
  await act(async () => { button.click(); button.click(); });
  expect(button.disabled).toBe(true);
  expect(stopIds).toEqual(Array(3).fill(sessionIds[0]));
  await clock.expireDeadlines();
  expect(recording.isFinalizing).toBe(true);
  expect(testButton().disabled).toBe(true);
  expect(button.disabled).toBe(false);
  expect(button.getAttribute("aria-label")).toBe("Start recording");
  await act(async () => button.click());
  expect(sessionIds).toHaveLength(2);
  expect(button.getAttribute("aria-pressed")).toBe("true");
});
