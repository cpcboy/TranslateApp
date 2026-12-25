import { create } from "zustand";
import { api } from "./ipc";
import { PcmPlayer, PlaybackStalled, sleep } from "./pcmPlayer";
import { misreadByDeepSeek, splitForSpeech, textForDeepSeek } from "./speechText";

/**
 * 朗读答案。有两种声音。能不能用 DeepSeek 由 Rust 定（`commands/speech.rs`），这段它会不会念错由 `speechText.ts` 看：
 *
 * - **DeepSeek 的声音**（默认）：当前服务是 DeepSeek、它又会念这种语言时用。要联网，按字数收费。
 * - **系统语音**（WebView 的 `speechSynthesis`）：在本机合成，不花钱，但机器味重。
 *   在设置里选了它、换了别的服务、DeepSeek 不会念的，都用它；DeepSeek 会念错、或者出错时也用它顶上，并写明原因。
 *   （第一次读某种语言时，macOS 可能自己去苹果那边下载一个声音文件。）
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
  /** 正在等声音：第一声还没到，或者收到的放完了、后面的还没来 */
  loading: boolean;
  /** 没读成、或换成了系统语音的原因，写在那颗按钮旁边 */
  problem: { id: string; message: string } | null;
  /** `explain`：选了 DeepSeek 的声音却用不了时，说一声为什么（设置里的试听要说，平时不必每次都说） */
  toggle: (id: string, text: string, langCode: string, explain?: boolean) => void;
  /** 停下。给了编号就只在正在读它的时候停：一颗按钮消失，不该打断别处的朗读 */
  stop: (id?: string) => void;
};

/** 点一次按钮就是一次。换一段、停掉都会换掉 `current`：异步的活儿回来时，先看 `current` 还是不是自己 */
type Turn = {
  id: string;
  /** 正在向 DeepSeek 要的那一条 */
  request: number | null;
  /** 留着引用：WebKit 里没人引用的 utterance 可能被回收，`end` 事件就永远不来，按钮停在「正在读」 */
  utterance: SpeechSynthesisUtterance | null;
  /** 点它的时候，系统语音正在读另一段 */
  afterSystem: boolean;
  /** 没用上 DeepSeek 的声音的原因 */
  failure: string | null;
  /** 换成系统语音时要多说的：前面已经读过一部分，或者要把听过的重读一遍 */
  handover: "这次用的是系统语音" | "后面用的是系统语音" | "换成系统语音从头重读" | "换成系统语音，从这一段开头重读";
  explain: boolean;
};

let current: Turn | null = null;
const player = new PcmPlayer();

/** 给 Rust 的编号只增不减，页面重新载入也不倒退：Rust 记着「停到了几号」，倒退的话新的朗读会一开始就被停掉 */
let lastRequest = Date.now();

/**
 * 换一段读时，停掉系统语音的上一段和开始下一段之间隔的毫秒数。
 *
 * WebKit 的「读完了」不带是哪一段：上一段的通知要是在下一段开始之后才到，就会记在下一段头上——
 * 按钮回到「没在读」，声音却还在念，查别的词也停不下来。隔一会儿再开始，迟到的通知就落空了。
 */
const SWITCH_GAP_MS = 80;
/** 长文还剩这么多秒没放完时，去取下一段 */
const AHEAD_SECONDS = 8;
/** 时钟走到头时，声音还在去耳机的路上（蓝牙尤其慢）：等一会儿再关，别吃掉最后一个字 */
const TAIL_MS = 300;
/** 长文中间的一段没取到时，隔这么久再试；最多再试两次，而且只在前面的声音还没放完时试 */
const RETRY_MS = [1_000, 2_000];
/** 手上的声音放完了，后面的还没来：静了这么久就让按钮重新闪起来，再静这么久就当断了 */
const DRY_MS = 300;
const GIVE_UP_MS = 4_000;

const systemVoice = () => globalThis.speechSynthesis as SpeechSynthesis | undefined;
/** 单测和浏览器预览里没有 Rust，只有系统语音 */
const hasBackend = () => "__TAURI_INTERNALS__" in globalThis;

