// src/types/recording.ts
export interface RecordingStartedPayload {
  output_path: string;
  elapsed_ms: number;
  width: number;
  height: number;
}

export interface CaptureWindowInfo {
  hwnd: string;
  title: string;
  process_name: string | null;
  identity: string | null;
}

export interface AvailableVideoEncoder {
  value: string;
  label: string;
}

export interface CleanupResult {
  deleted_count: number;
  freed_bytes: number;
  deleted_files: string[];
}

export interface RecordingInfo {
  filename: string;
  file_path: string;
  size_bytes: number;
  created_at: number;
  zone_name?: string;
  encounter_name?: string;
  encounter_category?: string;
  key_level?: number;
  incomplete_video?: boolean;
  missing_combat_metadata?: boolean;
}

export type RecordingOrigin = "manual" | "auto";
export type AutoTriggerMode = "mythicPlus" | "raid" | "pvp";

export interface RecordingSnapshot {
  settingsRevision: number;
  revision: number;
  sessionId: string | null;
  phase: "idle" | "starting" | "recording" | "cancelling" | "saving";
  origin: RecordingOrigin | null;
  mode: AutoTriggerMode | null;
  pendingStart: AutoTriggerMode | null;
  graceRemainingMs: number | null;
  media: RecordingStartedPayload | null;
  playerStatus: string | null;
  watcherStatus: string | null;
  lastError: string | null;
}

export interface SaveNoticeSnapshot {
  revision: number;
  attempts: MissingVideo[];
}

export interface MissingVideo {
  id: number;
  details: {
    time_unix_ms: number | null;
    activity: string | null;
    reason: "DiskFull" | "AccessDenied" | "DriveDisconnected" | "AlreadyExists" | null;
  };
}
