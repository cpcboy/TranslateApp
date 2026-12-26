import { describe, expect, it } from "vitest";
import { applyEdits, compose, createAdvice, editsFrom, findWhole, read, toIssues, type Doc, type Edit, type Issue } from "./corrections";

const say = (fragment: string, replacement: string, explanation = `${fragment} 不对`, category = "other") => ({ fragment, replacement, category, explanation });
type Said = ReturnType<typeof say>;
/** 第 `index` 句改成 `corrected` */
const fix = (doc: Doc, index: number, corrected: string | null, ...listed: Said[]): Edit[] => {
  const edits = editsFrom(doc, doc.sentences[index], corrected, listed);
  if (!edits) throw new Error("认不出来");
  return edits;
};
const one = (text: string, corrected: string | null, ...listed: Said[]) => {
  const doc = read(text);
  return { doc, edits: fix(doc, 0, corrected, ...listed) };
};
const done = ({ doc, edits }: { doc: Doc; edits: Edit[] }) => applyEdits(doc, edits);
const pairs = (issues: Issue[]) => issues.map((issue) => [issue.fragment, issue.replacement]);
const list = ({ doc, edits }: { doc: Doc; edits: Edit[] }) => pairs(toIssues(doc, edits));
const flat = (text: string) => text.replace(/[\u2018\u2019]/g, "'").replace(/[\u201c\u201d]/g, '"').replace(/\s+/g, " ").trim();

/** 照界面上列的一条条改：每条换掉第一处整词；一样的一条列了几次，就是从前往后的头几处 */
function follow(text: string, issues: { fragment: string; replacement: string }[]): string {
  const last = new Map<string, number>();
  const spots = issues.map((item) => {
    const key = `${item.fragment}\n${item.replacement}`;
    const at = findWhole(text, item.fragment, (last.get(key) ?? -1) + 1);
    if (at < 0) throw new Error(`找不到：${item.fragment}`);
    last.set(key, at);
    return { at, item };
  });
  return spots.sort((a, b) => b.at - a.at).reduce((now, { at, item }) => now.slice(0, at) + item.replacement + now.slice(at + item.fragment.length), text);
}

describe("拆成词和句子", () => {
  const split = (text: string) => {
    const doc = read(text);
    return doc.sentences.map(({ from, to }) => doc.words.slice(from, to).join(" "));
  };

  it("空行、列表、缩写、硬折行都不拆错；一个词都不漏", () => {
    const text = "Hi Tom,\n\nMr. Lee and Dr. Wu came at 3 p.m. yesterday. They was late!\n- three apple\n- a pen\nThe line is\nbroken here.  Bye. He said, “Dr. Smith is here.” OK";
    expect(split(text).join(" ")).toBe(text.split(/\s+/).join(" "));
    for (const sentence of ["Mr. Lee and Dr. Wu came at 3 p.m. yesterday.", "They was late!", "- a pen", "The line is broken here.", "Bye.", "He said, “Dr. Smith is here.”"]) {
      expect(split(text)).toContain(sentence);
    }
    expect(split("  \n ")).toEqual([]);
    expect(split("One line\r\nTwo line")).toEqual(["One line", "Two line"]);
  });
});

