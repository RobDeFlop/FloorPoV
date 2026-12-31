import { createContext, useCallback, useContext, useEffect, useRef, useState, ReactNode } from "react";
import { listen, type EventCallback, type UnlistenFn } from "@tauri-apps/api/event";
import { invoke } from "@tauri-apps/api/core";
import { useSettings } from "./SettingsContext";
import { useMarker } from "./MarkerContext";
import { useVideo } from "./VideoContext";
import { RECORDING_EVENT_TIMEOUT_MS } from "../types/settings";
import { getErrorMessage } from "../services/tauri";
import {
  convertCombatEvent,
  convertRecordingMetadataToGameEvents,
  CombatEvent,
  RecordingMetadata,
} from "../types/events";
import type { CleanupResult, RecordingSnapshot } from "../types/recording";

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

// A writer can flush footage before acceptance. That save does not own the playback timeline.
function hasAcceptedMedia(snapshot: RecordingSnapshot | null): boolean {
  return !!snapshot?.media && (snapshot.phase === "recording" || snapshot.phase === "saving");
}

const RecordingContext = createContext<RecordingContextType | undefined>(undefined);

export function RecordingProvider({ children }: { children: ReactNode }) {
  const { settings, revision, isLoading, reconcileSettings } = useSettings();
  const { addEvent, setEvents, setEncounters, setPlayers, clearEvents } = useMarker();
  const { isPlaybackFileSelected } = useVideo();
  const [snapshot, setSnapshot] = useState<RecordingSnapshot | null>(null);
  const latest = useRef<RecordingSnapshot | null>(null);
  const [commandError, setCommandError] = useState<string | null>(null);
  const starting = useRef<string | null>(null);
  const stopping = useRef<string | null>(null);
  const [stopRequest, setStopRequest] = useState<RecordingContextType["stopAction"]>(null);
  const [recordingPath, setRecordingPath] = useState<string | null>(null);
  const [recordingDuration, setRecordingDuration] = useState(0);
  const [windowGoneDetail, setWindowGoneDetail] = useState<string | null>(null);
  const [isSelectedWindowAlive, setIsSelectedWindowAlive] = useState(true);
  const [playbackMetadataEpoch, setPlaybackMetadataEpoch] = useState(0);
  const playbackMetadataRequestRef = useRef<{ filePath: string } | null>(null);
  const isStarting = snapshot?.phase === "starting";
  const isRecording = hasAcceptedMedia(snapshot);
  const isFinalizing = snapshot?.phase === "saving" || snapshot?.phase === "cancelling";
  const stopAction = snapshot?.phase === "cancelling" ? "cancelStart"
    : snapshot?.phase === "saving" ? "stopRecording" : stopRequest;
  const appStatusDetail = windowGoneDetail ?? snapshot?.watcherStatus ?? null;

  const applySnapshot = useCallback((next: RecordingSnapshot) => {
    reconcileSettings(next.settingsRevision);
    const previous = latest.current;
    if (previous && next.revision <= previous.revision) return;
    latest.current = next;
    if (next.sessionId !== previous?.sessionId || next.phase !== previous?.phase) {
      setCommandError(null);
      if (next.sessionId !== stopping.current || next.phase !== "recording") {
        stopping.current = null;
        setStopRequest(null);
      }
      if (previous?.sessionId === starting.current) starting.current = null;
    }
    if (next.media && (previous?.sessionId !== next.sessionId || !previous?.media)) {
      playbackMetadataRequestRef.current = null;
      clearEvents();
      setRecordingPath(next.media.output_path);
    }
    setSnapshot(next);
  }, [clearEvents, reconcileSettings]);

  const refresh = useCallback(async (isCurrent: () => boolean = () => true) => {
    try {
      const current = await waitForRecordingReply(
        invoke<RecordingSnapshot>("get_recording_snapshot"), "Could not check recording state.",
      );
      if (isCurrent()) applySnapshot(current);
    } catch (error) {
      console.warn("Could not check recording state:", error);
    }
  }, [applySnapshot]);

  useEffect(() => {
    let disposed = false;
    const subscriptions: UnlistenFn[] = [];
    let retry: number | undefined;
    async function subscribe<T>(name: string, handler: EventCallback<T>): Promise<void> {
      try {
        const unsubscribe = await listen<T>(name, (event) => {
          if (!disposed) handler(event);
        });
        if (disposed) unsubscribe();
        else subscriptions.push(unsubscribe);
      } catch (error) {
        console.error(`Failed to subscribe to ${name}:`, error);
      }
    }
    // Reconcile missed notifications without ever deciding to start, stop or delete.
    async function reconcile() {
      if (disposed) return;
      await refresh(() => !disposed);
      if (!disposed) retry = window.setTimeout(reconcile, 1000);
    }
    void subscribe<RecordingSnapshot>("recording-snapshot", ({ payload }) => {
      applySnapshot(payload);
    }).then(reconcile);
    void subscribe<CombatEvent>("combat-event", ({ payload }) => {
      if (hasAcceptedMedia(latest.current)) addEvent(convertCombatEvent(payload));
    });
    void subscribe<CleanupResult>("storage-cleanup", ({ payload }) => {
      console.info(`Deleted ${payload.deleted_count} old recording(s) to stay within storage limit`);
    });
    return () => {
      disposed = true;
      window.clearTimeout(retry);
      for (const unsubscribe of subscriptions) unsubscribe();
    };
  }, [addEvent, applySnapshot, refresh]);

  useEffect(() => {
    const elapsed = snapshot?.media?.elapsed_ms ?? 0;
    const start = performance.now() - elapsed;
    setRecordingDuration(Math.floor(elapsed / 1000));
    if (snapshot?.phase !== "recording" || !snapshot.media) return;
    const timer = window.setInterval(() => {
      setRecordingDuration(Math.floor((performance.now() - start) / 1000));
    }, 1000);
    return () => window.clearInterval(timer);
  }, [snapshot]);

  const startRecording = useCallback(async () => {
    if (isLoading || starting.current || (latest.current && latest.current.phase !== "idle")) return;
    const sessionId = crypto.randomUUID();
    starting.current = sessionId;
    setCommandError(null);
    try {
      await waitForRecordingReply(
        invoke("start_recording", { sessionId, settingsRevision: revision }),
        "Could not confirm the start request.",
      );
    } catch (error) {
      if (starting.current !== sessionId || stopping.current === sessionId) return;
      if (!latest.current?.sessionId || latest.current.sessionId === sessionId) {
        setCommandError(getErrorMessage(error));
        throw error;
      }
    } finally {
      if (starting.current === sessionId) starting.current = null;
      void refresh();
    }
  }, [isLoading, refresh, revision]);

  // An event can advance latest before React commits the replacement controls.
  const renderedSessionId = snapshot?.sessionId;
  const stopRecording = useCallback(async () => {
    const current = latest.current;
    if (!renderedSessionId || current?.sessionId !== renderedSessionId || stopping.current ||
      (current.phase !== "starting" && current.phase !== "recording")) return;
    const sessionId = renderedSessionId;
    stopping.current = sessionId;
    setStopRequest(current.phase === "starting" ? "cancelStart" : "stopRecording");
    setCommandError(null);
    try {
      await waitForRecordingReply(
        invoke("stop_recording", { sessionId }), "Could not confirm the stop request.",
      );
      await refresh();
    } catch (error) {
      if (stopping.current !== sessionId) return;
      setCommandError(getErrorMessage(error));
      throw error;
    } finally {
      if (stopping.current === sessionId) {
        stopping.current = null;
        setStopRequest(null);
      }
    }
  }, [refresh, renderedSessionId]);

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

  const loadPlaybackMetadata = useCallback(async (filePath: string) => {
    if (hasAcceptedMedia(latest.current) || !isPlaybackFileSelected(filePath)) {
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
      !hasAcceptedMedia(latest.current);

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

  return (
    <RecordingContext.Provider
      value={{
        isRecording,
        isStarting,
        isFinalizing,
        stopAction,
        lastError: commandError ?? snapshot?.lastError ?? null,
        recordingWarning: snapshot?.phase === "recording" ? snapshot.playerStatus : null,
        captureWidth: snapshot?.media?.width ?? 0,
        captureHeight: snapshot?.media?.height ?? 0,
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
