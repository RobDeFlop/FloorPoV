import { afterEach, beforeEach, expect, test } from "bun:test";
import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { Window } from "happy-dom";
import { PresenceContext } from "motion/react";
import { act, createElement, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { MarkerProvider } from "../../contexts/MarkerContext";
import { RecordingProvider, useRecording } from "../../contexts/RecordingContext";
import { SettingsProvider, useSettings } from "../../contexts/SettingsContext";
import { VideoProvider } from "../../contexts/VideoContext";
import type { RecordingCommandSettings } from "../../types/recording";
import { DEFAULT_SETTINGS, type RecordingSettings } from "../../types/settings";
import { Settings } from "./Settings";
import { GpuCaptureDiagnostics } from "./GpuCaptureDiagnostics";

let dom: Window;
let root: Root;
let restoreGlobals: () => void;
let startRecording: () => Promise<void>;
let stopRecording: () => Promise<void>;
let recordingWarning: string | null;
let lastError: string | null;
let requestLeave: () => void;

beforeEach(() => {
  dom = new Window();
  const globals = {
    window: dom,
    document: dom.document,
    HTMLElement: dom.HTMLElement,
    Node: dom.Node,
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
  ({ startRecording, stopRecording, recordingWarning, lastError } = useRecording());
  const [navigationRequest, setNavigationRequest] = useState<"main" | null>(null);
  requestLeave = () => setNavigationRequest("main");
  return createElement(Settings, {
    navigationRequest,
    openGroups: { recording: true, storage: false, wow: false, controls: true, app: true },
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

const windowTitles = [
  "Northwind raid team | Citadel of Embers | Mythic progression notes and assignments for Tuesday evening in the west wing",
  "Northwind | Strategy", "Raid healing cooldowns", "Raid log review", "Raid planner",
  "Team calendar", "Videos", "World of Warcraft",
];

async function mountSettings(
  stored: Partial<RecordingSettings>,
  pendingSave?: Promise<void>,
  diagnostic?: Promise<unknown>,
  recordingPending?: () => boolean,
  pendingStart?: Promise<unknown> | ((index: number) => Promise<unknown> | undefined),
  pendingStop?: Promise<string>,
) {
  const writes: RecordingSettings[] = [];
  const starts: RecordingCommandSettings[] = [];
  const sessionIds: string[] = [];
  const deletions: string[] = [];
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
      case "plugin:store|save": {
        const attempt = pendingSave;
        pendingSave = undefined;
        return attempt;
      }
      case "run_gpu_capture_test": return diagnostic;
      case "cancel_gpu_capture_test": return;
      case "gpu_capture_cleanup_pending": return false;
      case "stop_recording": return pendingStop ?? "clip.mp4";
      case "delete_recording": deletions.push((args as { filePath: string }).filePath); return;
      case "recording_session_pending": return recordingPending?.();
      case "release_gpu_capture_report": return;
      case "export_gpu_capture_report": return "failed";
      case "set_marker_hotkey":
      case "allow_recordings_folder": return;
      case "get_folder_size": return 0;
      case "list_capture_windows": return windowTitles.map((title, index) => ({
        hwnd: String(index + 1), title, process_name: null,
      }));
      case "get_available_video_encoders": return [
        { value: "auto", label: "Auto (recommended)" },
        { value: "h264_nvenc", label: "NVIDIA NVENC" },
      ];
      case "is_wow_process_running": return true;
      case "start_recording": {
        const pending = typeof pendingStart === "function" ? pendingStart(starts.length) : pendingStart;
        starts.push((args as { settings: RecordingCommandSettings }).settings);
        sessionIds.push((args as { sessionId: string }).sessionId);
        return pending ?? { output_path: "clip.mp4", elapsed_ms: 0, width: 640, height: 360 };
      }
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
  return { checkbox, save, cancel, writes, starts, sessionIds, deletions };
}

test("enhanced GPU recording defaults off and a monitor with software encoding can still save it", async () => {
  expect(DEFAULT_SETTINGS.enableDirectGpuCapture).toBe(false);
  const pendingSave = Promise.withResolvers<void>();
  const { checkbox, save, cancel, writes, starts } = await mountSettings({
    captureSource: "monitor", videoEncoderPreference: "libx264", enableAutoRecording: true,
  }, pendingSave.promise);
  expect(checkbox.checked).toBe(false);
  expect(save.disabled).toBe(true);
  const label = checkbox.closest("label")!;
  expect(label.querySelector(".text-sm")?.textContent).toBe("Enhanced GPU recording (experimental)");
  expect(label.querySelector(".text-xs")?.textContent).toBe(
    "Try direct window capture on NVIDIA or AMD. On supported NVIDIA systems (single GPU, H.264 NVENC, DXGI-reported driver version, SDR on all active outputs), sample windows at up to 4× the saved frame rate.",
  );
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

const fallback = "Enhanced recording is unavailable. Using the previous recorder.";

for (const frameRate of [30, 60] as const) {
  test(`manual and automatic window starts use saved enhancement and audio at ${frameRate} FPS`, async () => {
    const { starts, checkbox, writes } = await mountSettings({
      captureSource: "window", captureWindowHwnd: "1", captureWindowTitle: windowTitles[0],
      frameRate, enableDirectGpuCapture: true, enableAutoRecording: true,
      enableSystemAudio: frameRate === 60, audioCaptureMode: "wow",
    });
    await act(async () => checkbox.click());
    expect(starts).toHaveLength(0);
    expect(writes).toHaveLength(0);
    await act(async () => startRecording());
    await act(async () => emit("recording-warning", fallback));
    expect(recordingWarning).toBe(fallback);
    await act(async () => emit("recording-stopped"));
    expect(recordingWarning).toBeNull();
    await act(async () => emit("recording-warning", "Only part of the recording was saved."));
    await act(async () => emit("recording-warning", fallback));
    await act(async () => emit("recording-warning-cleared"));
    expect(recordingWarning).toBe("Only part of the recording was saved.");
    await act(async () => emit("combat-trigger", { triggerType: "start", mode: "raid" }));
    expect(recordingWarning).toBeNull();
    expect(starts).toHaveLength(2);
    for (const [index, command] of starts.entries()) {
      expect(command).toMatchObject({
        unattended: index === 1, capture_source: "window", capture_window_hwnd: "1",
        frame_rate: frameRate, enable_direct_gpu_capture: true, video_encoder_preference: "auto",
        enable_system_audio: frameRate === 60, audio_capture_mode: "wow",
      });
    }
  });
}

test("a confirmed status can precede the start reply and expires on accepted stop", async () => {
  const pending = Promise.withResolvers<unknown>();
  await mountSettings({ enableDirectGpuCapture: true }, undefined, undefined, undefined, pending.promise);
  let start!: Promise<void>;
  await act(async () => { start = startRecording(); });
  await act(async () => emit("recording-warning", fallback));
  expect(recordingWarning).toBeNull();
  await act(async () => {
    pending.resolve({ output_path: "clip.mp4", elapsed_ms: 0, width: 640, height: 360 });
    await start;
  });
  expect(recordingWarning).toBe(fallback);
  const minimized = "Recording black video while the window is minimized.";
  await act(async () => emit("recording-warning", minimized));
  expect(recordingWarning).toBe(minimized);
  await act(async () => emit("recording-warning", fallback));
  expect(recordingWarning).toBe(fallback);
  let stop!: Promise<void>;
  await act(async () => { stop = stopRecording(); });
  expect(recordingWarning).toBeNull();
  await act(async () => emit("recording-warning", fallback));
  expect(recordingWarning).toBeNull();
  await act(async () => {
    await emit("recording-finalized", "clip.mp4");
    await emit("recording-stopped");
    await stop;
  });
});

for (const cancel of [false, true]) {
  test(`a ${cancel ? "canceled" : "failed"} start does not leave a player status`, async () => {
    const pending = Promise.withResolvers<unknown>();
    await mountSettings({ enableDirectGpuCapture: true }, undefined, undefined, undefined, pending.promise);
    let start!: Promise<void>;
    await act(async () => { start = startRecording(); });
    await act(async () => emit("recording-warning", fallback));
    expect(recordingWarning).toBeNull();
    if (cancel) await act(async () => stopRecording());
    await act(async () => {
      pending.reject("Recording start failed.");
      if (cancel) await start;
      else await expect(start).rejects.toBe("Recording start failed.");
    });
    await act(async () => emit("recording-warning", fallback));
    expect(recordingWarning).toBeNull();
    expect(lastError).toBe(cancel ? null : "Recording start failed.");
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
    const { sessionIds, deletions } = await mountSettings({
      enableAutoRecording: true, minAutoRaidRecordingSeconds: 30,
    }, undefined, undefined, undefined, (index) => index === 1 ? next.promise : undefined);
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
    expect(recordingWarning).toBeNull();
    await act(async () => next.resolve({ output_path: "next.mp4", elapsed_ms: 0, width: 640, height: 360 }));
    expect(recordingWarning).toBe(fallback);
    await sessionEvent(second, "warning", "Current minimized status");
    await sessionEvent(first, "warning", "Old status");
    await sessionEvent(first, "clearWarning");
    await act(async () => emit("recording-warning-cleared"));
    expect(recordingWarning).toBe("Current minimized status");
    await sessionEvent(second, "clearWarning");
    expect(recordingWarning).toBeNull();
    await sessionEvent(second, "stopped");
    expect(recordingWarning).toBe(saveError);
    expect(lastError).toBeNull();
    await act(async () => startRecording());
    await sessionEvent(sessionIds[2], "stopped");
    expect(recordingWarning).toBeNull();
  });
}

test("a queued restart also retains a save warning delivered before the stop reply", async () => {
  const stop = Promise.withResolvers<string>();
  const { sessionIds } = await mountSettings({ enableAutoRecording: true },
    undefined, undefined, undefined, undefined, stop.promise);
  await act(async () => emit("combat-trigger", { triggerType: "start", mode: "raid" }));
  await act(async () => emit("combat-trigger", { triggerType: "start", mode: "pvp" }));
  await sessionEvent(sessionIds[0], "stopped");
  await sessionEvent(sessionIds[0], "saveWarning", "Save failed");
  expect(recordingWarning).toBe("Save failed");
  await act(async () => stop.resolve("clip.mp4"));
  expect(sessionIds).toHaveLength(2);
  expect(recordingWarning).toBeNull();
  await sessionEvent(sessionIds[1], "stopped");
  expect(recordingWarning).toBe("Save failed");
});

test("a canceled start's late stop reply and status cannot clear the next player status", async () => {
  const first = Promise.withResolvers<unknown>();
  const cancel = Promise.withResolvers<string>();
  const { sessionIds } = await mountSettings({}, undefined, undefined, undefined,
    (index) => index === 0 ? first.promise : undefined, cancel.promise);
  let starting!: Promise<void>;
  let stopping!: Promise<void>;
  await act(async () => { starting = startRecording(); });
  await act(async () => { stopping = stopRecording(); });
  await act(async () => { first.reject("Canceled"); await starting; });
  await act(async () => startRecording());
  await sessionEvent(sessionIds[1], "warning", fallback);
  await act(async () => { cancel.resolve(""); await stopping; });
  await sessionEvent(sessionIds[0], "warning", "Late status");
  await sessionEvent(sessionIds[0], "stopped");
  expect(recordingWarning).toBe(fallback);
});

test("only a matching finalization before stop can authorize short-pull deletion", async () => {
  const { sessionIds, deletions } = await mountSettings({
    enableAutoRecording: true, minAutoRaidRecordingSeconds: 30,
  });
  await act(async () => emit("combat-trigger", { triggerType: "start", mode: "raid" }));
  await act(async () => emit("combat-trigger", { triggerType: "start", mode: "pvp" }));
  await sessionEvent(sessionIds[0], "finalized", "clip.mp4");
  await act(async () => emit("recording-finalized", "clip.mp4"));
  await sessionEvent(sessionIds[0], "stopped");
  expect(deletions).toEqual(["clip.mp4"]);
  expect(sessionIds).toHaveLength(2);
});

const draft = {
  videoEncoderPreference: "auto", videoQuality: "high", frameRate: 30,
  expanded: true, saving: false, recordingBusy: false, modalOpen: false,
} as const;
const verified = {
  status: "report", reportId: "opaque", reason: "passed", path: "direct",
  encoder: "h264_nvenc", frameRate: 30,
};

function action(label: string) {
  const button = Array.from(document.querySelectorAll("button")).find((item) => item.textContent === label);
  if (!button) throw new Error(`Missing ${label}`);
  return button;
}

async function showDiagnostics(props: Partial<Parameters<typeof GpuCaptureDiagnostics>[0]> = {}) {
  await act(async () => root.render(createElement(GpuCaptureDiagnostics, { ...draft, ...props })));
}

test("GPU test snapshots only draft video values, guards repeats and keeps the result across collapse", async () => {
  const first = Promise.withResolvers<typeof verified>();
  const calls: unknown[] = [];
  mockIPC((command, args) => {
    if (command === "gpu_capture_cleanup_pending") return false;
    if (command === "release_gpu_capture_report") return;
    if (command !== "run_gpu_capture_test") throw new Error(command);
    calls.push(args);
    return calls.length === 1 ? first.promise : { status: "canceled" };
  });
  await showDiagnostics();
  const test = action("Test GPU capture");
  test.focus();
  await act(async () => { test.click(); test.click(); });
  expect(calls).toEqual([{
    runId: expect.any(String), videoEncoderPreference: "auto", videoQuality: "high", frameRate: 30,
  }]);
  expect(document.activeElement === action("Cancel test")).toBe(true);
  expect(document.getElementById("gpu-test-help")?.classList.contains("text-neutral-200")).toBe(true);
  await showDiagnostics({ frameRate: 60, modalOpen: true });
  expect(action("Cancel test").disabled).toBe(true);
  await showDiagnostics({ frameRate: 60 });
  await act(async () => first.resolve(verified));
  expect(document.activeElement === action("Test again")).toBe(true);
  expect(document.body.textContent).toContain("Direct capture passed");
  expect(document.body.textContent).toContain("Encoder used: NVIDIA NVENC · 30 FPS");
  await showDiagnostics({ expanded: false });
  await showDiagnostics({ saving: true });
  expect(action("Test again").disabled).toBe(true);
  expect(action("Export report").disabled).toBe(true);
  await showDiagnostics({ frameRate: 60, videoEncoderPreference: "h264_amf", videoQuality: "low" });
  await act(async () => action("Test again").click());
  expect(calls[1]).toMatchObject({ videoEncoderPreference: "h264_amf", frameRate: 60, videoQuality: "low" });
  expect(document.body.textContent).toContain("Test canceled.");
  expect(document.body.textContent).not.toContain("Export report");
});

test("cancel runs once, waits for terminal cleanup and a finalized report wins even if cancel fails", async () => {
  const first = Promise.withResolvers<unknown>();
  const second = Promise.withResolvers<unknown>();
  let runs = 0;
  const cancels: unknown[] = [];
  mockIPC((command, args) => {
    if (command === "run_gpu_capture_test") return ++runs === 1 ? first.promise : second.promise;
    if (command === "cancel_gpu_capture_test") {
      cancels.push(args);
      if (runs === 2) throw new Error("private");
    }
  });
  await showDiagnostics();
  await act(async () => action("Test GPU capture").click());
  const cancel = action("Cancel test");
  cancel.focus();
  await act(async () => { cancel.click(); cancel.click(); });
  expect(action("Canceling…").disabled).toBe(true);
  expect(document.activeElement?.textContent).toEqual("Closing the test window…");
  expect(cancels).toHaveLength(1);
  await act(async () => first.resolve({ status: "canceled" }));
  expect(document.activeElement === action("Test GPU capture")).toBe(true);
  await act(async () => action("Test GPU capture").click());
  await showDiagnostics({ expanded: false });
  expect(cancels).toHaveLength(2);
  await act(async () => second.resolve({ ...verified, encoder: "h264_amf", path: "standard" }));
  await showDiagnostics();
  expect(document.body.textContent).toContain("Standard capture passed instead");
  expect(document.body.textContent).toContain("Encoder used: AMD AMF");
  expect(document.body.textContent).not.toContain("private");
});

test("unmount cancels only the active nonce and releases a late report without updating the new visit", async () => {
  const result = Promise.withResolvers<unknown>();
  const calls: [string, unknown][] = [];
  mockIPC((command, args) => {
    if (command === "gpu_capture_cleanup_pending") return false;
    calls.push([command, args]);
    if (command === "run_gpu_capture_test") return result.promise;
  });
  await showDiagnostics();
  await act(async () => action("Test GPU capture").click());
  await act(async () => root.render(null));
  expect(calls[1]).toEqual(["cancel_gpu_capture_test", { runId: (calls[0][1] as { runId: string }).runId }]);
  await showDiagnostics();
  await act(async () => result.resolve(verified));
  expect(calls[2]).toEqual(["release_gpu_capture_report", { reportId: "opaque" }]);
  expect(document.body.textContent).not.toContain("Export report");
});

test("test rejection, fallback validation, dismissed picker and failed writes stay independent", async () => {
  const picker = Promise.withResolvers<string>();
  let attempts = 0;
  let exports = 0;
  mockIPC((command, args) => {
    if (command === "run_gpu_capture_test") {
      if (++attempts === 1) throw new Error("private");
      return { ...verified, encoder: "libx264", path: "standard", reason: "playback" };
    }
    if (command === "export_gpu_capture_report") {
      expect(args).toEqual({ reportId: "opaque" });
      if (++exports === 1) return picker.promise;
      if (exports === 2) throw new Error("private");
      return "saved";
    }
  });
  await showDiagnostics({ recordingBusy: true });
  expect(action("Test GPU capture").disabled).toBe(true);
  expect(document.body.textContent).toContain("Wait for recording to finish.");
  await showDiagnostics();
  await act(async () => action("Test GPU capture").click());
  expect(document.body.textContent).toContain("Could not start the test. Try again.");
  expectErrorTokens(document.getElementById("gpu-test-help")!);
  await act(async () => action("Retry test").click());
  expect(document.body.textContent).toContain("Encoder used: Software (libx264)");
  const save = action("Export report");
  save.focus();
  await act(async () => { save.click(); save.click(); });
  expect(exports).toBe(1);
  expect(action("Exporting…").disabled).toBe(true);
  expect(action("Test again").disabled).toBe(true);
  await act(async () => picker.resolve("canceled"));
  expect(document.activeElement === action("Export report")).toBe(true);
  expect(document.body.textContent).toContain("Export canceled.");
  await act(async () => save.click());
  expect(document.body.textContent).toContain("Could not save the report. Try another location.");
  expectErrorTokens(document.getElementById("gpu-report-notice")!);
  expectErrorTokens(document.getElementById("gpu-test-help")!.parentElement!.firstElementChild!);
  await act(async () => save.click());
  expect(document.body.textContent).toContain("Report saved.");
  expect(document.getElementById("gpu-report-notice")?.classList.contains("text-emerald-300")).toBe(true);
  expect(document.body.textContent).toContain("Standard capture failed");
  expect(document.body.textContent).not.toContain("private");
});

test("GPU verdicts require path and encoder evidence and never guess from Auto", async () => {
  const cases = [
    ["passed", "unknown", "h264_nvenc", "Could not verify capture"],
    ["passed", "direct", "unknown", "Could not verify capture"],
    ["passed", "direct", "h264_qsv", "Could not verify capture"],
    ["passed", "direct", "h264_amf", "Direct capture passed"],
    ["unavailable", "none", "none", "Direct capture unavailable"],
    ["encoder", "none", "none", "The selected encoder could not start."],
    ["timeout", "direct", "h264_amf", "The test timed out."],
    ["timeout", "unknown", "unknown", "Encoder used: Unknown"],
    ["unknown", "unknown", "unknown", "Encoder used: Unknown"],
    ["color", "direct", "h264_nvenc", "Direct capture failed"],
    ["motion", "standard", "libx264", "Standard capture failed"],
    ["capture", "none", "none", "Capture failed"],
    ["syncAfterRestore", "direct", "h264_amf", "Audio did not match the video after restore."],
  ];
  let index = 0;
  mockIPC((command) => {
    if (command !== "run_gpu_capture_test") return;
    const [reason, path, encoder] = cases[index++];
    return { ...verified, reason, path, encoder, frameRate: null };
  });
  await showDiagnostics();
  for (const [reason, , , detail] of cases) {
    await act(async () => action(index === 0 ? "Test GPU capture" : "Test again").click());
    expect(document.body.textContent).toContain(detail);
    if (["color", "motion", "capture"].includes(reason)) {
      expect(document.getElementById("gpu-test-help")?.textContent).toBe(
        "The test recording did not pass all checks. Try again.",
      );
    }
    expect(document.body.textContent).not.toContain(" FPS");
    expect(document.body.textContent).not.toContain("Encoder used: Auto");
  }
});

test("saving locks the test without changing its identity and export failure keeps the draft retryable", async () => {
  const pendingSave = Promise.withResolvers<void>();
  const diagnostic = Promise.withResolvers<unknown>();
  const { checkbox, save, writes } = await mountSettings({}, pendingSave.promise, diagnostic.promise);
  expect(checkbox.checked).toBe(false);
  expect(checkbox.closest("label")?.textContent).toContain("Try direct window capture on NVIDIA or AMD.");
  const test = action("Test GPU capture");
  expect(test.closest("label")).toBeNull();
  expect(test.closest("fieldset") === checkbox.closest("fieldset")).toBe(true);
  await act(async () => test.click());
  expect(save.disabled).toBe(true);
  expect(writes).toHaveLength(0);
  await act(async () => checkbox.click());
  await act(async () => save.click());
  expect(action("Cancel test").disabled).toBe(true);
  await act(async () => pendingSave.reject(new Error("write rejected")));
  expect(action("Cancel test").disabled).toBe(false);
  await act(async () => diagnostic.resolve({ ...verified, path: "standard", reason: "playback" }));
  await act(async () => action("Export report").click());
  expect(document.body.textContent).toContain("Could not save settings. Try again.");
  expect(document.body.textContent).toContain("Could not save the report. Try another location.");
  expect(checkbox.checked).toBe(true);
  await act(async () => save.click());
  expect(writes).toHaveLength(2);
  expect(document.body.textContent).not.toContain("Could not save settings. Try again.");
  expect(document.body.textContent).toContain("Standard capture failed");
  expect(document.body.textContent).toContain("Could not save the report. Try another location.");
});

async function settingsPresence(isPresent: boolean) {
  await act(async () => root.render(createElement(PresenceContext.Provider, {
    value: { id: "settings-view", isPresent, register: () => () => {} },
  }, createElement(GpuCaptureDiagnostics, draft))));
}

function expectEmptyGuard() {
  const test = action("Test GPU capture");
  expect(test.disabled).toBe(true);
  expect(document.getElementById("gpu-test-help")?.textContent).toBe(
    "Opens a test window with generated video and audio. Nothing is uploaded.",
  );
  expect(document.body.textContent).not.toContain("Export report");
  expect(document.body.textContent).not.toContain("Encoder used");
  expect(document.activeElement === document.body).toBe(true);
  return test;
}

test("cancel acknowledgment and clear deletion status do not release an outstanding test across visits", async () => {
  const terminal = Promise.withResolvers<{ status: "canceled" }>();
  let busy = false;
  let runs = 0;
  let cancels = 0;
  mockIPC((command) => {
    if (command === "gpu_capture_cleanup_pending") return false;
    if (command === "cancel_gpu_capture_test") {
      cancels++;
      return;
    }
    if (command === "run_gpu_capture_test") {
      runs++;
      if (busy) throw new Error("Native test gate occupied");
      busy = true;
      return terminal.promise.finally(() => { busy = false; });
    }
  });
  await settingsPresence(true);
  await act(async () => action("Test GPU capture").click());
  action("Cancel test").focus();
  await act(async () => action("Cancel test").click());
  expect(document.activeElement === document.getElementById("gpu-test-help")).toBe(true);
  await settingsPresence(false);
  await settingsPresence(true);
  await act(async () => expectEmptyGuard().click());
  await act(async () => root.render(null));
  await settingsPresence(true);
  await act(async () => expectEmptyGuard().click());
  expect(cancels).toBe(1);
  expect(runs).toBe(1);
  await act(async () => terminal.resolve({ status: "canceled" }));
  expect(action("Test GPU capture").disabled).toBe(false);
  expect(document.activeElement === document.body).toBe(true);
  expect(document.body.textContent).not.toContain("Test canceled");
  await act(async () => action("Test GPU capture").click());
  expect(runs).toBe(2);
});

test("an authorized write guards rapid return and remount without retaining report, feedback or focus", async () => {
  const oldExport = Promise.withResolvers<string>();
  const newExport = Promise.withResolvers<string>();
  const released: string[] = [];
  let runs = 0;
  let exports = 0;
  let writing = false;
  mockIPC((command, args) => {
    if (command === "gpu_capture_cleanup_pending") return false;
    if (command === "run_gpu_capture_test") {
      runs++;
      if (writing) throw new Error("Native export gate occupied");
      return { ...verified, reportId: `report-${runs}` };
    }
    if (command === "release_gpu_capture_report") released.push((args as { reportId: string }).reportId);
    if (command === "export_gpu_capture_report") {
      exports++;
      if (writing) throw new Error("Native export gate occupied");
      writing = true;
      return (exports === 1 ? oldExport : newExport).promise.finally(() => { writing = false; });
    }
  });
  await settingsPresence(true);
  await act(async () => action("Test GPU capture").click());
  action("Export report").focus();
  await act(async () => action("Export report").click());
  await settingsPresence(false);
  expect(released).toEqual(["report-1"]);
  await settingsPresence(true);
  await act(async () => expectEmptyGuard().click());
  await act(async () => root.render(null));
  await settingsPresence(true);
  await act(async () => expectEmptyGuard().click());
  expect(runs).toBe(1);
  expect(exports).toBe(1);
  await act(async () => oldExport.resolve("saved"));
  expect(action("Test GPU capture").disabled).toBe(false);
  expect(document.activeElement === document.body).toBe(true);
  expect(document.body.textContent).not.toContain("Report saved.");
  await act(async () => action("Test GPU capture").click());
  await act(async () => action("Export report").click());
  expect(action("Exporting…").disabled).toBe(true);
  expect(document.body.textContent).not.toContain("Report saved.");
  await act(async () => newExport.resolve("saved"));
  await settingsPresence(false);
  await settingsPresence(true);
  expect(released).toEqual(["report-1", "report-2"]);
  expect(document.body.textContent).not.toContain("Report saved.");
});

test("fast exit cancels the old nonce, ignores late reads and releases late reports", async () => {
  const oldRun = Promise.withResolvers<unknown>();
  const oldRead = Promise.withResolvers<boolean>();
  const released: string[] = [];
  const canceled: string[] = [];
  let runId = "";
  let pending = false;
  let reads = 0;
  mockIPC((command, args) => {
    if (command === "gpu_capture_cleanup_pending") return ++reads === 2 ? oldRead.promise : pending;
    if (command === "run_gpu_capture_test") {
      runId = (args as { runId: string }).runId;
      return oldRun.promise;
    }
    if (command === "cancel_gpu_capture_test") canceled.push((args as { runId: string }).runId);
    if (command === "release_gpu_capture_report") released.push((args as { reportId: string }).reportId);
  });
  await settingsPresence(true);
  await act(async () => action("Test GPU capture").click());
  await settingsPresence(false);
  expect(canceled).toEqual([runId]);
  pending = true;
  await settingsPresence(true);
  await act(async () => oldRead.resolve(false));
  expect(action("Cleaning up…").disabled).toBe(true);
  expect(document.activeElement === document.body).toBe(true);
  pending = false;
  await act(async () => oldRun.resolve(verified));
  expect(released).toEqual(["opaque"]);
  await act(async () => Bun.sleep(550));
  expect(action("Test GPU capture").disabled).toBe(false);
  expect(document.body.textContent).not.toContain("Export report");
  expect(document.activeElement === document.body).toBe(true);
});

test("denied deletion keeps cancellation pending through failed reads and restores only owned focus", async () => {
  const outcome = Promise.withResolvers<unknown>();
  let pending = false;
  let failedRead = false;
  let runs = 0;
  mockIPC((command) => {
    if (command === "gpu_capture_cleanup_pending") {
      if (failedRead) throw new Error("unavailable");
      return pending;
    }
    if (command === "run_gpu_capture_test") {
      runs++;
      return outcome.promise;
    }
    if (command === "cancel_gpu_capture_test") pending = true;
  });
  await showDiagnostics();
  await act(async () => action("Test GPU capture").click());
  action("Cancel test").focus();
  await act(async () => action("Cancel test").click());
  const cleaning = action("Cleaning up…");
  expect(cleaning.disabled).toBe(true);
  expectErrorTokens(document.getElementById("gpu-test-help")!);
  expect(document.activeElement === document.getElementById("gpu-test-help")).toBe(true);
  expect(document.querySelector('[role="alert"]')?.textContent).toBe(
    "Could not remove test files. FloorPoV will try again.",
  );
  failedRead = true;
  await act(async () => cleaning.click());
  await act(async () => Bun.sleep(550));
  expect(runs).toBe(1);
  expect(action("Cleaning up…").disabled).toBe(true);
  expect(document.body.textContent).not.toContain("Test canceled.");
  pending = failedRead = false;
  await act(async () => Bun.sleep(550));
  expect(action("Canceling…").disabled).toBe(true);
  await act(async () => outcome.resolve({ status: "canceled" }));
  expect(document.activeElement === action("Test GPU capture")).toBe(true);
  expect(document.body.textContent).toContain("Test canceled.");
});

test("a missed stop keeps diagnostics busy until the native session is actually idle", async () => {
  const schedule = window.setTimeout.bind(window);
  let checkAgain: (() => void) | undefined;
  window.setTimeout = ((callback: () => void, delay: number) => {
    if (delay === 1000) {
      checkAgain = callback;
      return -1;
    }
    return schedule(callback, delay === 15000 ? 1 : delay);
  }) as typeof window.setTimeout;
  let reads = 0;
  await mountSettings({}, undefined, undefined, () => ++reads === 1);
  await act(async () => startRecording());
  expect(reads).toBe(0);
  await act(async () => stopRecording());
  expect(reads).toBe(1);
  expect(action("Test GPU capture").disabled).toBe(true);
  await act(async () => checkAgain?.());
  expect(reads).toBe(2);
  expect(action("Test GPU capture").disabled).toBe(false);
});

function expectErrorTokens(element: Element) {
  expect(element.classList.contains("text-rose-300")).toBe(true);
  expect(element.classList.contains("[.theme-light_&]:text-rose-200")).toBe(true);
}

function observeReflow() {
  const observers = new Map<() => void, Set<Element>>();
  Object.defineProperty(window, "ResizeObserver", { configurable: true, value: class {
    constructor(private callback: () => void) { observers.set(callback, new Set()); }
    observe(element: Element) { observers.get(this.callback)!.add(element); }
    disconnect() { observers.delete(this.callback); }
  } });
  return async (element: Element) => act(async () => {
    for (const [callback, targets] of observers) {
      if (targets.has(element)) callback();
    }
  });
}

function placeControl(control: HTMLElement, top: number, height: number, wide = false) {
  const width = wide ? 1200 : 800;
  const clientHeight = wide ? 800 : 500;
  dom.happyDOM.setViewport({ width, height: clientHeight });
  const scrollport = control.closest<HTMLElement>(".overflow-y-auto")!;
  const layout = { top, scrollportHeight: clientHeight - 222, scrollport };
  scrollport.scrollTop = 200;
  scrollport.getBoundingClientRect = () => new dom.DOMRect(248, 138, width - 260, layout.scrollportHeight);
  control.getBoundingClientRect = () => new dom.DOMRect(
    290, layout.top + 200 - scrollport.scrollTop, width - 352, height,
  );
  return layout;
}

for (const enableSystemAudio of [false, true]) {
  test(`result reflow preserves the focused Audio checkbox and outline, audio ${enableSystemAudio}`, async () => {
    const reflow = observeReflow();
    const diagnostic = Promise.withResolvers<unknown>();
    const { save } = await mountSettings({ enableSystemAudio }, undefined, diagnostic.promise);
    await act(async () => action("Test GPU capture").click());
    const checkbox = document.querySelector<HTMLInputElement>("#settings-enable-system-audio")!;
    const layout = placeControl(checkbox, 390, 16);
    const { scrollport } = layout;
    checkbox.focus();
    await reflow(scrollport.firstElementChild!);
    expect(scrollport.scrollTop).toBe(200);
    await act(async () => diagnostic.resolve(enableSystemAudio ? verified : { ...verified, path: "standard" }));
    layout.top += enableSystemAudio ? 88 : 104;
    await reflow(scrollport.firstElementChild!);
    expect(checkbox.getBoundingClientRect().bottom).toBe(412);
    expect(document.activeElement === checkbox).toBe(true);
    expect(checkbox.checked).toBe(enableSystemAudio);
    expect(save.disabled).toBe(true);
    await act(async () => startRecording());
    const lock = document.querySelector("h2")?.closest('[role="status"]');
    expect(lock?.getAttribute("tabindex")).toBe("-1");
    expect(lock?.textContent).toContain("Settings locked while recording");
    expect(document.activeElement === lock).toBe(true);
  });
}

test("shrinking the result reveals a focused downstream field without moving other focus", async () => {
  const reflow = observeReflow();
  await mountSettings({}, undefined, Promise.resolve(verified));
  await act(async () => action("Test GPU capture").click());
  const field = document.getElementById("settings-enable-recording-diagnostics")!;
  const layout = placeControl(field, 154, 16);
  const { scrollport } = layout;
  field.focus();
  layout.top -= 88;
  await reflow(scrollport.firstElementChild!);
  expect(field.getBoundingClientRect().top).toBe(142);
  expect(document.activeElement === field).toBe(true);
  const before = scrollport.scrollTop;
  action("Test again").focus();
  layout.top -= 104;
  action("Test again").getBoundingClientRect = () => new dom.DOMRect(290, 200, 148, 40);
  await reflow(scrollport.firstElementChild!);
  expect(scrollport.scrollTop).toBe(before);
  expect(document.activeElement === action("Test again")).toBe(true);
});

test("recording lock does not take focus from outside Settings", async () => {
  await mountSettings({});
  const outside = document.createElement("button");
  document.body.appendChild(outside);
  outside.focus();
  await act(async () => startRecording());
  expect(document.activeElement === outside).toBe(true);
});

async function openMinimumWindowWithPointer() {
  const reflow = observeReflow();
  await mountSettings({
    captureSource: "window", captureWindowHwnd: "1", captureWindowTitle: windowTitles[0],
  });
  const trigger = document.getElementById("settings-capture-window") as HTMLButtonElement;
  const { scrollport } = placeControl(trigger, 138, 38);
  const list = () => document.getElementById("settings-capture-window-listbox")!;
  // happy-dom does not distinguish pointer focus from keyboard focus.
  const matches = trigger.matches.bind(trigger);
  let keyboard = false;
  trigger.matches = (selector) => selector === ":focus-visible" ? keyboard : matches(selector);
  trigger.focus();
  await act(async () => trigger.click());
  await reflow(scrollport.firstElementChild!);
  expect(trigger.getBoundingClientRect().top).toBe(138);
  expect(list().style.top).toBe("180px");
  expect(Array.from(list().children, (option) => option.textContent)).toEqual(windowTitles);
  const key = async (value: string) => act(async () => {
    keyboard = true;
    trigger.dispatchEvent(new dom.KeyboardEvent("keydown", { key: value, bubbles: true }));
  });
  return { trigger, list, key, scrollport };
}

for (const [firstKey, index] of [["End", 7], ["ArrowDown", 1], ["Home", 0], ["Escape", null]] as const) {
  test(`minimum Window reveals keyboard focus on ${firstKey} after pointer opening`, async () => {
    const { trigger, list, key, scrollport } = await openMinimumWindowWithPointer();
    await key(firstKey);
    if (index !== null) {
      expect(trigger.getBoundingClientRect().top).toBe(142);
      expect(list().style.top).toBe("184px");
      expect(document.activeElement === trigger).toBe(true);
      expect(trigger.getAttribute("aria-activedescendant")).toBe(`${trigger.id}-option-${index}`);
      expect(list().querySelector('[aria-selected="true"]')?.textContent).toBe(windowTitles[0]);
      await key("Escape");
    }
    expect(list()).toBeNull();
    expect(trigger.getAttribute("aria-expanded")).toBe("false");
    expect(trigger.getAttribute("aria-activedescendant")).toBeNull();
    expect(trigger.getBoundingClientRect().top).toBe(142);
    expect(document.activeElement === trigger).toBe(true);
    expect(trigger.textContent).toBe(windowTitles[0]);
    scrollport.scrollTop = 200;
    await key("Enter");
    expect(trigger.getBoundingClientRect().top).toBe(142);
    expect(list().style.top).toBe("184px");
    expect(trigger.getAttribute("aria-activedescendant")).toBe(`${trigger.id}-option-0`);
  });
}

test("a Window trigger crossing the header before Enter closes without committing", async () => {
  const { trigger, list, key, scrollport } = await openMinimumWindowWithPointer();
  await key("End");
  scrollport.scrollTop = 201;
  await key("Enter");
  expect(list()).toBeNull();
  expect(trigger.textContent).toBe(windowTitles[0]);
  expect(trigger.getBoundingClientRect().top).toBe(142);
  expect(document.activeElement === trigger).toBe(true);
});

const downstreamSelectors = [
  ["Audio source", "settings-audio-capture-mode", "WoW only"],
  ["Manual marker hotkey", "settings-marker-hotkey", "F9"],
  ["Video encoder", "settings-video-encoder-preference", "Auto (recommended)"],
] as const;

async function openSelector(id: string, wide = false) {
  const reflow = observeReflow();
  const diagnostic = Promise.withResolvers<unknown>();
  const { save, checkbox } = await mountSettings({ enableSystemAudio: true }, undefined, diagnostic.promise);
  const trigger = document.getElementById(id) as HTMLButtonElement;
  const list = () => document.getElementById(`${id}-listbox`);
  const layout = placeControl(trigger, wide ? 447 : 345, 38, wide);
  const key = async (value: string) => act(async () => {
    trigger.dispatchEvent(new dom.KeyboardEvent("keydown", { key: value, bubbles: true }));
  });
  await act(async () => action("Test GPU capture").click());
  trigger.focus();
  await act(async () => trigger.click());
  await key("ArrowDown");
  expect(list()?.style.top).toBe(wide ? "489px" : "387px");
  expect(trigger.getAttribute("aria-activedescendant")).toBe(`${id}-option-1`);
  return { trigger, list, layout, key, save, checkbox, diagnostic, reflow };
}

for (const [label, id, selection] of downstreamSelectors) {
  for (const wide of [false, true]) {
    test(`${label} follows diagnostic reflow and closes on lock at ${wide ? 1200 : 800}px`, async () => {
      const { trigger, list, layout, key, save, diagnostic, reflow } = await openSelector(id, wide);
      const { scrollport } = layout;
      await act(async () => diagnostic.resolve(verified));
      layout.top += 88;
      await reflow(scrollport.firstElementChild!);
      expect(document.activeElement === trigger).toBe(true);
      expect(scrollport.scrollTop).toBe(wide ? 200 : 259);
      if (wide) {
        expect(list()?.style.top).toBe("577px");
        expect(trigger.getAttribute("aria-activedescendant")).toBe(`${id}-option-1`);
        await key("Escape");
      }
      expect(list()).toBeNull();
      expect(trigger.getAttribute("aria-expanded")).toBe("false");
      expect(trigger.getAttribute("aria-activedescendant")).toBeNull();
      await key("Enter");
      expect(trigger.getAttribute("aria-activedescendant")).toBe(`${id}-option-0`);
      const option = list()!.querySelectorAll<HTMLElement>('[role="option"]')[1];
      await act(async () => startRecording());
      expect(trigger.disabled).toBe(true);
      expect(list()).toBeNull();
      expect(document.activeElement === trigger).toBe(false);
      await act(async () => option.click());
      await key("Enter");
      await act(async () => emit("recording-stopped"));
      expect(save.disabled).toBe(true);
      expect(trigger.textContent).toBe(selection);
    });
  }

  test(`${label} dismisses on either edge, not on list scrolling, and reopens unchanged`, async () => {
    const { trigger, list, layout, key, save, diagnostic, reflow } = await openSelector(id);
    const { scrollport } = layout;
    await act(async () => { list()!.dispatchEvent(new dom.Event("scroll")); });
    expect(trigger.getAttribute("aria-activedescendant")).toBe(`${id}-option-1`);
    scrollport.scrollTop -= 34; // Bottom pixel hidden by footer.
    await act(async () => { scrollport.dispatchEvent(new dom.Event("scroll")); });
    expect(list()).toBeNull();
    expect(trigger.getAttribute("aria-expanded")).toBe("false");
    expect(trigger.getAttribute("aria-activedescendant")).toBeNull();
    expect(trigger.getBoundingClientRect().bottom).toBe(412);
    expect(document.activeElement === trigger).toBe(true);
    await key("Enter");
    expect(trigger.getAttribute("aria-activedescendant")).toBe(`${id}-option-0`);
    await key("ArrowDown");
    layout.top = 108; // One pixel above the header edge after the previous correction.
    await act(async () => { window.dispatchEvent(new dom.Event("resize")); });
    expect(list()).toBeNull();
    expect(trigger.getAttribute("aria-activedescendant")).toBeNull();
    expect(trigger.getBoundingClientRect().top).toBe(142);
    await key("Enter");
    expect(trigger.getAttribute("aria-activedescendant")).toBe(`${id}-option-0`);
    await key("Escape");
    layout.top -= 88;
    await reflow(scrollport.firstElementChild!);
    expect(trigger.getBoundingClientRect().top).toBe(142);
    expect(document.activeElement === trigger).toBe(true);
    expect(trigger.textContent).toBe(selection);
    expect(save.disabled).toBe(true);
    await act(async () => diagnostic.resolve({ status: "canceled" }));
  });
}

test("a leave dialog closes an open menu and keeps focus through a diagnostic result", async () => {
  const { trigger, list, layout, checkbox, diagnostic, reflow } = await openSelector("settings-marker-hotkey");
  await act(async () => checkbox.click());
  await act(async () => requestLeave());
  const dialog = document.querySelector('[role="dialog"]')!;
  expect(list()).toBeNull();
  expect(trigger.disabled).toBe(true);
  expect(dialog.contains(document.activeElement)).toBe(true);
  await act(async () => diagnostic.resolve(verified));
  layout.top += 88;
  await reflow(layout.scrollport.firstElementChild!);
  expect(layout.scrollport.scrollTop).toBe(200);
  expect(dialog.contains(document.activeElement)).toBe(true);
});

test("cleanup does not steal focus or discard a finalized report on recovery", async () => {
  const result = Promise.withResolvers<unknown>();
  let pending = false;
  mockIPC((command) => {
    if (command === "gpu_capture_cleanup_pending") return pending;
    if (command === "run_gpu_capture_test") return result.promise;
    if (command === "cancel_gpu_capture_test") pending = true;
  });
  await showDiagnostics();
  await act(async () => action("Test GPU capture").click());
  action("Cancel test").focus();
  await act(async () => action("Cancel test").click());
  expect(action("Cleaning up…").disabled).toBe(true);
  const other = document.createElement("button");
  document.body.appendChild(other);
  other.focus();
  await act(async () => result.resolve(verified));
  expect(document.body.textContent).not.toContain("Export report");
  pending = false;
  await act(async () => Bun.sleep(550));
  expect(action("Export report").disabled).toBe(false);
  expect(document.activeElement === other).toBe(true);
});
