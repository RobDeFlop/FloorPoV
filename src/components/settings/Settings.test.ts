import { afterEach, beforeEach, expect, test } from "bun:test";
import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { Window } from "happy-dom";
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { MarkerProvider } from "../../contexts/MarkerContext";
import { RecordingProvider, useRecording } from "../../contexts/RecordingContext";
import { SettingsProvider, useSettings } from "../../contexts/SettingsContext";
import { VideoProvider } from "../../contexts/VideoContext";
import type { RecordingCommandSettings } from "../../types/recording";
import { DEFAULT_SETTINGS, type RecordingSettings } from "../../types/settings";
import { Settings } from "./Settings";

let dom: Window;
let root: Root;
let restoreGlobals: () => void;
let startRecording: () => Promise<void>;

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

function RecordingSettingsPanel() {
  startRecording = useRecording().startRecording;
  return createElement(Settings, {
    navigationRequest: null,
    openGroups: { recording: true, storage: false, wow: false, controls: false, app: false },
    onDirtyChange: () => {},
    onGroupToggle: () => {},
    onNavigationHandled: () => {},
    onNavigateWithoutGuard: () => {},
  });
}

function LoadedRecordingPanel() {
  if (useSettings().isLoading) return null;
  return createElement(RecordingProvider, null, createElement(RecordingSettingsPanel));
}

async function mountSettings(stored: Partial<RecordingSettings>, pendingSave?: Promise<void>) {
  const writes: RecordingSettings[] = [];
  const starts: RecordingCommandSettings[] = [];
  mockIPC((command, args) => {
    switch (command) {
      case "get_default_output_folder": return "recordings";
      case "plugin:store|load": return 1;
      case "plugin:store|get": return (args as { key: string }).key === "recording-settings"
        ? [{ outputFolder: "recordings", ...stored }, true]
        : [true, true];
      case "plugin:store|set":
        writes.push((args as { value: RecordingSettings }).value);
        return;
      case "plugin:store|save": return pendingSave;
      case "set_marker_hotkey":
      case "allow_recordings_folder": return;
      case "get_folder_size": return 0;
      case "get_available_video_encoders": return [];
      case "is_wow_process_running": return true;
      case "start_recording":
        starts.push((args as { settings: RecordingCommandSettings }).settings);
        return { output_path: "clip.mp4", elapsed_ms: 0, width: 640, height: 360 };
      default: throw new Error(`Unexpected command: ${command}`);
    }
  }, { shouldMockEvents: true });
  await act(async () => root.render(createElement(VideoProvider, null,
    createElement(SettingsProvider, null,
      createElement(MarkerProvider, null, createElement(LoadedRecordingPanel)),
    ),
  )));
  const checkbox = document.querySelector<HTMLInputElement>("#settings-enable-direct-gpu-capture")!;
  const buttons = Array.from(document.querySelectorAll("button"));
  const save = buttons.find((button) => button.textContent === "Save changes")!;
  const cancel = buttons.find((button) => button.textContent === "Cancel")!;
  return { checkbox, save, cancel, writes, starts };
}

test("direct GPU capture defaults off and a monitor with software encoding can still save it", async () => {
  expect(DEFAULT_SETTINGS.enableDirectGpuCapture).toBe(false);
  const pendingSave = Promise.withResolvers<void>();
  const { checkbox, save, cancel, writes, starts } = await mountSettings({
    captureSource: "monitor", videoEncoderPreference: "libx264", enableAutoRecording: true,
  }, pendingSave.promise);
  expect(checkbox.checked).toBe(false);
  expect(save.disabled).toBe(true);
  const label = checkbox.closest("label")!;
  expect(label.classList.contains("border-amber-300/60")).toBe(true);
  expect(label.classList.contains("border-white/20")).toBe(false);
  const audioLabel = document.querySelector("label[for='settings-enable-system-audio']")!;
  expect(audioLabel.classList.contains("border-white/20")).toBe(true);
  await act(async () => label.click());
  expect(checkbox.checked).toBe(true);
  expect(save.disabled).toBe(false);
  await act(async () => cancel.click());
  expect(checkbox.checked).toBe(false);
  expect(writes).toHaveLength(0);

  await act(async () => checkbox.click());
  await act(async () => save.click());
  expect(writes).toHaveLength(1);
  expect(writes[0].enableDirectGpuCapture).toBe(true);
  expect(checkbox.closest("fieldset")!.disabled).toBe(true);
  await act(async () => pendingSave.resolve());
  expect(checkbox.closest("fieldset")!.disabled).toBe(false);
  expect(save.disabled).toBe(true);
  expect(starts).toHaveLength(0);
  await act(async () => emit("combat-trigger", { triggerType: "start", mode: "raid" }));
  expect(starts[0]).toMatchObject({ enable_direct_gpu_capture: true, unattended: true, frame_rate: 30 });
  expect(checkbox.closest("fieldset")!.disabled).toBe(true);
});

test("manual recording uses the saved GPU preference, not the current draft", async () => {
  const { checkbox, save, starts } = await mountSettings({ enableDirectGpuCapture: true, frameRate: 60 });
  expect(checkbox.checked).toBe(true);
  await act(async () => checkbox.click());
  await act(async () => startRecording());
  expect(starts[0]).toMatchObject({ enable_direct_gpu_capture: true, unattended: false, frame_rate: 60 });
  await act(async () => emit("recording-stopped"));
  await act(async () => save.click());
  await act(async () => startRecording());
  expect(starts[1]).toMatchObject({ enable_direct_gpu_capture: false, unattended: false, frame_rate: 60 });
});
