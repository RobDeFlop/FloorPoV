import { afterEach, beforeEach, expect, test } from "bun:test";
import { emit } from "@tauri-apps/api/event";
import { mockIPC } from "@tauri-apps/api/mocks";
import { MotionConfig } from "motion/react";
import { act, createElement } from "react";
import { recordingFeed } from "../../../../tests/recording";
import { createTestDom, settingsBootstrap } from "../../../../tests/react-dom";
import { MarkerProvider } from "../../../contexts/MarkerContext";
import { RecordingProvider } from "../../../contexts/RecordingContext";
import { SaveNoticeProvider } from "../../../contexts/SaveNoticeContext";
import { SettingsProvider } from "../../../contexts/SettingsContext";
import { VideoProvider } from "../../../contexts/VideoContext";
import { WclUploadProvider } from "../../../contexts/WclUploadContext";
import { LIBRARY_READ_TIMEOUT_MS } from "../../../hooks/useRecordingsList";
import { RECORDING_EVENT_TIMEOUT_MS } from "../../../types/settings";
import type { MissingVideo, RecordingInfo, SaveNoticeSnapshot } from "../../../types/recording";
import { HomePage } from "../HomePage";
import { Sidebar } from "../Sidebar";

let fixture: ReturnType<typeof createTestDom>;
let snapshot: SaveNoticeSnapshot;
let rows: RecordingInfo[] | Promise<RecordingInfo[]>;
let libraryReads: number;
let read: () => SaveNoticeSnapshot | Promise<SaveNoticeSnapshot>;
let dismiss: () => Promise<SaveNoticeSnapshot>;
let batches: number[][];
let deleteRecording: (path: string) => Promise<void>;
let allowPlayback: () => Promise<void>;
let feed: ReturnType<typeof recordingFeed>;
let restoreGeometry: (() => void) | undefined;

function attempt(id: number, fields: Partial<MissingVideo["details"]> = {}): MissingVideo {
  return { id, details: { time_unix_ms: null, activity: null, reason: null, ...fields } };
}

beforeEach(() => {
  fixture = createTestDom();
  feed = recordingFeed();
  snapshot = { revision: 1, attempts: [attempt(1)] };
  read = () => snapshot;
  dismiss = async () => ({ revision: 2, attempts: [] });
  batches = [];
  deleteRecording = async () => { throw new Error("delete failed"); };
  allowPlayback = async () => {};
  rows = [];
  libraryReads = 0;
  mockIPC((command, args) => {
    switch (command) {
      case "get_save_notices": return read();
      case "dismiss_save_notices":
        batches.push((args as { ids: number[] }).ids);
        return dismiss();
      case "get_recordings_list": libraryReads++; return rows;
      case "delete_recording": return deleteRecording((args as { filePath: string }).filePath);
      case "allow_recordings_folder": return allowPlayback();
      case "get_recording_snapshot": return feed.read();
      case "get_wcl_live_upload_state": return { isRunning: true, reportUrl: null };
      case "plugin:app|version": return "0.2.4";
      default: return settingsBootstrap(command, args);
    }
  }, { shouldMockEvents: true });
});
afterEach(() => {
  restoreGeometry?.();
  restoreGeometry = undefined;
  return fixture.dispose();
});

async function mount(home = false, fullscreen = false) {
  await act(async () => fixture.root.render(createElement(MotionConfig, { isStatic: true },
    createElement(VideoProvider, null, createElement(SettingsProvider, null,
      createElement(MarkerProvider, null, createElement(RecordingProvider, null,
        createElement(WclUploadProvider, null, createElement(SaveNoticeProvider, null,
          !fullscreen && createElement(Sidebar, {
            currentView: "main", isDebugMode: true, onNavigate: () => {},
          }),
          home && createElement(HomePage),
        )),
      )),
    )),
  )));
}

function button(label: string) {
  return Array.from(document.querySelectorAll("aside button"))
    .find((element) => element.textContent === label) as HTMLButtonElement;
}

const list = () => document.querySelector<HTMLElement>('[aria-label="Attempts without video"]');
const status = () => document.querySelector('aside [role="status"]')?.textContent?.trim();

test("first read and retry keep diagnostics private and focus follows dismissal to GitHub", async () => {
  const first = Promise.withResolvers<SaveNoticeSnapshot>();
  read = () => first.promise;
  await mount();
  expect(document.body.textContent).toContain("Checking save notices…");
  await act(async () => first.reject("raw diagnostic"));
  expect(document.body.textContent).not.toContain("raw diagnostic");
  expect(status()).toBe("Could not load save notices.");
  const retry = Promise.withResolvers<SaveNoticeSnapshot>();
  read = () => retry.promise;
  button("Retry").focus();
  await act(async () => button("Retry").click());
  expect(button("Checking…").disabled).toBe(true);
  await act(async () => retry.resolve(snapshot));
  expect(list()?.textContent).toBe("Unknown attempt");
  expect(list()?.querySelector("li p")?.classList.contains("font-semibold")).toBe(true);
  expect(document.activeElement === button("Dismiss all")).toBe(true);
  await act(async () => button("Dismiss all").click());
  expect(list()).toBeNull();
  expect(document.activeElement === document.querySelector("footer a")).toBe(true);
});

