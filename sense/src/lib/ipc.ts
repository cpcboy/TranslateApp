import { Channel, invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { parseUpdateStatus, type UpdateStatus } from "./updateStatus";
import type { Frame } from "./windowFrame";

export type KeyBindingStatus = "none" | "bound" | "legacy_unconfirmed" | "conflict" | "damaged";

export type ProviderView = {
  id: string;
  label: string;
  base_url: string;
  model: string;
  requires_key: boolean;
  key_masked: string | null;
  key_base_url: string | null;
  key_status?: KeyBindingStatus;
  config_error?: string | null;
  active: boolean;
};

export type TestResult = {
  ok: boolean;
  model_verified: boolean;
  model: string;
  latency_ms: number;
  message: string;
  models: string[];
};

export type ProviderModelsResult = {
  models: string[];
  latency_ms: number;
};

export type PromptKeyResult =
  | { action: "saved"; mask: string; base_url: string }
  | { action: "draft"; draft_id: string; mask: string; base_url: string }
  | { action: "cancelled" };

export type CommitDraftResult = {
  mask: string;
  base_url: string;
};

export type LookupResult = {
  raw: string;
  source: "cache" | "network";
  model: string;
  first_delta_ms: number;
  total_ms: number;
  finish_reason?: string | null;
};

export type LookupError = { code: string; message: string };

/** 语言表里的一种语言。这张表只有 Rust 里有一份（`lang.rs`），前端拿来显示，不自己列。 */
export type Language = { code: string; name: string; native: string };

/**
 * 一段话的两端语言。`source` 为 null = 认不出；`source_confident` 为 false = 没把握——
 * 这时 `source` 只是「拉丁字母按英文处理」的默认值，界面写「自动识别」，不报语种。
 */
export type LanguagePair = { source: Language | null; source_confident: boolean; target: Language };

/** `dictionary`：这段输入该不该走查词卡（只有中 ↔ 英；整句和长文由 `isLongText` 先挡掉） */
export type TranslationPlan = LanguagePair & { dictionary: boolean };

/** `target`：`auto` 或语言代码 */
export type LanguageSettings = { target: string; languages: Language[] };

/** 长文翻译的结果；语言字段和模型名是后加的，旧的返回里可能没有 */
export type LongTextResult = {
  text: string;
  truncated: boolean;
  incomplete: string | null;
  model?: string;
} & Partial<LanguagePair>;

export type HistoryKind = "word" | "text" | "capture";

export type SaveHistoryInput = {
  kind: HistoryKind;
  sourceText: string;
  resultText: string;
  headword?: string | null;
  payloadJson?: string | null;
  studyNotesJson?: string | null;
  sourceLang?: string | null;
  sourceLangName?: string | null;
  sourceConfident?: boolean;
  targetLang?: string | null;
  targetLangName?: string | null;
  model?: string;
  truncated?: boolean;
  untranslated?: boolean;
};

export type HistorySummary = {
  id: number;
  kind: HistoryKind;
  source_preview: string;
  source_chars: number;
  result_preview: string;
  result_chars: number;
  headword: string | null;
  source_lang: string | null;
  source_lang_name: string | null;
  source_confident: boolean;
  target_lang: string | null;
  target_lang_name: string | null;
  model: string;
  has_study_notes: boolean;
  truncated: boolean;
  untranslated: boolean;
  created_at: number;
};

export type HistoryListResponse = {
  items: HistorySummary[];
  total: number;
};

export type HistoryDetail = {
  id: number;
  kind: HistoryKind;
  source_text: string;
  result_text: string;
  headword: string | null;
  payload_json: string | null;
  study_notes_json: string | null;
  source_lang: string | null;
  source_lang_name: string | null;
  source_confident: boolean;
  target_lang: string | null;
  target_lang_name: string | null;
  model: string;
  truncated: boolean;
  untranslated: boolean;
  created_at: number;
};

export type RankingBoard = "lookup_word" | "lookup_grammar" | "mistake";

export type RankingSubKind =
  | "word"
  | "sentence_word"
  | "grammar"
  | "mistake_word"
  | "mistake_grammar"
  | "mistake_pattern";

export type MistakeSubKind = "mistake_word" | "mistake_grammar" | "mistake_pattern";

export type RankingExample = {
  day_key: string;
  wrong_text: string;
  right_text: string;
  sentence_text: string;
  explanation: string;
  created_at: number;
};

export type RankingItem = {
  rank: number;
  board: RankingBoard;
  sub_kind: RankingSubKind;
  item_key: string;
  display_label: string;
  secondary_label: string;
  explanation: string;
  total_hits: number;
  active_days: number;
  sentence_count: number;
  last_seen_at: number;
  examples: RankingExample[];
};

export type RankingListResponse = {
  board: RankingBoard;
  window_start: string;
  window_end: string;
  last_refresh_day: string;
  last_refreshed_at: number;
  board_total: number;
  matched_total: number;
  items: RankingItem[];
};

export type WordStudyInput = {
  query: string;
  headword: string;
  phoneticPos?: string;
  glossSummary?: string;
  untranslated?: boolean;
  corrected?: string | null;
  correctionExplanation?: string | null;
};

export type GlossStudyInput = {
  term: string;
  pos?: string;
  gloss?: string;
  note?: string;
  context?: string;
};

export type TextStudyInput = {
  source: string;
  translation: string;
  sourceLang?: string | null;
  sourceConfident?: boolean;
  targetLang?: string | null;
};

export type StudyIssueSignalInput = {
  fragment: string;
  replacement: string;
  category: string;
  explanation: string;
  times?: number;
  sentence?: string;
};

export type StudyVocabSignalInput = {
  term: string;
  pos?: string;
  meaning?: string;
  synonyms?: string[];
};

export type NotesStudyInput = {
  check: boolean;
  issues: StudyIssueSignalInput[];
  vocab: StudyVocabSignalInput[];
  sourceText: string;
};

export type DeltaEvent = { request_id: string; text: string };

/** active 为 false：配置里写了这个键，但没注册上（多半被别的 App 占了），它并不生效 */
export type HotkeyView = { kind: "lookup" | "capture"; display: string; active: boolean };

/** 学习笔记的原始回复。`finish_reason` / `done` 说的是模型有没有正常写完 */
export type StudyReply = { text: string; finish_reason: string | null; done: boolean };

export type WordGloss = { term: string; gloss: string; pos: string; note: string };

export type OverlayRect = { x: number; y: number; w: number; h: number };

/** 原文里的一个词：宽度（逻辑像素）用来反推原文字号 */
export type OverlayWord = { t: string; w: number };

export type OverlayBlock = {
  text: string;
  x: number;
  y: number;
  w: number;
  h: number;
  /** 单行高度：多行合并后 h 会变大，字号要按这个算 */
  line_h: number;
  translated: boolean;
  /** 译成功了，但译文和原文一样（命令、版本号、专有名词原样保留）：覆盖层不画，留着原来的像素 */
  unchanged?: boolean;
  /**
   * 以下是「原位替换」用的样式信息，都可能缺省（旧版辅助程序、像素分析失败），缺了就退回固定的深色样式。
   */
  /** 合并了几行 OCR 文字 */
  lines?: number;
  /** 原文底下的底色与文字颜色，`#rrggbb` */
  bg?: string | null;
  fg?: string | null;
  /** 原文笔画的紧包围盒 */
  ink?: OverlayRect | null;
  /** 允许遮盖的范围：笔画外扩一点，每一侧只扩到下一个非底色像素为止，不会压到隔壁的色块、分隔线上 */
  cover?: OverlayRect | null;
  /** 笔画右边的空白宽度，0 = 不知道或没有 */
  room?: number | null;
  /** 笔画左边的空白宽度：从右往左的原文（阿拉伯文、希伯来文）的译文往这边延伸 */
  room_left?: number | null;
  /** 原文是从右往左的文字：译文顶着笔画的右边起笔、往左边的空白里延伸 */
  rtl?: boolean;
  /** 目标语言是从右往左的（阿拉伯语、希伯来语）：译文每一行按从右往左排版 */
  target_rtl?: boolean;
  /** 原文的逐词宽度 */
  words?: OverlayWord[];
};

export type CaptureStage = "ocr" | "translating" | "done";

export type OverlayBounds = { w: number; h: number };

export type ImageRect = { x: number; y: number; w: number; h: number };

export type SaveImageKind = "original" | "original_annotated" | "translated";

export type CaptureHitRect = { x: number; y: number; w: number; h: number };

export type SaveImageResult = { saved: boolean; path: string | null };

/**
 * 覆盖层的全部内容：翻译失败时 error 给出原因，blocks 里是识别出的原文；
 * notice 是翻译成功时要补充的一句话（比如译文没能对准原文的位置）。
 */
export type CaptureView = {
  blocks: OverlayBlock[];
  error: string | null;
  notice: string | null;
  stage?: CaptureStage;
  generation?: number;
  revision?: number;
  bounds?: OverlayBounds | null;
  image_rect?: ImageRect | null;
  has_image?: boolean;
  target_lang?: string | null;
  scale?: number;
};

/** 朗读用的声音：前两个是 DeepSeek 的（女声、男声），`system` 是 macOS 自带的 */
export type SpeechVoice = "stella" | "tide" | "system";

/** `reason`：选的是 DeepSeek 的声音、却只能用系统语音的原因；本来就该用系统语音时没有 */
export type SpokenBy = { engine: "lifelike" | "system"; reason: string | null };

type SpeakResult = SpokenBy & { bytes: number };

/** 返回值已经到了，最后几片声音还没到时最多等多久 */
const LAST_AUDIO_MS = 5_000;

export type LookupArgs = {
  word: string;
  lang?: "en" | "zh";
  context?: string;
  requestId: string;
  temperature?: number;
  /** 重试时跳过缓存，避免再次读到上一次写进去的坏数据 */
  bypassCache?: boolean;
};

/** Rust 返回的更新状态必须认得出来；认不出来说明前后端版本对不上，别悄悄当成功 */
function needUpdateStatus(raw: unknown): UpdateStatus {
  const status = parseUpdateStatus(raw);
  if (!status) throw new Error("更新状态的格式不认识（前后端版本对不上？）");
  return status;
}

export const api = {
  listProviders: () => invoke<ProviderView[]>("list_providers"),
  saveProvider: (id: string, baseUrl: string, model: string) =>
    invoke<void>("save_provider", { id, baseUrl, model }),
  setActiveProvider: (id: string) => invoke<void>("set_active_provider", { id }),
  /** 呼出原生 macOS 安全密钥弹窗（明文 Key 绝不进入 WebView 或 IPC） */
  promptApiKey: (id: string, baseUrl: string, defaultMode: "save" | "draft" = "save") =>
    invoke<PromptKeyResult>("prompt_api_key", { id, baseUrl, defaultMode }),
  /** 显式确认并将旧版未绑定地址的 API Key 迁移绑定至用户确认的 baseUrl */
  confirmLegacyApiKey: (id: string, baseUrl: string) =>
    invoke<CommitDraftResult>("confirm_legacy_api_key", { id, baseUrl }),
  /** 将 Rust 内存中的临时测试 Key（按不透明 draftId）正式写入系统钥匙串并同步绑定地址 */
  commitDraftApiKey: (id: string, baseUrl: string, draftId: string) =>
    invoke<CommitDraftResult>("commit_draft_api_key", { id, baseUrl, draftId }),
  /** 立即丢弃 Rust 内存中的临时测试 Key */
  discardDraftApiKey: (draftId: string) => invoke<void>("discard_draft_api_key", { draftId }),
  clearApiKey: (id: string) => invoke<void>("clear_api_key", { id }),
  /** 从服务商动态拉取全部可用模型（走 GET /models，不花 token，不落盘；临时 Key 仅传不透明 draftId） */
  fetchProviderModels: (id: string, form?: { baseUrl?: string; draftId?: string | null }) =>
    invoke<ProviderModelsResult>("fetch_provider_models", {
      id,
      baseUrl: form?.baseUrl !== undefined ? form.baseUrl : null,
      draftId: form?.draftId?.trim() ? form.draftId : null,
    }),
  /** 测的是表单里当前的值（都不落盘）；临时 Key 仅传不透明 draftId */
  testConnection: (id: string, form: { baseUrl: string; model: string; draftId?: string | null }) =>
    invoke<TestResult>("test_connection", {
      id,
      baseUrl: form.baseUrl,
      model: form.model,
      draftId: form.draftId?.trim() ? form.draftId : null,
    }),
  lookup: (args: LookupArgs) => invoke<LookupResult>("lookup", { req: { ...args } }),
  hotkeyHint: () => invoke<string>("hotkey_hint"),
  hideWindow: () => invoke<void>("hide_window"),
  /** 红灯：退出应用 */
  quitApp: () => invoke<void>("quit_app"),
  /** 绿灯：放大到屏幕可用区域 / 还原；返回操作之后是不是放大状态 */
  toggleZoom: () => invoke<boolean>("toggle_zoom"),
  /** 主窗口现在的外框（逻辑像素），边缘拖拽缩放的起点 */
  windowFrame: () => invoke<Frame>("get_window_frame"),
  /** 一次设好位置和大小 */
  setWindowFrame: (frame: Frame) =>
    invoke<void>("set_window_frame", {
      x: frame.x,
      y: frame.y,
      width: frame.width,
      height: frame.height,
    }),
  devFlags: () => invoke<{ dev_lookup: string | null }>("dev_flags"),
  hotkeyList: () => invoke<HotkeyView[]>("hotkey_list"),
  setHotkey: (kind: string, spec: string) =>
    invoke<HotkeyView>("set_hotkey", { kind, spec }),
  startCapture: () => invoke<void>("start_capture"),
  captureBlocks: () => invoke<CaptureView>("capture_blocks"),
  captureOriginalImage: () => invoke<string | null>("capture_original_image"),
  setCaptureHitRects: (rects: CaptureHitRect[], pointerLock = false, generation?: number) =>
    invoke<void>("set_capture_hit_rects", {
      rects,
      pointerLock,
      generation: generation ?? null,
    }),
  retranslateCapture: (targetLang: string) =>
    invoke<void>("retranslate_capture", { targetLang }),
  saveCaptureImage: (kind: SaveImageKind, pngBase64?: string | null) =>
    invoke<SaveImageResult>("save_capture_image", { kind, pngBase64: pngBase64 ?? null }),
  focusOverlay: (generation?: number) => invoke<void>("focus_overlay", { generation: generation ?? null }),
  closeOverlay: (generation?: number) => invoke<void>("close_overlay", { generation: generation ?? null }),
  translateText: (text: string, requestId: string) =>
    invoke<LongTextResult>("translate_text", {
      text,
      requestId,
    }),
  cancelTranslate: () => invoke<void>("cancel_translate"),
  /** 目标语言偏好 + 能选的语言 */
  translateLanguages: () => invoke<LanguageSettings>("translate_languages"),
  /** 存偏好（`auto` 或语言代码），返回实际存下的值 */
  setTranslateTarget: (target: string) => invoke<string>("set_translate_target", { target }),
  /** 这段输入会怎么译：认出的原文语言、目标语言，以及要不要走查词卡 */
  planTranslation: (text: string) => invoke<TranslationPlan>("plan_translation", { text }),
  /** 学习笔记（`check` 挑错、`words` 重点词汇）：文字按句子给，返回模型原文，校验和重试在 studyNotes.ts */
  studyNotes: (sentences: string[], check: boolean, words: boolean, temperature: number) =>
    invoke<StudyReply>("study_notes", { sentences, check, words, temperature }),
  explainWord: (term: string, context: string) =>
    invoke<WordGloss>("explain_word", { term, context }),
  speechVoice: () => invoke<SpeechVoice>("speech_voice"),
  setSpeechVoice: (voice: SpeechVoice) => invoke<SpeechVoice>("set_speech_voice", { voice }),
  /**
   * 读一段：声音一片片交给 `onAudio`，全部到齐才返回。
   * `engine` 是 `system` 表示 DeepSeek 读不了这段（没选它、没填 Key、它不会这种语言），请用系统语音。
   * `misread`：DeepSeek 念不好这段的原因。轮到它念时不请求，直接用这句话报错；没选它的声音时不用提。
   * `id` 只增不减，`stopSpeech(id)` 停掉这一条以及更早的。
   */
  speakText: async (
    args: { id: number; text: string; lang: string; misread: string | null },
    onAudio: (pcm: ArrayBuffer) => void,
  ): Promise<SpokenBy> => {
    let received = 0;
    let arrived = () => {};
    const channel = new Channel<ArrayBuffer>((pcm) => {
      received += pcm.byteLength;
      onAudio(pcm);
      arrived();
    });
    const { engine, reason, bytes } = await invoke<SpeakResult>("speak_text", { ...args, onAudio: channel });
    // 声音和返回值走的不是一条路，返回值可能先到：等最后几片到齐
    if (received < bytes) {
      await new Promise<void>((resolve, reject) => {
        const timer = setTimeout(() => reject(new Error("声音没有收全")), LAST_AUDIO_MS);
        arrived = () => {
          if (received < bytes) return;
          clearTimeout(timer);
          resolve();
        };
      });
    }
    return { engine, reason };
  },
  stopSpeech: (id: number) => invoke<void>("stop_speech", { id }),
  invalidateLookup: (word: string, lang: string, context?: string) =>
    invoke<void>("invalidate_lookup", { word, lang, context }),
  /** 翻译历史（最多保留最近 100 条，离线复看） */
  listHistory: (args?: { query?: string; kind?: HistoryKind | null; limit?: number }) =>
    invoke<HistoryListResponse>("list_history", {
      query: args?.query ?? null,
      kind: args?.kind ?? null,
      limit: args?.limit ?? null,
    }),
  getHistoryDetail: (id: number) => invoke<HistoryDetail | null>("get_history_detail", { id }),
  saveHistory: (entry: SaveHistoryInput) => invoke<number>("save_history", { entry }),
  updateHistoryStudyNotes: (id: number, studyNotesJson: string) =>
    invoke<boolean>("update_history_study_notes", { id, studyNotesJson }),
  deleteHistoryItem: (id: number) => invoke<boolean>("delete_history_item", { id }),
  clearHistory: () => invoke<number>("clear_history"),
  /** 滚动 30 天学习排行榜（上限 1000 条/榜，每日自动刷新排序） */
  listRankings: (args: { board: RankingBoard; subKind?: RankingSubKind | null; query?: string; limit?: number }) =>
    invoke<RankingListResponse>("list_rankings", {
      board: args.board,
      subKind: args.subKind ?? null,
      query: args.query ?? null,
      limit: args.limit ?? null,
    }),
  refreshRankings: () => invoke<boolean>("refresh_rankings"),
  recordWordStudy: (input: WordStudyInput) => invoke<boolean>("record_word_study", { input }),
  recordGlossStudy: (input: GlossStudyInput) => invoke<boolean>("record_gloss_study", { input }),
  recordTextStudy: (input: TextStudyInput) => invoke<boolean>("record_text_study", { input }),
  recordNotesStudy: (input: NotesStudyInput) => invoke<boolean>("record_notes_study", { input }),
  deleteRankingItem: (board: RankingBoard, itemKey: string) =>
    invoke<boolean>("delete_ranking_item", { board, itemKey }),
  clearRankings: (board?: RankingBoard | null) => invoke<number>("clear_rankings", { board: board ?? null }),
  /** 自动更新：状态 / 立刻检查（发现新版本会一直下载到验签完成才返回）/ 装上并重启 / 开关 */
  updateStatus: () => invoke<unknown>("update_status").then(needUpdateStatus),
  checkUpdate: () => invoke<unknown>("update_check_now").then(needUpdateStatus),
  restartForUpdate: () => invoke<void>("update_restart"),
  setAutoUpdate: (enabled: boolean) =>
    invoke<unknown>("set_auto_update", { enabled }).then(needUpdateStatus),
};

/**
 * 更新状态每变一次 Rust 发一个事件（下载进度也走它），载荷是完整的状态。
 * 格式不对的不交给 handler，但不能悄悄吞掉：打一行错误，并通知调用方（`onInvalid`），
 * 由它重新取一次状态、取不到就告诉用户——否则前后端版本一旦对不上，整块更新界面会无声无息地消失。
 */
export function onUpdateStatus(
  handler: (status: UpdateStatus) => void,
  onInvalid?: () => void,
): Promise<UnlistenFn> {
  return listen<unknown>("sense://update-status", (event) => {
    const status = parseUpdateStatus(event.payload);
    if (status) {
      handler(status);
      return;
    }
    console.error("[sense] 更新状态事件的格式不认识，已忽略", event.payload);
    onInvalid?.();
  });
}

/** 改键成功（或旧键装不回去）后，Rust 发这个事件；标题栏的键帽据此重新取 */
export function onHotkeyChanged(handler: () => void): Promise<UnlistenFn> {
  return listen("sense://hotkey-changed", () => handler());
}

export function onDelta(handler: (event: DeltaEvent) => void): Promise<UnlistenFn> {
  return listen<DeltaEvent>("sense://delta", (event) => handler(event.payload));
}

export function onCaptureUpdate(handler: (view: CaptureView) => void): Promise<UnlistenFn> {
  return listen<CaptureView>("sense://capture-update", (event) => handler(event.payload));
}

export function onHistoryChanged(handler: () => void): Promise<UnlistenFn> {
  return listen("sense://history-changed", () => handler());
}

export function onRankingsUpdated(handler: () => void): Promise<UnlistenFn> {
  return listen("sense://rankings-updated", () => handler());
}
