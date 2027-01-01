import { afterEach, beforeEach, expect, test } from "bun:test";
import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { Window } from "happy-dom";
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { SettingsProvider, useSettings } from "../contexts/SettingsContext";
import type { RecordingInfo } from "../types/recording";
import { DEFAULT_SETTINGS, RECORDING_EVENT_TIMEOUT_MS } from "../types/settings";
import { LIBRARY_READ_TIMEOUT_MS, useRecordingsList, type UseRecordingsListResult } from "./useRecordingsList";

let dom: Window;
let root: Root;
let restoreGlobals: () => void;
let list: UseRecordingsListResult;
let setFolder: (folder: string) => Promise<unknown>;

function Library({ home, revision }: { home: boolean; revision?: number }) {
  list = useRecordingsList(home ? { revision } : undefined);
  const { updateSettings } = useSettings();
  setFolder = (outputFolder) => updateSettings({ ...DEFAULT_SETTINGS, outputFolder, markerHotkey: "none" });
  return null;
}

beforeEach(() => {
  dom = new Window();
  const globals = { window: dom, document: dom.document, IS_REACT_ACT_ENVIRONMENT: true };
  const descriptors = Object.getOwnPropertyDescriptors(globalThis);
  for (const [name, value] of Object.entries(globals)) {
    Object.defineProperty(globalThis, name, { value, configurable: true, writable: true });
  }
  restoreGlobals = () => {
    for (const name of Object.keys(globals)) {
      const descriptor = descriptors[name];
      if (descriptor) Object.defineProperty(globalThis, name, descriptor);
      else Reflect.deleteProperty(globalThis, name);
    }
  };
  root = createRoot(document.body);
});

afterEach(async () => {
  try {
    await act(async () => root.unmount());
    clearMocks();
    await dom.happyDOM.close();
  } finally {
    restoreGlobals();
  }
});

async function renderLibrary(home: boolean, revision?: number) {
  await act(async () => root.render(createElement(SettingsProvider, null,
    createElement(Library, { home, revision }),
  )));
}

async function mountLibrary(
  load: (folderPath: string) => Promise<RecordingInfo[]>,
  eventIPC?: (command: string, args: { event: string; eventId: number }) => unknown,
  home = true,
) {
  mockIPC((command, args) => {
    switch (command) {
      case "get_recordings_list": return load((args as { folderPath: string }).folderPath);
      case "get_recording_settings": return {
        revision: 0, settings: { ...DEFAULT_SETTINGS, outputFolder: "original", markerHotkey: "none" },
      };
      case "commit_recording_settings": return 1;
      case "allow_recordings_folder": return undefined;
      case "plugin:event|listen":
      case "plugin:event|unlisten":
        return eventIPC?.(command, args as { event: string; eventId: number });
      default: throw new Error(`Unexpected command: ${command}`);
    }
  }, { shouldMockEvents: !eventIPC });
  await renderLibrary(home);
}

function recording(file_path: string): RecordingInfo {
  return { file_path, filename: file_path, created_at: 1, size_bytes: 10 };
}

test("Home watches warnings before the first snapshot and reconciles missed revisions", async () => {
  let scans = 0;
  await mountLibrary(async () => [recording(`${++scans}.mp4`)]);
  expect(scans).toBe(1);
  await act(async () => emit("save-warnings-changed", 5));
  expect(scans).toBe(2);
  await renderLibrary(true, 5);
  expect(scans).toBe(2);
  await renderLibrary(true, 6);
  expect(scans).toBe(3);
});

test("game mode ignores warnings but refreshes on stop, import and manual reads", async () => {
  let scans = 0;
  await mountLibrary(async () => [recording(`${++scans}.mp4`)], undefined, false);
  expect(scans).toBe(1);
  await act(async () => emit("save-warnings-changed", 5));
  expect(scans).toBe(1);
  await act(async () => emit("recording-stopped"));
  expect(scans).toBe(2);
  await act(async () => emit("combat-log-imported"));
  expect(scans).toBe(3);
  await act(async () => list.loadRecordings());
  expect(scans).toBe(4);
});

test("a recording-stopped refresh wins over the older list response", async () => {
  const old = Promise.withResolvers<RecordingInfo[]>();
  const newRecording = recording("new.mp4");
  let first = true;
  await mountLibrary(async () => {
    if (!first) return [newRecording];
    first = false;
    return old.promise;
  });

  await act(async () => emit("recording-stopped"));
  expect(list.recordings).toEqual([newRecording]);
  await act(async () => old.resolve([recording("old.mp4")]));
  expect(list.recordings).toEqual([newRecording]);
  expect(list.isLoading).toBe(false);
});

