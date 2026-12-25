import { describe, expect, it } from "vitest";
import { createScrollSync, type ScrollBox } from "./scrollSync";

/**
 * 假滚动容器，照 WebKit 的行为：写 scrollTop 会取整并夹到 [0, 最大值]；
 * 位置真的变了才排一个 scroll 事件，事件下一帧才派发（读的是派发时的位置）。
 */
class FakePane implements ScrollBox {
  private top = 0;
  fired = false;
  constructor(
    readonly scrollHeight: number,
    readonly clientHeight: number,
  ) {}
  get scrollTop() {
    return this.top;
  }
  set scrollTop(value: number) {
    const max = Math.max(0, this.scrollHeight - this.clientHeight);
    const next = Math.min(max, Math.max(0, Math.floor(value)));
    if (next !== this.top) this.fired = true;
    this.top = next;
  }
  /** macOS 橡皮筋：用户拖过了边界，位置临时超出 [0, 最大值]，写入才会被夹回来 */
  overscroll(top: number) {
    this.top = top;
    this.fired = true;
  }
}

/** 把两栏接上同步，并模拟逐帧派发 scroll 事件；frameMs 是帧间隔（卡顿时可以很大） */
function mount(left: FakePane, right: FakePane, frameMs = 16) {
  let clock = 0;
  const sync = createScrollSync(() => clock);
  let handled = 0;
  return {
    /** 派发这一帧该到的 scroll 事件；返回是否还有事件在路上 */
    frame() {
      clock += frameMs;
      const events = [left, right].filter((pane) => pane.fired);
      events.forEach((pane) => (pane.fired = false));
      for (const pane of events) {
        handled += 1;
        if (pane === left) sync(left, right);
        else sync(right, left);
      }
      return left.fired || right.fired;
    },
    get handled() {
      return handled;
    },
  };
}

/** 用户拖动 pane 滚到 target：每帧走一小段（带小数，贴近触控板），然后停手 */
function userScroll(pane: FakePane, rig: ReturnType<typeof mount>, to: number) {
  // 有上限：同步逻辑退化成互相推的时候，用户永远滚不到目标，要让测试红灯而不是卡死
  for (let step = 0; step < 400 && Math.abs(pane.scrollTop - to) > 1; step += 1) {
    pane.scrollTop = pane.scrollTop + Math.sign(to - pane.scrollTop) * Math.min(37.3, Math.abs(to - pane.scrollTop));
    rig.frame();
  }
}

/** 停手之后再放 N 帧，数还有多少个事件被处理 */
function settle(rig: ReturnType<typeof mount>, frames = 300) {
  const before = rig.handled;
  for (let i = 0; i < frames; i += 1) rig.frame();
  return rig.handled - before;
}

