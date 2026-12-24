import type { ReactElement, ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";
import { makeEntry } from "../../lib/testing";
import { isRowClick, SenseCard, SenseRow } from "./SenseCard";
import { SpeakButton } from "./SpeakButton";

type Props = { children?: ReactNode; [key: string]: unknown };

/** 组件树里的全部元素（不展开子组件）。SenseRow 没有 hook，直接调用就能拿到树，node 环境不需要 DOM */
function elements(node: ReactNode): Array<ReactElement<Props>> {
  if (Array.isArray(node)) return node.flatMap(elements);
  if (!node || typeof node !== "object" || !("props" in node)) return [];
  const element = node as ReactElement<Props>;
  return [element, ...elements(element.props.children)];
}

afterEach(() => vi.unstubAllGlobals());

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

  it("义项行的文字选得中、复制得走", () => {
    expect(html).not.toContain("select-none");
  });
});

describe("近义词", () => {
  it("不用点开义项就看得见，展开后也不重复；没有近义词就没有这一行", () => {
    const sense = { ...makeEntry("recharge").senses[0], synonyms: ["power up", "refill"] };
    for (const open of [false, true]) {
      const html = renderToStaticMarkup(<SenseRow sense={sense} lang="en" index={0} open={open} onToggle={() => {}} />);
      expect(html.match(/power up \/ refill/g)).toHaveLength(1);
    }
    expect(renderToStaticMarkup(<SenseCard entry={makeEntry("recharge")} />)).not.toContain("近义");
  });
});

describe("义项行", () => {
  const row = (text: string, onToggle = () => {}) => {
    const sense = { ...makeEntry("recharge").senses[0] };
    sense.examples = [{ ...sense.examples[0], text }];
    return elements(SenseRow({ sense, lang: "en", index: 0, open: false, onToggle }));
  };

  it("例句的喇叭读的是例句，按例句本身的文字选声", () => {
    const speaker = (text: string) => row(text).find((element) => element.type === SpeakButton)?.props;
    expect(speaker("Recharge your phone.")).toMatchObject({ text: "Recharge your phone.", lang: "en" });
    expect(speaker("手机快没电了，先充电吧。")).toMatchObject({ text: "手机快没电了，先充电吧。", lang: "zh" });
  });

  it("点一下展开；拖选文字之后松手的那一下不算；点标题按钮永远算", () => {
    const onToggle = vi.fn();
    const clickable = row("Recharge your phone.", onToggle).filter((element) => element.props.onClick);
    expect(clickable).toHaveLength(1); // 标题按钮靠冒泡，自己不处理，不会一次点击切两回
    const click = (inButton: boolean, isCollapsed: boolean) => {
      vi.stubGlobal("window", { getSelection: () => ({ isCollapsed }) });
      const target = { closest: () => (inButton ? {} : null) };
      (clickable[0].props.onClick as (event: unknown) => void)({ target });
    };
    click(false, true);
    expect(onToggle).toHaveBeenCalledTimes(1);
    click(false, false);
    expect(onToggle).toHaveBeenCalledTimes(1);
    click(true, false);
    expect(onToggle).toHaveBeenCalledTimes(2);
  });

  it("拿不到选区时按普通点击算", () => {
    expect(isRowClick({ closest: () => null } as unknown as Element, null)).toBe(true);
  });
});
