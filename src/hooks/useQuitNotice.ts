import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { useEffect, useState } from "react";
import { flushSync } from "react-dom";
import { waitForRecordingReply } from "../services/tauri";

const LIVENESS_GRACE_MS = 5000;

export enum QuitChoice {
  StayOpen = "StayOpen",
  QuitAnyway = "QuitAnyway",
}

type NoticeEvent =
  | { kind: "Request" | "Withdraw"; attemptId: number }
  | { kind: "Probe"; attemptId: number; probe: number };

type Response =
  | { kind: "Check" | "Presented" | "Withdrawn" }
  | { kind: "Alive"; probe: number }
  | { kind: "Reply"; choice: QuitChoice };

interface QuitNotice {
  attemptId: number;
  presented: () => void;
  reply: (choice: QuitChoice) => void;
}

export function useQuitNotice(): QuitNotice | null {
  const [notice, setNotice] = useState<QuitNotice | null>(null);

  useEffect(() => {
    let disposed = false;
    let unsubscribe: UnlistenFn | undefined;
    let retired = 0;
    let showing = 0;
    let presentation: Promise<boolean> | undefined;
    let decided = false;
    let timer: number | undefined;

    function withdraw(id: number) {
      retired = Math.max(retired, id);
      if (showing && showing <= retired) {
        window.clearInterval(timer);
        showing = 0;
        flushSync(() => setNotice(null));
      }
    }

    async function acknowledgeWithdrawal(attemptId: number) {
      // A retry can reach a reloaded renderer or follow an earlier local dismissal.
      // Rust may uncover the WebView only after the dialog is out of the DOM.
      try {
        const response: Response = { kind: "Withdrawn" };
        await invoke("quit_notice_response", { attemptId, response });
      } catch (error) {
        console.warn("Could not acknowledge quit notice withdrawal:", error);
      }
    }

    function stale(id: number) {
      return disposed || id <= retired || id < showing;
    }

    async function respond(attemptId: number, response: Response): Promise<boolean> {
      if (stale(attemptId)) return false;
      try {
        const current = await waitForRecordingReply(
          invoke<boolean>("quit_notice_response", { attemptId, response }),
          "Quit notice response timed out.", LIVENESS_GRACE_MS,
        );
        if (stale(attemptId)) return false;
        if (current === true) return true;
        withdraw(attemptId);
        void acknowledgeWithdrawal(attemptId);
      } catch (error) {
        console.warn("Could not reconcile quit notice:", error);
      }
      return false;
    }

    async function reply(id: number, choice: QuitChoice) {
      if (decided || showing !== id) return;
      decided = true;
      window.clearInterval(timer);
      const acknowledged = presentation;
      if (acknowledged) flushSync(() => setNotice(null));
      else setNotice(null); // showModal failed during layout.

      // A click can be queued behind a renderer stall. Keep the attempt ID for
      // validation, not the dialog. Neither a probe nor a late check may reopen it.
      if (choice === QuitChoice.QuitAnyway && await acknowledged &&
          await respond(id, { kind: "Check" }) && await respond(id, { kind: "Reply", choice })) {
        withdraw(id);
        return;
      }
      // Never replay permission on an uncertain IPC result. Rust checks the ID
      // and expiry on a safe reply too, without waiting for presentation.
      await respond(id, { kind: "Reply", choice: QuitChoice.StayOpen });
      if (!disposed) withdraw(id);
    }

    async function reconcile() {
      const id = showing;
      if (!id || decided) return;
      if (!await respond(id, { kind: "Check" }) && !stale(id)) withdraw(id);
    }

    async function receive(event: NoticeEvent) {
      const id = event.attemptId;
      if (disposed) return;
      if (event.kind === "Withdraw") {
        withdraw(id);
        await acknowledgeWithdrawal(id);
        return;
      }
      if (id <= retired) return;
      if (showing === id) {
        if (event.kind === "Probe" && presentation && !decided) {
          void respond(id, { kind: "Alive", probe: event.probe });
        }
        return;
      }
      // A probe can recover a missed request or a reload. Never display a queued
      // request solely on the strength of the event or a late check result.
      const started = performance.now();
      if (!await respond(id, { kind: "Check" }) || stale(id) || showing === id) return;
      if (performance.now() - started >= LIVENESS_GRACE_MS) return;
      if (showing) withdraw(showing);
      showing = id;
      decided = false;
      presentation = undefined;
      setNotice({
        attemptId: id,
        presented: () => {
          if (showing !== id || presentation || decided) return;
          presentation = respond(id, { kind: "Presented" });
        },
        reply: (choice) => { void reply(id, choice); },
      });
      // Reconcile even if withdrawal was lost and the owner never lost focus.
      timer = window.setInterval(reconcile, LIVENESS_GRACE_MS);
    }

    async function subscribe() {
      try {
        const stop = await listen<NoticeEvent>("quit-unsaved-notices", ({ payload }) => {
          void receive(payload);
        }, { target: { kind: "WebviewWindow", label: "main" } });
        if (disposed) stop();
        else unsubscribe = stop;
      } catch (error) {
        console.warn("Could not subscribe to quit notices:", error);
      }
    }
    void subscribe();
    window.addEventListener("focus", reconcile);
    document.addEventListener("visibilitychange", reconcile);
    return () => {
      disposed = true;
      window.clearInterval(timer);
      window.removeEventListener("focus", reconcile);
      document.removeEventListener("visibilitychange", reconcile);
      unsubscribe?.();
    };
  }, []);

  return notice;
}
