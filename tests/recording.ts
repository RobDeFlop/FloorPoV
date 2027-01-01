import { emit } from "@tauri-apps/api/event";
import type { RecordingSnapshot } from "../src/types/recording";

export function recordingFeed() {
  let snapshot: RecordingSnapshot = {
    revision: 0, settingsRevision: 0, sessionId: null, phase: "idle", origin: null, mode: null,
    pendingStart: null, graceRemainingMs: null, media: null, playerStatus: null,
    watcherStatus: null, lastError: null,
  };
  return {
    read: () => snapshot,
    async update(phase: RecordingSnapshot["phase"], fields: Partial<RecordingSnapshot> = {}) {
      const live = phase === "recording" || phase === "saving";
      snapshot = {
        ...snapshot, revision: snapshot.revision + 1, phase,
        sessionId: phase === "idle" ? null : snapshot.sessionId,
        origin: phase === "idle" ? null : "manual",
        media: live ? { output_path: "clip.mp4", elapsed_ms: 0, width: 640, height: 360 } : null,
        playerStatus: null, lastError: null, ...fields,
      };
      await emit("recording-snapshot", snapshot);
    },
  };
}
