import { afterEach, beforeEach, expect, test } from "bun:test";
import { emit } from "@tauri-apps/api/event";
import { mockIPC } from "@tauri-apps/api/mocks";
import { EventTarget as DomEventTarget } from "happy-dom";
import { MotionConfig, processFrame } from "motion/react";
import { act, createElement, Profiler } from "react";
import { recordingFeed } from "../../tests/recording";
import { createTestDom, settingsBootstrap } from "../../tests/react-dom";
import { Sidebar } from "../components/app/Sidebar";
import { PlaybackEventList } from "../components/events/PlaybackEventList";
import { GpuCaptureDiagnostics } from "../components/settings/GpuCaptureDiagnostics";
import { KeyCode } from "../types/key-code";
import type { RecordingSettings } from "../types/settings";
import { MarkerProvider } from "./MarkerContext";
import { RecordingProvider, useRecording } from "./RecordingContext";
import { SettingsProvider, useSettings } from "./SettingsContext";
import { VideoProvider, useVideo } from "./VideoContext";
import { WclUploadProvider } from "./WclUploadContext";

let fixture: ReturnType<typeof createTestDom>;
let recording: ReturnType<typeof useRecording>;
let video: ReturnType<typeof useVideo>;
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

function Playback() {
  video = useVideo();
  return createElement(PlaybackEventList);
}

function LoadedSession({ onSidebarRender, gestures, readMetadata }: SessionCommands) {
  if (useSettings().isLoading) return null;
  return createElement(RecordingProvider, null, createElement(Diagnostics),
    onSidebarRender && createElement(WclUploadProvider, null,
      createElement(Profiler, { id: "sidebar", onRender: onSidebarRender },
        createElement(MotionConfig, { isStatic: !gestures, skipAnimations: true },
          createElement(Sidebar, { currentView: "main", isDebugMode: true, onNavigate: () => {} }),
          readMetadata && createElement(Playback),
        ),
      ),
    ),
  );
}

function testButton() {
  return document.querySelector("button")!;
}

interface SessionCommands {
  settings?: Partial<RecordingSettings> | null;
  onSidebarRender?: () => void;
  gestures?: boolean;
  listWindows?: () => unknown;
  start?: (index: number) => Promise<unknown> | undefined;
  missStart?: boolean;
  stop?: () => Promise<string> | string;
  read?: () => unknown;
  snapshotListener?: Promise<number>;
  unlistenSnapshot?: (id: number) => void;
  readMetadata?: (path: string) => unknown;
  feed?: ReturnType<typeof recordingFeed>;
}

async function mountSession({
  settings, start, stop, read, readMetadata, missStart, feed = recordingFeed(), onSidebarRender,
  listWindows, gestures, snapshotListener, unlistenSnapshot,
}: SessionCommands = {}) {
  const sessionIds: string[] = [];
  const stopIds: string[] = [];
  const unexpected: string[] = [];
  const markerEdits: unknown[] = [];
  mockIPC((command, args) => {
    switch (command) {
      case "plugin:app|version": return "0.2.4";
      case "get_wcl_live_upload_state": return { isRunning: true, reportUrl: null };
      case "list_capture_windows": return listWindows?.() ?? [];
      case "get_recording_settings": return settings === null
        ? { revision: 0, settings: null }
        : settingsBootstrap(command, args, { enableDirectGpuCapture: true, ...settings });
      case "commit_recording_settings": return 1;
      case "gpu_capture_cleanup_pending": return false;
      case "plugin:event|listen":
        return (args as { event: string }).event === "recording-snapshot" ? snapshotListener : 1;
      case "plugin:event|unlisten": {
        const { event, eventId } = args as { event: string; eventId: number };
        if (event === "recording-snapshot") unlistenSnapshot?.(eventId);
        return;
      }
      case "get_recording_snapshot": return read ? read() : feed.read();
      case "get_recording_metadata": return readMetadata?.((args as { filePath: string }).filePath);
      case "update_manual_marker_name": markerEdits.push(args); return;
      case "start_recording": {
        const sessionId = (args as { sessionId: string }).sessionId;
        sessionIds.push(sessionId);
        const held = start?.(sessionIds.length - 1);
        if (!missStart) void feed.update(held ? "starting" : "recording", { sessionId });
        return held ?? started;
      }
      case "stop_recording":
        stopIds.push((args as { sessionId: string }).sessionId);
        if (stop) return stop();
        return feed.update(feed.read().phase === "starting" ? "cancelling" : "saving");
      case "start_combat_watch":
      case "stop_combat_watch":
      case "set_combat_watch_recording_output":
      case "is_wow_process_running":
      case "delete_recording":
        unexpected.push(command);
        return;
      default: return settingsBootstrap(command, args);
    }
  }, { shouldMockEvents: !snapshotListener });
  await act(async () => fixture.root.render(createElement(VideoProvider, null,
    createElement(SettingsProvider, null, createElement(MarkerProvider, null,
      createElement(LoadedSession, { onSidebarRender, gestures, readMetadata }),
    )),
  )));
  return { sessionIds, stopIds, unexpected, feed, markerEdits };
}

