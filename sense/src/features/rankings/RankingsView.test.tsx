import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";
import type { RankingItem } from "../../lib/ipc";
import { RankingRow, RankingsView } from "./RankingsView";

function sampleItem(over: Partial<RankingItem> = {}): RankingItem {
  return {
    rank: 1,
    board: "lookup_word",
    sub_kind: "word",
    item_key: "receive",
    display_label: "receive",
    secondary_label: "/rɪˈsiːv/ · v.",
    explanation: "收到；接收",
    total_hits: 9,
    active_days: 4,
    sentence_count: 6,
    last_seen_at: Date.now(),
    examples: [
      {
        day_key: "2026-12-27",
        wrong_text: "recieve",
        right_text: "receive",
        sentence_text: "Did you receive my email yesterday?",
        explanation: "c 后面写 ei。",
        created_at: Date.now(),
      },
    ],
    ...over,
  };
}

describe("RankingRow 与 RankingsView 渲染", () => {
  it("高频查词行展示名次、频次/天数/句数、朗读与查词按钮，展开后展示真实例句", () => {
    const html = renderToStaticMarkup(
      <ol>
        <RankingRow
          item={sampleItem()}
          maxHits={9}
          open={true}
          onToggle={() => {}}
          onLookupWord={vi.fn()}
          onDelete={() => {}}
        />
      </ol>,
    );
    expect(html).toContain("#1");
    expect(html).toContain("receive");
    expect(html).toContain("查词");
    expect(html).toContain("9</b> 次 · 4 天 · 6 句");
    expect(html).toContain("Did you receive my email yesterday?");
    expect(html).toContain("朗读 receive");
  });

  it("高频易错行展示错句划掉、正确写法与例句，易错语法不显示查词按钮", () => {
    const html = renderToStaticMarkup(
      <ol>
        <RankingRow
          item={sampleItem({
            rank: 2,
            board: "mistake",
            sub_kind: "mistake_grammar",
            item_key: "mistake_grammar:tense",
            display_label: "时态错误",
            secondary_label: "时态 · 动词时间与形态",
            explanation: "过去时间用过去式。",
            examples: [
              {
                day_key: "2026-12-26",
                wrong_text: "He go",
                right_text: "He went",
                sentence_text: "He go to school yesterday.",
                explanation: "过去时间用过去式。",
                created_at: Date.now(),
              },
            ],
          })}
          maxHits={12}
          open={true}
          onToggle={() => {}}
          onLookupWord={vi.fn()}
          onDelete={() => {}}
        />
      </ol>,
    );
    expect(html).toContain("#2");
    expect(html).toContain("时态错误");
    expect(html).toContain("易错语法");
    expect(html).toMatch(/<del[^>]*>He go<\/del>/);
    expect(html).toMatch(/<ins[^>]*>He went<\/ins>/);
    expect(html).toContain("朗读 He went");
    expect(html).not.toContain("朗读例句");
    expect(html).not.toContain(">查词</button>");
  });

  it("主视图展示三大榜单、滚动 30 天每日更新文案、1000 条上限与自绘中文搜索占位符", () => {
    const html = renderToStaticMarkup(<RankingsView onLookupWord={() => {}} />);
    expect(html).toContain("高频查词");
    expect(html).toContain("高频语法");
    expect(html).toContain("高频易错");
    expect(html).toContain("近 30 天");
    expect(html).toContain("每日自动更新");
    expect(html).toContain("1000 条");
    expect(html).toContain("清空本榜");
  });
});
