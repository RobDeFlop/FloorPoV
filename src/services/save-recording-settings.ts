import { invoke } from "@tauri-apps/api/core";
import type { Store } from "@tauri-apps/plugin-store";
import type { MarkerHotkey, RecordingSettings } from "../types/settings";
import { allowRecordingsFolderForPlayback } from "../utils/recording-playback";

export enum SettingsSaveResult {
  Saved = "saved",
  PlaybackUnavailable = "playback-unavailable",
}

export interface RecordingSettingsState {
  settings: RecordingSettings;
  playbackUnavailable: boolean;
}

export async function checkRecordingSettingsPlayback(
  settings: RecordingSettings,
  allowPlayback = allowRecordingsFolderForPlayback,
): Promise<RecordingSettingsState> {
  try {
    await allowPlayback(settings.outputFolder);
    return { settings, playbackUnavailable: false };
  } catch (error) {
    console.error("Failed to allow recordings folder for playback:", settings.outputFolder, error);
    return { settings, playbackUnavailable: true };
  }
}

export async function setMarkerHotkey(hotkey: MarkerHotkey): Promise<void> {
  await invoke("set_marker_hotkey", { hotkey });
}

export async function saveRecordingSettings(
  store: Pick<Store, "set" | "save">,
  settings: RecordingSettings,
  current: RecordingSettingsState,
  allowPlayback = allowRecordingsFolderForPlayback,
  applyMarkerHotkey = setMarkerHotkey,
): Promise<RecordingSettingsState> {
  const hotkeyChanged = settings.markerHotkey !== current.settings.markerHotkey;
  if (hotkeyChanged) {
    await applyMarkerHotkey(settings.markerHotkey);
  }

  try {
    await store.set("recording-settings", settings);
    await store.save();
  } catch (error) {
    if (hotkeyChanged) {
      try {
        await applyMarkerHotkey(current.settings.markerHotkey);
      } catch (restoreError) {
        console.error("Failed to restore the previous marker hotkey:", restoreError);
      }
      try {
        await store.set("recording-settings", current.settings);
        await store.save();
      } catch (restoreError) {
        console.error("Failed to restore the previous recording settings:", restoreError);
      }
    }
    throw error;
  }

  if (current.playbackUnavailable || current.settings.outputFolder !== settings.outputFolder) {
    return checkRecordingSettingsPlayback(settings, allowPlayback);
  }

  return { settings, playbackUnavailable: false };
}
