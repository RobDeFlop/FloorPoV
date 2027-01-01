import { RECORDING_EVENT_TIMEOUT_MS } from "../types/settings";

export async function waitForRecordingReply<T>(
  reply: Promise<T>,
  timeoutMessage: string,
  timeoutMs = RECORDING_EVENT_TIMEOUT_MS,
): Promise<T> {
  let timeout: number | undefined;
  try {
    return await Promise.race([
      reply,
      new Promise<never>((_, reject) => {
        timeout = window.setTimeout(
          () => reject(new Error(timeoutMessage)), timeoutMs,
        );
      }),
    ]);
  } finally {
    window.clearTimeout(timeout);
  }
}

export function getErrorMessage(error: unknown): string {
  if (typeof error === "string") {
    return error;
  }

  if (error && typeof error === "object") {
    const maybeMessage = (error as { message?: unknown }).message;
    if (typeof maybeMessage === "string") {
      return maybeMessage;
    }

    const maybeError = (error as { error?: unknown }).error;
    if (typeof maybeError === "string") {
      return maybeError;
    }
  }

  return String(error);
}
