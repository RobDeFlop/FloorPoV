import { afterEach, beforeEach, expect, test } from "bun:test";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { Window } from "happy-dom";
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { SettingsProvider } from "../../contexts/SettingsContext";
import { WclUploadProvider } from "../../contexts/WclUploadContext";
import { DEFAULT_SETTINGS } from "../../types/settings";
import { WarcraftLogsUploadPage } from "./WarcraftLogsUploadPage";

const signedOut = {
  status: "signedOut",
  authenticatedEmail: null,
  userName: null,
  savedEmail: null,
  hasAnySavedCredentials: false,
  hasSavedCredentialsForEmail: false,
};
const authenticated = {
  status: "authenticated",
  authenticatedEmail: "saved@example.com",
  userName: "Saved account",
  savedEmail: "saved@example.com",
  hasAnySavedCredentials: true,
  hasSavedCredentialsForEmail: true,
};

let dom: Window;
let root: Root;
let restoreGlobals: () => void;

beforeEach(() => {
  dom = new Window();
  const globals = { window: dom, document: dom.document, IS_REACT_ACT_ENVIRONMENT: true };
  const descriptors = Object.getOwnPropertyDescriptors(globalThis);
  for (const [name, value] of Object.entries(globals)) {
    Object.defineProperty(globalThis, name, { value, configurable: true, writable: true });
  }
  restoreGlobals = () => {
    for (const name of Object.keys(globals)) {
      const descriptor = descriptors[name];
      if (descriptor) Object.defineProperty(globalThis, name, descriptor);
      else Reflect.deleteProperty(globalThis, name);
    }
  };
  root = createRoot(document.body);
});

afterEach(async () => {
  try {
    await act(async () => root.unmount());
    clearMocks();
    await dom.happyDOM.close();
  } finally {
    restoreGlobals();
  }
});

async function mountPage(authCommands: (command: string) => unknown) {
  mockIPC((command, args) => {
    switch (command) {
      case "get_wcl_live_upload_state": return { isRunning: false };
      case "get_default_output_folder": return "recordings";
      case "plugin:store|load": return 1;
      case "plugin:store|get": {
        switch ((args as { key: string }).key) {
          case "recording-settings": return [{ ...DEFAULT_SETTINGS, markerHotkey: "none" }, true];
          case "fork-in-app-updates-v1": return [true, true];
          default: return [false, true];
        }
      }
      case "allow_recordings_folder":
      case "plugin:store|set":
      case "plugin:store|save": return undefined;
      default: return authCommands(command);
    }
  }, { shouldMockEvents: true });
  await act(async () => root.render(createElement(SettingsProvider, null,
    createElement(WclUploadProvider, null, createElement(WarcraftLogsUploadPage)),
  )));
}

function findButton(label: string): HTMLButtonElement | undefined {
  return [...document.querySelectorAll("button")].find((button) => button.textContent === label);
}

test("Forget disables login, sign out, and repeat clicks until credentials are cleared", async () => {
  const forget = Promise.withResolvers<typeof signedOut>();
  let forgetCalls = 0;
  await mountPage((command) => {
    switch (command) {
      case "get_wcl_auth_status": return forgetCalls ? forget.promise : authenticated;
      case "fetch_wcl_guilds": return { email: authenticated.authenticatedEmail, guilds: [] };
      case "clear_wcl_saved_login":
        forgetCalls += 1;
        return forget.promise;
      default: throw new Error(`Unexpected command: ${command}`);
    }
  });

  const forgetButton = findButton("Forget saved login")!;
  expect(forgetButton.disabled).toBe(false);
  expect(findButton("Log in")?.disabled).toBe(false);
  await act(async () => forgetButton.click());
  expect(forgetButton.disabled).toBe(true);
  expect(findButton("Log in")?.disabled).toBe(true);
  expect(findButton("Sign out")?.disabled).toBe(true);
  await act(async () => forgetButton.click());
  expect(forgetCalls).toBe(1);
  await act(async () => forget.resolve(signedOut));
  expect(findButton("Forget saved login")).toBeUndefined();
  expect(findButton("Sign out")).toBeUndefined();
});
