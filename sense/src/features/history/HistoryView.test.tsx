import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";
import { buildWordHistoryInput, serializeSavedStudyNotes } from "../../lib/history";
import type { HistoryDetail, HistorySummary } from "../../lib/ipc";
import type { StudyNotes } from "../../lib/studyNotes";
import { makeEntry } from "../../lib/testing";
import { HistoryDetailPane, HistoryRow, HistoryView } from "./HistoryView";

const NOW = new Date(2026, 11, 27, 15, 0, 0).getTime();

function sampleSummary(over: Partial<HistorySummary> = {}): HistorySummary {
  return {
    id: 1,
    kind: "word",
    source_preview: "充电",
    source_chars: 2,
    result_preview: "/ˌriːˈtʃɑːrdʒ/ · 充电；再充电",
    result_chars: 18,
    headword: "recharge",
    source_lang: "zh",
    source_lang_name: "中文",
    source_confident: true,
    target_lang: "en",
    target_lang_name: "英文",
    model: "deepseek-chat",
    has_study_notes: false,
    truncated: false,
    untranslated: false,
    created_at: NOW - 120_000,
    ...over,
  };
}

describe("HistoryRow 列表行渲染", () => {
  it("查词记录展示类型、中英方向、词头映射与摘要", () => {
    const html = renderToStaticMarkup(
      <ul>
        <HistoryRow item={sampleSummary()} onOpen={() => {}} onDelete={() => {}} nowMs={NOW} />
      </ul>,
    );
    expect(html).toContain("查词");
    expect(html).toContain("中 → 英");
    expect(html).toContain("充电");
    expect(html).toContain("recharge");
    expect(html).toContain("2 分钟前");
    expect(html).toContain("删除");
  });

  it("带学习笔记、截断或未译成英文的记录展示明确标记（不假装完整）", () => {
    const textHtml = renderToStaticMarkup(
      <ul>
        <HistoryRow
          item={sampleSummary({
            kind: "text",
            source_preview: "I goes home.",
            headword: null,
            source_lang: "en",
            target_lang: "zh",
            has_study_notes: true,
            truncated: true,
          })}
          onOpen={() => {}}
          onDelete={() => {}}
          nowMs={NOW}
        />
      </ul>,
    );
    expect(textHtml).toContain("翻译");
    expect(textHtml).toContain("英 → 中");
    expect(textHtml).toContain("含笔记");
    expect(textHtml).toContain("可能不完整");

    const degradedHtml = renderToStaticMarkup(
      <ul>
        <HistoryRow
          item={sampleSummary({ untranslated: true })}
          onOpen={() => {}}
          onDelete={() => {}}
          nowMs={NOW}
        />
      </ul>,
    );
    expect(degradedHtml).toContain("未译成英文");
  });
});

