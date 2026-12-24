import { MAX_ISSUES, type StudyIssue, type StudyNotes } from "../../lib/studyNotes";
import { issueLabel, posLabel } from "./labels";
import type { StudyState } from "./useStudyNotes";

/** 标题栏上的一句话：收起时也看得到有没有写错 */
export function studySummary(study: StudyState, check: boolean): string {
  if (study.status === "loading") return check ? "正在检查写法、挑重点词…" : "正在挑重点词…";
  if (study.status === "error") return "没有生成";
  const { issues, vocab } = study.notes;
  const parts: string[] = [];
  if (issues.length > 0) parts.push(`${study.notes.capped ? "至少 " : ""}${issues.length} 处要改`);
  else if (check && isClean(study.notes)) parts.push("没发现错误");
  if (vocab.length > 0) parts.push(`${vocab.length} 个重点词`);
  // 收起时下面的说明看不见，降级在这里也要说
  if (study.notes.dropped > 0) parts.push(`略过 ${study.notes.dropped} 条`);
  if (study.notes.truncated) parts.push("没写完");
  return parts.join(" · ") || "没有要记的词";
}

/** 有错误被略过、没写完，都不能说「没发现错误」；只是略过了重点词，不影响这句话 */
const isClean = (notes: StudyNotes) => notes.issues.length === 0 && notes.droppedIssues === 0 && !notes.truncated;

/**
 * 学习笔记：写错的地方（改法 + 为什么）、重点词汇（词义 + 近义词）。
 * 放在两栏下面、自己滚，不插进正文：正文的滚动位置和两栏同步都不受它影响。
 */
export function StudyPanel({
  study,
  check,
  open,
  onToggle,
  onRetry,
}: {
  study: StudyState;
  check: boolean;
  open: boolean;
  onToggle: () => void;
  onRetry: () => void;
}) {
  const done = study.status === "done";
  return (
    <section
      aria-label="学习笔记"
      className="flex max-h-[46%] shrink-0 flex-col overflow-hidden rounded-2xl border border-line bg-panel"
    >
      <header className="flex shrink-0 flex-wrap items-center justify-between gap-x-3 gap-y-1.5 px-4 py-2.5">
        <div role="status" className="flex flex-wrap items-baseline gap-x-2">
          <span className="text-[14px] font-medium text-paper">学习笔记</span>
          <span className="text-[13px] text-muted">{studySummary(study, check)}</span>
        </div>
        {done && (
          <button
            type="button"
            aria-expanded={open}
            onClick={onToggle}
            className="whitespace-nowrap rounded-md border border-line px-2.5 py-1 text-[12.5px] text-muted hover:border-line-strong hover:text-paper"
          >
            {open ? "收起" : "展开"}
          </button>
        )}
      </header>

      {study.status === "error" && (
        <div role="alert" className="min-h-0 overflow-y-auto border-t border-line px-4 py-3">
          <p className="text-[13.5px] leading-relaxed text-[#f0b45e]">
            学习笔记没有生成：{study.message}。译文不受影响。
          </p>
          <button
            type="button"
            onClick={onRetry}
            className="mt-2 rounded-md border border-line-strong px-3 py-1.5 text-[13px] text-paper hover:bg-[rgba(248,246,241,0.06)]"
          >
            重试
          </button>
        </div>
      )}

      {done && open && (
        <div className="@container min-h-0 overflow-y-auto border-t border-line px-4 py-3">
          <div className={check ? "grid gap-x-7 gap-y-4 @xl:grid-cols-2" : ""}>
            {check && <Issues notes={study.notes} />}
            <Words notes={study.notes} wide={!check} />
          </div>
          <Caveat notes={study.notes} onRetry={onRetry} />
        </div>
      )}
    </section>
  );
}