test("a stale failure cannot set an error or end a newer import-triggered load", async () => {
  const old = Promise.withResolvers<RecordingInfo[]>();
  const current = Promise.withResolvers<RecordingInfo[]>();
  const requests = [old, current];
  await mountLibrary(() => requests.shift()!.promise);

  await act(async () => emit("combat-log-imported"));
  await act(async () => old.reject(new Error("old scan failed")));
  expect(list.isLoading).toBe(true);
  expect(list.error).toBeNull();
  await act(async () => current.resolve([recording("imported.mp4")]));
  expect(list.isLoading).toBe(false);
  expect(list.recordings).toEqual([recording("imported.mp4")]);
});

test("a previous folder's response cannot replace the selected folder's recordings", async () => {
  const old = Promise.withResolvers<RecordingInfo[]>();
  const newRecording = recording("replacement.mp4");
  await mountLibrary(async (folderPath) => folderPath === "original" ? old.promise : [newRecording]);

  await act(async () => { await setFolder("replacement"); });
  expect(list.recordings).toEqual([newRecording]);
  await act(async () => old.resolve([recording("original.mp4")]));
  expect(list.recordings).toEqual([newRecording]);
});

test("a verified warning refresh replaces the pre-hash library response", async () => {
  const old = Promise.withResolvers<RecordingInfo[]>();
  const saved = recording("partial.mp4");
  let first = true;
  await mountLibrary(async () => {
    if (!first) return [{ ...saved, incomplete_video: true, missing_combat_metadata: true }];
    first = false;
    return old.promise;
  });
  await act(async () => emit("save-warnings-changed", 5));
  await act(async () => old.resolve([saved]));
  expect(list.recordings).toEqual([{ ...saved, incomplete_video: true, missing_combat_metadata: true }]);
});

test("a folder change clears known rows before the next scan, including on failure", async () => {
  const pending = Promise.withResolvers<RecordingInfo[]>();
  await mountLibrary(async (path) => path === "original" ? [recording("old.mp4")] : pending.promise);
  expect(list.recordings).toHaveLength(1);
  await act(async () => { await setFolder("other"); });
  expect(list.isLoading).toBe(true);
  expect(list.recordings).toEqual([]);
  await act(async () => pending.reject("unavailable"));
  expect(list.recordings).toEqual([]);
  expect(list.error).toBe("Could not load recordings from the output folder.");
});

test("stalled listener setup expires independently, retries once and cleans up late registration", async () => {
  const schedule = window.setTimeout.bind(window);
  const clear = window.clearTimeout.bind(window);
  const waits = new Map<number, { delay: number; expire: () => void }>();
  let id = -1;
  window.setTimeout = ((expire: () => void, delay: number) => {
    if (![RECORDING_EVENT_TIMEOUT_MS, LIBRARY_READ_TIMEOUT_MS].includes(delay)) {
      return schedule(expire, delay);
    }
    waits.set(--id, { delay, expire });
    return id;
  }) as typeof window.setTimeout;
  window.clearTimeout = ((timer: number) => {
    if (!waits.delete(timer)) clear(timer);
  }) as typeof window.clearTimeout;
  const stalled = Promise.withResolvers<number>();
  const slowScan = Promise.withResolvers<RecordingInfo[]>();
  const subscribed: string[] = [];
  const stopped: number[] = [];
  let scans = 0;
  await mountLibrary(async () => ++scans === 1 ? slowScan.promise : [recording("retry.mp4")],
    (command, { event, eventId }) => {
      if (command === "plugin:event|unlisten") {
        stopped.push(eventId);
        return;
      }
      subscribed.push(event);
      if (event === "save-warnings-changed" && subscribed.length === 3) return stalled.promise;
      return subscribed.length;
    });
  expect(waits.size).toBe(1);
  const [setup] = waits.values();
  expect(setup.delay).toBe(RECORDING_EVENT_TIMEOUT_MS);
  await act(async () => setup.expire());
  expect(scans).toBe(1);
  expect(list.error).toBeNull();
  expect(list.isLoading).toBe(true);
  const [scan] = waits.values();
  expect(scan.delay).toBe(LIBRARY_READ_TIMEOUT_MS);
  expect(scan.delay).toBeGreaterThan(RECORDING_EVENT_TIMEOUT_MS);
  await act(async () => slowScan.resolve([recording("verified.mp4")]));
  expect(list.recordings).toEqual([recording("verified.mp4")]);
  expect(waits.size).toBe(0);
  await act(async () => { await list.loadRecordings(); });
  expect(scans).toBe(2);
  expect(subscribed).toEqual([
    "recording-stopped", "combat-log-imported", "save-warnings-changed", "save-warnings-changed",
  ]);
  expect(list.recordings).toEqual([recording("retry.mp4")]);
  await act(async () => root.render(null));
  expect(stopped.sort()).toEqual([1, 2, 4]);
  await act(async () => stalled.resolve(3));
  expect(stopped.sort()).toEqual([1, 2, 3, 4]);
  expect(scans).toBe(2);
});
