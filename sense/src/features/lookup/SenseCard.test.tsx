import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { makeEntry } from "../../lib/testing";
import { SenseCard } from "./SenseCard";

describe("查词卡的朗读按钮", () => {
  const html = renderToStaticMarkup(<SenseCard entry={makeEntry("recharge")} />);

  it("词条和例句各有一颗", () => {
    expect(html).toContain('aria-label="朗读 recharge"');
    expect(html.match(/aria-label="朗读例句"/g)).toHaveLength(1);
  });

  it("按钮不套按钮：套了浏览器会拆坏结构，点喇叭也会变成展开义项", () => {
    let depth = 0;
    for (const [tag] of html.matchAll(/<\/?button\b/g)) {
      depth += tag === "<button" ? 1 : -1;
      expect(depth).toBeLessThanOrEqual(1);
    }
    expect(depth).toBe(0);
  });

  it("标题行仍是真按钮，读屏知道展开没有", () => {
    expect(html).toContain('aria-expanded="false"');
  });
});