describe("改法以整句为准", () => {
  it("几条合起来正好是整句：逐条列；次序写乱了也认", () => {
    const text = "He go to school yesterday and discuss about the plan.";
    const good = "He went to school yesterday and discussed the plan.";
    const [a, b] = [say("He go", "He went"), say("discuss about", "discussed")];
    for (const listed of [[a, b], [b, a]]) {
      const fixed = one(text, good, ...listed);
      expect(done(fixed)).toBe(good);
      expect(list(fixed)).toEqual([["He go", "He went"], ["discuss about", "discussed"]]);
    }
    // 后一条的 a 也是 That 里的一个字母：不能因此排错
    for (const listed of [[say("was", "is"), say("a", "the")], [say("a", "the"), say("was", "is")]]) {
      expect(done(one("That was a mistake.", null, ...listed))).toBe("That is the mistake.");
    }
    // 倒着列、片段里还带着换行
    expect(done(one("I goed to\nschool.", "She went to work.", say("to\nschool.", "to work."), say("I goed", "She went")))).toBe("She went to\nwork.");
    // 同一个错犯了两次、整句又对不上：理由各归各处
    const twice = one("He goed home and she goed to a school", "He went home and she went to a school.", say("goed", "went", "甲"), say("goed", "went", "乙"));
    expect(toIssues(twice.doc, twice.edits).map((issue) => issue.explanation)).toEqual(["甲", "乙"]);
  });

  it("两条打架、漏了一条、写了省略号：按整句重新比，照着改正好是整句，理由还在", () => {
    const text = "Our shop sell women's clothes since 2015.";
    const good = "Our shop has sold women's clothes since 2015.";
    for (const listed of [
      [say("Our shop sell", "Our shop sells", "主语是单数"), say("since 2015", "has sold women's clothes since 2015", "要用现在完成时")],
      [say("Our shop sell", "Our shop sells", "主语是单数")],
      [say("shop sell", "shop ... sold", "主语是单数")],
    ]) {
      const fixed = one(text, good, ...listed);
      expect(done(fixed)).toBe(good);
      expect(list(fixed)).toEqual([["sell", "has sold"]]);
      expect(toIssues(fixed.doc, fixed.edits)[0].explanation).toContain("主语是单数");
    }
    // 各处的理由跟着各处；没人说起的那处并到旁边
    const two = one("He go home and she eat a apple.", "He goes home and she eats an apple.", say("He go", "He goes", "甲"), say("she eat", "she eats", "乙"));
    expect(toIssues(two.doc, two.edits).map((issue) => [issue.fragment, issue.replacement, issue.explanation])).toEqual([["go", "goes", "甲"], ["eat a", "eats an", "乙"]]);
    const apart = one("He go home and they eats a big apple.", "He goes home and they eat a red apple.", say("They go", "x", "丙"), say("He go", "He goes", "甲"), say("they eats", "they eat", "乙"));
    expect(toIssues(apart.doc, apart.edits).map((issue) => [issue.fragment, issue.replacement, issue.explanation])).toEqual([["go", "goes", "甲"], ["eats a big", "eat a red", "乙"]]);
  });

  it("标点、缩写、空格：删了添了都不会把两个词粘在一起", () => {
    for (const [text, good, ...listed] of [
      ["I think, that he is right.", "I think that he is right.", say(",", "")],
      ["He is a (good boy.", "He is a good boy.", say("(", "")],
      ["I'm happy.", "I am happy.", say("I'm", "I am")],
      ["Hello,world is big.", "Hello, world is big.", say("Hello,world", "Hello, world")],
      ["Choose yes/no now.", "Choose yes or no now.", say("/", " or ")],
      ["I can not go.", "I cannot go.", say("can not", "cannot")],
      ["I like it .", "I like it.", say("it .", "it.")],
      ["I like it alot.", "I like it a lot.", say("alot", "a lot")],
      ["He said 'go'.", "He said 'please go'.", say("go", "please go")],
      ["I really very like it.", "I like it.", say("very", "")],
      ["Very I like it.", "I like it.", say("Very", "")],
      ["I went to home.", "I went home.", say("went to", "went ")],
      ["We discussed about the plan.", "We discussed the plan.", say("about", "")],
      ["I think\r\nit is goed.", "I think it is good.", say("think it is goed", "think it is good")],
      ["like apples.", "I like apples.", say("like", "I like")],
      ["He likes it", "He likes it very much", say("it", "it very much")],
      ["home", "My home now", say("home", "My home now")],
      ["I like it . .", "I like it .", say(". .", ".")],
    ] as [string, string, Said][]) {
      const fixed = one(text, good, ...listed);
      expect(flat(done(fixed)), text).toBe(good);
      expect(flat(follow(text, toIssues(fixed.doc, fixed.edits))), text).toBe(good);
      // 整句给了、理由没对上位置，也一样
      expect(flat(done(one(text, good, say("nowhere", "x")))), text).toBe(good);
    }
  });

  it("整句忘了写句末的标点：补回来，不当成要删句号，也不和下一句连成一句", () => {
    const doc = read("Please return back. I need my book.");
    const edits = fix(doc, 0, "Please return", say("return back.", "return"));
    expect(applyEdits(doc, edits)).toBe("Please return. I need my book.");
    const advice = createAdvice();
    advice.remember(doc, edits);
    expect(advice.recall(read("Please return. I need my book today."))).toMatchObject([{ from: 0, to: 2, edits: [] }]);
    expect(fix(read("He go home?"), 0, "He goes home", say("go", "goes"))).toHaveLength(1);
  });

  it("只认整个词：he 不会认到 the 里面去", () => {
    const fixed = one("Is I the he late?", "Is I the late?", say("he", ""));
    expect(list(fixed)).toEqual([["he", ""]]);
    expect(done(one("Is I the he late?", null, say("he", "")))).toBe("Is I the late?");
  });

  it("删掉换行旁边的词：换行还在", () => {
    expect(done(one("I like\nvery tea.", "I like tea.", say("very", "")))).toBe("I like\ntea.");
    const doc = read("I like\nvery\n\nTea is good.");
    expect(applyEdits(doc, [{ from: 2, to: 3, words: [], why: [] }])).toBe("I like\n\nTea is good.");
  });

  it("嘴上承认没错的不算错误", () => {
    const fixed = one("I called two times but nobody answer.", "I called twice but nobody answered.", say("two times", "twice", "two times 虽不算错，但 twice 更地道"), say("answer", "answered"));
    expect(done(fixed)).toBe("I called two times but nobody answered.");
    expect(one("She hasn't known it.", "She it.", say("hasn't known", "", "此处用法正确，无需修改。")).edits).toEqual([]);
  });

  it("整句和原句一样：没有错；没有理由、换成了另一句话：认不出来", () => {
    const doc = read("I’m  fine. He go home.");
    expect(editsFrom(doc, doc.sentences[0], "I'm fine.", [say("I’m", "I am")])).toEqual([]);
    expect(editsFrom(doc, doc.sentences[1], "He went home.", [])).toBeNull();
    expect(editsFrom(doc, doc.sentences[1], "Our factory needs thirty days.", [say("go", "went")])).toBeNull();
    expect(editsFrom(doc, doc.sentences[1], null, [say("nowhere", "x")])).toBeNull();
    expect(editsFrom(doc, doc.sentences[1], null, [])).toBeNull();
    expect(editsFrom(doc, doc.sentences[1], null, [say("home", "house"), say(".", "!")])).toBeNull(); // 落在同一个词上，分不清怎么合
  });
});

