/**
 * 学习笔记的改法：怎么保证「照着改完，再查一遍不会说改错了」。
 *
 * 以前模型只给一条条「片段 → 改法」，谁也没看过全改完是什么样：同一处两个错只改了一个
 * （She don't know … since last week → doesn't know，下一次又说该用 hasn't known），
 * 两条改法合在一起不成句（sells … has sold … since 2015）。现在以整句为准：
 * - 模型给出改好的整句，几条改法合起来必须正好等于它，对不上就按整句重新比出来（editsFrom）；
 * - 改好的句子自己再查一遍，又挑出来的并进原来那条（compose）；
 * - 给过的改法记着，用户照着改了的句子不再挑（createAdvice）。记的就是界面上最后列的那份（useStudyNotes 的 keep）。
 *
 * 位置一律按「第几个词」算，词就是空白隔开的一串字（标点跟着它挨着的词）。不按第几个字符算：
 * 删一个逗号、I'm 改成 I am、空格多一个少一个，按字符算处处要猜空格归谁，猜错就把两个词粘在一起。
 */

const WORD_CHAR = /[A-Za-z0-9_]/;

/**
 * 找 `fragment` 在 `text` 里第一处「整词」命中的位置，找不到返回 -1。
 *
 * 整词的意思：片段两端如果是字母数字，紧挨着它的字符就不能也是字母数字。
 * 以前是裸 indexOf，一条问题（fragment 为 go）会把 good、ago、going 都画上波浪线。
 */
export function findWhole(text: string, fragment: string, from = 0): number {
  if (!fragment) return -1;
  const first = fragment[0];
  const last = fragment[fragment.length - 1];
  let at = text.indexOf(fragment, from);
  while (at >= 0) {
    const end = at + fragment.length;
    const leftOk = at === 0 || !(WORD_CHAR.test(text[at - 1]) && WORD_CHAR.test(first));
    const rightOk = end === text.length || !(WORD_CHAR.test(text[end]) && WORD_CHAR.test(last));
    if (leftOk && rightOk) return at;
    at = text.indexOf(fragment, at + 1);
  }
  return -1;
}

/** 弯引号写成直的：模型抄原文、用户照着改，两种都会有，不算改动。一个字符换一个字符 */
const plain = (text: string) => text.replace(/[\u2018\u2019\u02bc]/g, "'").replace(/[\u201c\u201d]/g, '"');
const wordsOf = (text: string) => text.split(/\s+/).filter(Boolean);
const same = (a: string[], b: string[]) => a.length === b.length && a.every((word, index) => plain(word) === plain(b[index]));

export type Reason = { category: string; explanation: string };
/** 第几个词到第几个词（不含） */
export type Range = { from: number; to: number };
/** 把这几个词换成 `words`。至少动一个原来的词；`words` 空着是删掉。`why` 是为什么 */
export type Edit = Range & { words: string[]; why: Reason[] };
/** 一段文字：每个词在哪儿，每句是哪几个词 */
export type Doc = { text: string; words: string[]; places: { start: number; end: number }[]; sentences: Range[] };

