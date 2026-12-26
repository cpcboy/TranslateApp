// 学习笔记的记忆和界面对不对得上：真的 useStudyNotes、真的 fetchStudyNotes，只有模型是假的。
// 手写的最小 hooks 运行时同 useStudyNotes.runtime.test.tsx。
import { beforeEach, describe, expect, it, vi } from "vitest";

type Cell = { deps: unknown[]; cleanup?: void | (() => void) };
const rt = vi.hoisted(() => ({ hooks: [] as Cell[], idx: 0, queue: [] as Array<() => void> }));
vi.mock("react", async (importOriginal) => ({
  ...(await importOriginal<typeof import("react")>()),
  useSyncExternalStore: (_subscribe: unknown, get: () => unknown) => get(),
  useEffect: (fn: () => void | (() => void), deps: unknown[]) => {
    const index = rt.idx++;
    if (rt.hooks[index]?.deps.every((dep, at) => Object.is(dep, deps[at]))) return;
    const cell: Cell = (rt.hooks[index] = { deps });
    rt.queue.push(() => void (cell.cleanup = fn()));
  },
}));
const ipc = vi.hoisted(() => ({ studyNotes: vi.fn() }));
vi.mock("../../lib/ipc", async (original) => ({ ...(await original<object>()), api: ipc }));

import { after, applyEdits, read, sentenceText, type Edit } from "../../lib/corrections";
import { useLookup } from "../../lib/store";
import type { StudyNotes } from "../../lib/studyNotes";
import { forgetStudyNotes, useStudyNotes } from "./useStudyNotes";

const render = (source: string, busy: boolean) => {
  const pass = () => {
    rt.idx = 0;
    return useStudyNotes(busy ? null : { text: source, check: true }, source, busy, false);
  };
  pass();
  for (const effect of rt.queue.splice(0)) effect();
  return pass();
};
const settled = async () => {
  for (let turn = 0; turn < 40; turn += 1) await Promise.resolve();
};
const shown = (source: string): StudyNotes => {
  const { study } = render(source, false);
  if (study?.status !== "done") throw new Error(`没有笔记：${JSON.stringify(study)}`);
  return study.notes;
};
/** 发来一段、等笔记出来 */
const submit = async (source: string) => {
  useLookup.setState({ longSource: source, longText: "" });
  render(source, true);
  useLookup.setState({ longText: "译文" });
  render(source, false);
  await settled();
  return shown(source);
};
const retry = async (source: string) => {
  render(source, false).retry();
  await settled();
  return shown(source);
};

type Fix = [id: number, from: string, to: string];
type Reply = { fixes: Fix[]; cut?: boolean; english?: boolean };
/** 模型回一次。`cut`：写到词汇那里断了 */
const answer = (sentences: string[], { fixes, cut, english = true }: Reply) => {
  if (!english) return { text: '{"english":false}', finish_reason: "stop", done: true };
  const corrections = [...new Set(fixes.map(([id]) => id))].map((id) => {
    const mine = fixes.filter((fix) => fix[0] === id);
    return {
      id,
      corrected: mine.reduce((text, [, from, to]) => text.replace(from, to), sentences[id - 1]),
      issues: mine.map(([, fragment, replacement]) => ({ fragment, replacement, category: "other", explanation: `${fragment} 不对` })),
    };
  });
  const head = JSON.stringify({ english: true, corrections }).slice(0, -1);
  return cut
    ? { text: `${head},"vocab":[{"term":"pl`, finish_reason: "length", done: true }
    : { text: `${head},"vocab":[]}`, finish_reason: "stop", done: true };
};
/** 接下来几次依次这么回，再往后都说没有错 */
const script = (...replies: Reply[]) =>
  ipc.studyNotes.mockReset().mockImplementation(async (sentences: string[]) => answer(sentences, replies.shift() ?? { fixes: [] }));
const listed = (notes: StudyNotes) => notes.issues.map((item) => [item.fragment, item.replacement]);

beforeEach(() => {
  rt.hooks = [];
  rt.queue = [];
  forgetStudyNotes();
});