test("dismiss captures offscreen IDs once and a newer snapshot wins during live capture", async () => {
  const attempts = Array.from({ length: 128 }, (_, i) => attempt(128 - i, {
    activity: "Ashen Vault", time_unix_ms: Date.UTC(2026, 3, 18), reason: "DiskFull",
  }));
  snapshot = { revision: 128, attempts };
  const held = Promise.withResolvers<SaveNoticeSnapshot>();
  dismiss = () => held.promise;
  await mount();
  await act(async () => feed.update("recording", { sessionId: "next", lastError: "Watch failed" }));
  expect(status()).toBe("No video saved (128)");
  expect(list()?.querySelectorAll("li")).toHaveLength(128);
  expect(list()?.querySelector("li")?.textContent).toContain("2026");
  expect(list()?.querySelector("li")?.textContent).toContain(" · ");
  expect(list()?.querySelector("li")?.textContent).toContain("Disk full.");
  const action = button("Dismiss all");
  action.focus();
  await act(async () => { action.click(); action.click(); });
  expect(batches).toEqual([attempts.map(({ id }) => id)]);
  expect(button("Dismissing…").disabled).toBe(true);
  expect(list()?.querySelectorAll("li")).toHaveLength(128);
  const stop = document.querySelector<HTMLButtonElement>("aside button[aria-pressed]")!;
  expect(stop.disabled).toBe(false);
  stop.focus();
  snapshot = { revision: 130, attempts: [attempt(130, { reason: "AccessDenied" })] };
  await act(async () => emit("save-warnings-changed", 130));
  expect(button("Dismiss all").disabled).toBe(false);
  await act(async () => held.resolve({ revision: 129, attempts: [] }));
  expect(list()?.textContent).toBe("Access denied.");
  expect(document.activeElement === stop).toBe(true);
  expect(document.querySelector('aside [role="alert"]')?.textContent).toBe("Watch failed");
});

test("failed dismissal reconciles before retry and a missed reply never replays dismissal", async () => {
  await mount();
  dismiss = async () => { throw new Error("lost reply"); };
  button("Dismiss all").focus();
  await act(async () => button("Dismiss all").click());
  expect(status()).toContain("Could not dismiss notices.");
  expect(list()?.textContent).toBe("Unknown attempt");
  expect(document.activeElement === button("Dismiss all")).toBe(true);
  snapshot = { revision: 2, attempts: [] };
  await act(async () => button("Dismiss all").click());
  expect(list()).toBeNull();
  expect(batches).toEqual([[1], [1]]);
});

test("refresh keeps known attempts on failure and ignores stale and duplicate deliveries", async () => {
  await mount();
  const held = Promise.withResolvers<SaveNoticeSnapshot>();
  read = () => held.promise;
  await act(async () => emit("save-warnings-changed", 2));
  read = () => { throw new Error("unavailable"); };
  await act(async () => emit("save-warnings-changed", null));
  expect(list()?.textContent).toBe("Unknown attempt");
  expect(button("Dismiss all")).toBeUndefined();
  read = () => ({ revision: 3, attempts: [attempt(3, { activity: "New" }), attempt(1)] });
  await act(async () => button("Retry").click());
  read = () => { throw new Error("duplicate"); };
  await act(async () => emit("save-warnings-changed", 3));
  await act(async () => held.resolve({ revision: 2, attempts: [] }));
  expect(list()?.textContent).toBe("NewUnknown attempt");
  expect(status()).toBe("No video saved (2)");
});

test("Home shows each native flag on its own disabled playback control and refreshes on reconnect", async () => {
  const saved = (name: string): RecordingInfo => ({
    filename: name, file_path: name, created_at: 1, size_bytes: 120, zone_name: name,
  });
  rows = [
    { ...saved("partial"), incomplete_video: true },
    { ...saved("events"), missing_combat_metadata: true },
    { ...saved("both"), incomplete_video: true, missing_combat_metadata: true },
    saved("clean"),
  ];
  await act(async () => feed.update("recording", { sessionId: "active" }));
  await mount(true);
  const recent = document.querySelector('[aria-label="Recent recordings"]')!;
  const playback = (name: string) => recent.querySelector(`[title="${name}"]`)!.closest("button")!;
  expect(playback("partial").textContent).toContain("Incomplete video");
  expect(playback("partial").textContent).not.toContain("Combat events");
  expect(playback("events").textContent).not.toContain("Incomplete video");
  expect(playback("events").textContent).toContain("Combat events may be missing");
  expect(playback("both").textContent).toEndWith("Incomplete videoCombat events may be missing");
  const description = document.getElementById(playback("both").getAttribute("aria-describedby")!);
  expect(description?.textContent).toBe("Incomplete videoCombat events may be missing");
  expect(playback("both").disabled).toBe(true);
  expect(playback("clean").textContent).not.toContain("Incomplete video");
  rows = [saved("both")];
  snapshot = { revision: 2, attempts: [] };
  await act(async () => { window.dispatchEvent(new window.Event("focus")); });
  expect(recent.querySelectorAll("li")).toHaveLength(1);
  expect(playback("both").textContent).not.toContain("Incomplete video");
  expect(playback("both").hasAttribute("aria-describedby")).toBe(false);
  expect(list()).toBeNull();
});