/** 句点后面不是新的一句 */
const ABBREVIATION = /^["'(\u201c\u2018]*(?:Mr|Mrs|Ms|Dr|Prof|St|No|vs|e\.g|i\.e|Inc|Ltd|Co|Jr|Sr|Fig|approx|[A-Z])\.$/;

/** 拆成词、拆成句子。按行硬折的（下一行是小写开头）当一句，不然半句会被当成写错的 */
export function read(text: string): Doc {
  const places = Array.from(text.matchAll(/\S+/g), (match) => ({ start: match.index, end: match.index + match[0].length }));
  const words = places.map(({ start, end }) => text.slice(start, end));
  const sentences: Range[] = [];
  const joined = text.replace(/\r/g, " ").replace(/\n(?=[ \t]*[a-z])/g, " ");
  let end = 0;
  let from = 0;
  let to = 0;
  for (const { segment } of new Intl.Segmenter("en", { granularity: "sentence" }).segment(joined)) {
    end += segment.length;
    while (to < places.length && places[to].end <= end) to += 1;
    const more = to < places.length;
    if (to === from || (more && places[to].start < end)) continue; // 断在一个词中间的不算断
    if (more && !segment.includes("\n") && ABBREVIATION.test(words[to - 1])) continue;
    sentences.push({ from, to });
    from = to;
  }
  if (from < words.length) sentences.push({ from, to: words.length });
  return { text, words, places, sentences };
}

/** 一句的文字：换行、多出来的空格都收成一个空格 */
export const sentenceText = (doc: Doc, { from, to }: Range) => plain(doc.words.slice(from, to).join(" "));

/** 第 `at` 个词前面的空白 */
const gap = (doc: Doc, at: number) => (at > 0 && at < doc.words.length ? doc.text.slice(doc.places[at - 1].end, doc.places[at].start) : "");

/** 照着改。没动的词之间，原来是什么空白还是什么空白；删掉的词旁边有换行的，换行留着 */
export function applyEdits(doc: Doc, edits: Edit[], { from, to }: Range = { from: 0, to: doc.words.length }): string {
  let out = "";
  let gaps: string[] = [];
  const add = (word: string) => {
    const breaks = (one: string) => one.split("\n").length;
    if (out) out += gaps.reduce((kept, one) => (breaks(one) >= breaks(kept) ? one : kept)) || " ";
    out += word;
    gaps = [];
  };
  let at = from;
  for (const edit of [...edits, { from: to, to, words: [] }]) {
    for (; at < edit.from; at += 1) {
      gaps.push(gap(doc, at));
      add(doc.words[at]);
    }
    const kept = edit.words.length === edit.to - edit.from; // 一个换一个的，中间的空白也对得上
    edit.words.forEach((word, index) => {
      gaps.push(index === 0 || kept ? gap(doc, edit.from + index) : " ");
      add(word);
    });
    if (edit.words.length === 0) for (let index = edit.from; index < edit.to; index += 1) gaps.push(gap(doc, index));
    at = edit.to;
  }
  return out;
}

/** 照着改完，词是哪些 */
function changed(words: string[], edits: Edit[]): string[] {
  let out: string[] = [];
  let at = 0;
  for (const edit of edits) {
    out = out.concat(words.slice(at, edit.from), edit.words); // 不用 push(...)：几万个词当参数展开，WebKit 会栈溢出
    at = edit.to;
  }
  return out.concat(words.slice(at));
}

/** 嘴上承认原来没错的，不是错误（「two times 虽不算错，但 twice 更地道」「此处用法正确，无需修改」） */
const concedes = ({ explanation }: Reason) => /不算错|无误|无需(?:修)?改|不(?:需要|用|必)(?:修)?改|用法(?:是)?正确|本身(?:是)?正确/.test(explanation);

type Listed = { fragment: string; replacement: string; category: string; explanation: string };

/** 一条「片段 → 改法」落在哪几个词上。片段只占词的一部分（plan. 里的 plan），整个词都算进来 */
function wordsAt(words: string[], at: number, length: number, item: Listed): Edit {
  const line = words.join(" ");
  let from = 0;
  let start = 0;
  while (start + words[from].length <= at) start += words[from++].length + 1;
  let to = from;
  let next = start;
  do next += words[to++].length + 1;
  while (to < words.length && next < at + length);
  const now = line.slice(start, at) + item.replacement + line.slice(at + length, next - 1);
  return { from, to, words: wordsOf(now), why: [{ category: item.category, explanation: item.explanation }] };
}

/** 每条改法在句子里的位置：按先后、不重叠，合起来要正好等于 `goal`；找不到这样的摆法返回 null */
function place(words: string[], listed: Listed[], goal: string[] | null): Edit[] | null {
  const line = plain(words.join(" "));
  let tries = 0;
  const next = (index: number, from: number, edits: Edit[]): Edit[] | null => {
    if (index === listed.length) return goal === null || same(changed(words, edits), goal) ? edits : null;
    const fragment = plain(wordsOf(listed[index].fragment).join(" "));
    for (let at = findWhole(line, fragment, from); at >= 0 && tries < 500; at = findWhole(line, fragment, at + 1)) {
      tries += 1;
      const edit = wordsAt(words, at, fragment.length, listed[index]);
      if (edits.length > 0 && edit.from < edits[edits.length - 1].to) continue;
      const done = next(index + 1, at + fragment.length, [...edits, edit]);
      if (done) return done;
    }
    return null;
  };
  return next(0, 0, []);
}

type Hunk = Range & { words: string[] };

/** 两串词哪几处不一样（最长公共子序列）。只多出词的，带上旁边一个原来的词：改法总得指着原文里的字 */
function difference(old: string[], now: string[]): Hunk[] {
  const [a, b] = [old.map(plain), now.map(plain)];
  let head = 0;
  while (head < a.length && head < b.length && a[head] === b[head]) head += 1;
  let tail = 0;
  while (tail < a.length - head && tail < b.length - head && a[a.length - 1 - tail] === b[b.length - 1 - tail]) tail += 1;
  const rows = a.length - head - tail;
  const cols = b.length - head - tail;
  const found: { from: number; to: number; start: number; end: number }[] = [];
  if (rows * cols > 1_000_000) found.push({ from: head, to: head + rows, start: head, end: head + cols });
  else {
    const table = Array.from({ length: rows + 1 }, () => new Uint16Array(cols + 1));
    for (let i = rows - 1; i >= 0; i -= 1) {
      for (let j = cols - 1; j >= 0; j -= 1) {
        table[i][j] = a[head + i] === b[head + j] ? table[i + 1][j + 1] + 1 : Math.max(table[i + 1][j], table[i][j + 1]);
      }
    }
    let [i, j] = [0, 0];
    let open = false;
    while (i < rows || j < cols) {
      if (i < rows && j < cols && a[head + i] === b[head + j]) {
        [i, j, open] = [i + 1, j + 1, false];
        continue;
      }
      if (!open) found.push({ from: head + i, to: head + i, start: head + j, end: head + j });
      open = true;
      const hunk = found[found.length - 1];
      if (j === cols || (i < rows && table[i + 1][j] >= table[i][j + 1])) hunk.to = head + (i += 1);
      else hunk.end = head + (j += 1);
    }
  }
  const hunks: typeof found = [];
  for (const hunk of found) {
    const last = hunks[hunks.length - 1];
    if (hunk.from < hunk.to) hunks.push(hunk);
    else if (last && last.to === hunk.from) last.end = hunk.end;
    else if (hunk.from > 0) hunks.push({ ...hunk, from: hunk.from - 1, start: hunk.start - 1 });
    else hunks.push({ ...hunk, to: 1, end: hunk.end + 1 });
  }
  return hunks.map(({ from, to, start, end }) => ({ from, to, words: now.slice(start, end) }));
}

/** 改完还是不是这一句：模型把序号写串了、整句重写了，就不能拿来当改法 */
function related(old: string[], now: string[]): boolean {
  const bare = (words: string[]) => words.map((word) => plain(word).toLowerCase().replace(/[^\p{L}\p{N}']/gu, ""));
  const kept = new Set(bare(now));
  return bare(old).filter((word) => kept.has(word)).length * 3 >= old.length;
}

/** 挨着的两处并成一处，中间没动的词也带上 */
const join = (words: string[], a: Edit, b: Edit): Edit => ({
  from: a.from,
  to: b.to,
  words: [...a.words, ...words.slice(a.to, b.from), ...b.words],
  why: [...a.why, ...b.why],
});

/** 按整句比出来的几处，各配上说的是它的理由；没人说起的那处，并到最近的一处里。一句理由都没有的返回 null */
function explain(words: string[], hunks: Hunk[], listed: Listed[]): Edit[] | null {
  const line = plain(words.join(" "));
  const edits: Edit[] = hunks.map((hunk) => ({ ...hunk, why: [] }));
  const lost: Reason[] = [];
  for (const item of listed) {
    const fragment = plain(wordsOf(item.fragment).join(" "));
    const hits: Edit[] = [];
    for (let at = findWhole(line, fragment); at >= 0; at = findWhole(line, fragment, at + 1)) {
      const spot = wordsAt(words, at, fragment.length, item);
      hits.push(...edits.filter((edit) => edit.from < spot.to && spot.from < edit.to));
    }
    const hit = hits.find((edit) => edit.why.length === 0) ?? hits[0]; // 同一个错犯了几次的，一处一句
    (hit?.why ?? lost).push({ category: item.category, explanation: item.explanation });
  }
  if (edits.every((edit) => edit.why.length === 0)) {
    return lost.length > 0 ? [{ ...edits.reduce((a, b) => join(words, a, b)), why: lost }] : null;
  }
  for (let at = 0; at < edits.length; at += 1) {
    if (edits[at].why.length > 0) continue;
    const back = at > 0 && (at === edits.length - 1 || edits[at].from - edits[at - 1].to <= edits[at + 1].from - edits[at].to);
    const first = back ? at - 1 : at;
    edits.splice(first, 2, join(words, edits[first], edits[first + 1]));
    at = first - 1;
  }
  return edits;
}

/**
 * 模型给的「改好的整句 + 几条改法」变成一组位置确定的改法（位置从全文第一个词数起）。整句说了算：
 * 几条合起来正好等于整句，就逐条列；对不上（漏了一条、两条打架），就按整句重新比出来。
 * 没有错的返回 []；认不出来的返回 null。
 */
export function editsFrom(doc: Doc, sentence: Range, corrected: string | null, listed: Listed[]): Edit[] | null {
  const words = doc.words.slice(sentence.from, sentence.to);
  const goal = corrected === null ? null : wordsOf(corrected);
  // 整句忘了写句末的标点：补回来
  const mark = /[.!?\u2026\u3002\uff01\uff1f]["'\u201d\u2019)\]]*$/.exec(words[words.length - 1])?.[0];
  if (goal && mark && /[\p{L}\p{N}]$/u.test(goal[goal.length - 1] ?? "")) goal[goal.length - 1] += mark;
  if (goal && same(goal, words)) return [];
  const real = listed.filter((item) => plain(item.fragment) !== plain(item.replacement));
  if (real.length === 0) return null; // 说不出为什么
  const line = plain(words.join(" "));
  const spot = (item: Listed) => findWhole(line, plain(wordsOf(item.fragment).join(" ")));
  let edits = place(words, real, goal) ?? place(words, [...real].sort((a, b) => spot(a) - spot(b)), goal);
  if (!edits && goal && related(words, goal)) edits = explain(words, difference(words, goal), real);
  if (!edits) return null;
  return edits
    .filter((edit) => !edit.why.every(concedes) && !same(edit.words, words.slice(edit.from, edit.to)))
    .map((edit) => ({ ...edit, from: edit.from + sentence.from, to: edit.to + sentence.from }));
}

/** 原来第几个词，改完以后是第几个（不能问改动里头的） */
export const after = (edits: Edit[]) => (at: number) =>
  edits.reduce((now, edit) => (edit.to <= at ? now + edit.words.length - (edit.to - edit.from) : now), at);

/**
 * 两道改法合成一道：`first` 把 `words` 改成中间那段，`second` 再改中间那段。
 * 叠在一起的并成一条（don't know → doesn't know → hasn't known 就是 don't know → hasn't known），理由都留着。
 */
export function compose(words: string[], first: Edit[], second: Edit[]): Edit[] {
  const middle = changed(words, first);
  type Piece = Range & { own?: Edit; next?: Edit };
  let shift = 0;
  /** 第一道改出来的，在中间那段里占哪几个词 */
  const spans = first.map((own) => {
    const from = own.from + shift;
    shift += own.words.length - (own.to - own.from);
    return { from, to: from + own.words.length, own };
  });
  const within = (at: number) => spans.some((span) => span.from <= at && at < span.to);
  /** 没动过的词，中间那段的第 `at` 个原来是第几个 */
  const back = (at: number) => spans.reduce((now, { to, own }) => (to <= at ? now - own.words.length + (own.to - own.from) : now), at);

  const pieces: Piece[] = [...spans, ...second.map((next) => ({ from: next.from, to: next.to, next }))].sort((a, b) => a.from - b.from || a.to - b.to);
  const groups: Piece[][] = [];
  let reach = 0;
  for (const piece of pieces) {
    if (groups.length > 0 && piece.from < reach) groups[groups.length - 1].push(piece);
    else groups.push([piece]);
    reach = Math.max(reach, piece.to);
  }
  return groups.flatMap((group) => {
    const own = group.flatMap((piece) => piece.own ?? []);
    const next = group.flatMap((piece) => piece.next ?? []);
    const from = Math.min(...group.map((piece) => piece.from));
    const to = Math.max(...group.map((piece) => piece.to));
    const start = Math.min(...own.map((edit) => edit.from), ...next.map((edit) => back(edit.from)));
    const end = Math.max(...own.map((edit) => edit.to), ...next.filter((edit) => !within(edit.to - 1)).map((edit) => back(edit.to - 1) + 1));
    const now = changed(
      middle.slice(from, to),
      next.map((edit) => ({ ...edit, from: edit.from - from, to: edit.to - from })),
    );
    if (same(now, words.slice(start, end))) return []; // 改来改去又回到原样
    return [{ from: start, to: end, words: now, why: [...own, ...next].flatMap((edit) => edit.why) }];
  });
}

export type Issue = { fragment: string; replacement: string; category: string; explanation: string };

/**
 * 界面上列的几条：错的写法、改成什么、为什么。
 * 波浪线标的是第一处一模一样的字：前面有同样的字、又是对的，就把左右的词带上，直到只指着这一处；
 * 旁边紧挨着另一处改动、带不动了，就和它并成一条。
 * 前面那几处一样的字也都错、也这么改的（每行都写 he don't like），不用分开：写法照旧，由 listIssues 合成一条、写明次数。
 */
export function toIssues(doc: Doc, edits: Edit[]): Issue[] {
  const { text, words, places, sentences } = doc;
  type Item = Range & { parts: Edit[] };
  type Spot = { fragment: string; replacement: string; start: number; to: number };
  const items: Item[] = edits.map((edit) => ({ from: edit.from, to: edit.to, parts: [edit] }));
  const merge = (at: number) =>
    items.splice(at, 2, { from: items[at].from, to: items[at + 1].to, parts: [...items[at].parts, ...items[at + 1].parts] });
  /** 已经列好的，和 `items` 一一对应。后一条往前带词，不能带到前一条里去 */
  const spots: Spot[] = [];

  /** 第 `from` 到 `to` 个词，和照着改完的样子 */
  const show = ({ parts }: Item, from: number, to: number): Spot => ({
    start: places[from].start,
    to,
    fragment: text.slice(places[from].start, places[to - 1].end),
    replacement: applyEdits(doc, parts, { from, to }),
  });
  /** 两头一样的标点不列：to. → too. 写成 to → too */
  const trim = (spot: Spot): Spot => {
    const [a, b] = [plain(spot.fragment), plain(spot.replacement)];
    let [head, tail] = [0, 0];
    while (head < a.length && a[head] === b[head] && /["'([]/.test(a[head])) head += 1;
    while (tail < a.length && a[a.length - 1 - tail] === b[b.length - 1 - tail] && /[.,!?;:\u2026"')\]]/.test(a[a.length - 1 - tail])) tail += 1;
    if (Math.min(a.length, b.length) <= head + tail) return spot; // 去掉标点就什么都不剩了
    return {
      ...spot,
      start: spot.start + head,
      fragment: spot.fragment.slice(head, a.length - tail),
      replacement: spot.replacement.slice(head, b.length - tail),
    };
  };
  const unique = (from: number, to: number) => findWhole(text, text.slice(places[from].start, places[to - 1].end)) === places[from].start;
  /** 0 到 `most` 里最小的、`ok` 的那个数。越大越容易 ok，`most` 一定 ok：整篇贴了两遍时，一个词一个词地试太慢 */
  const least = (most: number, ok: (count: number) => boolean) => {
    let [bad, good, step] = [-1, 0, 1];
    while (!ok(good)) [bad, good, step] = [good, Math.min(most, good + step), step * 2];
    while (bad + 1 < good) {
      const middle = (bad + good) >> 1;
      if (ok(middle)) good = middle;
      else bad = middle;
    }
    return good;
  };
  /** 先往左、再往右带词，带得越少越好；`low` 到 `high` 都带上还指不准返回 null */
  const pinpoint = (item: Item, low: number, high: number): Spot | null => {
    if (!unique(low, high)) return null;
    let { from, to } = item;
    if (unique(low, to)) from -= least(from - low, (count) => unique(item.from - count, to));
    else {
      from = low;
      to += least(high - to, (count) => unique(low, item.to + count));
    }
    const spot = show(item, from, to);
    const short = trim(spot);
    return findWhole(text, short.fragment) === short.start ? short : spot;
  };

  for (let at = 0; at < items.length; at += 1) {
    const low = () => Math.max(items[at - 1]?.to ?? 0, spots[at - 1]?.to ?? 0);
    const high = () => items[at + 1]?.from ?? words.length;
    const near = () => {
      const from = sentences.find((one) => items[at].from < one.to)?.from ?? 0;
      const to = sentences.find((one) => items[at].to <= one.to)?.to ?? words.length;
      return pinpoint(items[at], Math.max(low(), from), Math.min(high(), to));
    };
    const self = trim(show(items[at], items[at].from, items[at].to));
    const last = [...spots].reverse().find((spot) => spot.fragment === self.fragment && spot.replacement === self.replacement);
    let found = last && findWhole(text, self.fragment, last.start + 1) === self.start ? self : near();
    while (!found) {
      // 先并同一句里紧挨着的（隔不到 3 个词），再带上别的句子的词，最后隔得远的也并：两头都到底时总分得开
      const beside = (a: Item | undefined, b: Item | undefined) => a !== undefined && b !== undefined && b.from - a.to < 3 && !sentences.some((one) => a.from < one.from && one.from <= b.from);
      const next = beside(items[at], items[at + 1]);
      const back = !next && beside(items[at - 1], items[at]);
      if (!next && !back) found = pinpoint(items[at], low(), high());
      if (found) break;
      if (!back && at + 1 < items.length) merge(at);
      else if (at > 0) {
        at -= 1;
        merge(at);
        spots.pop();
      } else break;
      found = near();
    }
    if (!found) break;
    spots.push(found);
  }
  return spots.map(({ fragment, replacement }, at) => {
    const reasons = items[at].parts.flatMap((part) => part.why);
    const why = [...new Set(reasons.map((item) => item.explanation.replace(/[。\s]+$/, "")))];
    return {
      fragment,
      replacement,
      category: reasons[reasons.length - 1]?.category ?? "other",
      explanation: why.length > 1 ? `${why.join("。")}。` : (reasons[0]?.explanation ?? ""),
    };
  });
}

/** 认得的一句：是哪几个词，还有哪几处没照着改 */
export type Known = Range & { edits: Edit[] };

/** 给过的改法。照着改了的句子（全改了、只改了几处）都认得，剩下没改的还是那几条，不再重新挑 */
export type Advice = {
  /**
   * `edits` 是界面上列的那份。`late`：用户已经换了一篇，同一句有更新的说法，就不抢在它前面。
   * `before`：用户要求重新看之前，界面上列的几处。这次看全了：以前列了、这次没列的句子记成没错，下次不再提。
   */
  remember: (doc: Doc, edits: Edit[], late?: boolean, before?: Edit[]) => void;
  /** `fresh`：一处都还没照着改的不算（用户要求重新看一遍） */
  recall: (doc: Doc, fresh?: boolean) => Known[];
};

const MAX_ADVICE = 200;
/** 去掉句首的引号、句末的标点：补了没补都是同一句 */
const bare = (word: string) => plain(word).replace(/^["'([]+/, "").replace(/[.!?\u2026\u3002\uff01\uff1f"')\]]+$/, "");

/** 改完连成一句的几句（句号改成逗号）算一句：用户发来的是连好的那一句，分开记就认不出来 */
function bySentence(doc: Doc, edits: Edit[]): Known[] {
  const moved = after(edits);
  const now = read(applyEdits(doc, edits));
  const starts = new Set([...now.sentences.map((one) => one.from), now.words.length]); // 最后一句整句删掉的，开头落在末尾
  const groups: Range[] = [];
  for (const { from, to } of doc.sentences) {
    const last = groups[groups.length - 1];
    const joined = edits.some((edit) => edit.from < from && from < edit.to) || !starts.has(moved(from));
    if (last && joined) last.to = to;
    else groups.push({ from, to });
  }
  return groups
    .map((group) => ({ ...group, edits: edits.filter((edit) => group.from <= edit.from && edit.to <= group.to) }))
    .filter((group) => group.edits.length > 0);
}

const overlaps = (one: Range, others: Range[]) => others.some((other) => one.from < other.to && other.from < one.to);

/** 一句里的词和改动的几处，位置从这句第一个词数起。`heads`：改没改都算上，这句可能以哪几个词开头 */
type Entry = { words: string[]; edits: Edit[]; heads: Set<string> };

function headsOf(words: string[], edits: Edit[]): Set<string> {
  const heads: string[] = [];
  let at = 0;
  for (const edit of edits) {
    if (edit.from > at) break;
    heads.push(words[at], ...edit.words.slice(0, 1));
    at = edit.to;
    if (edit.words.length > 0) return new Set(heads.map(bare));
  }
  if (at < words.length) heads.push(words[at]);
  return new Set(heads.map(bare));
}

/**
 * 第 `start` 到 `end` 个词是不是这一句（每一处改没改都行）。是的话返回哪几处没改。
 *
 * 句首的引号、句末的引号和标点可以有出入：用户会加个引号、补个句号，删了最后一个词句号就跑到前一个词上。
 * 哪儿是句首句末看 `doc`，不看记着的那句：记着的头一个、最后一个词可能正是该删的。
 */
function match({ words, edits }: Entry, doc: Doc, start: number, end: number): Known | null {
  const failed = new Set<string>();
  const head = /^["'([]+/;
  const tail = (level: number) => (level > 1 ? /[.!?\u2026\u3002\uff01\uff1f"')\]]+$/ : /["')\]]+$/);
  /** `level`：0 一字不差，1 不管句首句末的引号，2 连句末的标点也不管 */
  const strip = (word: string, at: number, level: number) => {
    let out = plain(word);
    if (level > 0 && at === start) out = out.replace(head, "");
    if (level > 0 && at + 1 === end) out = out.replace(tail(level), "");
    return out || plain(word);
  };
  const marks = (word: string, mark: RegExp) => mark.exec(plain(word))?.[0] ?? "";
  /**
   * 没照着改的那处：句首句末的引号、标点照用户现在写的。补了句号、加了引号再发来，不能又叫人删掉。
   * 只有改动没碰它们、去掉它们还剩个词的才照搬；改的就是句末标点、又没牵扯引号的，照改的来。
   * 别的说不准，返回 null，重新查。不管 `level`，看的都是整串标点：."、). 只看最后那个引号会拼错。
   */
  const dress = (old: string[], now: string[], at: number, level: number): string[] | null => {
    const [first, last] = [doc.words[at], doc.words[at + old.length - 1]];
    const [opens, closes] = [level > 0 && at === start, level > 0 && at + old.length === end];
    if (now.length === 0) return (opens && marks(first, head)) || (closes && marks(last, tail(2))) ? null : now;
    const out = [...now];
    if (opens && marks(first, head) !== marks(old[0], head)) {
      const was = marks(old[0], head);
      if (marks(out[0], head) !== was) return null;
      out[0] = first.slice(0, marks(first, head).length) + out[0].slice(was.length);
    }
    if (closes && marks(last, tail(2)) !== marks(old[old.length - 1], tail(2))) {
      const tip = out.length - 1;
      const [was, want, is] = [old[old.length - 1], out[tip], last].map((word) => marks(word, tail(2)));
      if (want !== was && /["'()[\]]/.test(was + want + is)) return null;
      if (want === was) out[tip] = out[tip].slice(0, out[tip].length - was.length) + last.slice(last.length - is.length);
    }
    return out.every((word) => /[\p{L}\p{N}]/u.test(word)) || out.every((word, index) => word === now[index]) ? out : null;
  };
  const alike = (a: string[], b: string[], at: number, level: number) =>
    a.length === b.length && a.every((word, index) => strip(word, at + index, level) === strip(b[index], at + index, level));
  const fits = (list: string[], at: number, level: number) => at + list.length <= end && alike(list, doc.words.slice(at, at + list.length), at, level);

  const walk = (index: number, at: number, left: Edit[]): Known | null => {
    const key = `${index}:${at}`;
    if (failed.has(key)) return null;
    const edit = edits[index] as Edit | undefined;
    const run = words.slice(index > 0 ? edits[index - 1].to : 0, edit?.from ?? words.length);
    const here = at + run.length;
    if (fits(run, at, 2)) {
      if (!edit) {
        if (here === end) return { from: start, to: end, edits: left };
      } else {
        const old = words.slice(edit.from, edit.to);
        // 两种都对得上时（an to an 里删没删 to an）先认长的那种：字还在，就是没删
        const options = edit.words.length < old.length ? [old, edit.words] : [edit.words, old];
        for (const level of [0, 1, 2]) {
          for (const option of options) {
            if (!fits(option, here, level)) continue;
            // 改的就是这一档不管的东西（. 改成 ?）：看不出改没改，算没改
            if (option !== old && level > 0 && alike(old, option, here, level)) continue;
            const now = option === old ? dress(old, edit.words, here, level) : [];
            if (!now) continue;
            const more = option === old ? [...left, { ...edit, from: here, to: here + old.length, words: now }] : left;
            const done = walk(index + 1, here + option.length, more);
            if (done) return done;
          }
        }
      }
    }
    failed.add(key);
    return null;
  };
  return walk(0, start, []);
}

export function createAdvice(): Advice {
  let kept = new Map<string, Entry>();
  return {
    remember(doc, all, late = false, before = []) {
      const told = bySentence(doc, all);
      const cleared = doc.sentences.filter((one) => overlaps(one, before) && !overlaps(one, told)).map((one) => ({ ...one, edits: [] }));
      // 没错的先记：同一句写了两遍、只列了一遍的，以列出来的为准
      for (const { from, to, edits } of [...cleared, ...told]) {
        const words = doc.words.slice(from, to);
        const own = edits.map((edit) => ({ ...edit, from: edit.from - from, to: edit.to - from }));
        const key = plain(`${words.join(" ")}\n${changed(words, own).join(" ")}`);
        const known = kept.has(key);
        if (late && known) continue;
        const entry = { words, edits: own, heads: headsOf(words, own) };
        kept.delete(key);
        if (late) kept = new Map([[key, entry], ...kept]);
        else kept.set(key, entry);
      }
      while (kept.size > MAX_ADVICE) kept.delete(kept.keys().next().value as string);
    },
    recall(doc, fresh = false) {
      /** 哪几句以这个词开头：两百句挨个去试几千个开头太慢 */
      const starts = new Map<string, number[]>();
      doc.sentences.forEach(({ from }, index) => {
        const head = bare(doc.words[from]);
        const same = starts.get(head);
        if (same) same.push(index);
        else starts.set(head, [index]);
      });
      const found: Known[] = [];
      /** 认过的地方：同一句更早的说法不再拿来试，哪怕最近那一次因为 `fresh` 不算 */
      const taken: Range[] = [];
      for (const entry of [...kept.values()].reverse()) {
        // 改没改都算上，这句最长、最短有几个词
        const size = (pick: (a: number, b: number) => number) =>
          entry.edits.reduce((sum, edit) => sum + pick(0, edit.words.length - (edit.to - edit.from)), entry.words.length);
        const [longest, shortest] = [size(Math.max), size(Math.min)];
        // 从前往后试：句首加了词的，整句要先于它的后半句认
        for (const index of [...entry.heads].flatMap((head) => starts.get(head) ?? []).sort((a, b) => a - b)) {
          const { from } = doc.sentences[index];
          if (taken.some((other) => other.from <= from && from < other.to)) continue;
          const ends: number[] = [];
          for (let at = index; at < doc.sentences.length && doc.sentences[at].to - from <= longest; at += 1) {
            if (doc.sentences[at].to - from >= shortest) ends.unshift(doc.sentences[at].to); // 长的先试：后半句还在，就是没删
          }
          const hit = ends.reduce<Known | null>((known, end) => known ?? match(entry, doc, from, end), null);
          if (!hit || taken.some((other) => hit.from < other.to && other.from < hit.to)) continue;
          taken.push(hit);
          if (!fresh || hit.edits.length < entry.edits.length) found.push(hit);
        }
      }
      return found.sort((a, b) => a.from - b.from);
    },
  };
}
