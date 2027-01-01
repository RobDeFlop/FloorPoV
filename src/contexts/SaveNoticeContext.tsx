import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import {
  createContext, useCallback, useContext, useEffect, useRef, useState, type ReactNode, type RefObject,
} from "react";
import { waitForRecordingReply } from "../services/tauri";
import type { MissingVideo, SaveNoticeSnapshot } from "../types/recording";

export interface AttemptAnchor {
  attempts: MissingVideo[];
  index: number;
  offset: number;
}

type NoticeAction = { kind: "retry" } | {
  kind: "dismiss";
  batch: Set<number>;
  reconciling: boolean;
};

interface SaveNotices {
  snapshot: SaveNoticeSnapshot | null;
  anchor: RefObject<AttemptAnchor | null>;
  readFailed: boolean;
  dismissFailed: boolean;
  pending: NoticeAction["kind"] | null;
  retry: () => void;
  dismiss: (ids: number[]) => void;
}

const SaveNoticeContext = createContext<SaveNotices | null>(null);

export function useSaveNotices(): SaveNotices | null {
  return useContext(SaveNoticeContext);
}

export function SaveNoticeProvider({ children }: { children: ReactNode }) {
  const [snapshot, setSnapshot] = useState<SaveNoticeSnapshot | null>(null);
  const anchor = useRef<AttemptAnchor | null>(null);
  const [readFailed, setReadFailed] = useState(false);
  const [failedBatch, setFailedBatch] = useState<Set<number> | null>(null);
  const dismissFailed = Boolean(failedBatch && snapshot?.attempts.some(({ id }) => failedBatch.has(id)));
  const [pending, setPending] = useState<SaveNotices["pending"]>(null);
  const action = useRef<NoticeAction | null>(null);
  const confirmed = useRef<SaveNoticeSnapshot | null>(null);
  const expectedRevision = useRef(-1);
  const latestRead = useRef(0);
  const reading = useRef(false);

  const finish = useCallback(() => {
    action.current = null;
    setPending(null);
  }, []);

  const accept = useCallback((next: SaveNoticeSnapshot) => {
    if (next.revision < expectedRevision.current) return false;
    expectedRevision.current = next.revision;
    if (confirmed.current?.revision !== next.revision) {
      confirmed.current = next;
      if (!next.attempts.length) anchor.current = null;
      setSnapshot(next);
    }
    setReadFailed(false);
    const current = action.current;
    if (current?.kind === "retry") finish();
    if (current?.kind === "dismiss") {
      const retained = confirmed.current.attempts.some(({ id }) => current.batch.has(id));
      // A concurrent arrival can precede the dismissal. Only absence proves success early.
      if (!retained) finish();
      else if (current.reconciling) {
        setFailedBatch(current.batch);
        finish();
      }
    }
    return true;
  }, [finish]);

  const read = useCallback(async () => {
    const request = ++latestRead.current;
    reading.current = true;
    try {
      const next = await waitForRecordingReply(
        invoke<SaveNoticeSnapshot>("get_save_notices"), "Save notice read timed out.",
      );
      if (request !== latestRead.current || accept(next)) return;
      if (!action.current && confirmed.current?.revision === expectedRevision.current) return;
      throw new Error("Save notice read predates the latest notification.");
    } catch (error) {
      if (request !== latestRead.current) return;
      console.warn("Could not load save notices:", error);
      const current = action.current;
      if (current?.kind === "dismiss" && !current.reconciling) return;
      setReadFailed(true);
      if (current?.kind === "dismiss") setFailedBatch(current.batch);
      if (current) finish();
    } finally {
      if (request === latestRead.current) reading.current = false;
    }
  }, [accept, finish]);

  useEffect(() => {
    let disposed = false;
    const reconnect = () => {
      if (!action.current && !reading.current) void read();
    };
    let unsubscribe: UnlistenFn | undefined;
    let timer: number | undefined;
    async function subscribe() {
      const stop = await listen<number | null>("save-warnings-changed", ({ payload }) => {
        if (disposed) return;
        if (payload !== null) {
          if (payload <= expectedRevision.current) return;
          expectedRevision.current = payload;
        }
        void read();
      });
      if (disposed) stop();
      else unsubscribe = stop;
    }
    async function connect() {
      try {
        await waitForRecordingReply(subscribe(), "Save warning subscription timed out.");
      } catch (error) {
        console.warn("Save warning subscription failed:", error);
      }
      if (disposed) return;
      reconnect();
      window.addEventListener("focus", reconnect);
      // A missed notification must not strand either the sidebar or a pre-verification row.
      timer = window.setInterval(reconnect, 5000);
    }
    void connect();
    return () => {
      disposed = true;
      action.current = null;
      latestRead.current++;
      reading.current = false;
      window.clearInterval(timer);
      window.removeEventListener("focus", reconnect);
      unsubscribe?.();
    };
  }, [read]);

  function retry() {
    if (action.current) return;
    action.current = { kind: "retry" };
    setPending("retry");
    void read();
  }

  async function dismiss(ids: number[]) {
    if (action.current || readFailed || !ids.length) return;
    const current: NoticeAction = { kind: "dismiss", batch: new Set(ids), reconciling: false };
    action.current = current;
    setPending("dismiss");
    setFailedBatch(null);
    latestRead.current++;
    reading.current = false;
    try {
      const result = await waitForRecordingReply(
        invoke<SaveNoticeSnapshot>("dismiss_save_notices", { ids }), "Dismissal timed out.",
      );
      if (action.current !== current) return;
      current.reconciling = true;
      if (accept(result)) {
        latestRead.current++;
        reading.current = false;
        return;
      }
    } catch (error) {
      if (action.current !== current) return;
      console.warn("Could not confirm save notice dismissal:", error);
    }
    current.reconciling = true;
    await read();
  }

  return (
    <SaveNoticeContext.Provider value={{
      snapshot, anchor, readFailed, dismissFailed, pending, retry, dismiss,
    }}>
      {children}
    </SaveNoticeContext.Provider>
  );
}
