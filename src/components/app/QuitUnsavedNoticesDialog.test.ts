import { afterEach, beforeEach, expect, test } from "bun:test";
import { emit } from "@tauri-apps/api/event";
import { mockIPC } from "@tauri-apps/api/mocks";
import { act, createElement, Fragment } from "react";
import { createTestDom } from "../../../tests/react-dom";
import { SettingsSelect } from "../settings/SettingsSelect";
import { DeleteConfirmDialog } from "../ui/DeleteConfirmDialog";
import { WclActivitySelectionModal } from "../warcraftlogs/WclActivitySelectionModal";
import { QuitUnsavedNoticesDialog } from "./QuitUnsavedNoticesDialog";

interface Message {
  attemptId: number;
  response: { kind: string; probe?: number; choice?: string };
}

let fixture: ReturnType<typeof createTestDom>;
let messages: Message[];
let respond: (message: Message) => boolean | Promise<boolean>;
let underlyingCancels: number;
let deletes: number;

function createRenderer() {
  fixture = createTestDom();
  mockIPC((command, args) => {
    if (command !== "quit_notice_response") throw new Error(command);
    const message = args as unknown as Message;
    messages.push(message);
    return respond(message);
  }, { shouldMockEvents: true });
}

beforeEach(() => {
  messages = [];
  underlyingCancels = 0;
  deletes = 0;
  respond = () => true;
  createRenderer();
});
afterEach(() => fixture.dispose());

async function mount(overlay = false) {
  await act(async () => fixture.root.render(createElement(Fragment, null,
    overlay && createElement(DeleteConfirmDialog, {
      title: "Delete?", description: "Test", isDeleting: false,
      onCancel: () => { underlyingCancels++; }, onConfirm: () => { deletes++; },
    }),
    createElement(QuitUnsavedNoticesDialog),
  )));
}

async function send(kind: string, attemptId = 1, probe?: number) {
  await act(async () => emit("quit-unsaved-notices", { kind, attemptId, probe }));
}

function dialog() {
  return document.querySelector<HTMLDialogElement>('dialog[role="alertdialog"]');
}

function buttons() {
  const [close, stay, quit] = dialog()!.querySelectorAll<HTMLButtonElement>("button");
  return { close, stay, quit };
}

function key(key: string, options: KeyboardEventInit = {}) {
  const event = new window.KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...options });
  document.activeElement!.dispatchEvent(event);
  return event;
}

function release(key: string, code = "") {
  const event = new window.KeyboardEvent("keyup", { key, code, bubbles: true, cancelable: true });
  document.activeElement!.dispatchEvent(event);
  return event;
}

const replies = () => messages.filter(({ response }) => response.kind === "Reply");

test("one named alertdialog owns focus, both Tab directions and shortcuts above a modal", async () => {
  await mount(true);
  const owner = document.activeElement;
  expect(owner?.textContent).toBe("Cancel");
  let shortcuts = 0;
  const shortcut = () => { shortcuts++; };
  window.addEventListener("keydown", shortcut);
  expect(dialog()).toBeNull();
  await send("Request");
  await send("Request");
  const root = dialog()!;
  const { close, stay, quit } = buttons();
  expect(root.open).toBe(true);
  expect(root.parentNode === document.body).toBe(true);
  expect(root.getAttribute("aria-modal")).toBe("true");
  expect(document.getElementById(root.getAttribute("aria-labelledby")!)?.textContent)
    .toBe("Save notices not saved");
  expect(document.getElementById(root.getAttribute("aria-describedby")!)?.textContent)
    .toBe("FloorPoV could not save all recording notices. If you quit now, unsaved notices will be lost.");
  expect(close.getAttribute("aria-label")).toBe("Close");
  expect(stay.textContent).toBe("Stay open");
  expect(quit.textContent).toBe("Quit anyway");
  expect(document.activeElement === stay).toBe(true);
  expect(messages.map((message) => message.response.kind)).toEqual(["Check", "Presented"]);
  root.click();
  key("f");
  expect(key("Enter").defaultPrevented).toBe(false);
  for (const target of [quit, close, stay]) {
    expect(key("Tab").defaultPrevented).toBe(true);
    expect(document.activeElement === target).toBe(true);
  }
  for (const target of [close, quit, stay]) {
    key("Tab", { shiftKey: true });
    expect(document.activeElement === target).toBe(true);
  }
  expect(replies()).toEqual([]);
  quit.focus();
  await act(async () => { key("Escape"); });
  expect(shortcuts).toBe(0);
  expect(underlyingCancels).toBe(0);
  expect(replies()).toEqual([{ attemptId: 1, response: { kind: "Reply", choice: "StayOpen" } }]);
  expect(dialog()).toBeNull();
  expect(document.activeElement === owner).toBe(true);
  key("Escape");
  expect(underlyingCancels).toBe(1);
  expect(shortcuts).toBe(1);
  window.removeEventListener("keydown", shortcut);
});