export const useSpeech = create<SpeechState>((set, get) => {
  /** 停掉正在读的，不动界面状态 */
  const halt = () => {
    const turn = current;
    current = null;
    if (turn?.request != null) api.stopSpeech(turn.request).catch(() => {});
    player.stop();
    systemVoice()?.cancel();
    return turn;
  };

  const finish = (turn: Turn, message: string | null) => {
    // 被换掉的那一段也会补一个 canceled 事件，不能把后来的那段标成读完
    if (current !== turn) return;
    current = null;
    player.stop();
    set({ speaking: null, loading: false, problem: message ? { id: turn.id, message } : null });
  };

  const readWithSystem = (turn: Turn, content: string, langCode: string) => {
    player.stop();
    const synth = systemVoice();
    const tag = voiceTag(langCode);
    if (!synth || !hasVoiceFor(tag, synth.getVoices())) {
      const missing = synth
        ? "这台 Mac 没有这种语言的语音，可在「系统设置 → 辅助功能 → 朗读内容」里下载"
        : "这台电脑用不了系统朗读";
      finish(turn, turn.failure ? `${turn.failure}；${missing}` : missing);
      return;
    }

    // 换了声音要说一声，读完了也留着：一个词一秒就读完，跟着消失就看不见了
    const note = turn.failure ? `${turn.failure}，${turn.handover}` : null;
    const utterance = new SpeechSynthesisUtterance(content);
    // 只给语言、不指定声音，由系统挑：自己从列表里选，容易选到 Bad News、Zarvox 这类搞怪声音
    utterance.lang = tag;
    utterance.onend = () => finish(turn, note);
    utterance.onerror = (event) =>
      finish(turn, event.error === "canceled" || event.error === "interrupted" ? note : "没读出来，再点一次试试");
    turn.utterance = utterance;
    set({ loading: false, problem: note ? { id: turn.id, message: note } : null });

    if (!turn.afterSystem) {
      synth.speak(utterance);
      return;
    }
    setTimeout(() => {
      // 等的这一会儿里又被停掉、或换成了别的，就不读了
      if (current === turn) synth.speak(utterance);
    }, SWITCH_GAP_MS);
  };

  /** 取一段来放。长文中间的一段（`later`）没取到、又一声都没出时，趁前面的声音还没放完再试 */
  const playPiece = async (turn: Turn, piece: { text: string; lang: string; misread: string | null }, later: boolean) => {
    for (let tries = 0; ; tries += 1) {
      const request = (lastRequest += 1);
      turn.request = request;
      let heard = false;
      let timer: ReturnType<typeof setTimeout> | undefined;
      let giveUp: (reason: string) => void = () => {};
      const silence = new Promise<never>((_, reject) => {
        giveUp = reject;
      });
      /** 放完了、这一条还没回来：别让人对着「停止」听不见声音 */
      const watch = () => {
        clearTimeout(timer);
        timer = setTimeout(() => {
          if (current !== turn) return;
          if (player.left() > 0) {
            watch();
            return;
          }
          set({ loading: true });
          timer = setTimeout(() => {
            api.stopSpeech(request).catch(() => {});
            giveUp(heard ? "声音传到一半断了" : "DeepSeek 的朗读服务没有及时响应");
          }, GIVE_UP_MS);
        }, player.left() * 1_000 + DRY_MS);
      };
      if (later) watch(); // 第一段的第一声由 Rust 计时
      try {
        const spoken = api.speakText({ id: request, ...piece }, (pcm) => {
          // 停掉、换掉、已经报错的那一条，迟到的声音不能混进来
          if (current !== turn || turn.request !== request) return;
          heard = true;
          player.push(pcm);
          watch();
          if (get().loading) set({ loading: false });
        });
        return await Promise.race([spoken, silence]);
      } catch (err) {
        const wait = RETRY_MS[tries];
        if (heard && current === turn) turn.handover = later ? "换成系统语音，从这一段开头重读" : "换成系统语音从头重读";
        if (!later || heard || wait === undefined || player.left() * 1_000 <= wait) throw err;
        turn.request = null;
        await sleep(wait);
        if (current !== turn) throw err;
      } finally {
        clearTimeout(timer);
        if (turn.request === request) turn.request = null;
      }
    }
  };

  const readLifelike = async (turn: Turn, content: string, langCode: string) => {
    let pieces: string[] = [];
    let index = 0;
    /** 系统语音要读的：从没读完的那一段起 */
    const rest = () => (index > 0 ? pieces.slice(index).join(" ") : content);
    try {
      try {
        player.open(); // 到这里还在点击的当下，没有等过任何东西
      } catch {
        throw "打不开声音设备";
      }
      const misread = misreadByDeepSeek(content, langCode);
      pieces = splitForSpeech(textForDeepSeek(content, langCode));
      for (; index < pieces.length; index += 1) {
        if (index > 0) await player.waitUntilLeft(AHEAD_SECONDS);
        if (current !== turn) return;
        if (index > 0) turn.handover = "后面用的是系统语音";
        const { engine, reason } = await playPiece(turn, { text: pieces[index], lang: langCode, misread }, index > 0);
        if (current !== turn) return;
        if (engine === "system") {
          if (turn.explain) turn.failure = reason;
          await player.waitUntilLeft(0); // 读到一半在设置里换了声音：前面的先放完
          if (current === turn) readWithSystem(turn, rest(), langCode);
          return;
        }
      }
      await player.waitUntilLeft(0);
      await sleep(TAIL_MS);
      finish(turn, null);
    } catch (err) {
      if (current !== turn) return;
      if (err instanceof PlaybackStalled) {
        finish(turn, "声音没放出来，再点一次试试");
        return;
      }
      turn.failure = String(err).replace(/^Error:\s*/, "");
      if (player.left() > 0) {
        // 收到的放完再换声音，别话说一半就掐。断在一段中间的，那一段从头读：重一点，总比漏掉好
        await player.waitUntilLeft(0).catch(() => {});
        await sleep(TAIL_MS);
        if (current !== turn) return;
      }
      readWithSystem(turn, rest(), langCode);
    }
  };

  return {
    speaking: null,
    loading: false,
    problem: null,

    toggle: (id, text, langCode, explain = false) => {
      if (get().speaking === id) {
        get().stop();
        return;
      }
      const content = text.trim();
      if (!content) return;

      const previous = halt();
      const turn: Turn = {
        id,
        request: null,
        utterance: null,
        afterSystem: Boolean(previous?.utterance),
        failure: null,
        handover: "这次用的是系统语音",
        explain,
      };
      current = turn;
      set({ speaking: id, loading: true, problem: null });
      if (!hasBackend()) {
        readWithSystem(turn, content, langCode);
        return;
      }
      void readLifelike(turn, content, langCode);
    },

    stop: (id) => {
      if (id !== undefined && get().speaking !== id) {
        // 没在读它，但它旁边可能还挂着上一段内容的「读不了」
        if (get().problem?.id === id) set({ problem: null });
        return;
      }
      halt();
      set({ speaking: null, loading: false, problem: null });
    },
  };
});
