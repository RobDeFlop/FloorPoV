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
  stopAction: "cancelStart" | "stopRecording" | null;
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
  phase: "preparing" | "sent" | "accepted";
  cancelPreparation?: () => void;
  reconcile?: () => void;
  mode: AutoTriggerMode | null;
}

interface CombatWatch {
  folder: string;
  started: Promise<void>;
  stopping?: Promise<void>;
}

async function waitForRecordingReply<T>(reply: Promise<T>, timeoutMessage: string): Promise<T> {
  let timeout: number | undefined;
  try {
    return await Promise.race([
      reply,
      new Promise<never>((_, reject) => {
        timeout = window.setTimeout(
          () => reject(new Error(timeoutMessage)), RECORDING_EVENT_TIMEOUT_MS,
        );
      }),
    ]);
  } finally {
    window.clearTimeout(timeout);
  }
}

function requestStop(attempt: RecordingAttempt): Promise<string> {
  return waitForRecordingReply(
    invoke<string>("stop_recording", { sessionId: attempt.id }),
    "Could not confirm the stop request.",
  );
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
  const [stopAction, setStopAction] = useState<RecordingContextType["stopAction"]>(null);
  const pendingStart = useRef<RecordingAttempt | null>(null);
  const session = useRef<RecordingAttempt | null>(null);
  const [acceptedSessionId, setAcceptedSessionId] = useState<string | null>(null);
  const scopedEvents = useRef(false);
  const missedStop = useRef(false);
  const stopWaiters = useRef<Partial<Record<"stopped" | "finalized", (received?: boolean) => void>>>({});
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
  // Native watch lifetime spans sessions, including an outstanding start or stop reply.
  const combatWatch = useRef<CombatWatch | null>(null);
  const [runningWatch, setRunningWatch] = useState<CombatWatch | null>(null);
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

  const clearLiveRecording = useCallback(() => {
    clearPendingAutoStop();
    setPlayerStatus(null);
    setIsRecording(false);
    isRecordingRef.current = false;
    setRecordingStartTime(null);
    setRecordingOrigin(null);
    recordingOriginRef.current = null;
    setActiveAutoTriggerMode(null);
    activeAutoTriggerModeRef.current = null;
  }, [clearPendingAutoStop]);

  const stopped = useCallback(() => {
    stopWaiters.current.stopped?.();
    if (session.current?.cancelled) setStopAction(null);
    session.current = null;
    setAcceptedSessionId(null);
    clearLiveRecording();
    setIsFinalizing(false);
    if (pendingStart.current) {
      pendingStart.current.cancelled = true;
      pendingStart.current = null;
      operationInFlightRef.current = false;
      setIsStarting(false);
    }
  }, [clearLiveRecording]);

  // Never query before native acceptance: an idle reply could precede startup.
  // Explicit Stop owns its event wait; idle is not evidence of a complete save.
  useEffect(() => {
    const attempt = session.current;
    if (!attempt || attempt.id !== acceptedSessionId || isStarting) return;
    let obsolete = false;
    let checking = false;
    let retry: number | undefined;
    const current = () => !obsolete && session.current === attempt;
    async function reconcile() {
      if (!current() || checking) return;
      window.clearTimeout(retry);
      if (!stopWaiters.current.stopped) {
        checking = true;
        try {
          const pending = await waitForRecordingReply(
            invoke<boolean>("recording_session_pending"), "Could not check recording completion.",
          );
          if (current() && !stopWaiters.current.stopped && pending === false) {
            missedStop.current = true;
            stopped();
            return;
          }
        } catch {
          if (current()) console.warn("Could not check recording completion.");
        } finally {
          checking = false;
        }
      }
      if (current()) retry = window.setTimeout(reconcile, 1000);
    }
    attempt.reconcile = reconcile;
    if (isFinalizing) void reconcile();
    else retry = window.setTimeout(reconcile, 1000);
    return () => {
      obsolete = true;
      attempt.reconcile = undefined;
      window.clearTimeout(retry);
    };
  }, [acceptedSessionId, isFinalizing, isStarting, stopped]);

  const stopCombatWatch = useCallback((watch: CombatWatch) => {
    if (!watch.stopping) {
      watch.stopping = (async () => {
        try {
          await watch.started;
        } catch {
          // A rejected start released its slot without installing a watch.
          return;
        }
        try {
          await invoke("stop_combat_watch");
          combatWatch.current = null;
          setRunningWatch(null);
        } catch (error) {
          watch.stopping = undefined;
          throw error;
        }
      })();
    }
    return watch.stopping;
  }, []);

  const ensureCombatWatchRunning = useCallback(async (isCurrent: () => boolean) => {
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
    if (!isCurrent()) return false;
    if (!wowFolderIsValid) {
      if (settings.enableAutoRecording) {
        setAutoRecordingConfigDetail("Auto recording: WoW folder is invalid.");
      }
      return false;
    }

    const existing = combatWatch.current;
    if (existing) {
      try {
        await existing.started;
        return isCurrent() && !existing.stopping && existing.folder === wowFolder;
      } catch {
        // A failed start from an earlier owner cannot fail the new recording.
        if (!isCurrent()) return false;
      }
    }
    const watch: CombatWatch = {
      folder: wowFolder, started: invoke<void>("start_combat_watch", { wowFolder }),
    };
    combatWatch.current = watch;
    try {
      await watch.started;
      setRunningWatch(watch);
    } catch (error) {
      combatWatch.current = null;
      throw error;
    }
    return isCurrent() && !watch.stopping;
  }, [settings.enableAutoRecording, settings.wowFolder]);

  const waitForEvent = (kind: "stopped" | "finalized"): Promise<boolean> => {
    const waiters = stopWaiters.current;
    return new Promise((resolve) => {
      const timeout = window.setTimeout(() => resolve(false), RECORDING_EVENT_TIMEOUT_MS);
      waiters[kind] = (received = true) => {
        window.clearTimeout(timeout);
        resolve(received);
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

  // Rust monitors live capture. Startup cancellation shows the target even before Stop replies.
  const pauseWindowChecks = isRecording && stopAction !== "cancelStart";
  useEffect(() => {
    const hwnd = settings.captureWindowHwnd;
    const title = settings.captureWindowTitle;
    if (pauseWindowChecks || settings.captureSource !== "window" || !hwnd) {
      setWindowGoneDetail(null);
      setIsSelectedWindowAlive(true);
      return;
    }

    let cancelled = false;
    let nextCheckId = 0;
    let lastAppliedCheckId = 0;

    const checkWindowAlive = async () => {
      if (cancelled) return;
      const checkId = ++nextCheckId;
      try {
        const windows = await invoke<{ hwnd: string; title: string; identity: string }[]>("list_capture_windows");
        // Slow replies still count unless a newer check already updated the target.
        if (cancelled || checkId < lastAppliedCheckId) return;

        const exactMatch = windows.some((w) => w.hwnd === hwnd && w.title === title &&
          (!settings.captureWindowIdentity || w.identity === settings.captureWindowIdentity));
        lastAppliedCheckId = checkId;
        if (exactMatch) {
          setIsSelectedWindowAlive(true);
          setWindowGoneDetail(null);
          return;
        }

        setIsSelectedWindowAlive(false);
        setWindowGoneDetail("Choose the recording window again in Settings.");
      } catch (error) {
        if (!cancelled) console.warn("Failed to check if selected window is still running:", error);
      }
    };

    void checkWindowAlive();
    const intervalId = window.setInterval(checkWindowAlive, 3000);

    return () => {
      cancelled = true;
      window.clearInterval(intervalId);
    };
  }, [
    pauseWindowChecks, settings.captureSource, settings.captureWindowHwnd,
    settings.captureWindowTitle, settings.captureWindowIdentity,
  ]);

  useEffect(() => {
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
      // After recovery even the first untagged terminal events may belong to an old pull.
      if (scopedEvents.current || missedStop.current || session.current?.cancelled) {
        session.current?.reconcile?.();
      } else if (isRecordingRef.current || stopWaiters.current.stopped) stopped();
    });
    const unlistenRecordingFinalized = listen("recording-finalized", () => {
      if (!scopedEvents.current && !missedStop.current && session.current) {
        stopWaiters.current.finalized?.();
      }
    });
    const unlistenRecordingWarning = listen<string>("recording-warning", ({ payload }) => {
      if (scopedEvents.current) return;
      if (!LEGACY_PLAYER_STATUSES.has(payload)) setSaveWarning(payload);
      else if (!missedStop.current) status(payload);
    });
    const unlistenRecordingWarningCleared = listen("recording-warning-cleared", () => {
      if (!scopedEvents.current && !missedStop.current) status(null);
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
      if (session.current?.cancelled) return;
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
  }, [addEvent, clearPendingAutoStop, settings.enableAutoRecording, stopped]);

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
      const previous = session.current;
      if (operationInFlightRef.current || isRecordingRef.current || previous?.cancelled) {
        return;
      }

      const attempt: RecordingAttempt = {
        id: crypto.randomUUID(), phase: "preparing", cancelled: false, mode: autoTriggerMode,
      };
      operationInFlightRef.current = true;
      // A failed Stop can retain a restart for its own retry, never for a new session.
      pendingAutoStartModeRef.current = null;
      session.current = attempt;
      pendingStart.current = attempt;
      setIsStarting(true);
      setLastError(null);
      setPlayerStatus(null);
      // A queued restart can run on either side of the previous save warning.
      if (!queuedRestart) setSaveWarning(null);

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

        // Rust attaches any existing watch at media start, without comparing folders.
        const watch = combatWatch.current;
        if (watch && (watch.stopping || watch.folder !== settings.wowFolder.trim())) {
          const prepareWatch = async () => {
            if (previous && (await invoke<boolean>("recording_session_pending")) !== false) {
              throw new Error("Recording already in progress");
            }
            if (session.current === attempt && !attempt.cancelled) await stopCombatWatch(watch);
          };
          const cancelled = new Promise<void>((resolve) => { attempt.cancelPreparation = resolve; });
          await waitForRecordingReply(
            Promise.race([prepareWatch(), cancelled]), "Could not confirm the combat watch stopped.",
          );
          attempt.cancelPreparation = undefined;
          if (session.current !== attempt || attempt.cancelled) return;
        }
        attempt.phase = "sent";
        const result = await invoke<RecordingStartedPayload>("start_recording", {
          sessionId: attempt.id,
          settings: recordingSettings,
          outputFolder: settings.outputFolder,
          maxStorageBytes: settings.maxStorageGB * 1024 * 1024 * 1024,
        });

        if (session.current !== attempt) return;
        attempt.phase = "accepted";
        setAcceptedSessionId(attempt.id);
        if (attempt.cancelled) {
          setIsFinalizing(true);
          setIsStarting(false);
          try {
            // A pre-acceptance Stop can miss the gate, even with a nonempty reply.
            await requestStop(attempt);
            return;
          } catch (error) {
            if (session.current !== attempt) return;
            // Keep a live session stoppable if the cancellation signal failed.
            attempt.cancelled = false;
            setStopAction(null);
            setLastError(getErrorMessage(error));
          }
        }
        clearEvents();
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

        const watchStarted = await ensureCombatWatchRunning(
          () => session.current === attempt && !attempt.cancelled,
        );
        if (watchStarted && session.current === attempt && !attempt.cancelled) {
          await invoke("set_combat_watch_recording_output", {
            recordingOutputPath: result.output_path,
          });
        }
      } catch (error) {
        if (session.current !== attempt) return;
        if (attempt.cancelled) return;
        setPlayerStatus(null);
        console.error("Failed to start recording:", error);
        setLastError(getErrorMessage(error));
        if (attempt.phase === "accepted") {
          // A watch setup failure after acceptance still requires publication.
          attempt.cancelled = true;
          setStopAction("cancelStart");
          try {
            await requestStop(attempt);
            if (session.current === attempt) {
              clearLiveRecording();
              setIsFinalizing(true);
            }
          } catch {
            if (session.current !== attempt) return;
            attempt.cancelled = false;
            setStopAction(null);
            console.warn("Could not stop recording after combat watch setup failed.");
          }
        }
        if (origin === "manual") throw error;
      } finally {
        if (pendingStart.current === attempt) {
          if (attempt.phase !== "accepted") {
            session.current = previous;
            setStopAction(null);
            previous?.reconcile?.();
          }
          if (attempt.cancelled) setPlayerStatus(null);
          pendingStart.current = null;
          setIsStarting(false);
          operationInFlightRef.current = false;
        }
      }
    },
    [
      clearEvents,
      clearLiveRecording,
      ensureCombatWatchRunning,
      stopCombatWatch,
      settings.wowFolder,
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
      if (attempt) {
        if (attempt.cancelled) return;
        attempt.cancelled = true;
        setStopAction("cancelStart");
        pendingAutoStartModeRef.current = null;
        clearPendingAutoStop();
        if (attempt.phase === "preparing") {
          attempt.cancelPreparation?.();
          return;
        }
        if (attempt.phase === "sent") {
          // The start reply owns the outcome. Neither a late acknowledgement nor
          // a failed early signal can undo cancellation after acceptance.
          void requestStop(attempt).catch(() => {
            if (session.current === attempt) console.warn("Could not cancel recording startup.");
          });
          return;
        }
        try {
          await requestStop(attempt);
          if (session.current === attempt) {
            clearLiveRecording();
            setIsFinalizing(true);
          }
        } catch (error) {
          if (session.current !== attempt) return;
          attempt.cancelled = false;
          setStopAction(null);
          setLastError(getErrorMessage(error));
        }
        return;
      }
      const current = session.current;
      if (!current || operationInFlightRef.current || !isRecordingRef.current || current.cancelled) {
        return;
      }

      if (isManualStop) {
        setStopAction("stopRecording");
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

        await requestStop(current);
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
          missedStop.current = true;
          setIsFinalizing(session.current !== null);
        }
        clearLiveRecording();
      } catch (error) {
        setIsFinalizing(false);
        console.error("Failed to stop recording:", error);
        setLastError(getErrorMessage(error));
        if (isManualStop) throw error;
        return;
      } finally {
        if (isManualStop) setStopAction(null);
        stopWaiters.current.stopped?.(false);
        stopWaiters.current.finalized?.(false);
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
      clearLiveRecording,
      clearPendingAutoStop,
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
    // Startup owns binding. Until native completion, Rust still needs that watch
    // to flush metadata and propagate any write failure to the save result.
    if (isStarting || acceptedSessionId || session.current) return;
    const wowFolder = settings.wowFolder.trim();
    if (runningWatch) {
      if (!settings.enableAutoRecording || runningWatch.folder !== wowFolder) {
        void stopCombatWatch(runningWatch).catch(() => console.warn("Could not stop the combat watch."));
      }
      return;
    }
    if (settings.enableAutoRecording && wowFolder) {
      let obsolete = false;
      void ensureCombatWatchRunning(() => !obsolete && !session.current).catch((error) => {
        console.warn("Failed to synchronize combat watch:", error);
      });
      return () => { obsolete = true; };
    }
  }, [
    acceptedSessionId,
    runningWatch,
    ensureCombatWatchRunning,
    isStarting,
    settings.enableAutoRecording,
    settings.wowFolder,
    stopCombatWatch,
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
        stopAction,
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