function observeScrollRegions() {
  const observers = new Set<() => void>();
  window.ResizeObserver = class extends window.ResizeObserver {
    constructor(private callback: () => void) {
      super(callback);
      observers.add(callback);
    }
    disconnect() {
      observers.delete(this.callback);
      super.disconnect();
    }
  };
  return () => act(async () => { for (const notify of observers) notify(); });
}

test("only overflowing regions join the Tab order, independently of live recording", async () => {
  const resize = observeScrollRegions();
  await act(async () => feed.update("recording", { sessionId: "active" }));
  await mount(true);
  const regions = ["Home", "Recent recordings", "Attempts without video"].map((name) =>
    document.querySelector<HTMLElement>(`[role="region"][aria-label="${name}"]`)!,
  );
  let height = 121;
  for (const region of regions) {
    Object.defineProperties(region, {
      clientHeight: { value: 120 }, scrollHeight: { get: () => height },
    });
  }
  await resize();
  expect(regions.map((region) => region.tabIndex)).toEqual([0, 0, 0]);
  height = 120;
  await resize();
  expect(regions.map((region) => region.tabIndex)).toEqual([-1, -1, -1]);
});

function deadlineClock(timeoutMs = RECORDING_EVENT_TIMEOUT_MS) {
  const schedule = window.setTimeout.bind(window);
  const clear = window.clearTimeout.bind(window);
  const deadlines = new Map<number, () => void>();
  let id = -1;
  window.setTimeout = ((callback: () => void, delay: number) => {
    if (delay !== timeoutMs) return schedule(callback, delay);
    deadlines.set(--id, callback);
    return id;
  }) as typeof window.setTimeout;
  window.clearTimeout = ((timer: number) => {
    if (!deadlines.delete(timer)) clear(timer);
  }) as typeof window.clearTimeout;
  return async () => {
    expect(deadlines.size).toBe(1);
    await act(async () => { for (const expire of deadlines.values()) expire(); });
  };
}

test("missing initial and retry replies release Retry; late snapshots cannot replace recovery", async () => {
  const expire = deadlineClock();
  const first = Promise.withResolvers<SaveNoticeSnapshot>();
  const retry = Promise.withResolvers<SaveNoticeSnapshot>();
  read = () => first.promise;
  await mount();
  await expire();
  read = () => retry.promise;
  button("Retry").focus();
  await act(async () => button("Retry").click());
  expect(button("Checking…").disabled).toBe(true);
  await expire();
  expect(button("Retry").disabled).toBe(false);
  expect(document.activeElement === button("Retry")).toBe(true);
  read = () => ({ revision: 3, attempts: [attempt(3, { activity: "Current" })] });
  await act(async () => emit("save-warnings-changed", 3));
  await act(async () => {
    retry.resolve({ revision: 2, attempts: [] });
    first.resolve(snapshot);
  });
  expect(list()?.textContent).toBe("Current");
  expect(batches).toEqual([]);
});

test("lost dismissal and reconciliation keep overflow and Retry until authoritative", async () => {
  const expire = deadlineClock();
  const held = Promise.withResolvers<SaveNoticeSnapshot>();
  const reconciliation = Promise.withResolvers<SaveNoticeSnapshot>();
  const retry = Promise.withResolvers<SaveNoticeSnapshot>();
  const activity = "NorthernWatchCitadel".repeat(4);
  snapshot = { revision: 3, attempts: [
    attempt(3, { activity, reason: "AlreadyExists" }), attempt(2), attempt(1),
  ] };
  await mount();
  const region = list();
  dismiss = () => held.promise;
  read = () => reconciliation.promise;
  button("Dismiss all").focus();
  await act(async () => button("Dismiss all").click());
  await expire();
  expect(button("Dismissing…").disabled).toBe(true);
  await expire();
  expect(status()).toContain("Could not load save notices.");
  expect(button("Dismiss all")).toBeUndefined();
  expect(document.activeElement === button("Retry")).toBe(true);
  read = () => retry.promise;
  await act(async () => button("Retry").click());
  expect(button("Checking…").disabled).toBe(true);
  expect(list() === region).toBe(true);
  expect(region?.textContent).toContain(`${activity}File already exists.`);
  expect(region?.nextElementSibling?.textContent).toBe("Could not load save notices.");
  await act(async () => retry.resolve(snapshot));
  expect(status()).toContain("Could not dismiss notices.");
  expect(button("Dismiss all").disabled).toBe(false);
  read = () => ({ revision: 5, attempts: [attempt(5, { activity: "Newest" })] });
  await act(async () => emit("save-warnings-changed", 5));
  await act(async () => {
    held.resolve({ revision: 4, attempts: [] });
    reconciliation.resolve(snapshot);
  });
  expect(list()?.textContent).toBe("Newest");
  expect(status()).toBe("No video saved");
  expect(batches).toEqual([[3, 2, 1]]);
});

test("missing dismissal reconciles once and hands focus to GitHub on confirmed zero", async () => {
  const expire = deadlineClock();
  await mount();
  dismiss = () => new Promise(() => {});
  snapshot = { revision: 2, attempts: [] };
  button("Dismiss all").focus();
  await act(async () => button("Dismiss all").click());
  await expire();
  expect(list()).toBeNull();
  expect(document.activeElement === document.querySelector("footer a")).toBe(true);
  expect(batches).toEqual([[1]]);
});

