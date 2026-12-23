import { createContext, useContext, useState, useEffect, useCallback, useRef, ReactNode } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { Store } from '@tauri-apps/plugin-store';
import { RecordingSettings, DEFAULT_SETTINGS } from '../types/settings';
import { applyAppTheme, normalizeAppTheme, persistAppTheme } from '../utils/theme';
import {
  checkRecordingSettingsPlayback,
  saveRecordingSettings,
  setMarkerHotkey,
  SettingsSaveResult,
  type RecordingSettingsState,
} from "../services/save-recording-settings";

interface SettingsContextType extends RecordingSettingsState {
  isLoading: boolean;
  updateSettings: (newSettings: RecordingSettings) => Promise<SettingsSaveResult>;
}

const SettingsContext = createContext<SettingsContextType | undefined>(undefined);

const FORK_IN_APP_UPDATES_KEY = "fork-in-app-updates-v1";

function getLegacyDefaultOutputFolderPath(defaultFolder: string): string | null {
  if (defaultFolder.endsWith('\\FloorPoV')) {
    return defaultFolder.slice(0, -'\\FloorPoV'.length) + '\\Floorpov';
  }

  if (defaultFolder.endsWith('/FloorPoV')) {
    return defaultFolder.slice(0, -'/FloorPoV'.length) + '/Floorpov';
  }

  return null;
}

export function SettingsProvider({ children }: { children: ReactNode }) {
  const [recordingSettings, setRecordingSettings] = useState<RecordingSettingsState>({
    settings: DEFAULT_SETTINGS,
    playbackUnavailable: false,
  });
  const { settings } = recordingSettings;
  const [isLoading, setIsLoading] = useState(true);
  const [store, setStore] = useState<Store | null>(null);
  const settingsSaveInFlight = useRef(false);

  useEffect(() => {
    const initStore = async () => {
      const storeInstance = await Store.load('settings.json');
      setStore(storeInstance);
    };
    initStore();
  }, []);

  useEffect(() => {
    if (store) {
      loadSettings();
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [store]);

  const loadSettings = useCallback(async () => {
    if (!store) return;
    
    try {
      const stored = await store.get<RecordingSettings>('recording-settings');
      
      if (stored) {
        const mergedSettings: RecordingSettings = {
          ...DEFAULT_SETTINGS,
          ...stored,
          appTheme: normalizeAppTheme(stored.appTheme),
        };

        const defaultFolder = await invoke<string>('get_default_output_folder');
        const legacyDefaultFolder = getLegacyDefaultOutputFolderPath(defaultFolder);
        const hasEnabledInAppUpdates =
          (await store.get<boolean>(FORK_IN_APP_UPDATES_KEY)) === true;
        let shouldPersistMergedSettings = false;

        if (!mergedSettings.outputFolder) {
          mergedSettings.outputFolder = defaultFolder;
          shouldPersistMergedSettings = true;
        }

        if (
          legacyDefaultFolder &&
          mergedSettings.outputFolder === legacyDefaultFolder
        ) {
          mergedSettings.outputFolder = defaultFolder;
          shouldPersistMergedSettings = true;
        }

        if (!hasEnabledInAppUpdates && !mergedSettings.enableAutoUpdate) {
          mergedSettings.enableAutoUpdate = true;
          shouldPersistMergedSettings = true;
        }

        if (shouldPersistMergedSettings) {
          await store.set('recording-settings', mergedSettings);
        }

        if (!hasEnabledInAppUpdates) {
          await store.set(FORK_IN_APP_UPDATES_KEY, true);
        }

        if (shouldPersistMergedSettings || !hasEnabledInAppUpdates) {
          await store.save();
        }

        setRecordingSettings(await checkRecordingSettingsPlayback(mergedSettings));

        await setMarkerHotkey(mergedSettings.markerHotkey);
      } else {
        const defaultFolder = await invoke<string>('get_default_output_folder');
        const initialSettings = { ...DEFAULT_SETTINGS, outputFolder: defaultFolder };
        setRecordingSettings(await checkRecordingSettingsPlayback(initialSettings));
        await store.set('recording-settings', initialSettings);
        await store.set(FORK_IN_APP_UPDATES_KEY, true);
        await store.save();

        await setMarkerHotkey(initialSettings.markerHotkey);
      }
    } catch (error) {
      console.error('Failed to load settings:', error);
    } finally {
      setIsLoading(false);
    }
  }, [store]);

  useEffect(() => {
    if (isLoading) {
      return;
    }

    persistAppTheme(applyAppTheme(settings.appTheme, document.documentElement));
  }, [isLoading, settings.appTheme]);

  const updateSettings = async (newSettings: RecordingSettings): Promise<SettingsSaveResult> => {
    if (!store || isLoading || settingsSaveInFlight.current) {
      throw new Error("Settings are not ready to save");
    }

    settingsSaveInFlight.current = true;
    try {
      const nextSettings: RecordingSettings = {
        ...newSettings,
        appTheme: normalizeAppTheme(newSettings.appTheme),
      };
      const saved = await saveRecordingSettings(store, nextSettings, recordingSettings);
      setRecordingSettings(saved);
      return saved.playbackUnavailable
        ? SettingsSaveResult.PlaybackUnavailable
        : SettingsSaveResult.Saved;
    } catch (error) {
      console.error('Failed to save settings:', error);
      throw error;
    } finally {
      settingsSaveInFlight.current = false;
    }
  };

  return (
    <SettingsContext.Provider value={{ ...recordingSettings, isLoading, updateSettings }}>
      {children}
    </SettingsContext.Provider>
  );
}

export function useSettings() {
  const context = useContext(SettingsContext);
  if (context === undefined) {
    throw new Error('useSettings must be used within a SettingsProvider');
  }
  return context;
}
