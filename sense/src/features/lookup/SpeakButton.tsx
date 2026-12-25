import { useEffect, useId } from "react";
import { cn } from "../../lib/cn";
import { useSpeech } from "../../lib/speech";

/**
 * 朗读按钮：点一下读，正在读时再点一下停。
 * `label` 说清楚读的是什么（给读屏和悬停提示）；`caption` 是写在图标后面的字，不给就只有图标。
 *
 * 没读成的说明不写在按钮旁边：它是读着的时候冒出来的，会把正文往下推、把「停止」从鼠标底下挪走。
 * 词卡的写在 `LookupView` 底部；阅读视图和设置给一个 `speakId`，自己用 [`SpeakProblem`] 摆。
 */
export function SpeakButton({
  text,
  lang,
  label,
  caption,
  captionClassName,
  disabled = false,
  className,
  speakId,
  explain = false,
}: {
  text: string;
  /** 语言代码，与 Rust 语言表一致（en / zh / ja……） */
  lang: string;
  label: string;
  caption?: string;
  /** 地方窄时用它把字藏起来，只留图标 */
  captionClassName?: string;
  disabled?: boolean;
  className?: string;
  speakId?: string;
  /** 用不了选中的声音时说明原因 */
  explain?: boolean;
}) {
  const ownId = useId();
  const id = speakId ?? ownId;
  const active = useSpeech((state) => state.speaking === id);
  const loading = useSpeech((state) => state.speaking === id && state.loading);
  const toggle = useSpeech((state) => state.toggle);
  const stop = useSpeech((state) => state.stop);

  // 要读的内容换了、或按钮不在了（查了别的词、退出阅读视图）：别对着已经看不见的内容继续念
  useEffect(() => () => stop(id), [stop, id, text]);

  const title = active ? "停止朗读" : label;
  return (
    <button
      type="button"
      aria-label={title}
      aria-pressed={active}
      aria-busy={loading}
      title={title}
      disabled={disabled}
      onClick={(event) => {
        event.stopPropagation(); // 例句整块点一下是展开义项，点喇叭只朗读
        toggle(id, text, lang, explain);
      }}
      className={cn(
        "inline-flex shrink-0 items-center gap-1.5 whitespace-nowrap rounded-md border px-1.5 py-1 text-[12.5px] disabled:opacity-50",
        active
          ? "border-[rgba(255,107,74,0.5)] text-acc"
          : "border-line text-muted hover:border-line-strong hover:text-paper",
        loading && "animate-pulse", // 声音还没到：闪着，说明点上了
        className,
      )}
    >
      <SpeakerIcon active={active} />
      {caption && <span className={captionClassName}>{active ? "停止" : caption}</span>}
    </button>
  );
}

/** 这颗按钮上一次没读成、或换成了系统语音的原因；没有就什么都不画 */
export function SpeakProblem({ id }: { id: string }) {
  const problem = useSpeakProblem(id);
  return (
    problem && (
      <span role="alert" className="text-[13px] leading-relaxed text-[#f0b45e]">
        {problem}
      </span>
    )
  );
}

export function useSpeakProblem(id: string): string | null {
  return useSpeech((state) => (state.problem?.id === id ? state.problem.message : null));
}

/** 现在挂着的说明是哪颗按钮的；没有为 null */
export function useSpeakProblemId(): string | null {
  return useSpeech((state) => state.problem?.id ?? null);
}

function SpeakerIcon({ active }: { active: boolean }) {
  return (
    <svg aria-hidden="true" viewBox="0 0 16 16" className="h-4 w-4" fill="none" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" strokeLinejoin="round">
      {active ? (
        <rect x="4" y="4" width="8" height="8" rx="1" fill="currentColor" />
      ) : (
        <>
          <path d="M2.5 6v4h2.3L8.5 13V3L4.8 6z" fill="currentColor" />
          <path d="M10.8 5.8a3.2 3.2 0 0 1 0 4.4M12.6 4a5.8 5.8 0 0 1 0 8" />
        </>
      )}
    </svg>
  );
}
