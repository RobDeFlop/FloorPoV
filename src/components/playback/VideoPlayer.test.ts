import { afterEach, beforeEach, expect, test } from "bun:test";
import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { Window } from "happy-dom";
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { MarkerProvider } from "../../contexts/MarkerContext";
import { RecordingProvider, useRecording } from "../../contexts/RecordingContext";
import { SettingsProvider } from "../../contexts/SettingsContext";
import { VideoProvider, useVideo } from "../../contexts/VideoContext";
import { VideoPlayer } from "./VideoPlayer";

let dom: Window;
let root: Root;
let restoreGlobals: () => void;
let video: ReturnType<typeof useVideo>;
let recording: ReturnType<typeof useRecording>;
let screenshot: PromiseWithResolvers<string>;
let sessionId: string;
const fallback = "Enhanced recording is unavailable. Using the previous recorder.";
const minimized = "Recording black video while the window is minimized.";
const error = "Could not save the screenshot.";

function Player() {
  video = useVideo();
  recording = useRecording();
  return createElement(VideoPlayer);
}

beforeEach(async () => {
  dom = new Window();
  const globals = {
    window: dom, document: dom.document, HTMLElement: dom.HTMLElement, Node: dom.Node,
    IS_REACT_ACT_ENVIRONMENT: true, isTauri: true,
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
  screenshot = Promise.withResolvers<string>();
  mockIPC((command, args) => {
    switch (command) {
      case "get_default_output_folder": return "recordings";
      case "plugin:store|load": return 1;
      case "plugin:store|get": return (args as { key: string }).key === "recording-settings"
        ? [{ outputFolder: "recordings" }, true] : [true, true];
      case "set_marker_hotkey":
      case "allow_recordings_folder": return;
      case "get_playback_tray_generation": throw new Error("Unavailable");
      case "save_playback_screenshot": return screenshot.promise;
      case "start_recording":
        sessionId = (args as { sessionId: string }).sessionId;
        return { output_path: "next.mp4", elapsed_ms: 0, width: 640, height: 360 };
      default: throw new Error(`Unexpected command: ${command}`);
    }
  }, { shouldMockEvents: true });
  root = createRoot(document.body);
  await act(async () => root.render(createElement(VideoProvider, null,
    createElement(SettingsProvider, null, createElement(MarkerProvider, null,
      createElement(RecordingProvider, null, createElement(Player)),
    )),
  )));
  await act(async () => {
    video.loadVideo("asset://clip.mp4", "clip.mp4");
    video.updateDuration(20);
    video.setVideoLoading(false);
  });
  await act(async () => button("Save screenshot (S)")!.click());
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

function button(label: string) {
  return document.querySelector<HTMLButtonElement>(`button[aria-label="${label}"]`);
}

function notices() {
  return Array.from(document.querySelectorAll('[role="alert"], [role="status"]'),
    (notice) => notice.textContent);
}

async function status(message: string | null) {
  await act(async () => emit("recording-session", {
    sessionId, kind: message ? "warning" : "clearWarning", message,
  }));
}

test("a live warning is not busy when recording interrupts playback loading", async () => {
  await act(async () => video.loadVideo("asset://other.mp4", "other.mp4"));
  const player = document.querySelector('[aria-label="Video player"]')!;
  expect(player.getAttribute("aria-busy")).toBe("true");

  await act(async () => recording.startRecording());
  await status(fallback);
  expect(video.isVideoLoading).toBe(true);
  expect(notices()).toEqual([fallback]);
  expect(player.getAttribute("aria-busy")).toBe("false");
  const warning = player.querySelector('[role="status"][aria-live="polite"]');
  expect(warning?.textContent).toBe(fallback);
});

test("recording exposes only the top error, then the current status after dismissal", async () => {
  await act(async () => screenshot.reject(error));
  await act(async () => video.toggleFullscreen());
  expect(notices()).toEqual(["Could not enter fullscreen.", error]);
  await act(async () => recording.startRecording());
  await status(fallback);
  expect(notices()).toEqual(["Could not enter fullscreen."]);
  expect(button("Dismiss screenshot error")).toBeNull();
  await act(async () => emit("playback-placement-restored", { trayGeneration: 1 }));
  expect(notices()).toEqual([error]);
  await status(minimized);
  expect(notices()).toEqual([error]);
  await act(async () => button("Dismiss screenshot error")!.click());
  expect(notices()).toEqual([minimized]);
  await status(fallback);
  expect(notices()).toEqual([fallback]);
});

for (const late of [false, true]) {
  test(`${late ? "late" : "pending"} screenshot success expires even under a recording warning`, async () => {
    const schedule = window.setTimeout.bind(window);
    const expiries: Array<() => void> = [];
    window.setTimeout = ((callback: () => void, delay: number) => {
      if (delay !== 3000) return schedule(callback, delay);
      expiries.push(callback);
      return -1;
    }) as typeof window.setTimeout;
    if (!late) await act(async () => screenshot.resolve("shot.png"));
    await act(async () => recording.startRecording());
    await status(fallback);
    if (late) await act(async () => screenshot.resolve("shot.png"));
    expect(notices()).toEqual([fallback]);
    expect(expiries).toHaveLength(1);
    await act(async () => expiries[0]());
    await status(null);
    expect(notices()).toEqual([]);
  });
}

for (const stop of [false, true]) {
  test(`a late screenshot error does not revive a ${stop ? "stopped" : "cleared"} status`, async () => {
    await act(async () => recording.startRecording());
    await status(fallback);
    await act(async () => screenshot.reject(error));
    expect(notices()).toEqual([error]);
    if (stop) await act(async () => emit("recording-session", { sessionId, kind: "stopped" }));
    else await status(null);
    await act(async () => button("Dismiss screenshot error")!.click());
    expect(notices()).toEqual([]);
  });
}

test("a screenshot reply from a replaced source cannot cover the recording", async () => {
  await act(async () => video.loadVideo("asset://other.mp4", "other.mp4"));
  await act(async () => recording.startRecording());
  await status(fallback);
  await act(async () => screenshot.reject(error));
  expect(notices()).toEqual([fallback]);
});
