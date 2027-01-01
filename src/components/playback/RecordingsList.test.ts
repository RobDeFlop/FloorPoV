import { afterEach, expect, test } from "bun:test";
import { mockIPC } from "@tauri-apps/api/mocks";
import { MotionConfig } from "motion/react";
import { act, createElement } from "react";
import { createTestDom, settingsBootstrap } from "../../../tests/react-dom";
import { recordingFeed } from "../../../tests/recording";
import { MarkerProvider } from "../../contexts/MarkerContext";
import { RecordingProvider } from "../../contexts/RecordingContext";
import { SettingsProvider } from "../../contexts/SettingsContext";
import { VideoProvider } from "../../contexts/VideoContext";
import type { RecordingInfo } from "../../types/recording";
import type { GameMode } from "../../types/ui";
import { RecordingsList } from "./RecordingsList";

let fixture: ReturnType<typeof createTestDom>;
afterEach(() => fixture.dispose());

async function mount(gameModeContext?: GameMode) {
  fixture = createTestDom();
  const feed = recordingFeed();
  const rows: Partial<RecordingInfo>[] = [
    { zone_name: "Frostgate", encounter_category: "raid", key_level: 9, incomplete_video: true },
    { zone_name: "Cinder Hall", encounter_category: "raid", encounter_name: "Veyra" },
    { zone_name: "Ash Arena", encounter_category: "pvp" },
    { zone_name: "Other Arena", encounter_category: "arena" },
    {},
  ];
  mockIPC((command, args) => {
    if (command === "get_recording_snapshot") return feed.read();
    if (command === "get_recordings_list") {
      return rows.map((row, i) => ({
        filename: `clip${i}`, file_path: `clip${i}`, created_at: i, size_bytes: 120, ...row,
      }));
    }
    return settingsBootstrap(command, args);
  }, { shouldMockEvents: true });
  await act(async () => fixture.root.render(createElement(MotionConfig, { isStatic: true },
    createElement(VideoProvider, null, createElement(SettingsProvider, null,
      createElement(MarkerProvider, null, createElement(RecordingProvider, null,
        createElement(RecordingsList, { gameModeContext }),
      )),
    )),
  )));
  return feed;
}

test("Home reserves a leading mode slot and names playback with the full mode", async () => {
  const feed = await mount();
  const cases = [
    ["Frostgate · +9", "M+", "Mythic+"],
    ["Cinder Hall · Veyra", "Raid", "Raid"],
    ["Ash Arena · Match", "PvP", "PvP"],
    ["Other Arena", "", null],
    ["Session", "", null],
  ] as const;
  for (const [title, code, name] of cases) {
    const playback = document.querySelector(`[title="${title}"]`)!.closest("button")!;
    const label = document.getElementById(playback.getAttribute("aria-labelledby")!)!;
    const slot = label.firstElementChild!.firstElementChild!;
    expect(slot.classList.contains("w-7")).toBe(true);
    expect(slot.classList.contains("h-4")).toBe(true);
    expect(slot.getAttribute("aria-hidden")).toBe("true");
    expect(slot.textContent).toBe(code);
    expect(Array.from(label.querySelectorAll("[title], .sr-only"), (el) => el.textContent))
      .toEqual(name ? [title, name] : [title]);
    expect(label.querySelector(".rounded-full, .lucide-hard-drive")).toBeNull();
  }
  await act(async () => feed.update("recording", { sessionId: "active" }));
  const warned = document.querySelector<HTMLButtonElement>("button[aria-describedby]")!;
  expect(warned.disabled).toBe(true);
  expect(warned.querySelector(".w-7")?.textContent).toBe("M+");
  const warning = document.getElementById(warned.getAttribute("aria-describedby")!)!;
  expect(warning.classList.contains("pl-9")).toBe(true);
});

test("scoped recordings keep the drive and title without a mode label", async () => {
  await mount("raid");
  const playback = document.querySelector("button[aria-labelledby]")!;
  expect(playback.querySelector(".lucide-hard-drive")).not.toBeNull();
  expect(playback.querySelector("[title]")?.textContent).toBe("Cinder Hall · Veyra");
  expect(playback.querySelector(".w-7, .sr-only")).toBeNull();
});
