import { describe, expect, it } from "vitest";
import {
  DEFAULT_MACRO_STATUS,
  defaultMacroFileName,
  describeEntry,
  describeStatus,
  formatDuration,
  sanitizePlayback,
  SPEED_MAX,
} from "../macroModel";

describe("macroModel", () => {
  it("formats short and long durations", () => {
    expect(formatDuration(4_200)).toBe("4.2 s");
    expect(formatDuration(83_456)).toBe("1:23.5");
    expect(formatDuration(-5)).toBe("0.0 s");
  });

  it("clamps untrusted playback values", () => {
    const p = sanitizePlayback({
      speed: 999,
      repeat: -3,
      repeatGapMs: Number.NaN,
      desktopMove: "nope" as never,
      gameMove: "nope" as never,
    });
    expect(p).toEqual({
      speed: SPEED_MAX,
      repeat: 0,
      repeatGapMs: 0,
      desktopMove: "absolute",
      gameMove: "relative",
    });
  });

  it("describes each state", () => {
    expect(describeStatus(DEFAULT_MACRO_STATUS, 1)).toMatch(/No macro yet/);
    expect(
      describeStatus(
        {
          ...DEFAULT_MACRO_STATUS,
          hasMacro: true,
          eventCount: 1200,
          durationMs: 4200,
        },
        1,
      ),
    ).toBe(`Ready: ${(1200).toLocaleString()} events, 4.2 s`);
    expect(
      describeStatus({ ...DEFAULT_MACRO_STATUS, state: "playing", run: 2 }, 0),
    ).toBe("Playing (run 2, looping)");
    expect(
      describeStatus({ ...DEFAULT_MACRO_STATUS, state: "playing", run: 2 }, 5),
    ).toBe("Playing (run 2 of 5)");
  });

  it("describes a library entry", () => {
    expect(
      describeEntry({
        id: "macro-1",
        name: "Macro 1",
        eventCount: 1315,
        durationMs: 2000,
        modifiedMs: 0,
      }),
    ).toBe(`${(1315).toLocaleString()} events · 2.0 s`);
  });

  it("builds a dated file name", () => {
    expect(defaultMacroFileName(new Date(2026, 11, 5, 9, 7))).toBe(
      "macro-20261205-0907.blurmacro",
    );
  });
});
