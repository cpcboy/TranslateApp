import { describe, expect, it } from "vitest";
import { parseCorrection } from "./correction";

const value = (correction: unknown) => ({ kind: "term", correction });

describe("查词时的写法改正", () => {
  it("写错了：给出改正和原因", () => {
    expect(parseCorrection("recieve", value({ corrected: "receive", explanation: "c 后面写 ei。" }))).toEqual({
      corrected: "receive",
      explanation: "c 后面写 ei。",
    });
  });

  it("没写错、没有这个字段、形状不对：null", () => {
    for (const item of [value(null), {}, null, "x", value("receive"), value({ corrected: "" }), value({ explanation: "x" })]) {
      expect(parseCorrection("recieve", item)).toBeNull();
    }
  });

  it("只差大小写或空格不算写错", () => {
    expect(parseCorrection("Charge", value({ corrected: "charge", explanation: "小写" }))).toBeNull();
    expect(parseCorrection("take  off ", value({ corrected: "take off", explanation: "" }))).toBeNull();
  });

  it("中文输入没有这回事；改正写成了中文也不要", () => {
    expect(parseCorrection("充电", value({ corrected: "recharge", explanation: "" }))).toBeNull();
    expect(parseCorrection("recieve", value({ corrected: "收到", explanation: "" }))).toBeNull();
  });

  it("原因缺了或太长：改正照样给", () => {
    expect(parseCorrection("recieve", value({ corrected: "receive" }))).toEqual({ corrected: "receive", explanation: "" });
    expect(parseCorrection("recieve", value({ corrected: "receive", explanation: "长".repeat(400) }))?.corrected).toBe("receive");
  });
});
