import { afterEach, beforeEach, expect, test } from "bun:test";
import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { Window } from "happy-dom";
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { SettingsProvider, useSettings } from "../contexts/SettingsContext";
import type { RecordingInfo } from "../types/recording";
import { DEFAULT_SETTINGS } from "../types/settings";
import { useRecordingsList, type UseRecordingsListResult } from "./useRecordingsList";

let dom: Window;
let root: Root;
let restoreGlobals: () => void;
let list: UseRecordingsListResult;
let setFolder: (folder: string) => Promise<unknown>;

function Library() {
  list = useRecordingsList();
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

async function mountLibrary(load: (folderPath: string) => Promise<RecordingInfo[]>) {
  mockIPC((command, args) => {
    switch (command) {
      case "get_recordings_list": return load((args as { folderPath: string }).folderPath);
      case "get_recording_settings": return {
        revision: 0, settings: { ...DEFAULT_SETTINGS, outputFolder: "original", markerHotkey: "none" },
      };
      case "commit_recording_settings": return 1;
      case "allow_recordings_folder": return undefined;
      default: throw new Error(`Unexpected command: ${command}`);
    }
  }, { shouldMockEvents: true });
  await act(async () => root.render(createElement(SettingsProvider, null, createElement(Library))));
}

function recording(file_path: string): RecordingInfo {
  return { file_path, filename: file_path, created_at: 1, size_bytes: 10 };
}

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
