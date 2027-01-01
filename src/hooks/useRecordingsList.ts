import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { useSettings } from "../contexts/SettingsContext";
import { waitForRecordingReply } from "../services/tauri";
import type { RecordingInfo } from "../types/recording";

// A scan may verify the full contents of multiple large videos on a slow drive.
export const LIBRARY_READ_TIMEOUT_MS = 5 * 60 * 1000;

export interface UseRecordingsListResult {
  recordings: RecordingInfo[];
  isLoading: boolean;
  error: string | null;
  loadRecordings: () => Promise<void>;
  removeDeleted: (paths: ReadonlySet<string>) => void;
  setRecordings: React.Dispatch<React.SetStateAction<RecordingInfo[]>>;
}

interface FolderReads {
  folder: string;
  removeDeleted: (paths: ReadonlySet<string>) => void;
  refresh: () => Promise<void>;
  warningsChanged: (revision: number) => void;
}

interface SaveWarnings {
  revision: number | undefined;
}

export function useRecordingsList(saveWarnings?: SaveWarnings): UseRecordingsListResult {
  const watchWarnings = saveWarnings !== undefined;
  const warningRevision = saveWarnings?.revision;
  const { settings: { outputFolder } } = useSettings();
  const [folder, setFolder] = useState(outputFolder);
  const [recordings, setRecordings] = useState<RecordingInfo[]>([]);
  const [isLoading, setIsLoading] = useState(Boolean(outputFolder));
  const [error, setError] = useState<string | null>(null);
  const reads = useRef<FolderReads | null>(null);
  const loadRecordings = useCallback(async () => { await reads.current?.refresh(); }, []);

  const removeDeleted = useCallback((paths: ReadonlySet<string>) => {
    if (reads.current?.folder === outputFolder) reads.current.removeDeleted(paths);
  }, [outputFolder]);

  // Do not commit the previous folder's rows to playback or selection effects.
  if (folder !== outputFolder) {
    setFolder(outputFolder);
    setRecordings([]);
    setError(null);
    setIsLoading(Boolean(outputFolder));
  }

  useLayoutEffect(() => {
    if (!outputFolder) return;

    let disposed = false;
    // A scan can enumerate a file before deletion and finish verifying it afterwards.
    let activeScan: { deleted: Set<string> } | null = null;
    let ready = false;
    let expectedRevision = 0;
    let loadedRevision = -1;
    const subscriptions = new Map<string, () => void>();

    async function scan() {
      if (disposed || !ready) return;
      const request = { deleted: new Set<string>() };
      const revision = expectedRevision;
      const current = () => !disposed && request === activeScan;
      activeScan = request;
      setIsLoading(true);
      setError(null);
      try {
        const result = await waitForRecordingReply(
          invoke<RecordingInfo[]>("get_recordings_list", { folderPath: outputFolder }),
          "Library read timed out.",
          LIBRARY_READ_TIMEOUT_MS,
        );
        if (current()) {
          loadedRevision = revision;
          setRecordings(result.filter((row) => !request.deleted.has(row.file_path)).reverse());
        }
      } catch (loadError) {
        if (current()) {
          console.error("Failed to load recordings:", loadError);
          setError("Could not load recordings from the output folder.");
        }
      } finally {
        if (current()) {
          activeScan = null;
          setIsLoading(false);
        }
      }
    }

    function warningsChanged(revision: number) {
      if (revision < expectedRevision || revision <= loadedRevision) return;
      if (revision === expectedRevision && activeScan) return;
      expectedRevision = revision;
      void scan();
    }

    async function subscribe<T>(name: string, handler: (payload: T) => void) {
      if (subscriptions.has(name)) return;
      let active = true;
      let stop: UnlistenFn | undefined;
      const cancel = () => {
        active = false;
        stop?.();
      };
      subscriptions.set(name, cancel);
      async function register() {
        const unsubscribe = await listen<T>(name, ({ payload }) => {
          if (active) handler(payload);
        });
        if (active) stop = unsubscribe;
        else unsubscribe();
      }
      try {
        await waitForRecordingReply(register(), `Library subscription timed out: ${name}`);
      } catch (error) {
        cancel();
        subscriptions.delete(name);
        console.warn(`Library subscription failed: ${name}`, error);
      }
    }

    function connect() {
      const pending = [
        subscribe("recording-stopped", scan),
        subscribe("combat-log-imported", scan),
      ];
      if (watchWarnings) {
        pending.push(subscribe<number | null>("save-warnings-changed", (revision) => {
          if (revision !== null) warningsChanged(revision);
        }));
      }
      return Promise.all(pending);
    }

    reads.current = {
      folder: outputFolder,
      removeDeleted(paths) {
        if (activeScan) {
          for (const path of paths) activeScan.deleted.add(path);
        }
        setRecordings((rows) => rows.filter((row) => !paths.has(row.file_path)));
      },
      warningsChanged,
      async refresh() {
        if (activeScan || !ready) return;
        void connect(); // Retry missing subscriptions without delaying manual reads.
        await scan();
      },
    };
    void connect().then(() => {
      ready = true;
      void scan();
    });
    return () => {
      disposed = true;
      reads.current = null;
      for (const cancel of subscriptions.values()) cancel();
    };
  }, [outputFolder, watchWarnings]);

  // A reconnect can uncover a change whose native event never reached this view.
  useEffect(() => {
    if (warningRevision !== undefined) reads.current?.warningsChanged(warningRevision);
  }, [warningRevision, outputFolder]);

  return { recordings, isLoading, error, loadRecordings, setRecordings, removeDeleted };
}