describe("两栏同步滚动", () => {
  it("用户停手后，两栏不再互相推：停手后只处理一个回响事件，位置纹丝不动", () => {
    // 原文比译文长得多（比例 ≠ 1），取整才会让每个来回丢 1px
    const left = new FakePane(8370, 639);
    const right = new FakePane(5770, 639);
    const rig = mount(left, right);

    userScroll(left, rig, 602);
    const stopped = { left: left.scrollTop, right: right.scrollTop };

    const handledAfterStop = settle(rig);
    expect(handledAfterStop).toBeLessThanOrEqual(1);
    expect({ left: left.scrollTop, right: right.scrollTop }).toEqual(stopped);
  });

  it("译文比原文长：同样停得住", () => {
    const left = new FakePane(5770, 639);
    const right = new FakePane(8370, 639);
    const rig = mount(left, right);

    userScroll(left, rig, 1203);
    const stopped = { left: left.scrollTop, right: right.scrollTop };

    expect(settle(rig)).toBeLessThanOrEqual(1);
    expect({ left: left.scrollTop, right: right.scrollTop }).toEqual(stopped);
  });

  it("按比例跟随：滚到一半、到底、回到顶，另一栏同步", () => {
    const left = new FakePane(8000, 600); // 最大 7400
    const right = new FakePane(4000, 600); // 最大 3400
    const rig = mount(left, right);

    userScroll(left, rig, 3700);
    settle(rig, 5);
    expect(right.scrollTop).toBe(1700);

    userScroll(left, rig, 7400);
    settle(rig, 5);
    expect(right.scrollTop).toBe(3400);

    userScroll(left, rig, 0);
    settle(rig, 5);
    expect(right.scrollTop).toBe(0);
  });

  it("反方向也一样：用户滚右栏，左栏跟着，也停得住", () => {
    const left = new FakePane(8370, 639);
    const right = new FakePane(5770, 639);
    const rig = mount(left, right);

    userScroll(right, rig, 2500);
    settle(rig, 5);
    expect(left.scrollTop).toBeGreaterThan(3500); // 2500/5131 × 7731 ≈ 3767

    const stopped = { left: left.scrollTop, right: right.scrollTop };
    expect(settle(rig)).toBeLessThanOrEqual(1);
    expect({ left: left.scrollTop, right: right.scrollTop }).toEqual(stopped);
  });

  it("回响还没到、用户已经又滚了这一栏：不能被当成回响吞掉", () => {
    const left = new FakePane(8000, 600);
    const right = new FakePane(4000, 600);
    const rig = mount(left, right);

    left.scrollTop = 1000;
    rig.frame(); // 左栏事件：右栏被写成 459，回响在路上
    expect(right.scrollTop).toBe(459);

    right.scrollTop = 520; // 用户在回响到达前亲手往下滚了 61px（小幅滚动也得算数）
    rig.frame(); // 右栏的事件：位置对不上写入值，是真滚动

    expect(left.scrollTop).toBe(Math.floor((520 / 3400) * 7400));
  });

  it("回响到达时位置与写入值差 1px（设备像素取整）：仍认得出是回响", () => {
    const left = new FakePane(8000, 600);
    const right = new FakePane(4000, 600);
    const rig = mount(left, right);

    left.scrollTop = 1000;
    rig.frame(); // 写了右栏（459）
    right.scrollTop = right.scrollTop + 1; // 回响到达前，右栏被排版挪了 1px
    right.fired = true; // 它自己的 scroll 事件

    rig.frame(); // 右栏的事件：差 1px 以内，是回响，不能往回写左栏
    expect(left.scrollTop).toBe(1000);
  });

  it("主线程卡顿（一帧 250ms，远慢于 16ms）：回响迟到也停得住", () => {
    const left = new FakePane(8370, 639);
    const right = new FakePane(5770, 639);
    const rig = mount(left, right, 250);

    userScroll(left, rig, 602);
    const stopped = { left: left.scrollTop, right: right.scrollTop };

    expect(settle(rig)).toBeLessThanOrEqual(1);
    expect({ left: left.scrollTop, right: right.scrollTop }).toEqual(stopped);
  });

  it("对方被夹在边界上（橡皮筋拖过头）：回响认的是夹紧后的读数，不是算出来的目标", () => {
    const left = new FakePane(8000, 600); // 最大 7400
    const right = new FakePane(4000, 600); // 最大 3400
    const rig = mount(left, right);

    left.overscroll(8200); // 拖过了底：比例 > 1，算出的目标超过右栏的最大值
    rig.frame(); // 右栏被夹到 3400
    expect(right.scrollTop).toBe(3400);

    rig.frame(); // 右栏的回响事件：读数 3400 就是写入后的位置，不能当真滚动写回
    expect(left.scrollTop).toBe(8200);
  });

  it("没写动对方就不登记回响：之后用户 1px 的真滚动照常同步", () => {
    const left = new FakePane(8000, 600);
    const right = new FakePane(4000, 600);
    let now = 0;
    const sync = createScrollSync(() => now);

    right.scrollTop = 459; // 用户自己滚到的，没有回响条目
    left.scrollTop = 1000;
    sync(left, right); // 目标还是 459：没动，不会有事件，也不该记回响

    right.scrollTop = 460; // 用户再往下滚 1px
    sync(right, left);
    expect(left.scrollTop).toBe(Math.floor((460 / 3400) * 7400));
  });

  it("回响过期后，同一位置的事件算用户滚的", () => {
    let now = 0;
    const left = new FakePane(8000, 600);
    const right = new FakePane(4000, 600);
    const sync = createScrollSync(() => now);

    left.scrollTop = 1000;
    sync(left, right); // 写了右栏（459），记下回响
    expect(right.scrollTop).toBe(459);

    sync(right, left); // 回响还新鲜：被忽略，左栏纹丝不动
    expect(left.scrollTop).toBe(1000);

    now = 1500; // 超过保质期：同一位置的事件不再是回响
    sync(right, left);
    expect(left.scrollTop).toBe(Math.floor((459 / 3400) * 7400));
  });

  it("对方没有滚动范围（内容比窗口短）：不写、不报错", () => {
    const left = new FakePane(8000, 600);
    const right = new FakePane(500, 600);
    const rig = mount(left, right);

    userScroll(left, rig, 3000);
    expect(right.scrollTop).toBe(0);
    expect(settle(rig)).toBe(0);
  });

  describe("栏高变了（学习笔记展开、收起）", () => {
    const pane = (scrollHeight: number, clientHeight: number) => ({ scrollTop: 0, scrollHeight, clientHeight });
    /** 对齐到 left = 1000 之后，两栏一起变矮 318px */
    const expanded = () => {
      let now = 0;
      const left = pane(2700, 560);
      const right = pane(1520, 560);
      const sync = createScrollSync(() => (now += 2000));
      left.scrollTop = 1000;
      sync(left, right);
      const before = right.scrollTop;
      left.clientHeight = right.clientHeight = 242;
      sync.hold(left, right);
      return { left, right, sync, before };
    };

    it("再滚 2px，对方只跟着动一点点，不跳", () => {
      const { left, right, sync, before } = expanded();
      left.scrollTop = 1002;
      sync(left, right);
      expect(Math.abs(right.scrollTop - before)).toBeLessThan(3);
      right.scrollTop = before;
      sync(right, left);
      expect(Math.abs(left.scrollTop - 1000)).toBeLessThan(3);
    });

    it("滚到头、滚到底，两栏仍然同时到；拖过了头也不会算出 NaN", () => {
      const { left, right, sync } = expanded();
      left.scrollTop = 2700 - 242;
      sync(left, right);
      expect(right.scrollTop).toBeCloseTo(1520 - 242);
      left.scrollTop = 0;
      sync(left, right);
      expect(right.scrollTop).toBe(0);
      left.scrollTop = 2458;
      right.scrollTop = 1278;
      sync.hold(left, right);
      left.scrollTop = 2470; // 橡皮筋
      sync(left, right);
      expect(Number.isFinite(right.scrollTop)).toBe(true);
    });

    it("变高时有一栏被夹到底：滚到头两栏一起到头，从头上再滚 2px 对方不会窜出去", () => {
      let now = 0;
      const left = pane(4400, 315);
      const right = pane(2243, 315);
      const sync = createScrollSync(() => (now += 2000));
      left.scrollTop = 3600;
      sync(left, right);
      left.clientHeight = right.clientHeight = 586; // 收起
      right.scrollTop = Math.min(right.scrollTop, 2243 - 586); // 浏览器把短的那栏夹到底，长的还在中间
      expect(right.scrollTop).toBe(1657);
      sync.hold(left, right);
      left.scrollTop = 4400 - 586;
      sync(left, right);
      expect(right.scrollTop).toBe(1657);
      right.scrollTop = 1655;
      sync(right, left);
      expect(3814 - left.scrollTop).toBeLessThan(6);
      right.scrollTop = 1657;
      sync(right, left);
      expect(left.scrollTop).toBe(3814);
    });

    it("展开前短的那栏不用滚：之后两栏仍然能一起回到开头", () => {
      let now = 0;
      const left = pane(1000, 586);
      const right = pane(550, 586);
      const sync = createScrollSync(() => (now += 2000));
      left.scrollTop = 414;
      sync(left, right);
      left.clientHeight = right.clientHeight = 315; // 展开
      sync.hold(left, right);
      right.scrollTop = 120;
      sync(right, left);
      right.scrollTop = 0;
      sync(right, left);
      expect(left.scrollTop).toBe(0);
      right.scrollTop = 2;
      sync(right, left);
      expect(left.scrollTop).toBeLessThan(10);
    });

    /** 展开着读到靠后，再收起：短的那栏被夹到底（1657），长的停在 3600，离底还有 214 */
    const clamped = () => {
      let now = 0;
      const left = pane(4400, 315);
      const right = pane(2243, 315);
      const sync = createScrollSync(() => (now += 2000));
      left.scrollTop = 3600;
      sync(left, right);
      left.clientHeight = right.clientHeight = 586;
      right.scrollTop = 1657;
      sync.hold(left, right);
      const to = (top: number) => {
        right.scrollTop = top;
        sync(right, left);
        return left.scrollTop;
      };
      return { to };
    };

    it("一栏被夹在底上：往回滚 1px、滚回去，对方都不跳", () => {
      const { to } = clamped();
      expect(Math.abs(to(1657) - 3600)).toBeLessThan(1); // 迟到的回夹事件，没人滚
      expect(3600 - to(1656)).toBeGreaterThan(0);
      expect(3600 - to(1655)).toBeLessThan(6);
      expect(to(1657) - 3600).toBeLessThan(12);
    });

    it("一栏被夹在底上：滚开一段再回来，两栏一起到底；一路上对方最多走平时的两倍快", () => {
      const { to } = clamped();
      let last = 3600;
      let fastest = 0;
      for (const top of [...Array(30).keys()].map((n) => 1657 - n * 10).concat([...Array(30).keys()].map((n) => 1367 + n * 10))) {
        const next = to(top);
        fastest = Math.max(fastest, Math.abs(next - last));
        last = next;
      }
      expect(last).toBeCloseTo(3814);
      expect(fastest).toBeLessThan((10 * 3814 * 2) / 1657 + 1);
    });

    it("栏高变了、没人来说一声（语言选择器、输入框长高、拖窗口）：没人滚就不动，滚一点对方也只动一点", () => {
      for (const [contentLeft, contentRight, change] of [[2000, 1000, -200], [1600, 900, -90], [2000, 1000, 120], [3000, 5200, -240]]) {
        let now = 0;
        const left = pane(contentLeft, 500);
        const right = pane(contentRight, 500);
        const sync = createScrollSync(() => (now += 2000));
        const resize = (height: number) => {
          for (const box of [left, right]) {
            box.clientHeight = height;
            box.scrollTop = Math.min(box.scrollTop, box.scrollHeight - height); // 浏览器的回夹
          }
        };
        const scroll = (by: number) => {
          const before = right.scrollTop;
          left.scrollTop += by;
          sync(left, right);
          return right.scrollTop - before;
        };
        scroll(600);
        resize(350); // 笔记展开：认下
        sync.hold(left, right);
        for (const height of [350 + change, 350]) {
          resize(height);
          const stay = [left.scrollTop, right.scrollTop];
          sync(right, left); // 迟到的回夹事件，没人滚
          expect(left.scrollTop).toBeCloseTo(stay[0]);
          const share = (10 * (right.scrollHeight - height)) / (left.scrollHeight - height);
          const moved = scroll(10);
          expect(moved, `${contentLeft}/${contentRight} ${height}`).toBeGreaterThanOrEqual(0);
          expect(moved, `${contentLeft}/${contentRight} ${height}`).toBeLessThan(share * 2 + 1);
        }
      }
    });

    /** 对齐着停在 `top`，时间每次走 2 秒（回响都过期） */
    const alignedAt = (top: number, contents: [number, number], height: number) => {
      let now = 0;
      const left = pane(contents[0], height);
      const right = pane(contents[1], height);
      const sync = createScrollSync(() => (now += 2000));
      left.scrollTop = top;
      sync(left, right);
      const resize = (box: typeof left, to: number) => {
        box.clientHeight = to;
        box.scrollTop = Math.min(box.scrollTop, Math.max(0, box.scrollHeight - to));
      };
      return { left, right, sync, resize };
    };

    it("只有一栏变矮（右栏底下冒出「译文不完整」）：滚另一栏也不跳", () => {
      const { left, right, sync, resize } = alignedAt(1200, [2700, 1520], 500);
      resize(right, 300);
      const before = right.scrollTop;
      left.scrollTop += 10;
      sync(left, right);
      expect(right.scrollTop - before).toBeGreaterThan(0);
      expect(right.scrollTop - before).toBeLessThan(15);
    });

    it("收起又展开、中间没滚：高度和原来一样，可是被夹过一次；从夹完的位置接着，不跳回去", () => {
      for (const top of [3600, 3900]) {
        const { left, right, sync, resize } = alignedAt(top, [4400, 2243], 315);
        for (const height of [586, 315]) {
          for (const box of [left, right]) resize(box, height);
          sync.hold(left, right);
        }
        const before = [left.scrollTop, right.scrollTop];
        left.scrollTop -= 2;
        sync(left, right);
        expect(Math.abs(right.scrollTop - before[1]), `${top}`).toBeLessThan(4);
      }
    });

    it("译文短得本来不用滚，栏变矮之后要滚了：不算内容重排，对方不跳", () => {
      const { left, right, sync, resize } = alignedAt(1500, [3000, 450], 500);
      Object.defineProperty(right, "scrollHeight", { get: () => Math.max(450, right.clientHeight) }); // 浏览器就是这么算的
      sync(left, right);
      for (const box of [left, right]) resize(box, 250);
      left.scrollTop += 5;
      sync(left, right);
      expect(right.scrollTop).toBeLessThan(5);
    });

    it("还没同步过、内容重排过、新开始一次翻译：仍按整篇的比例", () => {
      const ratio = (left: ReturnType<typeof pane>, right: ReturnType<typeof pane>) =>
        (left.scrollTop / (left.scrollHeight - left.clientHeight)) * (right.scrollHeight - right.clientHeight);
      const never = { left: pane(2700, 242), right: pane(1520, 242), sync: createScrollSync(() => 0) };
      never.left.scrollTop = 1000;
      never.sync.hold(never.left, never.right);
      const reflowed = expanded();
      reflowed.right.scrollHeight = 1700;
      const restarted = expanded();
      restarted.sync.reset();
      for (const { left, right } of [never, restarted]) left.clientHeight = right.clientHeight = 300; // 之后栏高又变了，也一样
      for (const { left, right, sync } of [never, reflowed, restarted]) {
        left.scrollTop = 1100;
        sync(left, right);
        expect(right.scrollTop).toBeCloseTo(ratio(left, right));
      }
    });
  });

  it("内容变矮、浏览器把位置往回夹（hold）：不带动对方；用户接着滚，照常同步", () => {
    let now = 0;
    const left = new FakePane(8000, 600);
    const right = new FakePane(4000, 600);
    const sync = createScrollSync(() => now);

    right.scrollTop = 3373; // 译文写完、光标撤掉，停在最底下的右栏被夹到这里；左栏还在开头
    sync.hold(right);
    now = 16;
    sync(right, left); // 夹回来引出的 scroll 事件
    expect(left.scrollTop).toBe(0);

    right.scrollTop = 1700; // 用户自己往回滚
    now = 32;
    sync(right, left);
    expect(left.scrollTop).toBe(3700);
  });
});