for (const gesture of ["Space", "pointer"]) {
  test(`${gesture} held on Retry cannot dismiss after a background recovery`, async () => {
    read = () => { throw new Error("offline"); };
    await mount();
    const retry = button("Retry");
    retry.focus();
    retry.dispatchEvent(gesture === "Space"
      ? new window.KeyboardEvent("keydown", { key: " ", bubbles: true })
      : new window.PointerEvent("pointerdown", { bubbles: true, isPrimary: true, button: 0 }));
    read = () => snapshot;
    await act(async () => { window.dispatchEvent(new window.Event("focus")); });
    const dismissAction = button("Dismiss all");
    expect(document.activeElement === dismissAction).toBe(true);
    expect(retry.isConnected).toBe(false);
    expect(retry === dismissAction).toBe(false);
    if (gesture === "Space") {
      const repeat = new window.KeyboardEvent("keydown", {
        key: " ", repeat: true, bubbles: true, cancelable: true,
      });
      dismissAction.dispatchEvent(repeat);
      expect(repeat.defaultPrevented).toBe(true);
      const release = new window.KeyboardEvent("keyup", { key: " ", bubbles: true, cancelable: true });
      dismissAction.dispatchEvent(release);
      expect(release.defaultPrevented).toBe(true);
    } else {
      dismissAction.dispatchEvent(new window.PointerEvent("pointerup", { bubbles: true }));
      dismissAction.dispatchEvent(new window.MouseEvent("click", { detail: 1, bubbles: true }));
    }
    retry.click();
    expect(batches).toEqual([]);
    await act(async () => dismissAction.click());
    expect(batches).toEqual([[1]]);
  });
}

// Model wrapped text and separators without relying on happy-dom for layout.
function attemptGeometry() {
  const viewportHeight = 120;
  let rowHeight = 60;
  const prototype = window.HTMLElement.prototype;
  const original = Object.getOwnPropertyDescriptors(prototype);
  restoreGeometry = () => {
    for (const name of ["clientHeight", "scrollHeight", "offsetHeight", "offsetTop"]) {
      if (original[name]) Object.defineProperty(prototype, name, original[name]);
      else Reflect.deleteProperty(prototype, name);
    }
  };
  Object.defineProperties(prototype, {
    clientHeight: { configurable: true, get() { return viewportHeight; } },
    scrollHeight: { configurable: true, get() { return this.querySelectorAll("li").length * rowHeight; } },
    offsetHeight: { configurable: true, get() { return rowHeight; } },
    offsetTop: { configurable: true, get() {
      const row = this.closest("li");
      if (!row) return 0;
      const index = Array.from(row.parentElement.children).indexOf(row);
      return index * rowHeight + (row !== this && index > 0 ? 6 : 0);
    } },
  });
  return (height: number) => { rowHeight = height; };
}

function scrollToAttempt(offset: number) {
  const region = list()!;
  region.scrollTop = offset;
  region.dispatchEvent(new window.Event("scroll"));
}

test("fullscreen preserves a partial attempt offset through prepends and falls back by order", async () => {
  const resize = attemptGeometry();
  snapshot = { revision: 10, attempts: [10, 8, 7, 3, 1].map((id) => attempt(id)) };
  await mount();
  scrollToAttempt(79); // 13 px into attempt 8 after its separator.
  snapshot = { revision: 11, attempts: [attempt(11), ...snapshot.attempts] };
  await act(async () => emit("save-warnings-changed", 11));
  expect(list()?.scrollTop).toBe(139);
  await mount(false, true);
  expect(list()).toBeNull();
  snapshot = { revision: 12, attempts: [attempt(12), ...snapshot.attempts] };
  await act(async () => emit("save-warnings-changed", 12));
  await mount();
  expect(list()?.scrollTop).toBe(199);
  await mount(false, true);
  snapshot = { revision: 13, attempts: snapshot.attempts.filter(({ id }) => id !== 8) };
  await act(async () => emit("save-warnings-changed", 13));
  resize(40);
  await mount();
  expect(list()?.scrollTop).toBe(120); // Nearest older attempt 7, clamped to the end.
  scrollToAttempt(0);
  snapshot = { revision: 14, attempts: [attempt(14), ...snapshot.attempts] };
  await act(async () => emit("save-warnings-changed", 14));
  expect(list()?.scrollTop).toBe(0);
  scrollToAttempt(54);
  await mount(false, true);
  const restored = snapshot.attempts;
  snapshot = { revision: 15, attempts: [] };
  await act(async () => emit("save-warnings-changed", 15));
  snapshot = { revision: 16, attempts: restored };
  await act(async () => emit("save-warnings-changed", 16));
  await mount();
  expect(list()?.scrollTop).toBe(0);
});

