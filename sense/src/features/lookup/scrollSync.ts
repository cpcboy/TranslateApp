/** 两栏同步滚动：只用到滚动容器的这三个字段，测试里可以用假对象代替 DOM。 */
export interface ScrollBox {
  scrollTop: number;
  readonly scrollHeight: number;
  readonly clientHeight: number;
}

/** 回响判定的容差：写入与事件读数之间允许差 1px（设备像素取整） */
const ECHO_TOLERANCE = 1;
/**
 * 回响的保质期，只是兜底：窗口被遮挡、主线程卡住，回响迟到超过它就不再认，
 * 代价至多一次 1px 的毛刺。设得太短会出事——帧间隔超过它，每个回响都迟到，
 * 写回循环就复发（200ms 时实测，每帧 ≥250ms 的卡顿下两栏照样漂）
 */
const ECHO_TTL_MS = 1000;

/**
 * 按比例把一栏的滚动位置带到另一栏。
 *
 * 写对方的 `scrollTop` 会让对方也触发 scroll 事件（下一帧才到）。以前靠「同一帧内互斥」
 * 挡这个回响，但事件到的时候互斥早已解除，对方就把它当成用户滚动、又按比例写回来；
 * WebKit 写 scrollTop 会取整，每个来回丢 1px，两栏就一直往顶部漂，用户停手了也停不下来。
 *
 * 现在记下每次写进去的位置：对方的下一个 scroll 事件如果还停在这个位置，就是我们自己的回响，
 * 直接忽略、不再往回写；位置对不上，说明用户又动了它，照常同步。回响不会引出新的写入，
 * 所以循环从结构上就不存在；判定靠位置，不靠帧时序（保质期只是兜底，见 ECHO_TTL_MS）。
 */
export function createScrollSync(now: () => number = () => performance.now()) {
  const echoes = new Map<ScrollBox, { top: number; at: number }>();
  /** 两栏现在是不是对齐的：上一次滚动是同步过去的 */
  let aligned = false;
  /** 每一栏上次认下来的样子：停在哪、栏多高、内容多高 */
  const seen = new Map<ScrollBox, { top: number; pane: number; content: number }>();
  /** 栏高变化之后，每一栏比对方多读了多少（占全程的比例） */
  let lead: Map<ScrollBox, number> | null = null;

  const span = (box: ScrollBox) => Math.max(0, box.scrollHeight - box.clientHeight);
  const progress = (box: ScrollBox, top = box.scrollTop) => Math.min(1, Math.max(0, top / Math.max(1, span(box))));
  const note = (box: ScrollBox) =>
    seen.set(box, { top: box.scrollTop, pane: box.clientHeight, content: box.scrollHeight });
  const setLead = (box: ScrollBox, other: ScrollBox, by: number) => {
    lead = new Map([
      [box, by],
      [other, -by],
    ]);
  };
  /** 内容重排过，或者还没见过。内容比栏矮时 scrollHeight 就是栏高，跟着栏高变的不算重排 */
  const reflowed = (box: ScrollBox) => {
    const last = seen.get(box);
    if (!last) return true;
    return last.content !== box.scrollHeight && last.content > last.pane && box.scrollHeight > box.clientHeight;
  };

  /**
   * `from` 现在的位置，对应 `to` 的哪里：整篇的比例，加上栏高变化留下的错位。
   * 栏高变过时两栏的比例对不上了，马上改正对方就会跳一大截，所以错位先留着，边滚边还：
   * 平摊在往这一头剩下的路上，到头时正好还完；路不够长，就滚多远还多远（对方最多走平时的两倍快），不跳。
   * 栏高为什么变不用知道：学习笔记、语言选择器、输入框长高、拖窗口，都在下一次滚动时和上次认下的栏高比出来。
   */
  function counterpart(from: ScrollBox, to: ScrollBox): number {
    const at = progress(from);
    if (!aligned || reflowed(from) || reflowed(to)) {
      lead = null;
      return at * span(to);
    }
    const last = seen.get(from)!;
    const was = progress(from, last.top);
    if (last.pane !== from.clientHeight || seen.get(to)!.pane !== to.clientHeight) setLead(from, to, was - progress(to));
    const by = lead?.get(from) ?? 0;
    const ahead = at > was ? 1 - was : was;
    const gap = Math.abs(by);
    const paid = Math.min(gap, Math.abs(at - was) * Math.min(1, gap / Math.max(ahead, 1e-6)));
    const rest = by - Math.sign(by) * paid;
    setLead(from, to, rest);
    return (at - rest) * span(to);
  }

  function sync(from: ScrollBox, to: ScrollBox): void {
    const echo = echoes.get(from);
    if (echo) {
      // 命中后刻意不删条目：一次写入之后可能连着来不止一个事件，都得认出来
      if (now() - echo.at <= ECHO_TTL_MS && Math.abs(from.scrollTop - echo.top) <= ECHO_TOLERANCE) return;
      echoes.delete(from); // 过期，或者用户在回响之前又动了它：这是真滚动
    }

    const before = to.scrollTop;
    to.scrollTop = counterpart(from, to);
    aligned = true;
    note(from);
    note(to);
    // 以写完之后读到的位置为准（取整、夹到边界后的实际值）；没动就不会有事件，也就不用记
    if (to.scrollTop !== before) echoes.set(to, { top: to.scrollTop, at: now() });
  }

  /**
   * 认下一栏现在的位置：接下来停在这里的 scroll 事件不是用户滚的，不带动对方。
   * 用在内容变矮、浏览器把滚动位置往回夹的时候（读 `scrollTop` 会先完成排版，拿到的就是夹完的值）。
   * 给了 `other` 说明是栏高变了：两栏都认下来，本来对齐的，接下来就从这两个位置接着同步。
   */
  sync.hold = (pane: ScrollBox, other?: ScrollBox): void => {
    if (other && aligned) setLead(pane, other, progress(pane) - progress(other));
    for (const item of other ? [pane, other] : [pane]) {
      echoes.set(item, { top: item.scrollTop, at: now() });
      note(item);
    }
  };

  /** 新开始一次翻译：两栏回到开头，以前的对应关系作废 */
  sync.reset = (): void => {
    aligned = false;
    lead = null;
    seen.clear();
  };

  return sync;
}
