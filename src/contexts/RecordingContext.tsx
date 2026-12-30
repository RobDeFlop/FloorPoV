import { createContext, useCallback, useContext, useEffect, useRef, useState, ReactNode } from "react";
import { listen } from "@tauri-apps/api/event";
import { invoke } from "@tauri-apps/api/core";
import { useSettings } from "./SettingsContext";
import { useMarker } from "./MarkerContext";
import { useVideo } from "./VideoContext";
import { QUALITY_SETTINGS, RECORDING_EVENT_TIMEOUT_MS } from "../types/settings";
import { getErrorMessage } from "../services/tauri";
import {
  convertCombatEvent,
  convertRecordingMetadataToGameEvents,
  CombatEvent,
  CombatTriggerEvent,
  CombatWatchStatusEvent,
  RecordingMetadata,
} from "../types/events";
import { RecordingStartedPayload, CleanupResult, RecordingCommandSettings, RecordingOrigin, AutoTriggerMode } from "../types/recording";
import {
  AUTO_STOP_GRACE_MS,
  WOW_PROCESS_GONE_POLL_MS,
  nextMissingWowCheckCount,
  resolveAutoRecordTriggerAction,
  shouldStopAutoRecordForMissingWow,
} from "../utils/auto-record-policy";

interface RecordingContextType {
  isRecording: boolean;
  isStarting: boolean;
  isFinalizing: boolean;
  lastError: string | null;
  recordingWarning: string | null;
  captureWidth: number;
  captureHeight: number;
  recordingPath: string | null;
  recordingDuration: number;
  appStatusDetail: string | null;
  isSelectedWindowAlive: boolean;
  playbackMetadataEpoch: number;
  loadPlaybackMetadata: (filePath: string) => Promise<void>;
  bumpPlaybackMetadataEpoch: () => void;
  startRecording: () => Promise<void>;
  stopRecording: () => Promise<void>;
}

interface RecordingAttempt {
  id: string;
  cancelled: boolean;
  mode: AutoTriggerMode | null;
}

type RecordingSessionEvent = { sessionId: string } & (
  | { kind: "warning" | "saveWarning" | "finalized"; message: string }
  | { kind: "clearWarning" | "stopped" }
  | { kind: "cleanup"; message: CleanupResult }
);

// Older recorders sent both save errors and transient statuses as untagged strings.
const LEGACY_PLAYER_STATUSES = new Set([
  "Enhanced recording is unavailable. Using the previous recorder.",
  "Recording black video while the window is minimized.",
  "Recording black video while the window is minimized. Restore it before stopping to avoid a partial save.",
]);

const RecordingContext = createContext<RecordingContextType | undefined>(undefined);