test("Stay open, X, Alt+F4, platform cancel and unexpected close never confirm loss", async () => {
  await mount();
  for (let id = 1; id <= 5; id++) {
    await send("Request", id);
    const { stay, quit, close } = buttons();
    await act(async () => {
      quit.focus();
      if (id === 1) stay.click();
      if (id === 2) close.click();
      if (id === 3) key("F4", { altKey: true });
      if (id === 4) dialog()!.dispatchEvent(new window.Event("cancel", { cancelable: true }));
      if (id === 5) dialog()!.close("QuitAnyway");
    });
    expect(dialog()).toBeNull();
  }
  expect(replies().map(({ response }) => response.choice)).toEqual(Array(5).fill("StayOpen"));
});

test("only an explicit activation sends QuitAnyway and the first action wins", async () => {
  await mount();
  await send("Request", 5);
  const { quit, stay } = buttons();
  await act(async () => { quit.click(); quit.click(); stay.click(); });
  expect(replies()).toEqual([{ attemptId: 5, response: { kind: "Reply", choice: "QuitAnyway" } }]);
  expect(dialog()).toBeNull();
  await send("Probe", 5, 1);
  expect(dialog()).toBeNull();
});

test("a delayed check cannot show withdrawn UI or displace a newer attempt recovered by probe", async () => {
  const late = Promise.withResolvers<boolean>();
  respond = ({ attemptId }) => attemptId === 1 ? late.promise : true;
  await mount();
  await send("Request");
  expect(dialog()).toBeNull();
  await send("Withdraw");
  await send("Probe", 2, 1);
  await act(async () => late.resolve(true));
  await send("Withdraw", 1);
  await send("Probe", 2, 2);
  expect(messages.slice(1)).toEqual([
    { attemptId: 1, response: { kind: "Withdrawn" } },
    { attemptId: 2, response: { kind: "Check" } },
    { attemptId: 2, response: { kind: "Presented" } },
    { attemptId: 1, response: { kind: "Withdrawn" } },
    { attemptId: 2, response: { kind: "Alive", probe: 2 } },
  ]);
  expect(dialog()?.open).toBe(true);
  await send("Withdraw", 2);
  expect(dialog()).toBeNull();
  expect(replies()).toEqual([]);
});

test("stale events, focus recovery and queued input reconcile with Rust before any choice", async () => {
  await mount();
  respond = () => false;
  await send("Request");
  expect(dialog()).toBeNull();
  respond = () => true;
  await send("Request", 2);
  respond = () => false;
  await act(async () => { window.dispatchEvent(new window.Event("focus")); });
  expect(dialog()).toBeNull();
  respond = () => true;
  await send("Request", 3);
  respond = () => false;
  await act(async () => buttons().quit.click());
  expect(dialog()).toBeNull();
  expect(replies()).toEqual([]);
});

test("withdrawal while consent is being checked prevents a late reply", async () => {
  await mount();
  await send("Request");
  const late = Promise.withResolvers<boolean>();
  respond = () => late.promise;
  await act(async () => buttons().quit.click());
  expect(dialog()).toBeNull();
  await send("Probe", 1, 1);
  expect(dialog()).toBeNull();
  await send("Withdraw");
  await act(async () => late.resolve(true));
  expect(dialog()).toBeNull();
  expect(replies()).toEqual([]);
});

test("a failed app presentation cancels without acknowledging or authorizing loss", async () => {
  await mount();
  const prototype = window.HTMLDialogElement.prototype;
  const show = prototype.showModal;
  try {
    prototype.showModal = () => { throw new Error("Unavailable dialog"); };
    await send("Request");
    expect(dialog()).toBeNull();
    expect(messages.some(({ response }) => response.kind === "Presented")).toBe(false);
    expect(replies()).toEqual([{ attemptId: 1, response: { kind: "Reply", choice: "StayOpen" } }]);
  } finally {
    prototype.showModal = show;
  }
});