describe("列出来的每一条都指得准", () => {
  const second = (text: string, corrected: string, ...listed: Said[]) => {
    const doc = read(text);
    return { doc, edits: fix(doc, doc.sentences.length - 1, corrected, ...listed) };
  };

  it("前面有同样的字、又是对的：带上旁边的词；旁边紧挨着另一处改动：并成一条", () => {
    const text = "I go there every day. Yesterday I go there too.";
    const fixed = second(text, "Yesterday I went there too.", say("I go", "I went"));
    expect(list(fixed)).toEqual([["Yesterday I go", "Yesterday I went"]]);
    expect(follow(text, toIssues(fixed.doc, fixed.edits))).toBe("I go there every day. Yesterday I went there too.");
    expect(list(second("I go home. I go to school yesterday.", "He went to school yesterday.", say("I", "He"), say("go", "went")))).toEqual([["I go to", "He went to"]]);
  });

  it("两句一模一样、只有后一句错；删词要带着上下文；跨行：都不错位，换行也还在", () => {
    for (const [text, corrected, said, goal] of [
      ["He go. He go.", "He goes.", say("go", "goes"), "He go. He goes."],
      ["I like cats very much. I like cats very.", "I like cats.", say("very", ""), "I like cats very much. I like cats."],
      ["She said I like.\nI like.", "I love.", say("like", "love"), "She said I like.\nI love."],
      ["We like apples\nI like apples", "I love apples", say("like", "love"), "We like apples\nI love apples"],
    ] as [string, string, Said, string][]) {
      const fixed = second(text, corrected, said);
      expect(follow(text, toIssues(fixed.doc, fixed.edits))).toBe(goal);
    }
  });

  it("指不准要并的时候，先并同一句里的：不把下一段的头一个词拉进来，段落还是段落", () => {
    const text = "It is so. Read the e.g. is\n\nThe end.";
    const doc = read(text);
    const why = [{ category: "other", explanation: "e" }];
    const at = doc.words.indexOf("e.g.");
    const edits = [{ from: at, to: at + 1, words: ["notes"], why }, { from: at + 1, to: at + 2, words: [], why }, { from: at + 2, to: at + 3, words: ["An"], why }];
    const issues = toIssues(doc, edits);
    expect(pairs(issues)).toEqual([["e.g. is", "notes"], ["The", "An"]]);
    expect(follow(text, issues)).toBe("It is so. Read the notes\n\nAn end.");
  });

  it("并掉的那一条不算列过：后面同样的改法不会因此标到前面去", () => {
    const doc = read("Go to so, a is a\n\nAbout go is the about.");
    const why = [{ category: "other", explanation: "e" }];
    const edits = [[4, "is,"], [5, "goes"], [8, "is,"]].map(([from, word]) => ({ from: Number(from), to: Number(from) + 1, words: [String(word)], why }));
    expect(doc.words[8]).toBe("is");
    expect(follow(doc.text, toIssues(doc, edits))).toBe("Go to so, a is, goes\n\nAbout go is, the about.");
  });

  it("挨着的两条不重叠", () => {
    const text = "Go away. Go home. Go home.";
    const doc = read(text);
    const edits = [1, 2].flatMap((index) => fix(doc, index, "Come home.", say("Go", "Come")));
    expect(follow(text, toIssues(doc, edits))).toBe("Go away. Come home. Come home.");
  });

  it("每句都犯同一个错：写法照旧，不为了分清是哪一处把整句都带上；中间有一处是对的，就得分清", () => {
    const doc = read("He go home. She go home. It go home.");
    const wrong = (...which: number[]) => which.flatMap((index) => fix(doc, index, null, say("go", "goes")));
    expect(pairs(toIssues(doc, wrong(0, 1, 2)))).toEqual([["go", "goes"], ["go", "goes"], ["go", "goes"]]);
    expect(pairs(toIssues(doc, wrong(0, 2)))).toEqual([["go", "goes"], ["It go", "It goes"]]);
  });
});