function completionClock() {
  const schedule = window.setTimeout.bind(window);
  const clear = window.clearTimeout.bind(window);
  const checks = new Map<number, () => void>();
  const deadlines = new Map<number, () => void>();
  let id = -1;
  window.setTimeout = ((callback: () => void, delay: number) => {
    if (delay === 15000) deadlines.set(--id, callback);
    else if (delay === 1000) checks.set(--id, callback);
    else return schedule(callback, delay);
    return id;
  }) as typeof window.setTimeout;
  window.clearTimeout = ((timer: number) => {
    if (!checks.delete(timer) && !deadlines.delete(timer)) clear(timer);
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
    expireDeadlines,
    async tick() {
      const timers = checks;
      expect(timers.size).toBe(1);
      const [timer, check] = timers.entries().next().value!;
      timers.delete(timer);
      await act(async () => { check(); });
    },
  };
}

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
  if (!pressed) expect(button.textContent).toStartWith("Stopping…");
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
    const { button, feed } = await mountSidebar({ gestures: true, start: () => start.promise });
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
      if (block === "recovery") await act(async () => { await feed.update("idle"); start.reject("Cancelled"); });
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

for (const phase of ["starting", "recording", "saving", "cancelling"] as const) {
  test(`reload during ${phase} restores native controls without replaying commands`, async () => {
    const feed = recordingFeed();
    const read = Promise.withResolvers<unknown>();
    const { button, sessionIds, stopIds, unexpected } = await mountSidebar({
      settings: { wowFolder: "Logs", enableAutoRecording: true }, read: () => read.promise, feed,
    });
    const old = feed.read();
    await act(async () => feed.update(phase, {
      sessionId: "auto-7", origin: "auto", mode: "raid", playerStatus: fallback,
      watcherStatus: "Watching combat log", graceRemainingMs: 1200,
      media: phase === "recording" || phase === "saving" ? { ...started, elapsed_ms: 684000 } : null,
    }));
    await act(async () => read.resolve(old));
    expect(testButton().disabled).toBe(true);
    expect(recording.appStatusDetail).toBe("Watching combat log");
    if (phase === "starting") expect(button.textContent).toStartWith("Starting… Cancel");
    else if (phase === "recording") {
      expect(button.getAttribute("aria-label")).toBe("Stop recording (11:24)");
      expect(recording.recordingPath).toBe("clip.mp4");
      expect(recording.captureWidth).toBe(640);
      expect(recording.captureHeight).toBe(360);
      expect(recording.recordingWarning).toBe(fallback);
    } else expectStopping(button, phase === "saving");
    expect(sessionIds).toEqual([]);
    expect(stopIds).toEqual([]);
    expect(unexpected).toEqual([]);
  });
}

test("saving without accepted media keeps marker edits on the selected playback video", async () => {
  const selected = "playback.mp4";
  const reads: string[] = [];
  const { button, feed, markerEdits, sessionIds, stopIds } = await mountSidebar({
    readMetadata: (filePath) => {
      reads.push(filePath);
      return {
        recordingFile: filePath, schemaVersion: 1,
        importantEvents: [
          { eventType: "MANUAL_MARKER", timestampSeconds: 7, name: "First" },
          { eventType: "MANUAL_MARKER", timestampSeconds: 7,
            name: reads.length === 1 ? "Second" : "Refreshed" },
        ],
      };
    },
  });
  await act(async () => feed.update("recording", { sessionId: "previous" }));
  await act(async () => feed.update("idle"));
  expect(recording.recordingPath).toBe("clip.mp4");
  await act(async () => {
    video.loadVideo(`asset://${selected}`, selected);
    video.setVideoLoading(false);
    await recording.loadPlaybackMetadata(selected);
  });
  const markers = () => document.querySelectorAll<HTMLButtonElement>(
    'button[aria-label^="Name marker at"]',
  );
  expect(markers()).toHaveLength(2);
  await act(async () => feed.update("starting", { sessionId: "flushed" }));
  await act(async () => feed.update("saving", { media: null }));
  expect(recording.isRecording).toBe(false);
  expect(recording.isFinalizing).toBe(true);
  expect(recording.stopAction).toBe("stopRecording");
  expectStopping(button);
  expect(testButton().disabled).toBe(true);
  await act(async () => {
    button.click();
    await emit("combat-event", { eventType: "MANUAL_MARKER", timestamp: 7 });
  });
  expect(markers()).toHaveLength(2);
  await act(async () => markers()[1].click());
  const input = document.querySelector<HTMLInputElement>('input[aria-label="Marker name"]')!;
  expect(input.value).toBe("Second");
  await act(async () => {
    const setValue = Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, "value")!.set!;
    setValue.call(input, "Renamed");
    input.dispatchEvent(new window.Event("input", { bubbles: true }));
    input.dispatchEvent(new window.KeyboardEvent("keyup", { bubbles: true, key: "d" }));
  });
  const save = document.querySelector<HTMLButtonElement>('button[aria-label="Save marker name"]')!;
  await act(async () => save.click());
  expect(markerEdits).toEqual([
    { filePath: selected, timestampSeconds: 7, occurrence: 1, name: "Renamed" },
  ]);
  await act(async () => recording.loadPlaybackMetadata(selected));
  expect(reads).toEqual([selected, selected]);
  expect(document.body.textContent).toContain("Refreshed");
  await act(async () => feed.update("recording", {
    sessionId: "successor", media: { ...started, output_path: "next.mp4" },
  }));
  expect(recording.isRecording).toBe(true);
  expect(recording.recordingPath).toBe("next.mp4");
  expect(markers()).toHaveLength(0);
  await act(async () => {
    await feed.update("saving", { media: feed.read().media });
    await recording.loadPlaybackMetadata(selected);
  });
  expectStopping(button, true);
  expect(reads).toEqual([selected, selected]);
  expect(sessionIds).toEqual([]);
  expect(stopIds).toEqual([]);
});

