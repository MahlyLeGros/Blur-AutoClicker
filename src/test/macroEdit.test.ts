import { describe, expect, it } from "vitest";
import {
  describeStep,
  eventCount,
  formatMs,
  insertStep,
  keyName,
  moveStep,
  moveStepTo,
  newStep,
  totalMs,
  vkFromKeyEvent,
  type KeyStep,
  type MacroDraft,
} from "../macroEdit";

const draft: MacroDraft = {
  name: "m",
  base: "x",
  endDelayMs: 100,
  steps: [
    {
      ...(newStep("key") as KeyStep & { delayMs: number }),
      delayMs: 10,
      holdMs: 50,
    },
    {
      type: "move",
      first: 2,
      last: 901,
      count: 900,
      relative: true,
      durationMs: 1000,
      dx: 40,
      dy: -3,
      delayMs: 5,
    },
    { ...newStep("wheel"), delayMs: 0 },
  ],
};

describe("macroEdit", () => {
  it("names keys", () => {
    expect(keyName(0x41)).toBe("A");
    expect(keyName(0x79)).toBe("F10");
    expect(keyName(0x20)).toBe("Space");
    expect(keyName(0x63)).toBe("Num 3");
  });

  it("maps browser keys to virtual keys", () => {
    expect(vkFromKeyEvent({ keyCode: 65, code: "KeyA" })).toBe(0x41);
    expect(vkFromKeyEvent({ keyCode: 16, code: "ShiftLeft" })).toBe(0xa0);
    expect(vkFromKeyEvent({ keyCode: 0, code: "" })).toBeNull();
  });

  it("sums time and events", () => {
    expect(totalMs(draft)).toBe(10 + 50 + 5 + 1000 + 0 + 100);
    expect(eventCount(draft)).toBe(2 + 900 + 1);
  });

  it("describes grouped movement in one line", () => {
    expect(describeStep(draft.steps[1])).toBe("Camera move · +40, -3");
    expect(describeStep(draft.steps[2])).toBe("Scroll down × 1");
  });

  it("formats durations", () => {
    expect(formatMs(0.4)).toBe("0.4 ms");
    expect(formatMs(80)).toBe("80 ms");
    expect(formatMs(1500)).toBe("1.5 s");
    expect(formatMs(83_000)).toBe("1:23");
  });

  it("inserts and reorders steps", () => {
    const added = insertStep(draft.steps, 1, newStep("click"));
    expect(added.map((s) => s.type)).toEqual([
      "key",
      "button",
      "move",
      "wheel",
    ]);
    expect(moveStep(added, 0, 1).map((s) => s.type)[0]).toBe("button");
    expect(moveStep(added, 0, -1)).toBe(added);
  });

  it("drops a dragged step at the insertion point", () => {
    const types = (steps: { type: string }[]) => steps.map((s) => s.type);
    expect(types(moveStepTo(draft.steps, 0, 3))).toEqual([
      "move",
      "wheel",
      "key",
    ]);
    expect(types(moveStepTo(draft.steps, 2, 0))).toEqual([
      "wheel",
      "key",
      "move",
    ]);
    expect(moveStepTo(draft.steps, 1, 2)).toBe(draft.steps);
  });
});