test("Home keeps management outside scrolling rows during initial load, reload and error", async () => {
  const initial = Promise.withResolvers<RecordingInfo[]>();
  rows = initial.promise;
  await mount(true);
  const recent = document.querySelector<HTMLElement>('[aria-label="Recent recordings"]')!;
  const library = recent.parentElement!;
  const buttons = (text: string) => Array.from(library.querySelectorAll("button"))
    .filter((button) => button.textContent === text);
  expect(recent.getAttribute("aria-busy")).toBe("true");
  expect(recent.textContent).toBe("");
  expect(buttons("Refresh").map(({ disabled }) => disabled)).toEqual([true]);
  await act(async () => initial.resolve([]));
  expect(recent.textContent).toContain("Start a recording");
  expect(buttons("Refresh").map(({ disabled }) => disabled)).toEqual([false]);
  const saved = (name: string) => ({
    filename: name, file_path: name, created_at: 1, size_bytes: 10, incomplete_video: true,
  });
  rows = [saved("first")];
  await act(async () => buttons("Refresh")[0].click());
  expect(recent.querySelectorAll("li")).toHaveLength(1);
  expect(recent.tabIndex).toBe(-1);
  expect(buttons("Refresh")).toHaveLength(2);
  expect(buttons("Refresh").every((button) => !recent.contains(button))).toBe(true);
  rows = [saved("first"), saved("second")];
  await act(async () => buttons("Refresh")[1].click());
  const selectAll = library.querySelector<HTMLInputElement>('[aria-label="Select all recordings"]')!;
  await act(async () => selectAll.click());
  expect(buttons("Compare")[0].disabled).toBe(false);
  expect(recent.contains(buttons("Compare")[0])).toBe(false);
  const reload = Promise.withResolvers<RecordingInfo[]>();
  rows = reload.promise;
  await act(async () => buttons("Refresh")[0].click());
  expect(buttons("Refresh").map(({ disabled }) => disabled)).toEqual([true, true]);
  expect(buttons("Compare")[0].disabled).toBe(false);
  await act(async () => reload.reject("unavailable"));
  expect(recent.querySelectorAll("li")).toHaveLength(2);
  expect(recent.previousElementSibling?.previousElementSibling?.textContent)
    .toBe("Could not load recordings from the output folder.");
  expect(buttons("Refresh").map(({ disabled }) => disabled)).toEqual([false, false]);
  rows = [saved("first")];
  await act(async () => buttons("Refresh")[1].click());
  expect(buttons("Compare")[0].disabled).toBe(true);
  expect(library.querySelector('[role="status"]')).toBeNull();
});

test("polling hands focused notice actions to their replacement or GitHub, never away from Search", async () => {
  const schedule = window.setInterval.bind(window);
  let poll!: () => void;
  window.setInterval = ((callback: () => void, delay: number) => {
    if (delay !== 5000) return schedule(callback, delay);
    poll = callback;
    return -1;
  }) as typeof window.setInterval;
  await mount(true);
  const dismissAction = button("Dismiss all");
  dismissAction.focus();
  dismissAction.dispatchEvent(new window.KeyboardEvent("keydown", { key: " ", bubbles: true }));
  read = () => { throw "unavailable"; };
  await act(async () => poll());
  const retry = button("Retry");
  expect(document.activeElement === retry).toBe(true);
  const release = new window.KeyboardEvent("keyup", { key: " ", bubbles: true, cancelable: true });
  retry.dispatchEvent(release);
  expect(release.defaultPrevented).toBe(true);
  read = () => snapshot;
  await act(async () => poll());
  expect(document.activeElement === button("Dismiss all")).toBe(true);
  const search = document.querySelector<HTMLInputElement>('input[type="search"]')!;
  search.focus();
  read = () => { throw "unavailable"; };
  await act(async () => poll());
  expect(document.activeElement === search).toBe(true);
  button("Retry").focus();
  read = () => ({ revision: 2, attempts: [] });
  await act(async () => poll());
  expect(document.activeElement === document.querySelector("footer a")).toBe(true);
  expect(batches).toEqual([]);
});

function libraryControls() {
  const recent = document.querySelector<HTMLElement>('[aria-label="Recent recordings"]')!;
  const panel = recent.parentElement!;
  const search = panel.querySelector<HTMLInputElement>('input[type="search"]')!;
  const refresh = () => Array.from(panel.querySelectorAll("button"))
    .filter((button) => button.textContent === "Refresh");
  const error = () => panel.querySelector('[role="status"]')?.textContent;
  return { recent, search, refresh, error };
}

const readFailure = "Could not load recordings from the output folder.";

test("failed first read preserves Search and only a successful empty retry shows guidance", async () => {
  const first = Promise.withResolvers<RecordingInfo[]>();
  rows = first.promise;
  await mount(true);
  const { recent, search, refresh, error } = libraryControls();
  search.focus();
  await act(async () => {
    const setter = Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, "value")!.set!;
    setter.call(search, "Hollow Gate");
    search.dispatchEvent(new window.Event("input", { bubbles: true }));
    search.dispatchEvent(new window.KeyboardEvent("keyup", { bubbles: true, key: "e" }));
  });
  search.setSelectionRange(2, 6);
  await act(async () => first.reject("not a directory"));
  expect(document.activeElement === search).toBe(true);
  expect([search.value, search.selectionStart, search.selectionEnd]).toEqual(["Hollow Gate", 2, 6]);
  expect(recent.textContent).toBe("");
  expect(recent.tabIndex).toBe(-1);
  expect(error()).toBe(readFailure);
  expect(refresh()).toHaveLength(1);
  const retry = Promise.withResolvers<RecordingInfo[]>();
  rows = retry.promise;
  const header = refresh()[0];
  header.focus();
  const reads = libraryReads;
  await act(async () => { header.click(); header.click(); });
  expect(libraryReads).toBe(reads + 1);
  expect(error()).toBeUndefined();
  expect(header.disabled).toBe(true);
  expect(search.disabled).toBe(false);
  expect(recent.getAttribute("aria-busy")).toBe("true");
  header.blur(); // WebView2 blurs a disabled native button; happy-dom does not.
  await act(async () => retry.resolve([]));
  expect(document.activeElement === header).toBe(true);
  expect(recent.textContent).toContain("Start a recording");
  expect(error()).toBeUndefined();
  expect(status()).toBe("No video saved");
  rows = [{ filename: "keep", file_path: "keep", created_at: 1, size_bytes: 10 }];
  await act(async () => header.click());
  expect(recent.textContent).toContain("No recordings match your search");
  const failedReload = Promise.withResolvers<RecordingInfo[]>();
  rows = failedReload.promise;
  await act(async () => header.click());
  await act(async () => failedReload.reject("offline"));
  expect(error()).toBe(readFailure);
  expect(recent.textContent).toBe("");
  expect(refresh()).toHaveLength(1);
});