test("a never-settling snapshot listener cannot block initial or periodic reads", async () => {
  const clock = completionClock();
  const idle = recordingFeed().read();
  let reads = 0;
  const { sessionIds, stopIds, unexpected } = await mountSession({
    snapshotListener: new Promise(() => {}),
    read: () => ++reads === 1
      ? { ...idle, revision: 1, sessionId: "native", phase: "starting" }
      : { ...idle, revision: 2 },
  });
  expect(recording.isStarting).toBe(true);
  await clock.tick();
  expect(recording.isStarting).toBe(false);
  expect(reads).toBe(2);
  expect(sessionIds).toEqual([]);
  expect(stopIds).toEqual([]);
  expect(unexpected).toEqual([]);
});

test("a snapshot listener registered after unmount is released", async () => {
  const listener = Promise.withResolvers<number>();
  const released: number[] = [];
  await mountSession({
    snapshotListener: listener.promise,
    unlistenSnapshot: (id) => released.push(id),
  });
  await act(async () => fixture.root.render(null));
  await act(async () => listener.resolve(42));
  expect(released).toEqual([42]);
});

test("initial snapshot alone reattaches to a native pending start and scopes cancellation", async () => {
  const feed = recordingFeed();
  const current = { ...feed.read(), sessionId: "native", revision: 3, phase: "starting" };
  const { button, stopIds, sessionIds } = await mountSidebar({ read: () => current });
  expect(button.getAttribute("aria-label")).toBe("Cancel recording start");
  await act(async () => button.click());
  expect(stopIds).toEqual(["native"]);
  expect(sessionIds).toHaveLength(0);
});

