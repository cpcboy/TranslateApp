import { beforeEach, describe, expect, it, vi } from "vitest";

const core = vi.hoisted(() => ({ send: (_: ArrayBuffer) => {}, invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: core.invoke,
  Channel: class {
    constructor(handler: (pcm: ArrayBuffer) => void) {
      core.send = handler;
    }
  },
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

import { api } from "./ipc";

const args = { id: 7, text: "hi", lang: "en", misread: null };
beforeEach(() => vi.useFakeTimers());

describe("朗读的声音收齐了才算完", () => {
  it("返回值先到：等最后几片", async () => {
    core.invoke.mockResolvedValue({ engine: "lifelike", bytes: 6, reason: null });
    let finished = false;
    const heard: number[] = [];
    const speaking = api.speakText(args, (pcm) => heard.push(pcm.byteLength)).then((spoken) => {
      finished = true;
      return spoken;
    });
    expect(core.invoke).toHaveBeenCalledWith("speak_text", expect.objectContaining(args));
    core.send(new ArrayBuffer(2));
    await vi.advanceTimersByTimeAsync(10);
    expect(finished).toBe(false);
    core.send(new ArrayBuffer(2));
    core.send(new ArrayBuffer(2));
    await expect(speaking).resolves.toEqual({ engine: "lifelike", reason: null });
    expect(heard).toEqual([2, 2, 2]);
  });

  it("系统语音：没有声音要等，立刻返回，带着原因", async () => {
    core.invoke.mockResolvedValue({ engine: "system", bytes: 0, reason: "还没填 DeepSeek Key" });
    await expect(api.speakText(args, () => {})).resolves.toEqual({ engine: "system", reason: "还没填 DeepSeek Key" });
  });

  it("最后几片一直不来：报错，不永远等着", async () => {
    core.invoke.mockResolvedValue({ engine: "lifelike", bytes: 6 });
    const failed = expect(api.speakText(args, () => {})).rejects.toThrow("没有收全");
    await vi.advanceTimersByTimeAsync(5_000);
    await failed;
  });
});
