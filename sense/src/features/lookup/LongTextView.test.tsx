import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { EchoNotice, LongTextView, Pane, Prose } from "./LongTextView";

describe("阅读视图的段落：文字方向", () => {
  it("每个段落、小标题、列表都带 dir=auto：阿拉伯语、希伯来语从右往左，中英文照旧从左往右", () => {
    const html = renderToStaticMarkup(
      <Prose text={"مرحبا بالعالم، هذه فقرة طويلة بما يكفي لتكون فقرة.\n\nשלום עולם\n\n- פריט ראשון\n- פריט שני"} tone="target" />,
    );
    // 一个段落（p）、一个小标题（h3）、一个列表（ul），各带一个
    expect(html.match(/dir="auto"/g)).toHaveLength(3);
    expect(html).toMatch(/<p[^>]*dir="auto"/);
    expect(html).toMatch(/<h3[^>]*dir="auto"/);
    expect(html).toMatch(/<ul[^>]*dir="auto"/);
  });

  it("列表的缩进用逻辑属性（ps-5）：从右往左的列表，缩进在右边", () => {
    const html = renderToStaticMarkup(<Prose text={"- one\n- two"} tone="source" />);
    expect(html).toContain("ps-5");
    expect(html).not.toContain("pl-5");
  });

  it("正文仍是按原样保留换行的段落（以前的行为不变）", () => {
    const html = renderToStaticMarkup(<Prose text={"First paragraph.\nSecond line."} tone="source" />);
    expect(html).toContain("whitespace-pre-wrap");
    expect(html).toContain("First paragraph.");
  });
});

describe("译文和原文一样时的说明", () => {
  it("原文语言没把握：原文可能本来就是目标语言，或者是不用翻译的内容；想查词典改回「自动」", () => {
    const html = renderToStaticMarkup(<EchoNotice target="英文" sourceKnown={false} auto={false} />);
    expect(html).toContain("译文和原文一样");
    expect(html).toContain("原文可能本来就是英文");
    expect(html).toContain("代码、专有名词");
    expect(html).toContain("改回「自动」");
    expect(html).toContain('role="status"');
  });

  it("目标语言本来就是「自动」：不叫人改回「自动」，改说可以换目标语言", () => {
    const html = renderToStaticMarkup(<EchoNotice target="中文" sourceKnown={false} auto />);
    expect(html).toContain("译文和原文一样");
    expect(html).not.toContain("改回「自动」");
    expect(html).toContain("想译成别的语言");
  });

  it("不知道目标语言时（事件没到）也能说：不写成 undefined / null", () => {
    const html = renderToStaticMarkup(<EchoNotice target={null} sourceKnown={false} auto={false} />);
    expect(html).toContain("原文可能本来就是目标语言");
    expect(html).not.toMatch(/null|undefined/);
  });

  it("原文语言已经确认、和目标不同：不能说原文可能本来就是目标语言（标题上写着「原文 · 英文」），也不叫人去查词典", () => {
    const html = renderToStaticMarkup(<EchoNotice target="中文" sourceKnown auto={false} />);
    expect(html).toContain("译文和原文一样");
    expect(html).toContain("代码、专有名词");
    expect(html).not.toContain("本来就是");
    expect(html).not.toContain("查词典");
    expect(html).toContain('role="status"');
  });
});

describe("阅读视图两栏的标题栏", () => {
  const render = (title: string) =>
    renderToStaticMarkup(
      <Pane title={title} hint="21 字符" action={<button type="button">停止</button>}>
        内容
      </Pane>,
    );

  it("窄窗口、放大字号时一行放不下：整块换行（flex-wrap），而不是把按钮挤成竖排", () => {
    const html = render("译文 · 印度尼西亚语");
    expect(html).toMatch(/<header[^>]*flex-wrap/);
    // 标题 + 提示不拆开
    expect(html).toMatch(/whitespace-nowrap[^>]*><span[^>]*>译文 · 印度尼西亚语/);
  });

  it("标题带语种：原样显示", () => {
    expect(render("原文 · 自动识别")).toContain("原文 · 自动识别");
  });
});

