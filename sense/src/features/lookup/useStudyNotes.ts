import { useCallback, useEffect, useRef, useState } from "react";
import { fetchStudyNotes, type StudyNotes, type StudyRequest } from "../../lib/studyNotes";

export type StudyState =
  | { status: "loading" }
  | { status: "done"; notes: StudyNotes }
  | { status: "error"; message: string };

const keyOf = (request: StudyRequest) => `${request.check ? "check" : "vocab"}\n${request.text}`;

/**
 * 学习笔记的取用：`request` 为 null（还在翻译、没写完、不是英文）就什么也没有。
 * 结果记着它是哪一份的：换了一篇之后，上一篇的笔记（包括还在路上的）不会画到新的一篇上；
 * 同一份内容（重新翻译、原文没变）不再问第二次。
 */
export function useStudyNotes(request: StudyRequest | null): { study: StudyState | null; retry: () => void } {
  const [held, setHeld] = useState<{ key: string; state: StudyState } | null>(null);
  // 最近一次发出去的是哪一份；序号管重试：同一份点了两次，只认后一次
  const asked = useRef<string | null>(null);
  const seq = useRef(0);
  const pending = useRef(false);
  const mounted = useRef(true);

  const key = request ? keyOf(request) : null;
  const text = request?.text ?? "";
  const check = request?.check ?? false;

  const load = useCallback(() => {
    if (key === null) return;
    asked.current = key;
    const my = ++seq.current;
    const isCurrent = () => mounted.current && my === seq.current;
    const show = (state: StudyState) => {
      if (!isCurrent()) return;
      pending.current = state.status === "loading";
      setHeld({ key, state });
    };
    show({ status: "loading" });
    void fetchStudyNotes({ text, check }, isCurrent).then(
      (notes) => show({ status: "done", notes }),
      (err) => show({ status: "error", message: String(err).replace(/^Error:\s*/, "").replace(/[。.\s]+$/, "") }),
    );
  }, [key, text, check]);

  /** 还在路上的那一份没人要了：它的回复不合格也不再重试（那是白花一次请求）；回到同一份时重新问 */
  const abandon = useCallback(() => {
    if (!pending.current) return;
    seq.current += 1;
    asked.current = null;
    pending.current = false;
  }, []);

  // 退出阅读视图之后同样不再重试。只记「还在不在」、不在清理里作废：
  // 开发模式的 StrictMode 会把 effect 清理一遍再重跑，作废了就会对同一份多发一次请求
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  useEffect(() => {
    if (key === null) abandon(); // 开始译另一篇、重新翻译：译完之前没有要问的
    else if (key !== asked.current) load();
  }, [key, load, abandon]);

  return { study: held && held.key === key ? held.state : null, retry: load };
}
