import { createContext, useContext, useState, useEffect, useCallback, useRef, ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { RecordingSettings, DEFAULT_SETTINGS } from "../types/settings";
import { applyAppTheme, normalizeAppTheme, persistAppTheme } from "../utils/theme";
import {
  checkRecordingSettingsPlayback,
  saveRecordingSettings,
  SettingsSaveResult,
  type RecordingSettingsState,
} from "../services/save-recording-settings";

interface SettingsContextType extends RecordingSettingsState {
  isLoading: boolean;
  reconcileSettings: (revision: number) => void;
  updateSettings: (newSettings: RecordingSettings) => Promise<SettingsSaveResult>;
}

const SettingsContext = createContext<SettingsContextType | undefined>(undefined);

export function SettingsProvider({ children }: { children: ReactNode }) {
  const [recordingSettings, setRecordingSettings] = useState<RecordingSettingsState>({
    revision: -1,
    settings: DEFAULT_SETTINGS,
    playbackUnavailable: false,
  });
  const { settings } = recordingSettings;
  const isLoading = recordingSettings.revision < 0;
  const settingsSaveInFlight = useRef(false);
  const loading = useRef(false);
  const confirmedRevision = useRef(-1);

  const accept = useCallback((next: RecordingSettingsState) => {
    if (next.revision <= confirmedRevision.current) return;
    confirmedRevision.current = next.revision;
    setRecordingSettings(next);
  }, []);

  // Recording snapshots also carry the settings revision. A late commit from a previous
  // webview is visible on the next reconciliation, even if its IPC reply was lost.
  const reconcileSettings = useCallback(async (revision: number) => {
    if (revision <= confirmedRevision.current || loading.current || settingsSaveInFlight.current) {
      return;
    }
    loading.current = true;
    try {
      const saved = await invoke<{ revision: number; settings: Partial<RecordingSettings> | null }>(
        "get_recording_settings",
      );
      const settings = {
        ...DEFAULT_SETTINGS,
        ...saved.settings,
        appTheme: normalizeAppTheme(saved.settings?.appTheme),
      };
      accept(await checkRecordingSettingsPlayback(settings, undefined, saved.revision));
    } catch (error) {
      console.error("Failed to load settings:", error);
    } finally {
      loading.current = false;
    }
  }, [accept]);

  useEffect(() => {
    void reconcileSettings(0);
  }, [reconcileSettings]);

  useEffect(() => {
    if (isLoading) {
      return;
    }

    persistAppTheme(applyAppTheme(settings.appTheme, document.documentElement));
  }, [isLoading, settings.appTheme]);

  const updateSettings = async (newSettings: RecordingSettings): Promise<SettingsSaveResult> => {
    if (isLoading || settingsSaveInFlight.current) {
      throw new Error("Settings are not ready to save");
    }

    settingsSaveInFlight.current = true;
    try {
      const nextSettings: RecordingSettings = {
        ...newSettings,
        appTheme: normalizeAppTheme(newSettings.appTheme),
      };
      const saved = await saveRecordingSettings(nextSettings, recordingSettings);
      accept(saved);
      return saved.playbackUnavailable
        ? SettingsSaveResult.PlaybackUnavailable
        : SettingsSaveResult.Saved;
    } catch (error) {
      console.error("Failed to save settings:", error);
      throw error;
    } finally {
      settingsSaveInFlight.current = false;
    }
  };

  return (
    <SettingsContext.Provider value={{ ...recordingSettings, isLoading, reconcileSettings, updateSettings }}>
      {children}
    </SettingsContext.Provider>
  );
}

export function useSettings() {
  const context = useContext(SettingsContext);
  if (context === undefined) {
    throw new Error("useSettings must be used within a SettingsProvider");
  }
  return context;
}