describe("改好的又被挑出来：并进原来那条", () => {
  it("同一处接着改：直接给最后的写法，不教半对的；理由都在", () => {
    const first = one("She don't know it since last week.", "She doesn't know it since last week.", say("don't know", "doesn't know", "第三人称单数"));
    const second = one(done(first), "She hasn't known it since last week.", say("doesn't know", "hasn't known", "since 配完成时"));
    const edits = compose(first.doc.words, first.edits, second.edits);
    expect(toIssues(first.doc, edits)).toEqual([{ fragment: "don't know", replacement: "hasn't known", category: "other", explanation: "第三人称单数。since 配完成时。" }]);
  });

  it("挨着、没叠着的各是各的，不并成一条", () => {
    const why = [{ category: "other", explanation: "e" }];
    expect(compose(["a", "b", "c"], [{ from: 0, to: 1, words: ["x"], why }], [{ from: 1, to: 2, words: ["y"], why }])).toHaveLength(2);
  });

  it("又改回原样的就没有这一条，别处的不受影响", () => {
    const first = one("He like tea, she like it to.", "He likes tea, she likes it to.", say("He like", "He likes"), say("she like", "she likes"));
    const undo = one(done(first), "He like tea, she likes it to.", say("He likes", "He like"));
    expect(pairs(toIssues(first.doc, compose(first.doc.words, first.edits, undo.edits)))).toEqual([["she like", "she likes"]]);
  });

  it("随便怎么改两道：合起来的一道和先后改两道，一个词都不差", () => {
    let seed = 7;
    const random = (limit: number) => (seed = (seed * 48271) % 2147483647) % limit;
    const some = (words: string[]): Edit[] => {
      const edits: Edit[] = [];
      for (let from = random(3); from < words.length; from += random(4)) {
        const to = Math.min(words.length, from + 1 + random(3));
        edits.push({ from, to, words: ["x", "y", "z"].slice(0, random(4)), why: [{ category: "other", explanation: "e" }] });
        from = to;
      }
      return edits;
    };
    for (let round = 0; round < 3000; round += 1) {
      const doc = read("a b c d e f g h".slice(0, 1 + 2 * random(8)));
      const first = some(doc.words);
      const middle = read(applyEdits(doc, first));
      const second = some(middle.words);
      const both = compose(doc.words, first, second);
      expect(flat(applyEdits(doc, both)), JSON.stringify([doc.text, first, second])).toBe(flat(applyEdits(middle, second)));
      both.forEach((edit, at) => expect(edit.from < edit.to && edit.from >= (both[at - 1]?.to ?? 0)).toBe(true));
    }
  });
});