describe("没写完的提示：不滚动也看得见，也不挪动正文", () => {
  const render = (props: Partial<Parameters<typeof LongTextView>[0]>) =>
    renderToStaticMarkup(
      <LongTextView
        source="Original text."
        text="已经收到的译文。"
        busy={false}
        truncated={false}
        incomplete={null}
        error={null}
        languages={null}
        autoTarget
        onStop={() => {}}
        onRetry={() => {}}
        onBack={() => {}}
        {...props}
      />,
    );
  /** 右栏拆成两截：滚动区里的正文，和滚动区下面钉住的部分（没有就是空串） */
  const answer = (html: string) => {
    const pane = html.split("<section")[2] ?? "";
    const at = pane.indexOf('<div class="max-h-[30%] shrink-0');
    return at < 0 ? { body: pane, footer: "" } : { body: pane.slice(0, at), footer: pane.slice(at) };
  };

  it.each([
    ["中途报错", { error: "连接断开" }, "译文不完整：连接断开"],
    ["点了停止", { incomplete: "你点了停止" }, "译文不完整：你点了停止"],
    ["触到输出上限", { truncated: true }, "译文触到输出上限"],
  ])("%s：有译文时钉在滚动区外面", (_name, props, message) => {
    const { body, footer } = answer(render(props));
    expect(footer).toContain(message);
    expect(body).toContain("已经收到的译文。");
    expect(body).not.toContain(message);
  });

  it("一个字都没收到：提示放在正文的位置，下面不另起一块", () => {
    const { body, footer } = answer(render({ text: "", error: "网络错误" }));
    expect(body).toContain("网络错误");
    expect(footer).toBe("");
  });

  it("正常写完、还在写：都没有这一块", () => {
    expect(answer(render({})).footer).toBe("");
    expect(answer(render({ busy: true })).footer).toBe("");
  });
});

describe("左栏「原文」可编辑与波浪线镜像层", () => {
  const render = (props: Partial<Parameters<typeof LongTextView>[0]>) =>
    renderToStaticMarkup(
      <LongTextView
        source="I sent it retune."
        text="我退回去了。"
        busy={false}
        truncated={false}
        incomplete={null}
        error={null}
        languages={null}
        autoTarget
        onStop={() => {}}
        onRetry={() => {}}
        onBack={() => {}}
        {...props}
      />,
    );

  it("渲染可编辑 textarea，并保留无障碍标签与初始文本", () => {
    const html = render({});
    expect(html).toMatch(/<textarea[^>]*data-source-editor[^>]*aria-label="原文"[^>]*>I sent it retune\.<\/textarea>/);
    expect(html).not.toContain("输入或粘贴原文…");
  });

  it("原文为空时显示自绘中文占位符", () => {
    const html = render({ source: "" });
    expect(html).toContain("输入或粘贴原文…");
  });

  it("镜像层与编辑器具备 grid-cols-1 / min-w-0 防横向溢出，且镜像层启用 unicode-bidi: plaintext 对齐多段混排", () => {
    const html = render({});
    expect(html).toContain("grid-cols-1");
    expect(html).toContain("[unicode-bidi:plaintext]");
    expect(html).toMatch(/<textarea[^>]*min-w-0[^>]*whitespace-pre-wrap[^>]*\[overflow-wrap:break-word\]/);
  });

  it("P2-03 与空草稿提示：双栏容器保留最小高度、返回按钮窄屏缩窄，清空原文时右栏标注「上一版 ·」且保留「不完整 ·」", () => {
    const html = render({ source: "" });
    expect(html).toContain("min-h-[192px]");
    expect(html).toContain('aria-label="返回查词"');
    expect(html).toContain("上一版 · ");
    expect(render({ source: "", incomplete: "你点了停止" })).toContain("上一版 · 不完整 · ");
    expect(render({ source: "Hello world." })).not.toContain("上一版 · ");
  });
});