describe("HistoryDetailPane 离线复看详情", () => {
  const baseProps = {
    loading: false,
    error: null,
    missing: false,
    nav: { index: 1, total: 5, prevId: 3, nextId: 1 },
    busyDelete: false,
    onBack: vi.fn(),
    onSelect: vi.fn(),
    onRetryLoad: vi.fn(),
    onDelete: vi.fn(),
    onReopen: vi.fn(),
    nowMs: NOW,
  };

  it("查词历史渲染完整 SenseCard 与写法改正，带上下条复习导航", () => {
    const saved = buildWordHistoryInput({
      query: "recieve",
      entry: makeEntry("receive", "en"),
      warnings: [],
      untranslated: false,
      correction: { corrected: "receive", explanation: "c 后面写 ei。" },
      model: "deepseek-chat",
    });
    const detail: HistoryDetail = {
      id: 2,
      kind: "word",
      source_text: saved.sourceText,
      result_text: saved.resultText,
      headword: saved.headword ?? null,
      payload_json: saved.payloadJson ?? null,
      study_notes_json: null,
      source_lang: "en",
      source_lang_name: "英文",
      source_confident: true,
      target_lang: "zh",
      target_lang_name: "中文",
      model: "deepseek-chat",
      truncated: false,
      untranslated: false,
      created_at: NOW - 60_000,
    };

    const html = renderToStaticMarkup(<HistoryDetailPane {...baseProps} detail={detail} />);
    expect(html).toContain("← 返回历史");
    expect(html).toContain("上一条");
    expect(html).toContain("2 / 5");
    expect(html).toContain("下一条");
    expect(html).toContain("重新查词");
    expect(html).toContain("<article");
    expect(html).toContain("写法有误");
    expect(html).toContain("receive");
    expect(html).toContain("c 后面写 ei。");
  });

  it("查词历史 payload 损坏时如实降级展示摘要并给出明确说明", () => {
    const detail: HistoryDetail = {
      id: 9,
      kind: "word",
      source_text: "charge",
      result_text: "充电；收费",
      headword: "charge",
      payload_json: "{corrupt",
      study_notes_json: null,
      source_lang: "en",
      source_lang_name: "英文",
      source_confident: true,
      target_lang: "zh",
      target_lang_name: "中文",
      model: "deepseek-chat",
      truncated: false,
      untranslated: false,
      created_at: NOW,
    };

    const html = renderToStaticMarkup(<HistoryDetailPane {...baseProps} detail={detail} />);
    expect(html).toContain("完整卡片数据损坏或缺失");
    expect(html).toContain("充电；收费");
    expect(html).not.toContain("<article");
  });

  it("文本翻译历史离线渲染双栏原文/译文、学习笔记与截断提示，不展示会触发付费请求的重试按钮", () => {
    const notes: StudyNotes = {
      english: true,
      disputed: false,
      issues: [
        {
          fragment: "goes",
          replacement: "go",
          category: "grammar",
          explanation: "主谓一致错误。",
        },
      ],
      vocab: [
        {
          term: "commute",
          pos: "v",
          meaning: "通勤",
          synonyms: ["travel"],
        },
      ],
      dropped: 0,
      droppedIssues: 0,
      capped: false,
      truncated: false,
    };
    const detail: HistoryDetail = {
      id: 7,
      kind: "text",
      source_text: "I goes home after commute.",
      result_text: "通勤后我回家了。",
      headword: null,
      payload_json: JSON.stringify({ version: 1, truncated: true }),
      study_notes_json: serializeSavedStudyNotes(true, notes),
      source_lang: "en",
      source_lang_name: "英文",
      source_confident: true,
      target_lang: "zh",
      target_lang_name: "中文",
      model: "deepseek-chat",
      truncated: true,
      untranslated: false,
      created_at: NOW,
    };

    const html = renderToStaticMarkup(<HistoryDetailPane {...baseProps} detail={detail} />);
    expect(html).toContain("原文 · 英文");
    expect(html).toContain("译文 · 中文");
    expect(html).toContain("1 处标记");
    expect(html).toContain("学习笔记");
    expect(html).toContain("主谓一致错误。");
    expect(html).toContain("commute");
    expect(html).toContain("这条历史记录在翻译时触到输出上限");
    expect(html).toContain("重新翻译");
    // 只读复习面板的「学习笔记」里不该有会静默发起请求的「重试」按钮
    expect(html).not.toContain(">重试</button>");
  });

  it("部分失败的截屏记录显示截屏专属提示；记录缺失时禁用删除按钮并隐藏重译按钮", () => {
    const captureDetail: HistoryDetail = {
      id: 12,
      kind: "capture",
      source_text: "Hello\nWorld",
      result_text: "你好\nWorld",
      headword: null,
      payload_json: null,
      study_notes_json: null,
      source_lang: "en",
      source_lang_name: "英文",
      source_confident: true,
      target_lang: "zh",
      target_lang_name: "中文",
      model: "deepseek-chat",
      truncated: true,
      untranslated: false,
      created_at: NOW,
    };
    const captureHtml = renderToStaticMarkup(<HistoryDetailPane {...baseProps} detail={captureDetail} />);
    expect(captureHtml).toContain("这条截屏翻译记录有部分区域未能译出");

    const missingHtml = renderToStaticMarkup(
      <HistoryDetailPane {...baseProps} detail={null} missing={true} />,
    );
    expect(missingHtml).toContain("这条历史记录已被删除");
    expect(missingHtml).not.toContain("重新翻译");
    expect(missingHtml).toMatch(/<button[^>]*disabled=""[^>]*>删除<\/button>/);
  });

  it("列表初始视图渲染搜索框（自绘中文占位符）、四个分类筛选与 100 条上限提示", () => {
    const html = renderToStaticMarkup(<HistoryView onReopen={() => {}} />);
    expect(html).toContain("全部");
    expect(html).toContain("查词");
    expect(html).toContain("翻译");
    expect(html).toContain("截图");
    expect(html).toContain("清空历史");
    expect(html).toContain("最近 100 条");
  });
});