test("legacy events never start, split, poll, stop or delete and stale snapshots cannot replace B", async () => {
  const clock = completionClock();
  const { feed, sessionIds, stopIds, unexpected } = await mountSession({
    settings: { enableAutoRecording: true, wowFolder: "Logs" },
  });
  await act(async () => feed.update("recording", { sessionId: "A", origin: "auto", mode: "raid" }));
  await act(async () => feed.update("saving", { pendingStart: "mythicPlus" }));
  const old = feed.read();
  await act(async () => feed.update("recording", {
    sessionId: "B", origin: "auto", mode: "mythicPlus", playerStatus: fallback,
  }));
  await act(async () => {
    await emit("combat-trigger", { triggerType: "start", mode: "mythicPlus" });
    await emit("combat-trigger", { triggerType: "end", mode: "mythicPlus" });
    await emit("recording-snapshot", old);
    await emit("recording-session", { sessionId: "A", kind: "stopped" });
    await emit("recording-finalized", "clip.mp4");
    await emit("recording-warning-cleared");
    await emit("recording-stopped");
    await emit("recording-warning", "Only part of the recording was saved.");
    await emit("recording-session", { sessionId: "A", kind: "saveWarning", message: "Lost" });
  });
  await clock.tick();
  expect(recording.isRecording).toBe(true);
  expect(recording.recordingWarning).toBe(fallback);
  expect(stopIds).toEqual([]);
  expect(sessionIds).toEqual([]);
  expect(unexpected).toEqual([]);
  await act(async () => feed.update("idle"));
  expect(recording.recordingWarning).toBeNull();
  expect(recording.lastError).toBeNull();
});

test("an unanswered manual start with only idle reconciliation releases both guards", async () => {
  const clock = completionClock();
  const { button, sessionIds, stopIds } = await mountSidebar({
    missStart: true, start: () => new Promise(() => {}),
    read: () => ({ ...recordingFeed().read(), revision: 3 }),
  });
  await act(async () => { button.click(); button.click(); });
  await clock.tick();
  expect(sessionIds).toHaveLength(1);
  await clock.expireDeadlines();
  await clock.tick();
  expect(sessionIds).toHaveLength(1);
  await act(async () => button.click());
  expect(new Set(sessionIds).size).toBe(2);
  expect(stopIds).toHaveLength(0);
});

test("a start reply timeout cannot change a confirmed pending session to idle", async () => {
  const clock = completionClock();
  const { button, sessionIds, stopIds } = await mountSidebar({ start: () => new Promise(() => {}) });
  await act(async () => button.click());
  await clock.expireDeadlines();
  await clock.tick();
  expect(recording.isStarting).toBe(true);
  expect(button.getAttribute("aria-label")).toBe("Cancel recording start");
  await act(async () => button.click());
  expect(sessionIds).toHaveLength(1);
  expect(stopIds).toEqual(sessionIds);
});

test("a missing terminal event retries a failed snapshot and cannot infer idle from a Stop reply", async () => {
  const clock = completionClock();
  const feed = recordingFeed();
  let offline = false;
  let idle = false;
  const { button, stopIds } = await mountSidebar({ feed, read: () => {
    if (offline) throw new Error("offline");
    return idle ? { revision: feed.read().revision + 1, sessionId: null, phase: "idle" } : feed.read();
  } });
  await act(async () => button.click());
  await act(async () => { button.click(); button.click(); });
  expect(stopIds).toHaveLength(1);
  expectStopping(button, true);
  offline = true;
  await clock.tick();
  expectStopping(button, true);
  expect(testButton().disabled).toBe(true);
  offline = false;
  await clock.tick();
  expectStopping(button, true);
  idle = true;
  await clock.tick();
  expect(testButton().disabled).toBe(false);
  expect(button.textContent).toBe("Ready to record.");
});

test("Sidebar keeps startup cancellation disabled through publication, even after the start reply", async () => {
  const start = Promise.withResolvers<unknown>();
  const { button, labels, sessionIds, stopIds, feed } = await mountSidebar({ start: () => start.promise });
  expect(button.getAttribute("aria-label")).toBe("Start recording");
  for (const key of [KeyCode.Enter, KeyCode.Space]) {
    for (const repeat of [false, true]) {
      const event = new window.KeyboardEvent("keydown", { key, repeat, bubbles: true, cancelable: true });
      button.dispatchEvent(event);
      expect(event.defaultPrevented).toBe(repeat);
    }
  }
  await act(async () => { button.click(); button.click(); });
  expect(sessionIds).toHaveLength(1);
  expect(button.textContent).toBe("Starting… Cancel");
  labels.length = 0;
  await act(async () => { button.click(); button.click(); });
  expectStopping(button);
  expect(stopIds).toEqual(sessionIds);
  const focusOrder = [...document.querySelectorAll("aside button:not(:disabled), aside a[href]")];
  expect(focusOrder.slice(-4).map((item) => item.textContent)).toEqual([
    "Upload", "Live log activeStop", "Debug", "GitHub",
  ]);
  const github = document.querySelector<HTMLAnchorElement>("aside footer a")!;
  github.focus();
  await act(async () => start.resolve(started));
  await act(async () => emit("recording-stopped"));
  expectStopping(button);
  expect(labels.every((label) => label === "Stopping…")).toBe(true);
  expect(testButton().disabled).toBe(true);
  await act(async () => feed.update("idle"));
  expect(button.disabled).toBe(false);
  expect(document.activeElement).toBe(github);
  expect(testButton().disabled).toBe(false);
});

