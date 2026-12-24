import { create } from "zustand";

/**
 * 朗读答案：用系统自带的语音（WebView 的 speechSynthesis），在本机合成——不联网、不经过模型、不花钱。
 *
 * 同一时刻只读一段：点另一个按钮就换过去，再点一次正在读的就停。
 */

/** `lang.rs` 语言表的代码 → 语音用的 BCP 47 标签；没列出的（ja、fr……）直接用代码，系统按主语言选声 */
const VOICE_TAG: Record<string, string> = { en: "en-US", zh: "zh-CN", "zh-Hant": "zh-TW", pt: "pt-BR" };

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

    current = utterance;
    set({ speaking: id, problem: null });
    synth.cancel();
    synth.speak(utterance);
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