describe("学习笔记：记着的和界面上最后列的是同一份", () => {
  const PLAN = "He go to school yesterday and discuss about the plan.";
  const WENT = "He went to school yesterday and discuss about the plan.";
  const go: Fix = [1, "He go", "He went"];
  const about: Fix = [1, "discuss about", "discussed"];

  it("按了重试、这次找出来的更少，界面留着原来的：照着改了一处，剩下那处不能没了", async () => {
    script({ fixes: [go, about], cut: true });
    await submit(PLAN);
    script({ fixes: [go] });
    expect(listed(await retry(PLAN))).toEqual([go.slice(1), about.slice(1)]);
    script();
    expect(listed(await submit(WENT))).toEqual([about.slice(1)]);
  });

  it("按了重试、这次没写完，界面留着原来的：没改的那处不能换成没给用户看过的说法", async () => {
    const [know, home]: Fix[] = [[1, "don't know", "hasn't known"], [2, "He go", "He goes"]];
    script({ fixes: [know, home] });
    await submit("She don't know it since last week. He go home.");
    script({ fixes: [[1, "don't know", "didn't know"], home], cut: true });
    expect(listed(await retry("She don't know it since last week. He go home."))).toEqual([know.slice(1), home.slice(1)]);
    script();
    expect(listed(await submit("She don't know it since last week. He goes home."))).toEqual([know.slice(1)]);
  });

  it("按重试去掉的误报：改了别的句子再发来，不能又提起来，模型又挑也不听；再按重试才重新看", async () => {
    const [like, home]: Fix[] = [[1, "like tea", "like the tea"], [2, "He go", "He goes"]];
    script({ fixes: [like, home] });
    await submit("I like tea. He go home.");
    script({ fixes: [home] });
    expect(listed(await retry("I like tea. He go home."))).toEqual([home.slice(1)]);
    script({ fixes: [like] });
    expect(listed(await submit("I like tea. He goes home."))).toEqual([]);
    script({ fixes: [like] });
    expect(listed(await retry("I like tea. He goes home."))).toEqual([like.slice(1)]);
    // 当初照着改了的，还是认得
    script({ fixes: [[1, "like the tea", "like tea"]] });
    expect(listed(await submit("I like the tea. He goes home."))).toEqual([]);
  });

  it("翻回以前查过的那段，界面上是当时的笔记：照着它改，剩下的也按它说", async () => {
    const [know, home]: Fix[] = [[1, "don't know", "hasn't known"], [2, "He go", "He goes"]];
    const first = "She don't know it since last week. He go home.";
    script({ fixes: [know, home] });
    await submit(first);
    script({ fixes: [] });
    await submit("She don't know it since last week.");
    script({ fixes: [[1, "don't know", "didn't know"]] });
    expect(listed(await retry("She don't know it since last week."))).toEqual([["don't know", "didn't know"]]);
    script();
    expect(listed(await submit(first))).toEqual([know.slice(1), home.slice(1)]);
    expect(listed(await submit("She don't know it since last week. He goes home."))).toEqual([know.slice(1)]);
  });

  it("没看全的（断在半路、列满了 20 句、说不是英文）：没提到的不等于没有错，以前说的还算数", async () => {
    const know: Fix = [1, "don't know", "hasn't known"];
    const more = Array.from({ length: 21 }, (_, index) => `Tom${index} go home.`);
    const many = more.slice(1).map((_, index): Fix => [index + 2, `Tom${index} go`, `Tom${index} goes`]);
    // 界面原来那份全不全、这次的采没采纳，都一样
    const replies: Reply[] = [{ fixes: many.slice(0, 2), cut: true }, { fixes: many }, { fixes: [], english: false }];
    for (const [first, reply] of [{ fixes: [] }, { fixes: many.slice(0, 1), cut: true }].flatMap((one: Reply) => replies.map((two) => [one, two]))) {
      forgetStudyNotes();
      script({ fixes: [know] });
      await submit("She don't know it since last week.");
      const text = ["She don't know it since last week.", ...more].join(" ");
      script(first);
      expect(listed(await submit(text))).toContainEqual(know.slice(1));
      script(reply);
      await retry(text);
      script();
      expect(listed(await submit("She don't know it since last week. It is late."))).toEqual([know.slice(1)]);
    }
  });

  it("迟到的回复不算数：界面上已经是别的一篇，同一句按现在这篇的说", async () => {
    const [know, home]: Fix[] = [[1, "don't know", "hasn't known"], [2, "He go", "He goes"]];
    let late = (_: unknown) => {};
    script({ fixes: [[1, "don't know", "didn't know"]] });
    const reply = ipc.studyNotes.getMockImplementation();
    // 第一次回了，改好的那段还在自己再查，用户就换了一篇
    ipc.studyNotes.mockReset().mockImplementationOnce(reply!).mockImplementationOnce(() => new Promise((ok) => (late = ok)));
    await submit("She don't know it since last week.").catch(() => null);
    const text = "She don't know it since last week. He go home.";
    script({ fixes: [know, home] });
    expect(listed(await submit(text))).toEqual([know.slice(1), home.slice(1)]);
    late(answer(["She didn't know it since last week."], { fixes: [] }));
    await settled();
    expect(listed(await submit("She don't know it since last week. He goes home."))).toEqual([know.slice(1)]);
  });

  it("重试把两句连成一句、又把连好的拆回两句：以界面上最后列的为准", async () => {
    const text = "When it rained. I stayed home. He go there.";
    const [join, goes]: Fix[] = [[1, "rained.", "rained,"], [3, "He go", "He goes"]];
    script({ fixes: [[2, "stayed", "stay"], goes] });
    await submit(text);
    script({ fixes: [join, goes] });
    expect(listed(await retry(text))).toEqual([join.slice(1), goes.slice(1)]);
    script();
    expect(listed(await submit("When it rained. I stayed home. He goes there."))).toEqual([join.slice(1)]);

    forgetStudyNotes();
    const [so, stayed]: Fix[] = [[1, "rained.", "rained, so"], [2, "I stay", "I stayed"]];
    script({ fixes: [so, stayed] });
    await submit("It rained. I stay home.");
    script({ fixes: [stayed] });
    expect(listed(await retry("It rained. I stay home."))).toEqual([stayed.slice(1)]);
    script({ fixes: [so] });
    expect(listed(await submit("It rained. I stayed home."))).toEqual([]);
  });

  it("界面留着没列全的那份：这次的回复再全，也不能拿它当看全了，把别处说过的真错误清掉", async () => {
    const parts = ["He go home.", "She like tea.", "They was late.", "I has a dog."];
    const fixes: Fix[] = [[1, "He go", "He goes"], [2, "She like", "She likes"], [3, "They was", "They were"], [4, "I has", "I have"]];
    script({ fixes: fixes.slice(0, 3), cut: true });
    await submit(parts.join(" "));
    script({ fixes: [[1, "I has", "I have"]] });
    await submit(parts[3]);
    // 重译还没完、界面上先摆着那份没列全的，就按了重试
    useLookup.setState({ longSource: parts.join(" "), longText: "" });
    script({ fixes: [fixes[0], fixes[3]] });
    render(parts.join(" "), true).retry();
    await settled();
    expect(shown(parts.join(" ")).issues).toHaveLength(3);
    script();
    expect(listed(await submit(`Hi. ${parts[3]}`))).toEqual([["I has", "I have"]]);
  });

  it("同一句写了两遍、重试只挑了其中一遍：列出来的那条还在", async () => {
    const twice = "I like tea. I like tea. He go home.";
    const [like, goes]: Fix[] = [[1, "like tea", "like the tea"], [3, "He go", "He goes"]];
    script({ fixes: [like, [2, "like tea", "like the tea"], goes] });
    await submit(twice);
    script({ fixes: [like, goes] });
    expect(listed(await retry(twice))).toEqual([like.slice(1), goes.slice(1)]);
    script();
    expect(listed(await submit("I like tea. I like tea. He goes home."))).toContainEqual(like.slice(1));
  });

  it("按了重试、没等回来就换了一篇：别处还按老的说；翻回来看到误报没了，才算去掉", async () => {
    const [go, are]: Fix[] = [[1, "He go", "He goes"], [2, "She are", "She is"]];
    const text = "He go home. She are nice.";
    for (const back of [false, true]) {
      forgetStudyNotes();
      script({ fixes: [go, are] });
      await submit(text);
      script({ fixes: [are] });
      render(text, false).retry();
      useLookup.setState({ longSource: "另一篇", longText: "" });
      render("另一篇", true);
      await settled();
      script();
      if (back) expect(listed(await submit(text))).toEqual([are.slice(1)]);
      script({ fixes: [go] });
      expect(listed(await submit("He go home. She is nice."))).toEqual(back ? [] : [go.slice(1)]);
    }
  });

  it("翻回以前那段，那段没列出来的不等于没错：别处后来说它有错的，照说", async () => {
    const [text, has]: [string, Fix] = ["He go home. I has a dog.", [2, "I has", "I have"]];
    const go: Fix = [1, "He go", "He goes"];
    const leave = async () => {
      useLookup.setState({ longSource: "另一篇", longText: "" });
      render("另一篇", true);
      await settled();
    };
    const ways = [
      async () => void (await submit(text)),
      async () => void (await submit(text), await retry(text)),
      async () => void (await submit(text), render(text, false).retry(), await leave(), await submit(text)),
      async () => void (await submit(text), render(text, false).retry(), await leave()),
      async () => {
        useLookup.setState({ longSource: text, longText: "译文" });
        render(text, false);
        await leave();
      },
    ];
    for (const way of ways) {
      forgetStudyNotes();
      ipc.studyNotes.mockReset().mockImplementation(async (sentences: string[]) => answer(sentences, { fixes: sentences[0] === "He go home." ? [go] : [] }));
      await way();
      script({ fixes: [has] });
      expect(listed(await submit("Hi. I has a dog."))).toEqual([has.slice(1)]);
      script();
      expect(listed(await submit(text))).toEqual([go.slice(1)]);
      expect(listed(await submit("Oh. I has a dog."))).toEqual([has.slice(1)]);
    }
  });

  it("还没改、先补了句号又接着写：剩下的改法不叫人把句号删掉", async () => {
    script({ fixes: [[1, "apple", "apples"]] });
    await submit("I like apple");
    script({ fixes: [[2, "He go", "He goes"]] });
    const now = await submit("I like apple. He go home.");
    expect(listed(now)).toEqual([["apple", "apples"], ["He go", "He goes"]]);
    expect(ipc.studyNotes.mock.lastCall?.[0]).toEqual(["I like apples.", "He goes home."]);
  });

  it("断网以后点重试是再问一次，不是重新看：以前给过的说法不变", async () => {
    const [know, home]: Fix[] = [[1, "don't know", "hasn't known"], [2, "He go", "He goes"]];
    script({ fixes: [know, home] });
    await submit("She don't know it since last week. He go home.");
    const next = "She don't know it since last week. He goes home.";
    ipc.studyNotes.mockReset().mockRejectedValue(new Error("断网"));
    await expect(submit(next)).rejects.toThrow("断网");
    script({ fixes: [[1, "don't know", "didn't know"]] });
    expect(listed(await retry(next))).toEqual([know.slice(1)]);
  });

  it("翻回以前查过的那段，译文还没出来就照着改：也按那段的说", async () => {
    const [know, home]: Fix[] = [[1, "don't know", "hasn't known"], [2, "He go", "He goes"]];
    const first = "She don't know it since last week. He go home.";
    script({ fixes: [know, home] });
    await submit(first);
    script();
    await submit("She don't know it since last week.");
    script({ fixes: [[1, "don't know", "didn't know"]] });
    await retry("She don't know it since last week.");
    useLookup.setState({ longSource: first, longText: "" });
    expect(render(first, true).study).toMatchObject({ status: "done" });
    script();
    expect(listed(await submit("She don't know it since last week. He goes home."))).toEqual([know.slice(1)]);
  });

  it("随便怎么走（改几处、按重试、翻回去、走开又回来，模型乱挑、把句子连上拆开、断在半路、断网）：没改的照旧，改了的、去掉了的不再挑", { timeout: 60_000 }, async () => {
    const [SEED, ROUNDS] = [11, 200];
    let seed = SEED;
    const random = (limit: number) => (seed = (seed * 48271) % 2147483647) % limit;
    const pick = <T,>(items: T[]) => items[random(items.length)];
    const words = ["he", "go", "to", "the", "school", "a", "is", "very", "and", "Tom", "we", "like", "it", "home"];
    /** 不写一模一样的两句：假模型会各给各的改法，改了一半就分不清是哪句（真模型给一样的） */
    const used = new Set<string>();
    const sentence = (): string => {
      const one = `The ${Array.from({ length: 4 + random(5) }, () => pick(words)).join(" ")}.`;
      return used.size === used.add(one).size ? sentence() : one;
    };
    /** 这一轮模型动不动标点：把两句连上、把一句拆开 */
    let marks = false;
    let splits = 0;
    ipc.studyNotes.mockReset().mockImplementation(async (sentences: string[]) => {
      if (random(9) === 0) throw new Error("断网");
      const fixes = sentences.flatMap((text, index): Fix[] => {
        const parts = text.split(" ");
        const end = parts[parts.length - 1];
        if (random(2)) return [];
        if (marks && random(2) && index + 1 < sentences.length && end.endsWith(".")) return [[index + 1, end, end.replace(".", ",")]];
        return parts.length < 3 ? [] : [[index + 1, pick(parts.slice(1, -1)), pick(["alpha", "beta gamma", marks ? `delta${(splits += 1)}. Then` : "delta"])]];
      });
      return answer(sentences, { fixes, cut: random(4) === 0 });
    });
    const line = (text: string, edit: Edit) => `${read(text).words.slice(edit.from, edit.to).join(" ")} → ${edit.words.join(" ")}`;
    /** 每一句，和界面上说它要改的几处 */
    const view = (text: string, notes: StudyNotes) => {
      const doc = read(text);
      return doc.sentences.map(({ from, to }) => {
        const edits = (notes.edits ?? []).filter((edit) => from <= edit.from && edit.to <= to);
        return { from, to, edits, text: doc.words.slice(from, to).join(" "), say: edits.map((edit) => line(text, edit)) };
      });
    };
    let checked = 0;
    for (let round = 0; round < ROUNDS; round += 1) {
      forgetStudyNotes();
      marks = round % 2 === 1;
      let text = Array.from({ length: 1 + random(3) }, sentence).join(" ");
      const before = [text];
      const log: unknown[] = [];
      /** 界面上最后怎么说这一句。空的：说过有错，按重试又去掉了 */
      const last = new Map<string, string[]>();
      const fixed = ["改好了"];
      let now = await submit(text).catch(() => null);
      const same = () => {
        // 连上、拆开的时候一句不再是那一句，只看下面按位置核对的
        for (const one of now && !marks ? view(text, now) : []) {
          const want = last.get(one.text);
          if (!want) continue;
          checked += 1;
          expect(one.say, JSON.stringify([...log, text], null, 1)).toEqual(want === fixed ? [] : want);
        }
      };
      for (let step = 0; step < 10; step += 1) {
        log.push([text, now?.issues.map((item) => `${item.fragment} → ${item.replacement}`) ?? "没成"]);
        for (const one of now ? view(text, now) : []) if (one.edits.length > 0) last.set(one.text, one.say);
        const action = random(7);
        if (!now || action === 0) {
          log.push("重试");
          const old = now;
          const listedNow = old ? view(text, old).filter((one) => one.edits.length > 0).map((one) => one.text) : [];
          if (random(3) === 0) {
            log.push("没等回来就换了一篇，再翻回来");
            render(text, false).retry();
            useLookup.setState({ longSource: "另一篇", longText: "" });
            render("另一篇", true);
            await settled();
            now = await submit(text).catch(() => null);
          } else now = await retry(text).catch(() => null);
          if (!old) same();
          else if (!marks && now && now.edits !== old.edits && !now.truncated && now.droppedIssues === 0) {
            // 翻回原文按重试，可能给出更严的改法：别处照老改法改好的，算只改了一部分
            const here = view(text, now).map((one) => one.text);
            for (const [one, say] of last) if (say === fixed && !here.includes(one)) last.delete(one);
            for (const one of view(text, now)) {
              if (last.get(one.text) === fixed) expect(one.say, JSON.stringify([...log, text], null, 1)).toEqual([]);
              else if (listedNow.includes(one.text)) last.set(one.text, one.say);
            }
          }
          continue;
        }
        if (action === 1) {
          log.push("翻回去");
          text = pick(before);
          now = await submit(text).catch(() => null);
          // 原文的老说法刚又摆出来：别处按重试去掉过的，以刚看到的为准
          const here = read(text).sentences.map((one) => sentenceText(read(text), one));
          for (const [one, say] of last) if (say.length === 0 && !here.includes(one)) last.delete(one);
          continue;
        }
        if (action === 2) {
          log.push("走开又回来");
          useLookup.setState({ longSource: `${text} ${sentence()}`, longText: "译文" });
          render(useLookup.getState().longSource ?? "", false);
        }
        const doc = read(text);
        const edits = now.edits ?? [];
        const done = edits.filter(() => random(2) === 0);
        for (const one of view(text, now)) {
          const mine = one.edits.filter((edit) => done.includes(edit));
          if (mine.length === 0) continue;
          const left = one.say.filter((_, index) => !mine.includes(one.edits[index]));
          last.set(applyEdits(doc, mine, one).replace(/\s+/g, " "), left.length > 0 ? left : fixed);
        }
        const next = applyEdits(doc, done) + (action === 3 ? ` ${sentence()}` : "");
        if (action > 3 && done.length === 0) break;
        const old = text;
        text = next;
        now = await submit(text).catch(() => null);
        if (now && !before.includes(text)) {
          same();
          // 有改法的那几句，照着改了几处以后：只剩没改的，一处不多、一处不少
          const moved = after(done);
          for (const { from, to } of doc.sentences) {
            const mine = edits.filter((edit) => edit.from < to && from < edit.to);
            if (mine.length === 0 || mine.some((edit) => edit.from < from || to < edit.to)) continue;
            checked += 1;
            const say = (now.edits ?? []).filter((edit) => edit.from < moved(to) && moved(from) < edit.to);
            const want = mine.filter((edit) => !done.includes(edit));
            expect(say.map((edit) => line(text, edit)), JSON.stringify([...log, text], null, 1)).toEqual(want.map((edit) => line(old, edit)));
          }
        }
        before.push(text);
      }
    }
    expect(checked).toBeGreaterThan(ROUNDS * 3);
  });
});