test("unanswered Stop restores current live controls and retries only the same session", async () => {
  const clock = completionClock();
  const reply = Promise.withResolvers<string>();
  let count = 0;
  const { button, stopIds, feed } = await mountSidebar({
    stop: () => ++count === 1 ? reply.promise : Promise.reject("Stop failed"),
  });
  await act(async () => feed.update("recording", { sessionId: "A", playerStatus: fallback }));
  await act(async () => button.click());
  expectStopping(button, true);
  await clock.expireDeadlines();
  expect(button.disabled).toBe(false);
  expect(recording.lastError).toBe("Could not confirm the stop request.");
  await act(async () => button.click());
  expect(stopIds).toEqual(["A", "A"]);
  expect(recording.lastError).toBe("Stop failed");
  expect(recording.recordingWarning).toBe(fallback);
  await act(async () => feed.update("recording", { sessionId: "B", playerStatus: "Minimized" }));
  await act(async () => reply.resolve("clip.mp4"));
  expect(recording.lastError).toBeNull();
  expect(recording.recordingWarning).toBe("Minimized");
});

test("a late startup rejection and cancellation reply cannot affect the replacement", async () => {
  const start = Promise.withResolvers<unknown>();
  const stop = Promise.withResolvers<string>();
  const { button, sessionIds, stopIds, feed } = await mountSidebar({
    start: () => start.promise, stop: () => stop.promise,
  });
  await act(async () => button.click());
  await act(async () => button.click());
  await act(async () => feed.update("idle"));
  await act(async () => feed.update("recording", { sessionId: "B", playerStatus: fallback }));
  await act(async () => { stop.reject("Old cancellation failed"); start.reject("Canceled"); });
  expect(stopIds).toEqual(sessionIds);
  expect(button.disabled).toBe(false);
  expect(recording.recordingWarning).toBe(fallback);
  expect(recording.lastError).toBeNull();
});

test("window loss wins over watch status without unlocking cancellation or accepting stale checks", async () => {
  const target = { hwnd: "1", title: "WoW", identity: "game" };
  const schedule = window.setInterval.bind(window);
  let poll!: () => void;
  window.setInterval = ((callback: () => void, delay: number) => {
    if (delay === 3000) poll = callback;
    return schedule(callback, delay);
  }) as typeof window.setInterval;
  const stale = Promise.withResolvers<typeof target[]>();
  const missing = Promise.withResolvers<typeof target[]>();
  const replies = [[target], stale.promise, missing.promise];
  const { button, feed } = await mountSidebar({
    settings: { wowFolder: "Logs", captureSource: "window", captureWindowHwnd: target.hwnd,
      captureWindowTitle: target.title, captureWindowIdentity: target.identity },
    listWindows: () => replies.shift() ?? [target],
  });
  await act(async () => feed.update("cancelling", { sessionId: "A", watcherStatus: "Watching combat log" }));
  await act(async () => { poll(); poll(); });
  await act(async () => missing.resolve([]));
  await act(async () => stale.resolve([target]));
  expectStopping(button);
  expect(button.classList.contains("bg-amber-500/15")).toBe(true);
  expect(button.querySelector("p")?.title).toBe("Choose the recording window again in Settings.");
  await act(async () => feed.update("idle"));
  expect(button.textContent).toStartWith("Window unavailable");
  await act(async () => poll());
  expect(button.disabled).toBe(false);
  expect(button.querySelector("p")?.title).toBe("Watching combat log");
  await act(async () => preferences.updateSettings({ ...preferences.settings, captureWindowHwnd: "2" }));
  expect(button.disabled).toBe(true);
});