test("expired first read allows retry and an obsolete reply cannot hide the recovered row", async () => {
  const expire = deadlineClock(LIBRARY_READ_TIMEOUT_MS);
  const first = Promise.withResolvers<RecordingInfo[]>();
  rows = first.promise;
  await act(async () => feed.update("recording", { sessionId: "active" }));
  await mount(true);
  const { recent, refresh, error } = libraryControls();
  await expire();
  expect(error()).toBe(readFailure);
  expect(recent.textContent).toBe("");
  expect(refresh()[0].disabled).toBe(false);
  rows = [{ filename: "clip", file_path: "clip", created_at: 1, size_bytes: 10, incomplete_video: true }];
  await act(async () => refresh()[0].click());
  await act(async () => first.resolve([]));
  expect(recent.textContent).toContain("Incomplete video");
  expect(refresh()).toHaveLength(2);
  expect(error()).toBeUndefined();
});

test("timed-out warning scan keeps rows and restores toolbar focus unless the user moved", async () => {
  const expire = deadlineClock(LIBRARY_READ_TIMEOUT_MS);
  const saved = { filename: "clip", file_path: "clip", created_at: 1, size_bytes: 10 };
  rows = [saved];
  await act(async () => feed.update("recording", { sessionId: "active" }));
  await mount(true);
  const { recent, refresh, error, search } = libraryControls();
  const toolbar = refresh()[1];
  toolbar.focus();
  const held = Promise.withResolvers<RecordingInfo[]>();
  rows = held.promise;
  snapshot = { revision: 2, attempts: [attempt(1)] };
  const reads = libraryReads;
  await act(async () => emit("save-warnings-changed", 2));
  expect(libraryReads).toBe(reads + 1);
  expect(refresh().every(({ disabled }) => disabled)).toBe(true);
  toolbar.blur();
  await expire();
  expect(document.activeElement === toolbar).toBe(true);
  expect(error()).toBe(readFailure);
  expect(recent.querySelectorAll("li")).toHaveLength(1);
  const retry = Promise.withResolvers<RecordingInfo[]>();
  rows = retry.promise;
  await act(async () => emit("save-warnings-changed", 2));
  expect(libraryReads).toBe(reads + 2);
  search.focus();
  await act(async () => retry.resolve([{ ...saved, incomplete_video: true }]));
  await act(async () => held.resolve([]));
  expect(document.activeElement === search).toBe(true);
  expect(recent.textContent).toContain("Incomplete video");
  await act(async () => emit("save-warnings-changed", 2));
  expect(libraryReads).toBe(reads + 2);
  toolbar.focus();
  const empty = Promise.withResolvers<RecordingInfo[]>();
  rows = empty.promise;
  await act(async () => toolbar.click());
  toolbar.blur();
  await act(async () => empty.resolve([]));
  expect(refresh()).toHaveLength(1);
  expect(document.activeElement === refresh()[0]).toBe(true);
  expect(sendKey(refresh()[0], "keydown", "Enter", true)).toBe(true);
  expect(sendKey(refresh()[0], "keydown", " ", true)).toBe(true);
});

function sendKey(target: Element, type: string, key: string, repeat = false) {
  const event = new window.KeyboardEvent(type, { key, repeat, bubbles: true, cancelable: true });
  target.dispatchEvent(event);
  return event.defaultPrevented;
}

for (const input of ["pointer", " ", "Enter"]) {
  test(`held ${input === " " ? "Space" : input} dismisses only the attempts listed at press`, async () => {
    snapshot = { revision: 3, attempts: [attempt(3), attempt(2), attempt(1)] };
    await mount();
    const action = button("Dismiss all");
    action.focus();
    const pointer = { bubbles: true, isPrimary: true, button: 0 };
    if (input === "pointer") action.dispatchEvent(new window.PointerEvent("pointerdown", pointer));
    else sendKey(action, "keydown", input);
    const fourth = attempt(4, { activity: "Newest" });
    snapshot = { revision: 4, attempts: [fourth, ...snapshot.attempts] };
    await act(async () => emit("save-warnings-changed", 4));
    expect(status()).toBe("No video saved (4)");
    dismiss = async () => ({ revision: 5, attempts: [fourth] });
    if (input === "pointer") {
      action.dispatchEvent(new window.PointerEvent("pointerup", pointer));
      await act(async () => { action.dispatchEvent(new window.MouseEvent("click", { detail: 1, bubbles: true })); });
    } else {
      expect(sendKey(action, "keydown", input, true)).toBe(true);
      if (input === " ") expect(sendKey(action, "keyup", input)).toBe(false);
      await act(async () => action.click());
    }
    expect(batches).toEqual([[3, 2, 1]]);
    expect(list()?.textContent).toBe("Newest");
    expect(document.activeElement === action).toBe(true);
  });
}

