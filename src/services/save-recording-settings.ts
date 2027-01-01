import { invoke } from "@tauri-apps/api/core";
import type { RecordingSettings } from "../types/settings";
import { allowRecordingsFolderForPlayback } from "../utils/recording-playback";

export enum SettingsSaveResult {
  Saved = "saved",
  PlaybackUnavailable = "playback-unavailable",
}

export interface RecordingSettingsState {
  revision: number;
  settings: RecordingSettings;
  playbackUnavailable: boolean;
}

export async function checkRecordingSettingsPlayback(
  settings: RecordingSettings,
  allowPlayback = allowRecordingsFolderForPlayback,
  revision = 0,
): Promise<RecordingSettingsState> {
  try {
    await allowPlayback(settings.outputFolder);
    return { revision, settings, playbackUnavailable: false };
  } catch (error) {
    console.error("Failed to allow recordings folder for playback:", settings.outputFolder, error);
    return { revision, settings, playbackUnavailable: true };
  }
}

export async function saveRecordingSettings(
  settings: RecordingSettings,
  current: RecordingSettingsState,
  allowPlayback = allowRecordingsFolderForPlayback,
  commit = (settings: RecordingSettings, revision: number) =>
    invoke<number>("commit_recording_settings", { settings, revision }),
): Promise<RecordingSettingsState> {
  const revision = await commit(settings, current.revision);
  if (current.playbackUnavailable || current.settings.outputFolder !== settings.outputFolder) {
    return checkRecordingSettingsPlayback(settings, allowPlayback, revision);
  }
  return { revision, settings, playbackUnavailable: false };
}