test("an uncertain reply never replays consent", async () => {
  await mount();
  await send("Request");
  respond = ({ response }) => {
    if (response.choice === "QuitAnyway") throw new Error("Lost IPC reply");
    return true;
  };
  await act(async () => buttons().quit.click());
  expect(replies().map(({ response }) => response.choice)).toEqual(["QuitAnyway", "StayOpen"]);
  expect(dialog()).toBeNull();
});

test("a decision unmounts immediately even with a delayed presentation or reply", async () => {
  const presented = Promise.withResolvers<boolean>();
  const reply = Promise.withResolvers<boolean>();
  respond = ({ response }) => {
    if (response.kind === "Presented") return presented.promise;
    if (response.kind === "Reply") return reply.promise;
    return true;
  };
  await mount();
  await send("Request");
  const { quit, close } = buttons();
  await act(async () => {
    quit.click();
    expect(dialog()).toBeNull();
    close.click();
  });
  expect(replies()).toEqual([]);
  await act(async () => presented.resolve(true));
  await send("Probe", 1, 1);
  expect(dialog()).toBeNull();
  expect(replies()).toEqual([{ attemptId: 1, response: { kind: "Reply", choice: "QuitAnyway" } }]);
  await act(async () => reply.resolve(true));
});

test("Escape before presentation acknowledgement cancels immediately and survives delayed IPC", async () => {
  const late = Promise.withResolvers<boolean>();
  respond = ({ response }) => response.kind === "Check" ? true : late.promise;
  await mount();
  await send("Request");
  buttons().quit.focus();
  await act(async () => { key("Escape"); });
  expect(dialog()).toBeNull();
  expect(replies()).toEqual([{ attemptId: 1, response: { kind: "Reply", choice: "StayOpen" } }]);
  await send("Withdraw");
  await send("Request", 2);
  await act(async () => late.resolve(true));
  expect(dialog()?.open).toBe(true);
  expect(replies()).toHaveLength(1);
});

test("withdrawal confirms removal before uncovering the owner and can be retried after reload", async () => {
  const cleared: boolean[] = [];
  respond = ({ response }) => {
    if (response.kind === "Withdrawn") cleared.push(dialog() === null);
    return true;
  };
  await mount();
  await send("Request");
  await send("Withdraw");
  await fixture.dispose();
  createRenderer();
  await mount();
  await send("Withdraw");
  await send("Probe", 1, 2);
  expect(cleared).toEqual([true, true]);
  expect(dialog()).toBeNull();
});

test("holding Enter on Stay open cannot activate Delete after focus returns", async () => {
  await mount(true);
  const remove = document.querySelectorAll<HTMLButtonElement>('[role="dialog"] button')[1];
  remove.focus();
  await send("Request");
  const enter = (repeat: boolean) => {
    // Synthetic keyboard events do not perform a browser's default button activation.
    const target = document.activeElement as HTMLButtonElement;
    if (!key("Enter", { repeat }).defaultPrevented) target.click();
  };
  await act(async () => enter(false));
  expect(document.activeElement === remove).toBe(true);
  enter(true);
  enter(true);
  expect(deletes).toBe(0);
  expect(release("Enter").defaultPrevented).toBe(true);
  enter(false);
  expect(deletes).toBe(1);
  await send("Request", 2);
  await act(async () => enter(false));
  enter(true);
  expect(deletes).toBe(1);
  enter(false); // Lost keyup, but this is a fresh press.
  expect(deletes).toBe(2);
});

test("Enter first pressed in Windows cannot activate restored Delete, with or without a grant", async () => {
  await mount(true);
  const [cancel, remove] = document.querySelectorAll<HTMLButtonElement>('[role="dialog"] button');
  let releases = 0;
  remove.addEventListener("keyup", () => { releases++; });
  for (const granted of [false, true]) {
    remove.focus();
    if (granted) await send("Request");
    // The WebView never receives the initial keydown on Windows Stay open.
    window.dispatchEvent(new window.Event("blur"));
    if (granted) {
      await send("Withdraw");
      await send("Withdraw");
      await send("Probe", 1, 5);
    }
    window.dispatchEvent(new window.Event("focus"));
    expect(dialog()).toBeNull();
    expect(document.activeElement === remove).toBe(true);
    for (const code of ["Enter", "NumpadEnter"]) {
      for (let i = 0; i < 2; i++) {
        if (!key("Enter", { code, repeat: true }).defaultPrevented) remove.click();
      }
      expect(release("Enter", code).defaultPrevented).toBe(true);
    }
    expect(releases).toBe(0);
    expect(deletes).toBe(0);
    expect(replies()).toEqual([]);
    cancel.focus();
    if (!key("Enter", { code: "Enter" }).defaultPrevented) cancel.click();
    expect(release("Enter", "Enter").defaultPrevented).toBe(false);
  }
  expect(underlyingCancels).toBe(2);
});