function Issues({ notes }: { notes: StudyNotes }) {
  return (
    <div>
      <h2 className="text-[13px] text-subtle">写错的地方</h2>
      {notes.issues.length > 0 ? (
        <ol className="mt-2 space-y-3">
          {notes.issues.map((issue, index) => (
            <Issue key={`${index}\u0000${issue.fragment}\u0000${issue.replacement}`} issue={issue} />
          ))}
        </ol>
      ) : (
        <p className="mt-2 text-[14px] leading-relaxed text-muted">
          {isClean(notes) ? "没发现语法和用词错误。" : "这次没能确认有没有错误。"}
        </p>
      )}
    </div>
  );
}

/** 错的划掉、对的加粗，中间有箭头：不只靠颜色区分 */
function Issue({ issue }: { issue: StudyIssue }) {
  return (
    <li>
      <p className="text-[15px] leading-relaxed">
        <del className="text-[#f6b09b] decoration-[#ff6b4a]">{issue.fragment}</del>
        <span aria-hidden="true" className="px-2 font-mono text-subtle">
          →
        </span>
        <span className="sr-only">改为</span>
        {issue.replacement ? (
          <ins className="font-semibold text-[#a9cf92] no-underline">{issue.replacement}</ins>
        ) : (
          <span className="font-semibold text-[#a9cf92]">删掉</span>
        )}
        <span className="ml-2.5 whitespace-nowrap rounded border border-line px-1.5 py-0.5 text-[12px] text-subtle">
          {issueLabel(issue.category)}
        </span>
      </p>
      <p className="mt-1 text-[13.5px] leading-relaxed text-muted">{issue.explanation}</p>
    </li>
  );
}

function Words({ notes, wide }: { notes: StudyNotes; wide: boolean }) {
  const words = notes.vocab;
  // 词被略过了、还没轮到就断了：是没拿到，不是没有
  const lost = notes.truncated || notes.dropped > notes.droppedIssues;
  return (
    <div>
      <h2 className="text-[13px] text-subtle">重点词汇</h2>
      {words.length > 0 ? (
        <ul className={wide ? "mt-2 grid gap-x-7 gap-y-2.5 @xl:grid-cols-2" : "mt-2 space-y-2.5"}>
          {words.map((word) => (
            <li key={word.term}>
              <p className="text-[15px] leading-relaxed text-muted">
                <b className="font-semibold text-paper">{word.term}</b>
                <span className="px-1.5 text-[12.5px] text-subtle">{posLabel(word.pos)}</span>
                {word.meaning}
              </p>
              {word.synonyms.length > 0 && (
                <p className="text-[14px] leading-relaxed text-muted">
                  <span className="text-subtle">近义 </span>
                  {word.synonyms.join(" / ")}
                </p>
              )}
            </li>
          ))}
        </ul>
      ) : (
        <p className="mt-2 text-[14px] leading-relaxed text-muted">
          {lost ? "这次没能列出重点词汇。" : "这段话里没有要单独记的词。"}
        </p>
      )}
    </div>
  );
}

/** 降级要明说；不全的可以再要一次，列满上限的再要也一样，不给按钮 */
function Caveat({ notes, onRetry }: { notes: StudyNotes; onRetry: () => void }) {
  const parts: string[] = [];
  if (notes.capped) parts.push(`最多列 ${MAX_ISSUES} 处，后面可能还有没列出来的错误`);
  if (notes.dropped > 0) parts.push(`有 ${notes.dropped} 条格式不对或在原文里找不到，已略过`);
  if (notes.truncated) parts.push("模型没有写完，内容可能不全");
  if (parts.length === 0) return null;
  return (
    <p className="mt-3 text-[13px] leading-relaxed text-[#f0b45e]">
      {parts.join("；")}。
      {(notes.dropped > 0 || notes.truncated) && (
        <button
          type="button"
          onClick={onRetry}
          className="ml-2 rounded-md border border-line-strong px-2.5 py-0.5 text-[12.5px] text-paper hover:bg-[rgba(248,246,241,0.06)]"
        >
          重试
        </button>
      )}
    </p>
  );
}
