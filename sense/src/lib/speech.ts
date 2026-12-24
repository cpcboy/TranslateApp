import { create } from "zustand";

/**
 * 朗读答案：用系统自带的语音（WebView 的 speechSynthesis），在本机合成——文字不离开电脑、不经过模型、不花钱。
 * （第一次读某种语言时，macOS 可能自己去苹果那边下载一个声音文件。）
 *
 * 同一时刻只读一段：点另一个按钮就换过去，再点一次正在读的就停。
 */

/**
 * `lang.rs` 语言表的代码 → 语音用的 BCP 47 标签；没列出的（ja、de……）直接用代码，系统按主语言选声。
 * 英文用英式：卡片上的音标多半是英式（提示词的示例就是），念出来要和音标对得上。
 * 法语、荷兰语要写明地区：只给 fr / nl，系统会挑加拿大、比利时口音。
 */
const VOICE_TAG: Record<string, string> = {
  en: "en-GB",
  zh: "zh-CN",
  "zh-Hant": "zh-TW",
  pt: "pt-BR",
  fr: "fr-FR",
  nl: "nl-NL",
};

export function voiceTag(code: string): string {
  return VOICE_TAG[code] ?? code;
}

/**
 * 这台电脑有没有能读这种语言的声音。没有时系统会拿默认声音硬读（英文嗓子念泰文，多半一声不出），不如直说。
 * 列表是异步到的（实测 WKWebView 刚打开时是空的）：空列表说明还不知道，不算没有。
 */
export function hasVoiceFor(tag: string, voices: ReadonlyArray<{ lang: string }>): boolean {
  if (voices.length === 0) return true;
  const primary = (value: string) => value.toLowerCase().split(/[-_]/)[0];
  return voices.some((voice) => primary(voice.lang) === primary(tag));
}

// 声音列表要先问一次系统才开始加载；现在就问，等用户点朗读时列表已经到了
(globalThis.speechSynthesis as SpeechSynthesis | undefined)?.getVoices();

type SpeechState = {
  /** 正在读的那颗按钮的编号；没在读为 null */
  speaking: string | null;
  /** 上一次没读成的原因，写在那颗按钮旁边 */
  problem: { id: string; message: string } | null;
  toggle: (id: string, text: string, langCode: string) => void;
  /** 停下。给了编号就只在正在读它的时候停：一颗按钮消失，不该打断别处的朗读 */
  stop: (id?: string) => void;
};

/** 正在读的那一段。留着引用：WebKit 里没人引用的 utterance 可能被回收，`end` 事件就永远不来，按钮停在「正在读」 */
let current: SpeechSynthesisUtterance | null = null;

/**
 * 换一段读时，停掉上一段和开始下一段之间隔的毫秒数。
 *
 * WebKit 的「读完了」不带是哪一段：上一段的通知要是在下一段开始之后才到，就会记在下一段头上——
 * 按钮回到「没在读」，声音却还在念，查别的词也停不下来。隔一会儿再开始，迟到的通知就落空了。
 */
const SWITCH_GAP_MS = 80;

export const useSpeech = create<SpeechState>((set, get) => ({
  speaking: null,
  problem: null,

  toggle: (id, text, langCode) => {
    if (get().speaking === id) {
      get().stop();
      return;
    }
    const content = text.trim();
    if (!content) return;

    const synth = globalThis.speechSynthesis as SpeechSynthesis | undefined;
    const tag = voiceTag(langCode);
    if (!synth || !hasVoiceFor(tag, synth.getVoices())) {
      get().stop();
      set({
        problem: {
          id,
          message: synth ? "这台 Mac 没有这种语言的语音，可在「系统设置 → 辅助功能 → 朗读内容」里下载" : "这台电脑用不了系统朗读",
        },
      });
      return;
    }

    const utterance = new SpeechSynthesisUtterance(content);
    // 只给语言、不指定声音，由系统挑：自己从列表里选，容易选到 Bad News、Zarvox 这类搞怪声音
    utterance.lang = tag;
    const finish = (message: string | null) => {
      // 被换掉的那一段也会补一个 canceled 事件，不能把后来的那段标成读完
      if (current !== utterance) return;
      current = null;
      set({ speaking: null, problem: message ? { id, message } : null });
    };
    utterance.onend = () => finish(null);
    utterance.onerror = (event) =>
      finish(event.error === "canceled" || event.error === "interrupted" ? null : "没读出来，再点一次试试");

    const switching = current !== null;
    current = utterance;
    set({ speaking: id, problem: null });
    synth.cancel();
    if (!switching) {
      synth.speak(utterance);
      return;
    }
    setTimeout(() => {
      // 等的这一会儿里又被停掉、或换成了别的，就不读了
      if (current === utterance) synth.speak(utterance);
    }, SWITCH_GAP_MS);
  },

  stop: (id) => {
    if (id !== undefined && get().speaking !== id) {
      // 没在读它，但它旁边可能还挂着上一段内容的「读不了」
      if (get().problem?.id === id) set({ problem: null });
      return;
    }
    current = null;
    set({ speaking: null, problem: null });
    (globalThis.speechSynthesis as SpeechSynthesis | undefined)?.cancel();
  },
}));