test("canceled pointer cannot dismiss and a fresh accessible activation uses current IDs", async () => {
  await mount();
  const action = button("Dismiss all");
  action.dispatchEvent(new window.PointerEvent("pointerdown", { bubbles: true, isPrimary: true, button: 0 }));
  action.dispatchEvent(new window.PointerEvent("pointercancel", { bubbles: true }));
  action.dispatchEvent(new window.MouseEvent("click", { detail: 1, bubbles: true }));
  expect(batches).toEqual([]);
  snapshot = { revision: 2, attempts: [attempt(2), attempt(1)] };
  await act(async () => emit("save-warnings-changed", 2));
  dismiss = async () => ({ revision: 3, attempts: [] });
  await act(async () => action.click());
  expect(batches).toEqual([[2, 1]]);
});

test("held Enter cannot open GitHub after dismissal transfers focus", async () => {
  await mount();
  const action = button("Dismiss all");
  action.focus();
  expect(sendKey(action, "keydown", "Enter")).toBe(false);
  await act(async () => action.click());
  const github = document.querySelector("footer a")!;
  expect(document.activeElement === github).toBe(true);
  expect(sendKey(github, "keydown", "Enter", true)).toBe(true);
  expect(sendKey(github, "keydown", "Enter", true)).toBe(true);
  sendKey(github, "keyup", "Enter");
  expect(sendKey(github, "keydown", "Enter")).toBe(false);
  expect(batches).toEqual([[1]]);
});

async function retainedLibrary(count: number) {
  await mount(true);
  const { recent, refresh } = libraryControls();
  const panel = recent.parentElement!;
  const control = (label: string) => Array.from(panel.querySelectorAll("button"))
    .find((button) => button.textContent === label)!;
  const errors = () => Array.from(panel.querySelectorAll('[role="status"]'), (node) => node.textContent);
  const saved = Array.from({ length: count }, (_, i) => ({
    filename: `clip${i}`, file_path: `clip${i}`, created_at: i, size_bytes: 10,
  }));
  rows = saved;
  await act(async () => refresh()[0].click());
  const failed = Promise.withResolvers<RecordingInfo[]>();
  rows = failed.promise;
  await act(async () => refresh()[1].click());
  await act(async () => failed.reject("offline"));
  expect(errors()).toEqual([readFailure]);
  await act(async () => panel.querySelector<HTMLInputElement>('[aria-label="Select all recordings"]')!.click());
  return { recent, refresh, control, errors, saved };
}

test("failed scan and complete then partial deletion report independently and keep survivors", async () => {
  const { recent, refresh, control, errors, saved } = await retainedLibrary(3);
  const remove = async () => {
    const trigger = control("Delete selected");
    trigger.focus();
    await act(async () => trigger.click());
    await act(async () => document.querySelector<HTMLButtonElement>('[role="dialog"] button:last-child')!.click());
    expect(document.activeElement === trigger).toBe(true);
  };
  await remove();
  expect(errors()).toEqual([readFailure, "Could not delete the selected recordings."]);
  expect(recent.querySelectorAll("li")).toHaveLength(3);
  deleteRecording = async (path) => { if (path !== "clip0") throw new Error("locked"); };
  await remove();
  const partial = "Deleted 1 recording, but 2 failed to delete.";
  expect(errors()).toEqual([readFailure, partial]);
  expect(recent.querySelectorAll("li")).toHaveLength(2);
  expect(recent.querySelector('[aria-label="Delete recording clip0"]')).toBeNull();
  expect(control("Compare").disabled).toBe(false);
  rows = saved.slice(1);
  await act(async () => emit("combat-log-imported", null));
  expect(errors()).toEqual([partial]);
  await act(async () => refresh()[1].click());
  expect(errors()).toEqual([]);
  expect(recent.querySelectorAll("li")).toHaveLength(2);
});

test("playback and compare failures coexist with read failure, including a failure during Refresh", async () => {
  const { recent, refresh, control, errors, saved } = await retainedLibrary(2);
  allowPlayback = async () => { throw new Error("offline"); };
  await act(async () => control("Compare").click());
  expect(errors()).toEqual([readFailure, "Could not load the selected recordings for compare."]);
  const playback = Promise.withResolvers<void>();
  allowPlayback = () => playback.promise;
  await act(async () => recent.querySelector<HTMLButtonElement>("button[aria-labelledby]")!.click());
  expect(errors()).toEqual([readFailure]);
  const retry = Promise.withResolvers<RecordingInfo[]>();
  rows = retry.promise;
  await act(async () => refresh()[1].click());
  await act(async () => playback.reject("locked"));
  const failed = "Could not load the selected recording.";
  expect(errors()).toEqual([failed]);
  await act(async () => retry.reject("offline"));
  expect(errors()).toEqual([readFailure, failed]);
  rows = saved;
  await act(async () => refresh()[0].click());
  expect(errors()).toEqual([]);
});

