import { expect, mock, test } from "bun:test";
import { DEFAULT_SETTINGS, type RecordingSettings } from "../types/settings";
import { checkRecordingSettingsPlayback, saveRecordingSettings } from "./save-recording-settings";

test("keeps the startup warning until a retry grants access to the same folder", async () => {
  const folder = "D:\\Recordings";
  const savedSettings = { ...DEFAULT_SETTINGS, outputFolder: folder };
  const persisted = new Map<string, unknown>([["recording-settings", savedSettings]]);
  const commit = async (value: RecordingSettings) => { persisted.set("recording-settings", value); return 1; };
  let folderAccessible = false;
  const allowPlayback = mock(async (_folderPath: string) => {
    if (!folderAccessible) {
      throw new Error("Access denied");
    }
  });

  const startup = await checkRecordingSettingsPlayback(savedSettings, allowPlayback);
  expect(startup.settings.outputFolder).toBe(folder);
  expect(startup.playbackUnavailable).toBe(true);
  expect(persisted.get("recording-settings")).toMatchObject({ outputFolder: folder });

  const failedRetry = await saveRecordingSettings(startup.settings, startup, allowPlayback, commit);
  expect(failedRetry.settings.outputFolder).toBe(folder);
  expect(failedRetry.playbackUnavailable).toBe(true);
  expect(persisted.get("recording-settings")).toMatchObject({ outputFolder: folder });

  folderAccessible = true;
  const successfulRetry = await saveRecordingSettings(
    failedRetry.settings, failedRetry, allowPlayback, commit,
  );
  expect(successfulRetry.settings.outputFolder).toBe(folder);
  expect(successfulRetry.playbackUnavailable).toBe(false);
  expect(persisted.get("recording-settings")).toMatchObject({ outputFolder: folder });
  expect(allowPlayback.mock.calls).toEqual([[folder], [folder], [folder]]);
});

test("checks a changed folder for playback access after saving it", async () => {
  const steps: string[] = [];
  const commit = mock(async (_settings: RecordingSettings) => { steps.push("commit"); return 1; });
  const settings = { ...DEFAULT_SETTINGS, outputFolder: "C:/Recordings" };
  const current = { revision: 0, settings, playbackUnavailable: false };
  const next = { ...settings, outputFolder: "D:/Videos" };
  const allowPlayback = mock(async (_folder: string) => { steps.push("allow"); });

  expect(await saveRecordingSettings(next, current, allowPlayback, commit))
    .toEqual({ revision: 1, settings: next, playbackUnavailable: false });
  expect(commit.mock.calls).toEqual([[next, 0]]);
  expect(allowPlayback.mock.calls).toEqual([[next.outputFolder]]);
  expect(steps).toEqual(["commit", "allow"]);
});

test("does not attempt playback access if saving fails", async () => {
  const commit = async () => { throw new Error("Disk full"); };
  const allowPlayback = mock(async () => {});
  const current = { revision: 0, settings: DEFAULT_SETTINGS, playbackUnavailable: true };
  await expect(saveRecordingSettings(DEFAULT_SETTINGS, current, allowPlayback, commit))
    .rejects.toThrow("Disk full");
  expect(allowPlayback).not.toHaveBeenCalled();
});

test("a failed shortcut change does not recommit stale settings over a replacement", async () => {
  const current = { revision: 4, settings: DEFAULT_SETTINGS, playbackUnavailable: false };
  const next = { ...DEFAULT_SETTINGS, markerHotkey: "none" as const };
  const commit = mock(async () => { throw new Error("Disk full"); });
  await expect(saveRecordingSettings(next, current, async () => {}, commit)).rejects.toThrow("Disk full");
  expect(commit.mock.calls).toEqual([[next, 4]]);
});

test("saving unrelated settings does not request playback access", async () => {
  const commit = async () => 1;
  const allowPlayback = mock(async () => {});
  const current = { revision: 0, settings: DEFAULT_SETTINGS, playbackUnavailable: false };
  const next = { ...DEFAULT_SETTINGS, enableAutoUpdate: !DEFAULT_SETTINGS.enableAutoUpdate };
  expect(await saveRecordingSettings(next, current, allowPlayback, commit))
    .toEqual({ revision: 1, settings: next, playbackUnavailable: false });
  expect(allowPlayback).not.toHaveBeenCalled();
});
