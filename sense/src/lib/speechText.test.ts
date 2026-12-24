import { describe, expect, it } from "vitest";
import { billedChars, englishForSpeech, splitForSpeech } from "./speechText";

const squeeze = (text: string) => text.replace(/\s+/g, "");

describe("朗读前切段", () => {
  it("计费字符：汉字算 2，其它算 1（与 Rust 的 billed 用同样的例子）", () => {
    expect([billedChars("She replied."), billedChars("她又回复了。"), billedChars("")]).toEqual([12, 11, 0]);
  });

  it("短的不切，原样一段", () => {
    expect(splitForSpeech("Dr. Smith paid $3.50. She left!")).toEqual(["Dr. Smith paid $3.50. She left!"]);
  });

  it.each([
    ["英文", "She paid $3.50 for it. Then she left, and nobody asked why! ".repeat(60)],
    ["中文", "她又回复了。我觉得她是真的想聊一聊，今晚给她回个电话吧！".repeat(60)],
    ["分段的文章", "First paragraph here.\n\nSecond one follows.\n\n".repeat(60)],
  ])("%s：每段不超限，都停在句末，一个字不少", (_, text) => {
    const pieces = splitForSpeech(text);
    expect(pieces.length).toBeGreaterThan(1);
    for (const piece of pieces) {
      expect(billedChars(piece)).toBeLessThanOrEqual(1_000);
      expect(piece).toMatch(/[.!。！]$/);
    }
    expect(squeeze(pieces.join(""))).toBe(squeeze(text));
  });

  it("一句话就超了：在词之间切，不把词切开", () => {
    const pieces = splitForSpeech("wonderful ".repeat(300));
    expect(pieces.length).toBeGreaterThan(1);
    for (const piece of pieces) expect(piece).toMatch(/^(wonderful ?)+$/);
  });

  it("只剩符号的一段不要：接口会当成错误退回来", () => {
    expect(splitForSpeech(`Hello there. ${"* ".repeat(20)}`, 13)).toEqual(["Hello there."]);
  });
});

