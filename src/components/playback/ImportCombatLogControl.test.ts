import { afterEach, beforeEach, expect, test } from "bun:test";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { Window } from "happy-dom";
import { act, createElement, Fragment } from "react";
import { createRoot, type Root } from "react-dom/client";
import { MarkerProvider, useMarker } from "../../contexts/MarkerContext";
import { RecordingProvider, useRecording } from "../../contexts/RecordingContext";
import { SettingsProvider } from "../../contexts/SettingsContext";
import { VideoProvider, useVideo } from "../../contexts/VideoContext";
import type { ImportCombatLogResult, RecordingMetadata } from "../../types/events";
import { DEFAULT_SETTINGS } from "../../types/settings";
import { ImportCombatLogControl } from "./ImportCombatLogControl";

const importResult: ImportCombatLogResult = {
  recordingPath: "a.mp4",
  mode: "overwrite",
  importedEventCount: 1,
  totalEventCount: 1,
};

let dom: Window;
let root: Root;
let restoreGlobals: () => void;
let selectRecording: (filePath: string) => Promise<void>;

function Playback() {
  const { loadVideo, updateDuration } = useVideo();
  const { loadPlaybackMetadata, playbackMetadataEpoch } = useRecording();
  const { events } = useMarker();
  selectRecording = (filePath) => {
    loadVideo(`asset://${filePath}`, filePath);
    updateDuration(10);
    return loadPlaybackMetadata(filePath);
  };
  return createElement(Fragment, null,
    createElement(ImportCombatLogControl),
    createElement("output", null, `${playbackMetadataEpoch}:${events.map((event) => event.note)}`),
  );
}

beforeEach(() => {
  dom = new Window();
  const globals = {
    window: dom,
    document: dom.document,
    HTMLElement: dom.HTMLElement,
    IS_REACT_ACT_ENVIRONMENT: true,
  };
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

function metadata(recordingFile: string, marker: string): RecordingMetadata {
  return {
    recordingFile,
    schemaVersion: 1,
    notes: [{ id: marker, timestampSeconds: 1, text: marker }],
  };
}

async function startImport(
  readMetadata: (filePath: string) => RecordingMetadata | null | Promise<RecordingMetadata>,
  importFile: () => Promise<ImportCombatLogResult>,
) {
  mockIPC((command, args) => {
    switch (command) {
      case "get_recording_metadata": return readMetadata((args as { filePath: string }).filePath);
      case "plugin:dialog|open": return "combat.log";
      case "import_combat_log_onto_recording": {
        expect(args).toMatchObject({ recordingPath: "a.mp4" });
        return importFile();
      }
      case "get_default_output_folder": return "recordings";
      case "plugin:store|load": return 1;
      case "plugin:store|get": return (args as { key: string }).key === "recording-settings"
        ? [{ ...DEFAULT_SETTINGS, outputFolder: "recordings", markerHotkey: "none" }, true]
        : [true, true];
      case "allow_recordings_folder": return undefined;
      default: throw new Error(`Unexpected command: ${command}`);
    }
  }, { shouldMockEvents: true });
  await act(async () => root.render(createElement(VideoProvider, null,
    createElement(SettingsProvider, null,
      createElement(MarkerProvider, null,
        createElement(RecordingProvider, null, createElement(Playback)),
      ),
    ),
  )));
  await act(async () => selectRecording("a.mp4"));
  const importButton = document.querySelector<HTMLButtonElement>("button[aria-label='Import combat log']");
  expect(importButton).not.toBeNull();
  await act(async () => importButton!.click());
}

test("a slow import never reloads recording A's metadata over the selected recording B", async () => {
  const completion = Promise.withResolvers<ImportCombatLogResult>();
  let imported = false;
  await startImport((filePath) => {
    if (filePath === "b.mp4") return metadata(filePath, "B marker");
    return imported ? metadata(filePath, "Imported A marker") : null;
  }, () => completion.promise);

  await act(async () => selectRecording("b.mp4"));
  expect(document.querySelector("output")?.textContent).toBe("0:B marker");
  await act(async () => {
    imported = true;
    completion.resolve(importResult);
  });
  expect(document.querySelector("output")?.textContent).toBe("0:B marker");
  expect(document.querySelector("[role=status]")).toBeNull();
});

test("metadata already loading after the import cannot affect playback once the selection changes", async () => {
  const completion = Promise.withResolvers<ImportCombatLogResult>();
  const refreshedMetadata = Promise.withResolvers<RecordingMetadata>();
  let imported = false;
  await startImport((filePath) => {
    if (filePath === "b.mp4") return metadata(filePath, "B marker");
    return imported ? refreshedMetadata.promise : null;
  }, () => completion.promise);

  await act(async () => {
    imported = true;
    completion.resolve(importResult);
  });
  await act(async () => selectRecording("b.mp4"));
  await act(async () => refreshedMetadata.resolve(metadata("a.mp4", "Imported A marker")));
  expect(document.querySelector("output")?.textContent).toBe("0:B marker");
});

test("an import refreshes markers and details if its recording is still selected", async () => {
  const completion = Promise.withResolvers<ImportCombatLogResult>();
  let imported = false;
  await startImport((filePath) => imported ? metadata(filePath, "Imported A marker") : null,
    () => completion.promise);

  await act(async () => {
    imported = true;
    completion.resolve(importResult);
  });
  expect(document.querySelector("output")?.textContent).toBe("1:Imported A marker");
  expect(document.querySelector("[role=status]")?.textContent).toContain("Imported 1 combat events");
});