test("Sidebar retains one complete unrelated error without repeating a classified save warning", async () => {
  const { button, feed } = await mountSidebar();
  const alerts = () => document.querySelectorAll("aside [role=alert]");
  const github = document.querySelector<HTMLAnchorElement>("aside footer a")!;
  github.focus();
  const message = `Could not start recording: ${"A".repeat(200)}`;
  await act(async () => feed.update("idle", { lastError: message }));
  await act(async () => emit("recording-session", { sessionId: "A", kind: "saveWarning", message: "Lost" }));
  expect(alerts()).toHaveLength(1);
  expect(alerts()[0].querySelector(".wrap-anywhere")?.textContent).toBe(message);
  expect(document.activeElement).toBe(github);
  await act(async () => button.click());
  expect(alerts()).toHaveLength(0);
});

for (const success of [true, false]) {
  test(`reload observes only confirmed capture settings after ${success ? "save" : "rollback"}`, async () => {
    const clock = completionClock();
    const feed = recordingFeed();
    let revision = 0;
    let writes = 0;
    const starts: number[] = [];
    const delayed = Promise.withResolvers<number>();
    const previous = { captureSource: "monitor", outputFolder: "clips" };
    const next = { captureSource: "window", outputFolder: "clips", markerHotkey: "none" };
    mockIPC((command, args) => {
      switch (command) {
        case "get_recording_snapshot": return { ...feed.read(), settingsRevision: revision };
        case "get_recording_settings": return { revision, settings: revision ? next : previous };
        case "commit_recording_settings": {
          expect(args).toMatchObject({ revision: 0, settings: next });
          writes++;
          return delayed.promise;
        }
        case "start_recording": starts.push((args as { settingsRevision: number }).settingsRevision); return started;
        case "gpu_capture_cleanup_pending": return false;
        case "allow_recordings_folder": return;
        default: throw new Error(`Unexpected command: ${command}`);
      }
    }, { shouldMockEvents: true });
    async function render(key: string) {
      await act(async () => fixture.root.render(createElement(VideoProvider, null,
        createElement(SettingsProvider, { key }, createElement(MarkerProvider, null,
          createElement(LoadedSession, {}),
        )),
      )));
    }
    await render("first");
    const save = preferences.updateSettings({ ...preferences.settings, captureSource: "window", markerHotkey: "none" });
    const result = save.then(() => true, () => false);
    await render("reload");
    expect(preferences.settings.captureSource).toBe("monitor");
    await act(async () => {
      if (success) delayed.resolve(++revision);
      else delayed.reject(new Error("Disk full"));
      expect(await result).toBe(success);
    });
    // No event reached the new view. An idle snapshot still reconciles the settings revision.
    await clock.tick();
    expect(preferences.revision).toBe(revision);
    expect(preferences.settings.captureSource).toBe(success ? "window" : "monitor");
    expect(preferences.settings.markerHotkey).toBe(success ? "none" : "F9");
    await act(async () => recording.startRecording());
    expect(starts).toEqual([revision]);
    expect(writes).toBe(1);
  });
}

test("a null settings response loads defaults and still permits repair", async () => {
  await mountSession({ settings: null });
  expect(testButton()).not.toBeNull();
  expect(preferences.isLoading).toBe(false);
  expect(preferences.settings.captureSource).toBe("monitor");
  expect(preferences.settings.enableAutoRecording).toBe(false);
  await act(async () => {
    await preferences.updateSettings({ ...preferences.settings, outputFolder: "clips" });
  });
  expect(preferences.revision).toBe(1);
  expect(preferences.settings.outputFolder).toBe("clips");
});

for (const phase of ["starting", "recording"] as const) {
  test(`a retained ${phase} handler cannot stop a replacement session`, async () => {
    const { feed, stopIds } = await mountSession();
    await act(async () => feed.update(phase, { sessionId: "A" }));
    const staleStop = recording.stopRecording;
    await act(async () => {
      await feed.update("recording", { sessionId: "B" });
      await staleStop();
    });
    await act(async () => staleStop());
    expect(stopIds).toEqual([]);
    expect(recording.stopAction).toBeNull();
    expect(recording.isRecording).toBe(true);
    await act(async () => recording.stopRecording());
    expect(stopIds).toEqual(["B"]);
  });
}