describe("英文交给 DeepSeek 之前的整理：数字符号写成单词，单独的词写成一句", () => {
  it.each([
    ["It costs $3.50, and Dr. Lee paid at 9:15.", "It costs 3.50 dollars, and Dr. Lee paid at 9:15."],
    ["She paid £1 of the €1,200 bill.", "She paid 1 pound of the 1,200 euros bill."],
    ["They raised US$2.5 million, then $3bn, then $40k.", "They raised 2.5 million dollars, then 3 billion dollars, then 40 thousand dollars."],
    ["It was $200, then $1,200, now $90.", "It was 200 dollars, then 1,200 dollars, now 90 dollars."],
    ["Tickets are $10-$20, or $10–20.", "Tickets are 10 to 20 dollars, or 10 to 20 dollars."],
    ["It is worth $10-20 million ($3-5 each).", "It is worth 10 to 20 million dollars (3 to 5 dollars each)."],
    ["From $10k-$20k to $2m–3m, or £5–£10 million.", "From 10 thousand to 20 thousand dollars to 2 million to 3 million dollars, or 5 to 10 million pounds."],
    ["a $20 bill, an $8 ticket, a $1.5 million house", "a 20 dollar bill, an 8 dollar ticket, a 1.5 million dollar house"],
    ["$20 - $30", "20 to 30 dollars"],
    ["$900k-$1m, $900-1 million, $10 -$20", "900 thousand to 1 million dollars, 900 to 1 million dollars, 10 to 20 dollars"],
    ["a $100-million deal, $2-billion", "a 100 million dollar deal, 2 billion dollars"],
    ["2 1/2 cups and 11 3/4 inches", "2 and one half cups and 11 and three quarters inches"],
    ["50%off", "50 percent off"],
    ["The dress costs ¥299.", "The dress costs 299 yuan."],
    ["Sales rose 12% in 2026.", "Sales rose 12 percent in 2026."],
    ["Read lines 3-5 and pages 10–12.", "Read lines 3 to 5 and pages 10 to 12."],
    ["Up 3-5% in 1998-2005, a 3-5-day trip.", "Up 3 to 5 percent in 1998 to 2005, a 3 to 5-day trip."],
    ["The project will cost $1 to $2 billion.", "The project will cost 1 to 2 billion dollars."],
    ["They raised between $50 and $100 million.", "They raised between 50 and 100 million dollars."],
    ["They spend $10-20 million/year.", "They spend 10 to 20 million dollars/year."],
    ["Revenue was $10–$20 million – up from last year.", "Revenue was 10 to 20 million dollars – up from last year."],
    ["Rooms are $100-$150/night, salaries $80-$120k/year.", "Rooms are 100 to 150 dollars/night, salaries 80 to 120 thousand dollars/year."],
    ["Tickets cost $15–$25 – free for children.", "Tickets cost 15 to 25 dollars – free for children."],
    ["a $100 to $200 fee", "a 100 to 200 dollar fee"],
    ["It was a $50-to-$100 million deal.", "It was a 50 to 100 million dollar deal."],
    ["Between US$50 and US$100 million, or US$1 to US$2 billion.", "Between 50 and 100 million dollars, or 1 to 2 billion dollars."],
    ["The government gave $50 billion to 10 million farmers.", "The government gave 50 billion dollars to 10 million farmers."],
    ["It fell from $20 to $10, then from $2 billion to $500 million.", "It fell from 20 to 10 dollars, then from 2 billion to 500 million dollars."],
    ["It grew from $900 to $1 million.", "It grew from 900 dollars to 1 million dollars."],
    ["I have $5 and $10, or $5 to spend.", "I have 5 dollars and 10 dollars, or 5 dollars to spend."],
    ["She paid $5 to 3 people and $100 - 150 people came.", "She paid 5 dollars to 3 people and 100 dollars - 150 people came."],
    ["Add 1/2 cup of sugar & stir 3/4 of it.", "Add one half cup of sugar and stir three quarters of it."],
    ["women", "Women."],
    ["look forward to", "Look forward to."],
  ])("%s", (text, spoken) => {
    expect(englishForSpeech(text)).toBe(spoken);
  });

  // 后面这些都是评审时真的念错过的：改错了比不改更糟
  it.each([
    ["a $100 B&B", "a 100 dollar B&B"],
    ["$2 M&Ms", "2 dollars M&Ms"],
    ["Earn $200 M-F.", "Earn 200 dollars M-F."],
    ["a $15 K-pop album", "a 15 dollar K-pop album"],
    ["$10 - 5 = 5", "10 dollars - 5 = 5"],
    ["$10 - $20.50 = x", "10 dollars - 20.50 dollars = x"],
    ["Pay $5 and $10 to $20 million.", "Pay 5 dollars and 10 to 20 million dollars."],
    ["$100 - $20 discount", "100 dollars - 20 dollars discount"],
    ["$100 - $30 - $20 = $50", "100 dollars - 30 dollars - 20 dollars = 50 dollars"],
  ])("不是量级、也不是范围：%s", (text, spoken) => {
    expect(englishForSpeech(text)).toBe(spoken);
  });

  it.each([
    "Call 555-0142, 555-1234, 020 7946-1234 or 415–555–1234.",
    "Due 2026-12-24, 2026–12–24 or 2026-12.",
    "On 1/2/2026, on 11/2, on 1/2.",
    "Open 24/7.",
    "10-3=7, 10 - 3 is 7, 12 – 5 = 7, 5-3=2, 3-5=-2.",
    "What is 7-4? 5-3 is 2. 8-3 equals 5. We won 3-2.",
    "It is $100-$20.",
    "The charity gave $10 to 50 thousand children.",
    "It costs $10 – 20 million, or win $5 - 10 thousand winners!",
    "Between $5 and 10 million was lost.",
    "The bill cost $5 to 10 million dollars.",
    "a $20-for-$5 deal",
    "It is $5 million dollars.",
    "Boeing 737-800, Intel Core i7-9700K, DDR4-3200, COVID-19",
    "The AT&T plan and the R&D budget",
    "HK$100 and CA$50, CA$50-$100",
    "$10x and $5km",
    "a well-known, state-of-the-art tool",
    "iPhone",
    "WeChat",
  ])("意思不明确的不动：%s", (text) => {
    expect(englishForSpeech(text)).toBe(text);
  });
});
