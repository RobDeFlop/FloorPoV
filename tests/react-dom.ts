import { clearMocks } from "@tauri-apps/api/mocks";
import { Window } from "happy-dom";
import { act } from "react";
import { createRoot } from "react-dom/client";

export function settingsBootstrap(command: string, _args: unknown, settings: object = {}) {
  switch (command) {
    case "get_recording_settings": return { revision: 0, settings: { outputFolder: "recordings", ...settings } };
    case "allow_recordings_folder": return;
    default: throw new Error(`Unexpected command: ${command}`);
  }
}

export function createTestDom({ isTauri = false } = {}) {
  const dom = new Window();
  const globals = {
    window: dom,
    document: dom.document,
    HTMLElement: dom.HTMLElement,
    Node: dom.Node,
    IS_REACT_ACT_ENVIRONMENT: true,
    ...(isTauri ? { isTauri } : {}),
  };
  const descriptors = Object.getOwnPropertyDescriptors(globalThis);
  for (const [name, value] of Object.entries(globals)) {
    Object.defineProperty(globalThis, name, { value, configurable: true, writable: true });
  }
  const root = createRoot(document.body);
  async function dispose(): Promise<void> {
    try {
      await act(async () => root.unmount());
    } finally {
      try {
        clearMocks();
        await dom.happyDOM.close();
      } finally {
        for (const name of Object.keys(globals)) {
          const descriptor = descriptors[name];
          if (descriptor) Object.defineProperty(globalThis, name, descriptor);
          else Reflect.deleteProperty(globalThis, name);
        }
      }
    }
  }
  return { dom, root, dispose };
}