test("Windows handoff forgets earlier presses, not fresh local presses or their repeats", async () => {
  await mount(true);
  for (const name of ["Enter", " ", "Escape", "F4"]) {
    if (name !== "Escape") key(name);
    window.dispatchEvent(new window.Event("blur"));
    window.dispatchEvent(new window.Event("focus"));
    expect(key(name, { repeat: true }).defaultPrevented).toBe(true);
    expect(release(name).defaultPrevented).toBe(true);
  }
  expect(underlyingCancels).toBe(0);
  expect(key("Enter", { repeat: true }).defaultPrevented).toBe(true);
  // The key was released outside the WebView, so there is no intervening keyup.
  expect(key("Enter").defaultPrevented).toBe(false);
  expect(key("Enter", { repeat: true }).defaultPrevented).toBe(false);
  expect(release("Enter").defaultPrevented).toBe(false);
});

test("finishing a scan behind quit restores header Close, not Upload or the page", async () => {
  let changes = 0;
  const action = () => { changes++; };
  const renderScan = (isScanning: boolean) => act(async () => {
    fixture.root.render(createElement(Fragment, null,
      createElement(WclActivitySelectionModal, {
        isScanning, scanPercent: isScanning ? 86 : 100, scanStatus: null, scanError: null,
        groups: [{
          id: "dungeon", kind: "mythicPlus", title: "The Stonevault", subtitle: null,
          activities: ["first", "second"].map((id) => ({
            id, title: id, kind: "mythicPlus" as const, subtitle: null, startedAt: null,
            endedAt: null, durationMs: null, status: "complete" as const, difficulty: null,
            keyLevel: 10, fightCount: 1,
          })),
        }],
        selectedActivityIds: new Set(["first"]), onSelectionChange: action,
        onUpload: action, onCancel: action, onRetry: action,
      }),
      createElement(QuitUnsavedNoticesDialog),
    ));
  });
  for (const id of [1, 2]) {
    await renderScan(true);
    const scan = document.activeElement!;
    expect(scan.textContent).toBe("Cancel scan");
    await send("Request", id);
    const { stay } = buttons();
    await renderScan(false);
    expect(scan.isConnected).toBe(false);
    expect(document.activeElement === stay).toBe(true);
    const modal = document.querySelector('[role="dialog"]')!;
    const close = modal.querySelector('[aria-label="Close"]');
    const upload = Array.from(modal.querySelectorAll("button")).at(-1)!;
    expect(upload.textContent).toBe("Upload selected (1)");
    if (id === 1) await act(async () => stay.click());
    else await send("Withdraw", id);
    expect(document.activeElement === close).toBe(true);
    expect(key("Tab", { shiftKey: true }).defaultPrevented).toBe(true);
    expect(document.activeElement === upload).toBe(true);
    expect(key("Tab").defaultPrevented).toBe(true);
    expect(document.activeElement === close).toBe(true);
    expect(changes).toBe(0);
  }
});

test("a hidden or disabled previous action falls back to the modal's safe action", async () => {
  await mount(true);
  const [cancel, remove] = document.querySelectorAll<HTMLButtonElement>('[role="dialog"] button');
  for (const id of [1, 2]) {
    remove.focus();
    await send("Request", id);
    if (id === 1) remove.style.visibility = "hidden";
    else remove.disabled = true;
    await send("Withdraw", id);
    expect(document.activeElement === cancel).toBe(true);
    remove.style.visibility = "visible";
  }
  expect(deletes + underlyingCancels).toBe(0);
});

test("Escape returns to the expanded region trigger without changing the selection", async () => {
  const changes: string[] = [];
  await act(async () => fixture.root.render(createElement(Fragment, null,
    createElement(SettingsSelect, {
      id: "region", value: "eu", options: [{ value: "eu", label: "EU" }, { value: "us", label: "US" }],
      onChange: (value) => { changes.push(value); },
    }),
    createElement(QuitUnsavedNoticesDialog),
  )));
  const trigger = document.getElementById("region")!;
  trigger.focus();
  await act(async () => trigger.click());
  await act(async () => { key("ArrowDown"); });
  expect(trigger.getAttribute("aria-expanded")).toBe("true");
  await send("Request");
  await act(async () => { key("Escape"); });
  expect(document.activeElement === trigger).toBe(true);
  expect(trigger.textContent).toBe("EU");
  expect(changes).toEqual([]);
});