test("both Refresh controls suppress held keys after focus returns", async () => {
  const { refresh, saved } = await retainedLibrary(1);
  rows = saved;
  expect(refresh()[0].classList.contains("h-7")).toBe(true);
  expect(refresh()[1].classList.contains("h-6")).toBe(true);
  for (const action of refresh()) {
    expect(action.classList.contains("focus-visible:outline-none!")).toBe(true);
    expect(action.classList.contains("focus-visible:ring-2")).toBe(true);
    expect(action.classList.contains("focus-visible:ring-white/45")).toBe(true);
    for (const key of ["Enter", " "]) {
      action.focus();
      const before = libraryReads;
      expect(sendKey(action, "keydown", key)).toBe(false);
      if (key === " ") sendKey(action, "keyup", key);
      await act(async () => action.click());
      expect(document.activeElement === action).toBe(true);
      expect(sendKey(action, "keydown", key, true)).toBe(true);
      expect(libraryReads).toBe(before + 1);
    }
  }
});

for (const bulk of [false, true]) {
  test(`a reconnect scan cannot restore a ${bulk ? "partially bulk-deleted" : "deleted"} recording`, async () => {
    const { recent, refresh, control, errors, saved } = await retainedLibrary(3);
    const scan = Promise.withResolvers<RecordingInfo[]>();
    const before = libraryReads;
    rows = scan.promise;
    snapshot = { revision: 2, attempts: [] };
    await act(async () => { window.dispatchEvent(new window.Event("focus")); });
    expect(libraryReads).toBe(before + 1);
    expect(refresh().every((action) => action.disabled)).toBe(true);
    deleteRecording = async (path) => { if (path !== "clip0") throw new Error("locked"); };
    const remove = bulk ? control("Delete selected")
      : recent.querySelector<HTMLButtonElement>('[aria-label="Delete recording clip0"]')!;
    await act(async () => remove.click());
    await act(async () => document.querySelector<HTMLButtonElement>('[role="dialog"] button:last-child')!.click());
    expect(recent.querySelectorAll("li")).toHaveLength(2);
    const verified = saved.map((row) => ({ ...row, incomplete_video: true }));
    await act(async () => scan.resolve(verified));
    expect(recent.querySelectorAll("li")).toHaveLength(2);
    expect(recent.querySelector('[aria-label="Delete recording clip0"]')).toBeNull();
    expect(recent.querySelectorAll("button[aria-describedby]")).toHaveLength(2);
    expect(errors()).toEqual(bulk ? ["Deleted 1 recording, but 2 failed to delete."] : []);
    expect(refresh().every((action) => !action.disabled)).toBe(true);
    await act(async () => emit("save-warnings-changed", 2));
    expect(libraryReads).toBe(before + 1);
    rows = [{ ...saved[0], created_at: 4 }, ...verified.slice(1)];
    await act(async () => emit("save-warnings-changed", 3));
    expect(recent.querySelectorAll("li")).toHaveLength(3);
    expect(recent.querySelector('[aria-label="Delete recording clip0"]')).not.toBeNull();
    expect(recent.querySelectorAll("button[aria-describedby]")).toHaveLength(2);
  });
}

test("deletion during a timed-out scan allows same-revision recovery and rejects the late rows", async () => {
  const expire = deadlineClock(LIBRARY_READ_TIMEOUT_MS);
  const { recent, refresh, errors, saved } = await retainedLibrary(3);
  const held = Promise.withResolvers<RecordingInfo[]>();
  rows = held.promise;
  snapshot = { revision: 2, attempts: [] };
  await act(async () => emit("save-warnings-changed", 2));
  await act(async () => recent.querySelector<HTMLButtonElement>('[aria-label="Delete recording clip0"]')!.click());
  deleteRecording = async () => {};
  await act(async () => document.querySelector<HTMLButtonElement>('[role="dialog"] button:last-child')!.click());
  await expire();
  expect(errors()).toEqual([readFailure]);
  expect(refresh()[1].disabled).toBe(false);
  rows = saved.slice(1).map((row) => ({ ...row, missing_combat_metadata: true }));
  await act(async () => emit("save-warnings-changed", 2));
  await act(async () => held.resolve(saved));
  expect(errors()).toEqual([]);
  expect(recent.querySelectorAll("li")).toHaveLength(2);
  expect(recent.querySelectorAll("button[aria-describedby]")).toHaveLength(2);
});

test("row entry transforms do not leave a Tab stop when the settled list fits", async () => {
  const resize = observeScrollRegions();
  const { saved, refresh, recent } = await retainedLibrary(3);
  rows = [{ ...saved[0], incomplete_video: true, missing_combat_metadata: true }, ...saved.slice(1)];
  await act(async () => refresh()[0].click());
  let layoutHeight = 152;
  let translation = 4;
  Object.defineProperties(recent, {
    clientHeight: { value: 154 }, scrollHeight: { get: () => Math.max(154, layoutHeight + translation) },
  });
  Object.defineProperty(recent.querySelector("ul"), "offsetHeight", { get: () => layoutHeight });
  await resize();
  expect(recent.scrollHeight).toBe(156);
  translation = 0; // No ResizeObserver delivery when the transform finishes.
  expect(recent.scrollHeight).toBe(154);
  expect(recent.tabIndex).toBe(-1);
  layoutHeight = 168;
  await resize();
  expect(recent.tabIndex).toBe(0);
  layoutHeight = 154;
  await resize();
  expect(recent.tabIndex).toBe(-1);
});