describe("给过的改法记着", () => {
  const text = "He go to school and discuss about the plan.";
  const fixed = one(text, "He went to school and discussed the plan.", say("He go", "He went"), say("discuss about", "discussed"));
  const after = (now: string, memory = fixed, fresh = false) => {
    const advice = createAdvice();
    advice.remember(memory.doc, memory.edits);
    const doc = read(now);
    const found = advice.recall(doc, fresh);
    return found.length === 0 ? null : pairs(toIssues(doc, found.flatMap((item) => item.edits)));
  };

  it("全照着改了：认得，没有要改的；只改了一处：剩下的还是原来那条", () => {
    expect(after("He went to school and discussed the plan.")).toEqual([]);
    expect(after("He went to school and discuss about the plan.")).toEqual([["discuss about", "discussed"]]);
    expect(after("He go to school and discussed the plan.")).toEqual([["He go", "He went"]]);
    expect(after(text)).toHaveLength(2);
  });

  it("放在别的段落里、换行、弯引号、句号补没补、多了个空格、后面还有话，都认得", () => {
    for (const now of [
      "Hi Tom.\n\nHe went to school\nand discussed  the plan!\nBye.",
      "He went to school and discussed the plan",
      "“He went to school and discussed the plan.”",
      "He went to school and discussed the plan\r\nHe sleeps.",
      "He went to school and discussed the plan。 Then he left.",
    ]) {
      expect(after(now), now).toEqual([]);
    }
  });

  it("引语、句末连着标点、改的就是标点：照着改了都认得，没改的不会当成改了", () => {
    for (const [old, good, ...listed] of [
      ['He said, "I goes home."', 'He said, "I go home."', say("goes", "go")],
      ['He said, "hi."', 'He said, "Hi."', say("hi", "Hi")],
      ["I like it to.", "I like it too.", say("to", "too")],
      ["How are you.", "How are you?", say("you.", "you?")],
      ["Really?!", "Really?", say("?!", "?")],
      ["I went home..", "I went home.", say("..", ".")],
      ["Hello , world.", "Hello, world.", say("Hello ,", "Hello,")],
      ["We go home now.", "We go home.", say("home now.", "home.")],
      ["We go home now", "We go home", say("now", "")],
    ] as [string, string, Said][]) {
      const memory = one(old, good, ...listed);
      for (const now of [good, `Hi Tom. ${good}\nThen he left.`]) expect(after(now, memory), now).toEqual([]);
      const doc = read(`Hi Tom. ${old}\nThen he left.`);
      const advice = createAdvice();
      advice.remember(memory.doc, memory.edits);
      expect(flat(applyEdits(doc, advice.recall(doc).flatMap((item) => item.edits))), old).toBe(`Hi Tom. ${good} Then he left.`);
      expect(advice.recall(doc, true), old).toEqual([]);
    }
  });

  it("两种读法都对得上时，字还在就是没删", () => {
    const old = read("to it's! it's I so.");
    const edits = [{ from: 0, to: 2, words: [], why: [{ category: "other", explanation: "e" }] }];
    const advice = createAdvice();
    advice.remember({ ...old, sentences: [{ from: 0, to: old.words.length }] }, edits);
    const doc = read("to it's! it's I so.");
    expect(advice.recall({ ...doc, sentences: [{ from: 0, to: doc.words.length }] })).toMatchObject([{ edits: [{ from: 0, to: 2 }] }]);
  });

  describe("句首、句末的出入", () => {
    const why = [{ category: "other", explanation: "e" }];
    const edit = (from: number, to: number, ...words: string[]) => ({ from, to, words, why });
    /** 记着 `old` 的改法，`now` 里还剩哪几处；不认得为 null */
    const rest = (old: string, edits: Edit[], now: string) => {
      const advice = createAdvice();
      advice.remember(read(old), edits);
      const found = advice.recall(read(now));
      return found.length === 0 ? null : found.flatMap((item) => item.edits.map((one) => one.words.join(" ")));
    };

    it("删的是头一个词：剩下的带着原来的引号也认得", () => {
      const text = '"Actually, he likes it."';
      expect(rest(text, [edit(0, 1)], '"he likes it."')).toEqual([]);
      expect(rest(text, [edit(0, 1), edit(1, 2, "He")], '"He likes it."')).toEqual([]);
      expect(rest(text, [edit(0, 1), edit(1, 2, "He")], '"he likes it."')).toEqual(['"He']);
      expect(rest("Actually, I like it.", [edit(0, 1)], '"I like it."')).toEqual([]);
    });

    it("删的是最后几个词：句号留在前一个词上也认得", () => {
      const back = [edit(1, 2, "returned"), edit(2, 3)];
      expect(rest("I return back.", back, "I returned.")).toEqual([]);
      expect(rest("I return back.", back, "I return.")).toEqual(["returned."]);
      const much = [edit(3, 5), edit(5, 6)];
      expect(rest("I like it very much too.", much, "I like it.")).toEqual([]);
      expect(rest("I like it very much too.", much, "I like it very much.")).toBeNull(); // 照着删，句号就没了：重新查
    });

    it("改的就是句末的标点：没改的不会因为加了引号、少了句号就当成改了", () => {
      const ask = [edit(2, 3, "ok?")];
      for (const now of ["Are you ok", "Are you ok.", "Are you ok!"]) expect(rest("Are you ok.", ask, now), now).toEqual(["ok?"]);
      for (const now of ['"Are you ok."', '"Are you ok!"']) expect(rest("Are you ok.", ask, now), now).toBeNull(); // 又牵扯引号，说不准该写成什么：重新查
      for (const now of ['"Are you ok?"', "Are you ok?"]) expect(rest("Are you ok.", ask, now), now).toEqual([]);
    });

    it("没改的那处，句首句末的引号、标点照现在写的：补了句号、加了引号，照着改完还在", () => {
      const listed = (old: string, edits: Edit[], now: string) => {
        const [advice, doc] = [createAdvice(), read(now)];
        advice.remember(read(old), edits);
        const left = advice.recall(doc).flatMap((item) => item.edits);
        return [...pairs(toIssues(doc, left)), applyEdits(doc, left)];
      };
      const apple = [edit(2, 3, "apples")];
      expect(listed("I like apple", apple, "I like apple. It is good.")).toEqual([["apple", "apples"], "I like apples. It is good."]);
      expect(listed("I like apple", apple, "“I like apple.”")).toEqual([["apple", "apples"], "“I like apples.”"]);
      expect(listed("I like apple.", [edit(2, 3, "apples.")], "I like apple!")).toEqual([["apple", "apples"], "I like apples!"]);
      expect(listed("I like apple.", [edit(2, 3, "apples.")], "I like apple")).toEqual([["apple", "apples"], "I like apples"]);
      expect(listed("I like apple.", [edit(2, 3, "many", "apples.")], "(I like apple.)")).toEqual([["apple", "many apples"], "(I like many apples.)"]);
      expect(listed("He go home.", [edit(0, 2, "He", "goes")], '"He go home."')).toEqual([["He go", "He goes"], '"He goes home."']);
      expect(listed('"He go home."', [edit(0, 2, '"He', "goes")], "He go home.")).toEqual([["He go", "He goes"], "He goes home."]);
      expect(listed("Go.", [edit(0, 1, "Went.")], '"Go!"')).toEqual([["Go", "Went"], '"Went!"']);
      // 该删的词带着刚补上的句号、刚加的引号：照着删就没了，重新查
      expect(rest("I like it really", [edit(3, 4)], "I like it really.")).toBeNull();
      expect(rest("Well, I like it.", [edit(0, 1)], '"Well, I like it."')).toBeNull();
      expect(rest("I like it really", [edit(3, 4)], "I like it really")).toEqual([""]);
      expect(rest("I like it really\"", [edit(3, 4)], "I like it really.")).toBeNull(); // 换了一个标点，也是用户现在写的
      expect(rest("I like it. Really.", [edit(3, 4)], '"I like it. Really"')).toBeNull();
      expect(rest('"Well, I like it.', [edit(0, 1)], "(Well, I like it.)")).toBeNull();
      // 改成的词只有标点（really. 去掉 really）：标点再去掉就是空的，不是一个词
      expect(rest("I like it really.", [edit(3, 4, ".")], "I like it really")).toBeNull();
      expect(rest('"Very good.', [edit(0, 1, '"')], "Very good.")).toBeNull();
      expect(rest('Hello," he said.', [edit(0, 1, '"Hello,"')], '(Hello," he said.)')).toBeNull(); // 改的就是引号，又换了括号
    });

    it("当初的、改成的、现在的引号标点挨个组合：没动过照当初说的；改动没碰就照现在的；都动了又牵扯引号的，不认", () => {
      const opens = ["", '"', "(", '("'];
      const closes = ["", ".", "?", "!", '"', '."', '".', ")", ").", ".)", '?"', '!")'];
      const quoted = (...all: string[]) => /["()]/.test(all.join(""));
      /** 该说成什么；null 是不认 */
      const should = (was: string, want: string, is: string) => (was === is ? want : want === was ? is : quoted(was, want, is) ? null : want);
      const every = (marks: string[], check: (was: string, want: string, is: string) => void) =>
        marks.forEach((was) => marks.forEach((want) => marks.forEach((is) => check(was, want, is))));
      every(closes, (was, want, is) => {
        const now = should(was, want, is);
        const label = JSON.stringify([was, want, is]);
        expect(rest(`We like apple${was}`, [edit(2, 3, `apples${want}`)], `We like apple${is}`), label).toEqual(now === null ? null : [`apples${now}`]);
        // 照着改了的，引号标点怎么动都认得
        expect(rest(`We like apple${was}`, [edit(2, 3, `apples${want}`)], `We like apples${is}`), label).toEqual([]);
      });
      every(opens, (was, want, is) => {
        const now = should(was, want, is);
        const left = rest(`${was}Apple is good.`, [edit(0, 1, `${want}Apples`)], `${is}Apple is good.`);
        expect(left, JSON.stringify([was, want, is])).toEqual(now === null ? null : [`${now}Apples`]);
      });
      // 整个词该删的：只有和当初一样、或者什么标点都不带了，才照删
      for (const was of closes) for (const is of closes) expect(rest(`We like it too${was}`, [edit(3, 4)], `We like it too${is}`), was + is).toEqual(was === is || !is ? [""] : null);
      for (const was of opens) for (const is of opens) expect(rest(`${was}Well, I like it.`, [edit(0, 1)], `${is}Well, I like it.`), was + is).toEqual(was === is || !is ? [""] : null);
      // 一句就一个词，两头都算
      for (const [was, want, is, now] of [["Go.", "Went.", '"Go!"', '"Went!"'], ["Actually.", ".", '"Actually.', null], ["(Wait", "(", "(Wait.", null]] as const) {
        expect(rest(was, [edit(0, 1, want)], is), is).toEqual(now === null ? null : [now]);
      }
      expect(rest('"Actually.', [edit(0, 1)], "Actually.")).toBeNull();
    });

    it("随便怎么改几处、再随便动句首句末的引号标点：照剩下的改完，正好是全改好的那句，引号标点一个不丢", { timeout: 60_000 }, () => {
      const [SEED, ROUNDS] = [7, 3000];
      let seed = SEED;
      const random = (limit: number) => (seed = (seed * 48271) % 2147483647) % limit;
      const pick = <T,>(items: T[]) => items[random(items.length)];
      const names = ["He", "Go", "To", "School", "Very", "Tom", "Don't", "It"]; // 都大写：后面的一句不管从哪个词开始都断得开
      let known = 0;
      for (let round = 0; round < ROUNDS; round += 1) {
        const size = 3 + random(5);
        const core = Array.from({ length: size }, (_, index) => `${pick(names)}${index}`);
        const edits: Edit[] = [];
        for (let at = 0; at < size; at += 1) {
          if (random(3)) continue;
          const to = Math.min(size, at + 1 + random(2));
          edits.push(edit(at, to, ...Array.from({ length: random(3) }, () => `New${random(1000)}`)));
          at = to;
        }
        if (edits.length === 0) continue;
        type Dress = [open: string, close: string];
        const straight = (value: string) => value.replace(/[“”]/g, '"'); // 弯的直的不算出入
        const looks: Dress[] = [["", "."], ["", ""], ["", "!"], ['"', '."'], ["“", "”"], ["(", ".)"], ['"', '"'], ["", "?!"]];
        const wear = (words: string[], [open, close]: Dress) => (words.length === 0 ? "" : `${open}${words.join(" ")}${close}`);
        const done = (list: Edit[]) => applyEdits(read(core.join(" ")), list).split(" ").filter(Boolean);
        const [then, now] = [pick(looks), pick(looks)];
        const full = done(edits);
        if (full.length === 0) continue;
        // 记着的那句带着当时的引号标点：头尾的词要是改了，改成的词也带着；头尾的词整个删了的，另有用例
        const old = read(wear(core, then));
        const kept = edits.map((one) => {
          const words = random(9) ? [...one.words] : [pick([".", '"', "!)"])]; // 改成的词只有标点
          if (one.from === 0 && words.length > 0) words[0] = then[0] + words[0];
          if (one.to === size && words.length > 0) words[words.length - 1] += then[1];
          return { ...one, words };
        });
        const some = edits.filter(() => random(2));
        const doc = read(`${pick(["", "Hi Tom. "])}${wear(done(some), now)}${pick(["", "\nBye now."])}`);
        const advice = createAdvice();
        advice.remember(old, kept);
        const left = advice.recall(doc).flatMap((one) => one.edits);
        const label = JSON.stringify([old.text, kept.map((one) => [one.from, one.to, one.words]), doc.text]);
        // 不管怎样：改成的都是一个个的词，照着改完词数对得上（自己再查时按词数对位置）
        const count = left.reduce((sum, one) => sum + one.words.length - (one.to - one.from), doc.words.length);
        expect(read(applyEdits(doc, left)).words.length, label).toBe(count);
        if (kept.some((one, at) => one.words.length !== edits[at].words.length || /^[^A-Za-z]+$/.test(one.words.join("")))) continue;
        // 头尾的词整个该删的：引号标点和当初一样，照当初说的；不一样的，要么不认，要么一个不丢
        const [first, last] = [edits.find((one) => one.from === 0), edits.find((one) => one.to === size)];
        const gone = (one: Edit | undefined) => one !== undefined && !some.includes(one) && one.words.length === 0;
        const [bare, end] = [gone(first) && straight(then[0]) === straight(now[0]), gone(last) && straight(then[1]) === straight(now[1])];
        if (left.length === 0 && (gone(first) || gone(last))) continue;
        expect(left.length, label).toBe(edits.length - some.length);
        expect(straight(applyEdits(doc, left)), label).toContain(straight(wear(full, [bare ? "" : now[0], end ? "" : now[1]])));
        known += 1;
      }
      expect(known).toBeGreaterThan(ROUNDS / 3);
    });

    it("句子中间的标点不能有出入：拆成两句的不是同一句，没删的不算删了", () => {
      expect(rest("He told me I am late.", [edit(4, 5, "was")], "He told me. I am late.")).toBeNull();
      expect(rest("I went home I was tired.", [edit(2, 3, "home", "because")], "I went home. I was tired.")).toBeNull();
      expect(rest("Do you know? Where he lives.", [edit(2, 4, "know", "where"), edit(5, 6, "lives?")], "Do you know? where he lives?")).toBeNull();
      expect(rest("I went to the store, I bought milk.", [edit(4, 5, "store."), edit(5, 8)], "I went to the store. I bought milk")).toEqual([""]);
    });

    it("句首加了词、加了一小句：照着改完认得整句，不拿后半句当没改的", () => {
      expect(rest("I agree with you.", [edit(0, 1, "Yes.", "I")], "Yes. I agree with you.")).toEqual([]);
      expect(rest("I went to school.", [edit(0, 1, "Actually,", "I")], "Actually,\nI went to school.")).toEqual([]);
      expect(rest("I agree with you.", [edit(0, 1, "Yes.", "I")], "I agree with you.")).toEqual(["Yes. I"]);
    });

    it("最后一句整句该删：不和前一句混在一起", () => {
      const advice = createAdvice();
      advice.remember(read("I go home."), [edit(1, 2, "went")]);
      advice.remember(read("I go home. Really."), [edit(3, 4)]);
      expect(advice.recall(read("I go home."))).toMatchObject([{ from: 0, to: 3, edits: [{ words: ["went"] }] }]);
      expect(advice.recall(read("I like it. Really."))).toMatchObject([{ from: 3, to: 4, edits: [{ words: [] }] }]);
    });

    it("要求重新看：最近给的说法一处都没照着改，就重新查，不拿更早的说法顶上", () => {
      const advice = createAdvice();
      advice.remember(read("I go to school and buy book."), [edit(1, 2, "went"), edit(6, 7, "a", "book.")]);
      advice.remember(read("I went to school and buy book."), [edit(5, 6, "bought")]);
      expect(advice.recall(read("I went to school and buy book."), true)).toEqual([]);
      expect(advice.recall(read("I went to school and buy book."))).toMatchObject([{ edits: [{ words: ["bought"] }] }]);
    });
  });

  it("改完连成一句的几句算一句：照着改了的、只改了一处的都认得", () => {
    const doc = read("Because it rained. I go home.");
    const edits = [...fix(doc, 0, "Because it rained,", say("rained.", "rained,")), ...fix(doc, 1, "I went home.", say("go", "went"))];
    const memory = { doc, edits };
    expect(after("Because it rained, I went home.", memory)).toEqual([]);
    expect(after("Because it rained, I go home.", memory)).toEqual([["go", "went"]]);
    expect(after("Because it rained. I went home.", memory)).toEqual([["rained.", "rained,"]]);
    // 一处改动就跨着两句，改完还是两句
    const two = read("I stop. Now He go.");
    const across = { doc: two, edits: [{ from: 1, to: 3, words: ["stopped.", "Then"], why: [{ category: "other", explanation: "e" }] }] };
    expect(after("I stopped. Then He go.", across)).toEqual([]);
  });

  it("自己又改了别的字、前后又接了话：不是同一句，重新查", () => {
    expect(after("He went to school and discussed the plans.")).toBeNull();
    expect(after("He went to school and discussed the plan and leave.")).toBeNull();
    expect(after("Yesterday He went to school and discussed the plan.")).toBeNull();
  });

  it("要求重新看一遍时：一处都没照着改的重新查，照着改过的仍然算数", () => {
    expect(after(text, fixed, true)).toBeNull();
    expect(after("He went to school and discuss about the plan.", fixed, true)).toEqual([["discuss about", "discussed"]]);
    expect(after("He went to school and discussed the plan.", fixed, true)).toEqual([]);
  });

  it("同一句先后给过两种改法：原句按后一种说，照前一种改了的也算数；迟到的不抢在前面", () => {
    const advice = createAdvice();
    const goes = one("He go home.", "He goes home.", say("go", "goes"));
    const went = one("He go home.", "He went home.", say("go", "went"));
    const now = (sentence: string) => advice.recall(read(sentence)).map((item) => pairs(toIssues(read(sentence), item.edits)));
    advice.remember(went.doc, went.edits);
    advice.remember(goes.doc, goes.edits, true);
    expect(now("He go home.")).toEqual([[["go", "went"]]]);
    advice.remember(went.doc, went.edits, true); // 早就记着的，迟到的再来一次也不往后挪
    expect(now("He go home.")).toEqual([[["go", "went"]]]);
    advice.remember(goes.doc, goes.edits);
    expect(now("He go home.")).toEqual([[["go", "goes"]]]);
    for (const good of ["He goes home.", "He went home."]) expect(now(good)).toEqual([[]]);
  });

  it("很长的正文、记满 200 句、一句里几十处改动都不卡", () => {
    const advice = createAdvice();
    const line = (index: number, verb: string) => `Number ${index} ${verb} to the big school with his friends every single day.`;
    for (let index = 0; index < 300; index += 1) {
      const item = one(line(index, "go"), line(index, "goes"), say("go", "goes"));
      advice.remember(item.doc, item.edits);
    }
    const commas = (gap: string, end: string) => `${Array.from({ length: 40 }, (_, index) => `word${index}${gap},`).join(" ")} ${end}.`;
    const many = one(commas(" ", "end"), commas("", "end"), say("word0 ,", "word0,"));
    advice.remember(many.doc, many.edits);
    const long = read(Array.from({ length: 400 }, (_, index) => line(index, "goes")).join(" "));
    const start = performance.now();
    expect(advice.recall(long)).toHaveLength(199);
    expect(advice.recall(read(commas(" ", "done")))).toEqual([]);
    const same = read("He go home. ".repeat(400));
    expect(toIssues(same, fix(same, 399, "He goes home.", say("go", "goes")))).toHaveLength(1);
    const blank = read(`go ${"中".repeat(30000)} end. I go.`);
    expect(toIssues(blank, fix(blank, blank.sentences.length - 1, "I went.", say("go", "went")))).toHaveLength(1);
    // 同一篇贴了两遍，错在后一遍里
    const once = Array.from({ length: 1500 }, (_, index) => `Line ${index} he go to the big school.`).join(" ");
    const copied = read(`${once} ${once}`);
    const last = copied.words.lastIndexOf("go");
    const issues = toIssues(copied, [{ from: last, to: last + 1, words: ["goes"], why: [{ category: "other", explanation: "e" }] }]);
    expect(findWhole(copied.text, issues[0].fragment)).toBeGreaterThan(0);
    // 特别长的：词表不能当函数参数展开，WebKit 过了六万多个就栈溢出
    const huge = Array.from({ length: 200_000 }, () => "word");
    expect(compose(huge, [{ from: 199_000, to: 199_001, words: ["x"], why: [] }], [])).toHaveLength(1);
    expect(performance.now() - start).toBeLessThan(2500);
  });
});

it.each([11, 44])("随便什么句子（重复的词、逗号、引号、括号、换行）：照列出来的改，全改正好是改好的那段；只改几处，剩下的改完也正好是（%i）", (start) => {
  let seed = start;
  const random = (limit: number) => (seed = (seed * 48271) % 2147483647) % limit;
  const pick = (items: string[]) => items[random(items.length)];
  const words = ["he", "she", "go", "to", "the", "a", "an", "is", "I", "and", "don\u2019t", "it's", "well-known", '"good"', "(very", "much)", "3", "Tom,", "about", "so,", "e.g."];
  let checked = 0;
  for (let round = 0; round < 2000; round += 1) {
    const text = Array.from(
      { length: 1 + random(3) },
      () => `${Array.from({ length: 2 + random(7) }, () => pick(words)).join(pick([" ", " ", "  ", "\n"]))}${pick([".", "!", "?", '."', ""])}${pick([" ", "  ", "\n\n"])}`,
    ).join("");
    const doc = read(text);
    const edits = doc.sentences.flatMap((sentence) => {
      const listed: Said[] = [];
      const corrected = doc.words.slice(sentence.from, sentence.to).flatMap((word) => {
        if (random(4)) return [word];
        const now = pick(["goes", "went,", "his own", "", word.replace(/[.,!?"()]/g, ""), `${word},`]);
        listed.push(say(word, now));
        return now ? now.split(" ") : [];
      });
      if (random(4) === 0) listed.pop(); // 模型漏列了一条
      return corrected.length > 0 && listed.length > 0 ? (editsFrom(doc, sentence, corrected.join(" "), listed) ?? []) : [];
    });
    const issues = toIssues(doc, edits);
    if (issues.length === 0) continue;
    checked += 1;
    const goal = flat(applyEdits(doc, edits));
    expect(flat(follow(text, issues)), text).toBe(goal);
    // 各条占的地方不重叠（一样的一条列了几次的不好认位置，不看）
    const spots = issues.filter((issue) => issues.filter((other) => other.fragment === issue.fragment).length === 1).map((issue) => [findWhole(text, issue.fragment), issue.fragment.length]);
    spots.forEach(([start, length], at) => expect(start + length, text).toBeLessThanOrEqual(spots[at + 1]?.[0] ?? text.length));
    // 一模一样的句子，给的改法也一样：下面没法一处处对
    const sentences = doc.sentences.map((sentence) => flat(doc.words.slice(sentence.from, sentence.to).join(" ")).replace(/^\W+|\W+$/g, ""));
    if (new Set(sentences).size < sentences.length) continue;
    const advice = createAdvice();
    advice.remember(doc, edits);
    const half = follow(text, issues.filter((issue, index) => random(2) && !issues.some((other, at) => at !== index && other.fragment === issue.fragment)));
    const rest = read(half);
    expect(flat(follow(half, toIssues(rest, advice.recall(rest).flatMap((item) => item.edits)))), JSON.stringify([text, half])).toBe(goal);
  }
  expect(checked).toBeGreaterThan(1200);
});