export function RecordingProvider({ children }: { children: ReactNode }) {
  const [isRecording, setIsRecording] = useState(false);
  const [isStarting, setIsStarting] = useState(false);
  const [isFinalizing, setIsFinalizing] = useState(false);
  const pendingStart = useRef<RecordingAttempt | null>(null);
  const session = useRef<RecordingAttempt | null>(null);
  const scopedEvents = useRef(false);
  const stopWaiters = useRef<Partial<Record<"stopped" | "finalized", () => void>>>({});
  const [lastError, setLastError] = useState<string | null>(null);
  const [playerStatus, setPlayerStatus] = useState<string | null>(null);
  const [saveWarning, setSaveWarning] = useState<string | null>(null);
  const [captureWidth, setCaptureWidth] = useState(0);
  const [captureHeight, setCaptureHeight] = useState(0);
  const [recordingPath, setRecordingPath] = useState<string | null>(null);
  const [recordingDuration, setRecordingDuration] = useState(0);
  const [recordingStartTime, setRecordingStartTime] = useState<number | null>(null);
  const [recordingOrigin, setRecordingOrigin] = useState<RecordingOrigin | null>(null);
  const [activeAutoTriggerMode, setActiveAutoTriggerMode] = useState<AutoTriggerMode | null>(null);
  const [isCombatWatchRunning, setIsCombatWatchRunning] = useState(false);
  const [combatWatchWowFolder, setCombatWatchWowFolder] = useState<string | null>(null);
  // Three priority-ordered slots for the sidebar App Status detail line.
  // Priority: windowGoneDetail (1, highest) > combatWatchDetail (2) > autoRecordingConfigDetail (3).
  // appStatusDetail is derived from these and passed to consumers.
  const [windowGoneDetail, setWindowGoneDetail] = useState<string | null>(null);
  const [combatWatchDetail, setCombatWatchDetail] = useState<string | null>(null);
  const [autoRecordingConfigDetail, setAutoRecordingConfigDetail] = useState<string | null>(null);
  const [isSelectedWindowAlive, setIsSelectedWindowAlive] = useState(true);
  const [playbackMetadataEpoch, setPlaybackMetadataEpoch] = useState(0);
  const appStatusDetail = windowGoneDetail ?? combatWatchDetail ?? autoRecordingConfigDetail;
  const { settings } = useSettings();
  const { addEvent, setEvents, setEncounters, setPlayers, clearEvents } = useMarker();
  const { isPlaybackFileSelected } = useVideo();
  const playbackMetadataRequestRef = useRef<{ filePath: string } | null>(null);
  const operationInFlightRef = useRef(false);
  const isRecordingRef = useRef(false);
  const recordingOriginRef = useRef<RecordingOrigin | null>(null);
  const pendingAutoStopTimeoutRef = useRef<number | null>(null);
  const pendingAutoStopModeRef = useRef<AutoTriggerMode | null>(null);
  const pendingAutoStartModeRef = useRef<AutoTriggerMode | null>(null);
  const activeAutoTriggerModeRef = useRef<AutoTriggerMode | null>(null);
  const startRecordingInternalRef = useRef<
    (origin: RecordingOrigin, autoTriggerMode?: AutoTriggerMode | null) => Promise<void>
  >(async () => {});
  const stopRecordingInternalRef = useRef<(isManualStop: boolean) => Promise<void>>(async () => {});

  const clearPendingAutoStop = useCallback(() => {
    if (pendingAutoStopTimeoutRef.current !== null) {
      window.clearTimeout(pendingAutoStopTimeoutRef.current);
      pendingAutoStopTimeoutRef.current = null;
    }
    pendingAutoStopModeRef.current = null;
  }, []);

  useEffect(() => {
    isRecordingRef.current = isRecording;
  }, [isRecording]);

  useEffect(() => {
    recordingOriginRef.current = recordingOrigin;
  }, [recordingOrigin]);

  useEffect(() => {
    activeAutoTriggerModeRef.current = activeAutoTriggerMode;
  }, [activeAutoTriggerMode]);

  // The event timeout bounds the UI wait, not native publication. Only reconcile
  // after a missed stop; a late event or a new session invalidates this read.
  useEffect(() => {
    if (!isFinalizing || isRecording || isStarting) return;
    let obsolete = false;
    let retry: number | undefined;
    async function reconcile() {
      try {
        const pending = await invoke<boolean>("recording_session_pending");
        if (!obsolete && pending === false) {
          setIsFinalizing(false);
          return;
        }
      } catch {
        console.warn("Could not check recording completion.");
      }
      if (!obsolete) retry = window.setTimeout(reconcile, 1000);
    }
    void reconcile();
    return () => {
      obsolete = true;
      window.clearTimeout(retry);
    };
  }, [isFinalizing, isRecording, isStarting]);

  const ensureCombatWatchRunning = useCallback(async () => {
    const wowFolder = settings.wowFolder.trim();
    if (!wowFolder) {
      if (settings.enableAutoRecording) {
        setAutoRecordingConfigDetail("Auto recording: set WoW folder in Settings.");
      }
      return false;
    }

    const wowFolderIsValid = await invoke<boolean>("validate_wow_folder", {
      path: wowFolder,
    });
    if (!wowFolderIsValid) {
      if (settings.enableAutoRecording) {
        setAutoRecordingConfigDetail("Auto recording: WoW folder is invalid.");
      }
      return false;
    }

    await invoke("start_combat_watch", { wowFolder });
    setIsCombatWatchRunning(true);
    setCombatWatchWowFolder(wowFolder);
    return true;
  }, [settings.enableAutoRecording, settings.wowFolder]);

  const waitForEvent = (kind: "stopped" | "finalized"): Promise<boolean> => {
    const waiters = stopWaiters.current;
    return new Promise((resolve) => {
      const timeout = window.setTimeout(() => resolve(false), RECORDING_EVENT_TIMEOUT_MS);
      waiters[kind] = () => {
        window.clearTimeout(timeout);
        resolve(true);
      };
    });
  };

  useEffect(() => {
    let intervalId: number | undefined;

    if (isRecording && recordingStartTime) {
      intervalId = window.setInterval(() => {
        const elapsed = Math.floor((Date.now() - recordingStartTime) / 1000);
        setRecordingDuration(elapsed);
      }, 1000);
    } else {
      setRecordingDuration(0);
    }

    return () => {
      if (intervalId) {
        clearInterval(intervalId);
      }
    };
  }, [isRecording, recordingStartTime]);

  // Poll the running window list every 3 seconds while idle to detect if the selected window
  // has been closed. Paused during recording because the Rust backend handles that at 150 ms.
  // A title match alone cannot authorize a different window.
  useEffect(() => {
    const hwnd = settings.captureWindowHwnd;
    const title = settings.captureWindowTitle;
    if (isRecording || settings.captureSource !== "window" || !hwnd) {
      setWindowGoneDetail(null);
      setIsSelectedWindowAlive(true);
      return;
    }

    let cancelled = false;

    const checkWindowAlive = async () => {
      try {
        const windows = await invoke<{ hwnd: string; title: string; identity: string }[]>("list_capture_windows");
        if (cancelled) {
          return;
        }

        const exactMatch = windows.some((w) => w.hwnd === hwnd && w.title === title &&
          (!settings.captureWindowIdentity || w.identity === settings.captureWindowIdentity));
        if (exactMatch) {
          setIsSelectedWindowAlive(true);
          setWindowGoneDetail(null);
          return;
        }

        setIsSelectedWindowAlive(false);
        setWindowGoneDetail("Choose the recording window again in Settings.");
      } catch (error) {
        console.warn("Failed to check if selected window is still running:", error);
      }
    };

    void checkWindowAlive();
    const intervalId = window.setInterval(checkWindowAlive, 3000);

    return () => {
      cancelled = true;
      clearInterval(intervalId);
    };
  }, [isRecording, settings]);

  useEffect(() => {
    const stopped = () => {
      stopWaiters.current.stopped?.();
      session.current = null;
      clearPendingAutoStop();
      setPlayerStatus(null);
      setIsFinalizing(false);
      setIsRecording(false);
      isRecordingRef.current = false;
      setRecordingStartTime(null);
      setRecordingOrigin(null);
      setActiveAutoTriggerMode(null);
      if (pendingStart.current) pendingStart.current.cancelled = true;
    };

    const status = (message: string | null) => {
      const current = session.current;
      if (!current || current.cancelled) return;
      if (pendingStart.current || (isRecordingRef.current && !operationInFlightRef.current)) {
        setPlayerStatus(message);
      }
    };

    const unlistenSession = listen<RecordingSessionEvent>("recording-session", ({ payload }) => {
      // Rust sends this before its legacy copy. Keep ignoring those copies across restarts.
      scopedEvents.current = true;
      if (payload.kind === "saveWarning") {
        // Publication can report an error after stopped has already started the next pull.
        setSaveWarning(payload.message);
        return;
      }
      if (payload.sessionId !== session.current?.id) return;
      switch (payload.kind) {
        case "warning": status(payload.message); break;
        case "clearWarning": status(null); break;
        case "finalized": stopWaiters.current.finalized?.(); break;
        case "stopped": stopped(); break;
      }
    });

    const unlistenRecordingStopped = listen("recording-stopped", () => {
      if (!scopedEvents.current) stopped();
    });
    const unlistenRecordingFinalized = listen("recording-finalized", () => {
      if (!scopedEvents.current && session.current) stopWaiters.current.finalized?.();
    });
    const unlistenRecordingWarning = listen<string>("recording-warning", ({ payload }) => {
      if (scopedEvents.current) return;
      if (LEGACY_PLAYER_STATUSES.has(payload)) status(payload);
      else setSaveWarning(payload);
    });
    const unlistenRecordingWarningCleared = listen("recording-warning-cleared", () => {
      if (!scopedEvents.current) status(null);
    });

    const unlistenCleanup = listen<CleanupResult>("storage-cleanup", (event) => {
      const { deleted_count, freed_bytes } = event.payload;
      console.info(`Deleted ${deleted_count} old recording(s) (${(freed_bytes / (1024 ** 3)).toFixed(2)} GB) to stay within storage limit`);
    });

    const unlistenCombatEvent = listen<CombatEvent>("combat-event", (event) => {
      if (!isRecordingRef.current) {
        return;
      }

      const gameEvent = convertCombatEvent(event.payload);
      addEvent(gameEvent);
    });

    const unlistenCombatTrigger = listen<CombatTriggerEvent>("combat-trigger", (event) => {
      const trigger = event.payload;
      if (pendingStart.current) {
        if (trigger.triggerType === "end" && pendingStart.current.mode === trigger.mode) {
          void stopRecordingInternalRef.current(false);
        }
        return;
      }
      const action = resolveAutoRecordTriggerAction(
        {
          enableAutoRecording: settings.enableAutoRecording,
          isRecording: isRecordingRef.current,
          recordingOrigin: recordingOriginRef.current,
          activeAutoTriggerMode: activeAutoTriggerModeRef.current,
          operationInFlight: operationInFlightRef.current,
          pendingAutoStopMode: pendingAutoStopModeRef.current,
        },
        { triggerType: trigger.triggerType, mode: trigger.mode },
      );

      switch (action.type) {
        case "ignore":
          return;
        case "keepRecording":
          clearPendingAutoStop();
          return;
        case "start":
          clearPendingAutoStop();
          void startRecordingInternalRef.current("auto", action.mode);
          return;
        case "queueStart":
          clearPendingAutoStop();
          pendingAutoStartModeRef.current = action.mode;
          return;
        case "stopThenStart":
          clearPendingAutoStop();
          pendingAutoStartModeRef.current = action.mode;
          void stopRecordingInternalRef.current(false);
          return;
        case "scheduleStop":
          pendingAutoStopModeRef.current = action.mode;
          pendingAutoStopTimeoutRef.current = window.setTimeout(() => {
            pendingAutoStopTimeoutRef.current = null;
            pendingAutoStopModeRef.current = null;

            if (
              !isRecordingRef.current ||
              recordingOriginRef.current !== "auto" ||
              operationInFlightRef.current
            ) {
              return;
            }

            void stopRecordingInternalRef.current(false);
          }, AUTO_STOP_GRACE_MS);
          return;
      }
    });

    const unlistenCombatWatchStatus = listen<CombatWatchStatusEvent>("combat-watch-status", (event) => {
      const statusPayload = event.payload;
      const logSuffix = statusPayload.watchedLogPath
        ? ` (${statusPayload.watchedLogPath})`
        : "";
      setCombatWatchDetail(`${statusPayload.message}${logSuffix}`);
    });

    return () => {
      unlistenSession.then((unsubscribe) => unsubscribe());
      unlistenRecordingFinalized.then((unsubscribe) => unsubscribe());
      unlistenRecordingStopped.then((unsubscribe) => unsubscribe());
      unlistenRecordingWarning.then((unsubscribe) => unsubscribe());
      unlistenRecordingWarningCleared.then((unsubscribe) => unsubscribe());
      unlistenCleanup.then((unsubscribe) => unsubscribe());
      unlistenCombatEvent.then((unsubscribe) => unsubscribe());
      unlistenCombatTrigger.then((unsubscribe) => unsubscribe());
      unlistenCombatWatchStatus.then((unsubscribe) => unsubscribe());
    };
  }, [addEvent, clearPendingAutoStop, settings.enableAutoRecording]);

  const loadPlaybackMetadata = useCallback(async (filePath: string) => {
    if (isRecordingRef.current || !isPlaybackFileSelected(filePath)) {
      return;
    }

    if (playbackMetadataRequestRef.current?.filePath !== filePath) {
      clearEvents();
    }
    const request = { filePath };
    playbackMetadataRequestRef.current = request;
    const isCurrent = () =>
      playbackMetadataRequestRef.current === request &&
      isPlaybackFileSelected(filePath) &&
      !isRecordingRef.current;

    try {
      const metadata = await invoke<RecordingMetadata | null>("get_recording_metadata", { filePath });
      if (isCurrent()) {
        setEvents(convertRecordingMetadataToGameEvents(metadata));
        setEncounters(metadata?.encounters ?? []);
        setPlayers(metadata?.players ?? []);
      }
    } catch (error) {
      if (isCurrent()) {
        console.warn("Failed to load recording metadata. Falling back to no markers.", error);
        clearEvents();
      }
    }
  }, [clearEvents, isPlaybackFileSelected, setEncounters, setEvents, setPlayers]);

  const bumpPlaybackMetadataEpoch = useCallback(() => {
    setPlaybackMetadataEpoch((currentEpoch) => currentEpoch + 1);
  }, []);

  const startRecordingInternal = useCallback(
    async (
      origin: RecordingOrigin,
      autoTriggerMode: AutoTriggerMode | null = null,
      queuedRestart = false,
    ) => {
      if (operationInFlightRef.current || isRecordingRef.current) {
        return;
      }

      const attempt = { id: crypto.randomUUID(), cancelled: false, mode: autoTriggerMode };
      operationInFlightRef.current = true;
      session.current = attempt;
      pendingStart.current = attempt;
      setIsStarting(true);
      setLastError(null);
      setPlayerStatus(null);
      // A queued restart can run on either side of the previous save warning.
      if (!queuedRestart) setSaveWarning(null);
      let recordingStarted = false;

      try {
        const bitrateSettings = QUALITY_SETTINGS[settings.videoQuality];
        const recordingSettings: RecordingCommandSettings = {
          video_quality: settings.videoQuality,
          frame_rate: settings.frameRate,
          enable_direct_gpu_capture: settings.enableDirectGpuCapture,
          bitrate: bitrateSettings.bitrate,
          video_encoder_preference: settings.videoEncoderPreference,
          capture_source: settings.captureSource,
          capture_window_hwnd: settings.captureWindowHwnd,
          capture_window_title: settings.captureWindowTitle,
          capture_window_identity: settings.captureWindowIdentity,
          unattended: origin === "auto",
          enable_system_audio: settings.enableSystemAudio,
          audio_capture_mode: settings.audioCaptureMode,
          enable_recording_diagnostics: settings.enableRecordingDiagnostics,
        };

        const result = await invoke<RecordingStartedPayload>("start_recording", {
          sessionId: attempt.id,
          settings: recordingSettings,
          outputFolder: settings.outputFolder,
          maxStorageBytes: settings.maxStorageGB * 1024 * 1024 * 1024,
        });

        if (attempt.cancelled) {
          // A stop can reach Rust before the start command has claimed its gate.
          await invoke("stop_recording");
          return;
        }
        clearEvents();
        recordingStarted = true;
        isRecordingRef.current = true;
        setIsStarting(false);
        setIsRecording(true);
        setIsFinalizing(false);
        setRecordingOrigin(origin);
        setActiveAutoTriggerMode(origin === "auto" ? autoTriggerMode : null);
        setRecordingPath(result.output_path);
        setCaptureWidth(result.width);
        setCaptureHeight(result.height);
        setRecordingStartTime(Date.now() - result.elapsed_ms);
        setRecordingDuration(Math.floor(result.elapsed_ms / 1000));

        const watchStarted = await ensureCombatWatchRunning();
        if (watchStarted && !attempt.cancelled) {
          await invoke("set_combat_watch_recording_output", {
            recordingOutputPath: result.output_path,
          });
        }
      } catch (error) {
        if (attempt.cancelled) return;
        if (recordingStarted) {
          await invoke("stop_recording").catch(() => undefined);
          setIsRecording(false);
          setRecordingStartTime(null);
          setRecordingOrigin(null);
          setActiveAutoTriggerMode(null);
        }
        session.current = null;
        setPlayerStatus(null);
        console.error("Failed to start recording:", error);
        setLastError(getErrorMessage(error));
        if (origin === "manual") throw error;
      } finally {
        if (attempt.cancelled) {
          setPlayerStatus(null);
        }
        pendingStart.current = null;
        setIsStarting(false);
        operationInFlightRef.current = false;
      }
    },
    [
      clearEvents,
      ensureCombatWatchRunning,
      settings.captureSource,
      settings.captureWindowHwnd,
      settings.captureWindowTitle,
      settings.captureWindowIdentity,
      settings.videoEncoderPreference,
      settings.enableDirectGpuCapture,
      settings.enableRecordingDiagnostics,
      settings.enableSystemAudio,
      settings.audioCaptureMode,
      settings.frameRate,
      settings.maxStorageGB,
      settings.outputFolder,
      settings.videoQuality,
    ],
  );

  const stopRecordingInternal = useCallback(
    async (isManualStop: boolean) => {
      const attempt = pendingStart.current;
      if (attempt && !attempt.cancelled) {
        attempt.cancelled = true;
        pendingAutoStartModeRef.current = null;
        clearPendingAutoStop();
        try {
          await invoke("stop_recording");
          if (session.current === attempt) setPlayerStatus(null);
        } catch (error) {
          if (session.current !== attempt) return;
          attempt.cancelled = false;
          setLastError(getErrorMessage(error));
        }
        return;
      }
      if (operationInFlightRef.current) {
        return;
      }

      if (isManualStop) {
        pendingAutoStartModeRef.current = null;
      }

      clearPendingAutoStop();

      operationInFlightRef.current = true;
      setLastError(null);

      const recordingPathSnapshot = recordingPath;
      const recordingStartTimeSnapshot = recordingStartTime;
      const recordingOriginSnapshot = recordingOriginRef.current;
      const activeAutoTriggerModeSnapshot = activeAutoTriggerMode;

      let shouldDiscardAutoRaidRecording = false;
      if (
        !isManualStop &&
        recordingPathSnapshot &&
        typeof recordingStartTimeSnapshot === "number" &&
        recordingOriginSnapshot === "auto" &&
        activeAutoTriggerModeSnapshot === "raid" &&
        settings.minAutoRaidRecordingSeconds > 0
      ) {
        const autoRecordingDurationSeconds = (Date.now() - recordingStartTimeSnapshot) / 1000;
        shouldDiscardAutoRaidRecording = autoRecordingDurationSeconds < settings.minAutoRaidRecordingSeconds;
      }

      try {
        stopWaiters.current = {};
        const waitForFinalize = waitForEvent("finalized");
        const waitForStopped = waitForEvent("stopped");

        await invoke("stop_recording");
        setPlayerStatus(null);

        const finalizedReceived = await Promise.race([
          waitForFinalize,
          waitForStopped.then(() => false),
        ]);
        if (shouldDiscardAutoRaidRecording && recordingPathSnapshot && finalizedReceived) {
          try {
            await invoke("delete_recording", { filePath: recordingPathSnapshot });
            console.info("Deleted short auto raid recording as likely reset pull", {
              filePath: recordingPathSnapshot,
              minAutoRaidRecordingSeconds: settings.minAutoRaidRecordingSeconds,
            });
          } catch (error) {
            console.warn("Failed to delete short auto raid recording:", error);
          }
        }

        const stoppedReceived = await waitForStopped;

        if (!finalizedReceived) {
          console.warn("Recording stopped without a recording-finalized event");
        }
        if (!stoppedReceived) {
          console.warn("Timed out waiting for recording-stopped event");
          setIsFinalizing(true);
        } else {
          setIsFinalizing(false);
        }

        setIsRecording(false);
        isRecordingRef.current = false;
        setRecordingStartTime(null);
        setRecordingOrigin(null);
        recordingOriginRef.current = null;
        setActiveAutoTriggerMode(null);
        activeAutoTriggerModeRef.current = null;

        if (isManualStop && !settings.enableAutoRecording && isCombatWatchRunning) {
          await invoke("stop_combat_watch").catch(() => undefined);
          setIsCombatWatchRunning(false);
          setCombatWatchWowFolder(null);
        }
      } catch (error) {
        setIsFinalizing(false);
        console.error("Failed to stop recording:", error);
        setLastError(getErrorMessage(error));
        throw error;
      } finally {
        stopWaiters.current = {};
        operationInFlightRef.current = false;
      }

      const queuedAutoStartMode = pendingAutoStartModeRef.current;
      pendingAutoStartModeRef.current = null;
      if (queuedAutoStartMode && settings.enableAutoRecording && !isRecordingRef.current) {
        void startRecordingInternal("auto", queuedAutoStartMode, true);
      }
    },
    [
      activeAutoTriggerMode,
      clearPendingAutoStop,
      isCombatWatchRunning,
      recordingPath,
      recordingStartTime,
      settings.enableAutoRecording,
      settings.minAutoRaidRecordingSeconds,
      startRecordingInternal,
    ],
  );

  const startRecording = useCallback(async () => {
    await startRecordingInternal("manual", null);
  }, [startRecordingInternal]);

  const stopRecording = useCallback(async () => {
    await stopRecordingInternal(true);
  }, [stopRecordingInternal]);

  useEffect(() => {
    startRecordingInternalRef.current = startRecordingInternal;
  }, [startRecordingInternal]);

  useEffect(() => {
    stopRecordingInternalRef.current = stopRecordingInternal;
  }, [stopRecordingInternal]);

  useEffect(() => {
    if (!isRecording || recordingOrigin !== "auto") {
      return;
    }

    let cancelled = false;
    let consecutiveMissingWowChecks = 0;

    const checkWowProcess = async () => {
      try {
        const wowIsRunning = await invoke<boolean>("is_wow_process_running");
        if (cancelled) {
          return;
        }

        consecutiveMissingWowChecks = nextMissingWowCheckCount(
          wowIsRunning,
          consecutiveMissingWowChecks,
        );
        if (
          !shouldStopAutoRecordForMissingWow(
            consecutiveMissingWowChecks,
            isRecordingRef.current,
            recordingOriginRef.current,
            operationInFlightRef.current,
          )
        ) {
          return;
        }

        console.info("Stopping auto recording because World of Warcraft is not running");
        void stopRecordingInternal(false);
      } catch (error) {
        console.warn("Failed to check whether WoW is running:", error);
      }
    };

    void checkWowProcess();
    const intervalId = window.setInterval(checkWowProcess, WOW_PROCESS_GONE_POLL_MS);

    return () => {
      cancelled = true;
      window.clearInterval(intervalId);
    };
  }, [isRecording, recordingOrigin, stopRecordingInternal]);

  useEffect(() => {
    let isDisposed = false;

    const syncCombatWatch = async () => {
      const wowFolder = settings.wowFolder.trim();
      const shouldKeepWatchRunning = settings.enableAutoRecording || isRecording;

      if (!wowFolder || !shouldKeepWatchRunning) {
        if (isCombatWatchRunning) {
          await invoke("stop_combat_watch").catch(() => undefined);
          if (!isDisposed) {
            setIsCombatWatchRunning(false);
            setCombatWatchWowFolder(null);
          }
        }
        return;
      }

      if (isCombatWatchRunning && combatWatchWowFolder && combatWatchWowFolder !== wowFolder) {
        await invoke("stop_combat_watch").catch(() => undefined);
        if (!isDisposed) {
          setIsCombatWatchRunning(false);
          setCombatWatchWowFolder(null);
        }
      }

      try {
        const watchStarted = await ensureCombatWatchRunning();
        if (!isDisposed) {
          if (watchStarted) {
            setIsCombatWatchRunning(true);
            setCombatWatchWowFolder(wowFolder);
          } else if (isCombatWatchRunning) {
            await invoke("stop_combat_watch").catch(() => undefined);
            setIsCombatWatchRunning(false);
            setCombatWatchWowFolder(null);
          }
        }
      } catch (error) {
        console.warn("Failed to synchronize combat watch:", error);
      }
    };

    void syncCombatWatch();

    return () => {
      isDisposed = true;
    };
  }, [
    combatWatchWowFolder,
    ensureCombatWatchRunning,
    isCombatWatchRunning,
    isRecording,
    settings.enableAutoRecording,
    settings.wowFolder,
  ]);

  useEffect(() => {
    return () => {
      clearPendingAutoStop();
    };
  }, [clearPendingAutoStop]);

  return (
    <RecordingContext.Provider
      value={{
        isRecording,
        isStarting,
        isFinalizing,
        lastError,
        recordingWarning: isRecording ? playerStatus : isStarting ? null : saveWarning,
        captureWidth,
        captureHeight,
        recordingPath,
        recordingDuration,
        appStatusDetail,
        isSelectedWindowAlive,
        playbackMetadataEpoch,
        loadPlaybackMetadata,
        bumpPlaybackMetadataEpoch,
        startRecording,
        stopRecording,
      }}
    >
      {children}
    </RecordingContext.Provider>
  );
}

export function useRecording() {
  const context = useContext(RecordingContext);
  if (!context) {
    throw new Error("useRecording must be used within a RecordingProvider");
  }
  return context;
}
