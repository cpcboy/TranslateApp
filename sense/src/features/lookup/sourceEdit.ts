/**
 * 可编辑「原文」栏里的纯逻辑，单独放出来是为了能写单测（组件本身在 node 下没有 DOM）。
 */
import type { StudyIssue } from "../../lib/studyNotes";
import { sliceAround } from "./reading";

/** 停顿多久后自动重新翻译（毫秒） */
export const AUTO_TRANSLATE_DELAY_MS = 800;

/** 草稿非空且与当前已提交的 `source` 不同时，才需要触发重新翻译 */
export function shouldAutoTranslate(draft: string, source: string): boolean {
  const trimmed = draft.trim();
  return trimmed.length > 0 && trimmed !== source;
}

/** ⌘Enter / Ctrl+Enter 立即翻译（输入法组字时不拦） */
export function isImmediateTranslateShortcut(event: {
  key: string;
  metaKey: boolean;
  ctrlKey: boolean;
  isComposing?: boolean;
  keyCode?: number;
}): boolean {
  return (
    event.key === "Enter" &&
    (event.metaKey || event.ctrlKey) &&
    !event.isComposing &&
    event.keyCode !== 229
  );
}

/** 窗口重新获得焦点时，焦点还在「原文」编辑器里就不要抢回顶部输入框 */
export function shouldFocusTopInputOnWindowFocus(
  activeElement: { hasAttribute?: (name: string) => boolean } | null,
): boolean {
  return !(activeElement?.hasAttribute?.("data-source-editor") === true);
}

const WORD_OR_HAN = /[A-Za-z0-9]+|[\u3400-\u9fff]/g;

/**
 * 正在编辑原文时，决定还留着哪些旧的语法波浪线：
 * - 内容没变，原样保留；
 * - 清空了，全部收掉；
 * - 只改了几个词时保留还对得上的未改错误（`splitMarked` 找不到改掉的词自然不画）；
 * - 全选贴了另一段无关文字（重叠词不足 1/3），立刻清掉旧波浪线避免误标。
 */
export function issuesStillRelevant(source: string, draft: string, issues: StudyIssue[]): StudyIssue[] {
  if (issues.length === 0) return issues;
  if (draft === source) return issues;
  if (!draft.trim()) return [];
  const sourceWords = source.toLowerCase().match(WORD_OR_HAN) ?? [];
  if (sourceWords.length === 0) return issues;
  const draftWords = draft.toLowerCase().match(WORD_OR_HAN) ?? [];
  const draftCounts = new Map<string, number>();
  for (const word of draftWords) draftCounts.set(word, (draftCounts.get(word) ?? 0) + 1);
  let overlap = 0;
  for (const word of sourceWords) {
    const left = draftCounts.get(word) ?? 0;
    if (left > 0) {
      overlap += 1;
      draftCounts.set(word, left - 1);
    }
  }
  const threshold = Math.ceil(sourceWords.length / 3);
  return overlap >= threshold ? issues : [];
}

/** 从 `<textarea>` 读取当前选中的文本与以其为中心的上下文；未选中或只有标点/表情时返回 null */
export function readTextareaSelection(
  area: { value: string; selectionStart: number | null; selectionEnd: number | null } | null,
): { text: string; context: string; start: number; end: number } | null {
  if (!area) return null;
  const { selectionStart, selectionEnd } = area;
  if (typeof selectionStart !== "number" || typeof selectionEnd !== "number" || selectionStart === selectionEnd) {
    return null;
  }
  const start = Math.min(selectionStart, selectionEnd);
  const end = Math.max(selectionStart, selectionEnd);
  const raw = area.value.slice(start, end);
  const text = raw.trim();
  if (!/[\p{L}\p{N}]/u.test(text)) return null;
  const leading = raw.length - raw.trimStart().length;
  const context = sliceAround(area.value, start + leading, text.length);
  return { text, context, start, end };
}

/** 在镜像层里找到字符区间 `[start, end]` 的屏幕坐标（供 ⌘⇧D 弹出浮层）；没有 DOM Range 时回退到容器左上角附近 */
export function mirrorSelectionRect(
  mirror: Element | null,
  start: number,
  end: number,
  fallback: { left: number; top: number },
): { left: number; bottom: number } {
  const defaultRect = { left: fallback.left + 24, bottom: fallback.top + 48 };
  if (!mirror || typeof document === "undefined" || typeof document.createRange !== "function") {
    return defaultRect;
  }
  const textNodes: Node[] = [];
  const collect = (node: Node) => {
    if (node.nodeType === 3) {
      textNodes.push(node);
      return;
    }
    const children = node.childNodes;
    for (let i = 0; i < children.length; i += 1) collect(children[i]);
  };
  collect(mirror);
  if (textNodes.length === 0) return defaultRect;

  let cursor = 0;
  let startNode: Node | null = null;
  let startOffset = 0;
  let endNode: Node | null = null;
  let endOffset = 0;
  const lo = Math.min(start, end);
  const hi = Math.max(start, end);

  for (const node of textNodes) {
    const len = node.textContent?.length ?? 0;
    const next = cursor + len;
    if (!startNode && lo <= next) {
      startNode = node;
      startOffset = Math.max(0, lo - cursor);
    }
    if (startNode && hi <= next) {
      endNode = node;
      endOffset = Math.max(0, hi - cursor);
      break;
    }
    cursor = next;
  }
  if (!startNode) return defaultRect;
  if (!endNode) {
    const last = textNodes[textNodes.length - 1];
    endNode = last;
    endOffset = last.textContent?.length ?? 0;
  }

  try {
    const range = document.createRange();
    range.setStart(startNode, startOffset);
    range.setEnd(endNode, endOffset);
    const rect = range.getBoundingClientRect();
    if (rect.width > 0 || rect.height > 0) {
      return { left: rect.left, bottom: rect.bottom };
    }
  } catch {
    /* 镜像与选区短暂不一致时退回默认位置 */
  }
  return defaultRect;
}
