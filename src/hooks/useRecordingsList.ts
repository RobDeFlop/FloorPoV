import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useSettings } from "../contexts/SettingsContext";
import { RecordingInfo } from "../types/recording";

export interface UseRecordingsListResult {
  recordings: RecordingInfo[];
  isLoading: boolean;
  error: string | null;
  loadRecordings: () => Promise<void>;
  setRecordings: React.Dispatch<React.SetStateAction<RecordingInfo[]>>;
}

/**
 * Fetches the recordings list from the output folder and reloads automatically
 * whenever a new recording finishes (recording-stopped event).
 */
export function useRecordingsList(): UseRecordingsListResult {
  const { settings } = useSettings();
  const { outputFolder } = settings;
  const [recordings, setRecordings] = useState<RecordingInfo[]>([]);
  const [isLoading, setIsLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const folderLoadRef = useRef<{ folderPath: string; latestRequest: number } | null>(null);

  useLayoutEffect(() => {
    folderLoadRef.current = { folderPath: outputFolder, latestRequest: 0 };
    return () => {
      folderLoadRef.current = null;
    };
  }, [outputFolder]);

  const loadRecordings = useCallback(async () => {
    const folderLoad = folderLoadRef.current;
    if (!folderLoad) {
      return;
    }

    const request = ++folderLoad.latestRequest;
    const isCurrent = () =>
      folderLoadRef.current === folderLoad && folderLoad.latestRequest === request;
    if (!folderLoad.folderPath) {
      setRecordings([]);
      setError(null);
      setIsLoading(false);
      return;
    }

    setIsLoading(true);
    setError(null);

    try {
      const result = await invoke<RecordingInfo[]>("get_recordings_list", {
        folderPath: folderLoad.folderPath,
      });
      if (isCurrent()) {
        setRecordings([...result].reverse());
      }
    } catch (loadError) {
      if (isCurrent()) {
        console.error("Failed to load recordings:", loadError);
        setError("Could not load recordings from the output folder.");
      }
    } finally {
      if (isCurrent()) {
        setIsLoading(false);
      }
    }
  }, []);

  useEffect(() => {
    let disposed = false;
    const refresh = () => {
      if (!disposed) void loadRecordings();
    };
    // A verification result can arrive while a view is mounting, after recording-stopped.
    const subscriptions = Promise.allSettled([
      listen("recording-stopped", refresh),
      listen("combat-log-imported", refresh),
      listen<number | null>("save-warnings-changed", ({ payload }) => {
        if (payload !== null) refresh();
      }),
    ]);
    void subscriptions.then((results) => {
      for (const result of results) {
        if (result.status === "rejected") console.warn("Library subscription failed:", result.reason);
      }
      refresh();
    });
    return () => {
      disposed = true;
      void subscriptions.then((results) => {
        for (const result of results) {
          if (result.status === "fulfilled") result.value();
        }
      });
    };
  }, [loadRecordings, outputFolder]);

  return { recordings, isLoading, error, loadRecordings, setRecordings };
}
