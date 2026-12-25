import { describe, expect, it } from "vitest";
import { billedChars, englishForSpeech, misreadByDeepSeek, splitForSpeech, textForDeepSeek } from "./speechText";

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
      expect(billedChars(piece)).toBeLessThanOrEqual(500);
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
    ["She paid £1 of the €1,200 bill.", "She paid 1 pound of the 1,200 euro bill."],
    ["They raised US$2.5 million, then $3bn, then $40k.", "They raised 2.5 million dollars, then 3 billion dollars, then 40 thousand dollars."],
    ["It was $200, then $1,200, now $90.", "It was 200 dollars, then 1,200 dollars, now 90 dollars."],
    ["Tickets are $10-$20, or $10–20.", "Tickets are 10 to 20 dollars, or 10 to 20 dollars."],
    ["It is worth $10-20 million ($3-5 each).", "It is worth 10 to 20 million dollars (3 to 5 dollars each)."],
    ["From $10k-$20k to $2m–3m, or £5–£10 million.", "From 10 thousand to 20 thousand dollars to 2 million to 3 million dollars, or 5 to 10 million pounds."],
    ["a $20 bill, an $8 ticket, a $1.5 million house", "a 20 dollar bill, an 8 dollar ticket, a 1.5 million dollar house"],
    ["a $100-million deal, $2-billion", "a 100 million dollar deal, 2 billion dollars"],
    ["2 1/2 cups and 11 3/4 inches", "2 and one half cups and 11 and three quarters inches"],
    ["50%off", "50 percent off"],
    ["The dress costs ¥299.", "The dress costs 299 yuan."],
    ["Sales rose 12% in 2026.", "Sales rose 12 percent in 2026."],
    ["Read lines 3-5 and pages 10–12.", "Read lines 3 to 5 and pages 10 to 12."],
    ["Up 3-5% in 1998-2005, a 3-5-day trip.", "Up 3 to 5 percent in 1998 to 2005, a 3 to 5-day trip."],
    ["They spend $10-20 million/year.", "They spend 10 to 20 million dollars/year."],
    ["Revenue was $10–$20 million – up from last year.", "Revenue was 10 to 20 million dollars – up from last year."],
    ["Rooms are $100-$150/night, salaries $80-$120k/year.", "Rooms are 100 to 150 dollars/night, salaries 80 to 120 thousand dollars/year."],
    ["Tickets cost $15–$25 – free for children.", "Tickets cost 15 to 25 dollars – free for children."],
    ["$900k-$1m, or $900-1 million", "900 thousand to 1 million dollars, or 900 to 1 million dollars"],
    ["$20 - $30", "20 dollars - 30 dollars"],
    ["a $100 to $200 fee", "a 100 dollar to 200 dollars fee"],
    ["The government gave $50 billion to 10 million farmers.", "The government gave 50 billion dollars to 10 million farmers."],
    ["It fell from $20 to $10, then from $2 billion to $500 million.", "It fell from 20 dollars to 10 dollars, then from 2 billion dollars to 500 million dollars."],
    ["I have $5 and $10, or $5 to spend.", "I have 5 dollars and 10 dollars, or 5 dollars to spend."],
    ["She paid $5 to 3 people and $100 - 150 people came.", "She paid 5 dollars to 3 people and 100 dollars - 150 people came."],
    ["Add 1/2 cup of sugar & stir 3/4 of it.", "Add one half cup of sugar and stir three quarters of it."],
    // 跌了 5 美元、跌到 95 美元，不是「5 到 95」
    ["Tesla shares fell $5 to $95 on Tuesday.", "Tesla shares fell 5 dollars to 95 dollars on Tuesday."],
    ["Its debt fell by $300 million to $1.2 billion.", "Its debt fell by 300 million dollars to 1.2 billion dollars."],
    ["Allow 5-10 minutes for ages 3-5, about 10-12 in all.", "Allow 5 to 10 minutes for ages 3 to 5, about 10 to 12 in all."],
    ["Ships in 3-5 business days, 10-15 yuan each.", "Ships in 3 to 5 business days, 10 to 15 yuan each."],
    ["Open 2-4 p.m. on December 24-26 or 3-6 June.", "Open 2 to 4 p.m. on December 24 to 26 or 3 to 6 June."],
    ["For 0-3 months, 1.5-2 kg, 1,000-1,500 people, 110-150°C.", "For 0 to 3 months, 1.5 to 2 kg, 1,000 to 1,500 people, 110 to 150°C."],
    ["By 2030 ~50% of cars will be electric.", "By 2030 ~50 percent of cars will be electric."],
    ["Take 20%-30% off, or 1.5%–2.5%.", "Take 20 to 30 percent off, or 1.5 to 2.5 percent."],
    ["From 30%-20% it fell.", "From 30 percent-20 percent it fell."],
    ["It went 30%-40%-50%.", "It went 30 percent-40 percent-50 percent."],
    ["House prices rose from $800,000 to $1 million, up 25%.", "House prices rose from 800,000 dollars to 1 million dollars, up 25 percent."],
    ["It grew from $900 to $1 million.", "It grew from 900 dollars to 1 million dollars."],
    ["The scarf costs $15 and is 2 m long.", "The scarf costs 15 dollars and is 2 m long."],
    ["The app charges $10 and has 5 million users.", "The app charges 10 dollars and has 5 million users."],
    ["Free shipping on orders of $50+.", "Free shipping on orders of 50 dollars+."],
    ["You pay $20 + $5 shipping.", "You pay 20 dollars + 5 dollars shipping."],
    ["The dress is US$20-US$30, now 15% off.", "The dress is 20 to 30 dollars, now 15 percent off."],
    ["It will cost $10~20 million, or $10～$20.", "It will cost 10 to 20 million dollars, or 10 to 20 dollars."],
    ["It will cost $10 ~ 20 million, or US$10~US$20.", "It will cost 10 to 20 million dollars, or 10 to 20 dollars."],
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
    ["$100 - $20 discount", "100 dollars - 20 dollars discount"],
    ["$100 - $30 - $20 = $50", "100 dollars - 30 dollars - 20 dollars = 50 dollars"],
  ])("不是量级、也不是范围：%s", (text, spoken) => {
    expect(englishForSpeech(text)).toBe(spoken);
  });

  it.each([
    ["My $50 headphones broke.", "My 50 dollar headphones broke."],
    ["Google's record $2.7 billion fine", "Google's record 2.7 billion dollar fine"],
    ["A new $5 fee applies.", "A new 5 dollar fee applies."],
    ["The $5 I gave you is gone.", "The 5 dollars I gave you is gone."],
    ["My $100 was stolen.", "My 100 dollars was stolen."],
    ["The $1 million raised helps.", "The 1 million dollars raised helps."],
    ["It's $30 plus tax, that’s $5 extra.", "It's 30 dollars plus tax, that’s 5 dollars extra."],
    ["He's $500 richer.", "He's 500 dollars richer."],
    ["This is $50 cheaper, that was $20 lower.", "This is 50 dollars cheaper, that was 20 dollars lower."],
    ["I bought a dress for $50 last week.", "I bought a dress for 50 dollars last week."],
    ["A laptop is $100 cheaper.", "A laptop is 100 dollars cheaper."],
    ["His was $5 cheaper.", "His was 5 dollars cheaper."],
    ["I think that $20 settles it.", "I think that 20 dollars settles it."],
    ["My $25 arrived.", "My 25 dollars arrived."],
    ["I gave her my $50 headphones.", "I gave her my 50 dollar headphones."],
    ["That saved $20 again.", "That saved 20 dollars again."],
    ["That $60 dress is lovely.", "That 60 dollar dress is lovely."],
    ["the $20 to $30 range", "the 20 dollars to 30 dollars range"],
    ["The movie made $2.9 billion worldwide.", "The movie made 2.9 billion dollars worldwide."],
  ])("修饰名词时单位用单数，单独说的用复数：%s", (text, spoken) => {
    expect(englishForSpeech(text)).toBe(spoken);
  });

  it.each([
    "It costs €30 000 a year.",
    "The prize is $1 000 000.",
    "The rent is €1\u00a0200 a month.",
    "It cost €5 bn.",
    "He paid £20 m for the player.",
    "The project could cost $100+ million.",
    "It cost $2½ million, a loss of $5 mln.",
    "He won $5 millions.",
    "It cost $2 1/2 million.",
    "A $1/2 million home.",
    "It cost $5 mil, or $5 hundred.",
  ])("金额没认全，不把单位插进数字中间：%s", (text) => {
    expect(englishForSpeech(text)).toBe(text);
  });

  it.each([
    "Prizes range from $2 to $50 million.",
    "The project will cost $1 to $2 billion.",
    "They raised between US$50 and US$100 million.",
    "It was a $50-to-$100 million deal.",
    "It will cost $2 or 3 million.",
    "The fund raised $5, $10 and $15 million.",
    "The $30 to $50 bn plan",
    "Offers of $2 or perhaps $3 million came in.",
    "between US$5 and 10 million",
    "It will cost $10—20 million.",
  ])("第一个金额借没借后面的量级说不准，整句不动：%s", (text) => {
    expect(englishForSpeech(text)).toBe(text);
  });

  it.each([
    "Step 1 – 2 cups of flour",
    "Steps 1 – 2 people each",
    "Season 2 – 10 episodes",
    "The sale ends 12-24.",
    "Call 2123-2456 now.",
    "Order number 1234-2345.",
    "She stopped at a 7-11 for coffee after the 9-11 attacks.",
    "What is 3-5? If x = 3-5, then x is negative.",
    "It opened about 9-11 and closed around 7-11.",
    "Call 555-1234 people, or 03-05 days.",
    "See 3~4.",
    "Phase 1 ~3 months, step 1 ~5 business days.",
    "She got another 10 pounds lighter, and this 50 dollars bill is old.",
  ])("不是范围：%s", (text) => {
    expect(englishForSpeech(text)).toBe(text);
  });

  it.each(["polish", "august", "sat", "wed", "fig", "no"])("大写或加句点会变成别的词，原样发：%s", (word) => {
    expect(englishForSpeech(word)).toBe(word);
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

/** 英文以外的规则来自一次真声音测试（2026-12-24，两个声音各念一遍，再听写核对），不是猜的 */
describe("英文以外：DeepSeek 念得对的原样发，念错的改写或留给系统语音", () => {
  it.each([
    ["zh", "售价199-299元，尺码36-40码，3-5天发货，涨了1.5-2%。"],
    ["zh", "中国 0-7 日本，英格兰 1-2 克罗地亚，我在7-11点了份关东煮。"],
    ["zh-Hant", "會議"],
    ["ja", "価格は$200です。12%オフ、3～5日で届きます。"],
    ["ja", "お茶"],
    ["ja", "サイズ"],
    ["ko", "가격은 $200, 12% 할인, 배송은 3-5일 걸립니다."],
    ["vi", "Hôm nay trời rất đẹp."],
    ["th", "สวัสดี"],
    ["ar", "مرحبا"],
    ["id", "Saya punya 25 buku."],
  ])("念得对，原样发：%s %s", (lang, text) => {
    expect(misreadByDeepSeek(text, lang)).toBeNull();
    expect(textForDeepSeek(text, lang)).toBe(text);
  });

  it("中文只改「折」，韩语只改 ₩", () => {
    expect(textForDeepSeek("打8-9折，3-5天发货，或7~8.5折。", "zh")).toBe("打8到9折，3-5天发货，或7到8.5折。");
    expect(textForDeepSeek("型号88-9折叠椅", "zh")).toBe("型号88-9折叠椅");
    expect(textForDeepSeek("₩15,000, ₩3만입니다.", "ko")).toBe("15,000원, 3만원입니다.");
  });

  it.each([
    ["ja", "会議中止", "只有汉字"],
    ["vi", "Giao trong 3-5 ngày.", "数字念成英文"],
    ["th", "ราคา ๒๐๐ บาท", "数字念成英文"],
    ["ar", "خصم ١٢٪", "数字念成英文"],
    ["id", "Diskon 12%.", "数字念成英文"],
    ["id", "Dikirim dalam 3-5 hari.", "数字念成英文"],
    ["id", "Harganya Rp150.000.", "数字念成英文"],
    ["id", "Ada 1.500 orang.", "数字念成英文"],
  ])("念错又救不了，要说明原因：%s %s", (lang, text, reason) => {
    expect(misreadByDeepSeek(text, lang)).toContain(reason);
  });
});
