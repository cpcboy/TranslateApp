/** 给 TypeScript 看的类型声明：mockProvider.test.ts 要 import 这个 mock。 */
export const MARKERS: {
  capture: string;
  longText: string;
  study: string;
  explain: string;
};

/** 长文续译的 user 提示词标记（与 commands/longtext.rs 的 CONTINUE_PROMPT 对应） */
export const LONG_CONTINUE_MARKER: string;

/** 认出请求类型和翻译目标语言（长文、截屏提示词里的「翻译成{语言名}」）；只用于日志 */
export function describeRequest(body: { messages?: Array<{ content?: string }> } | null | undefined): {
  task: "capture" | "longText" | "study" | "explain" | "word";
  target: string | null;
};

/** 中文输入那一节提示词的标题；system 里有它，mock 才会回译成英文的词条 */
export const ZH_SECTION: string;
/** 英文输入那一节的标题；system 里有它，mock 才会判断整句、改正拼写 */
export const EN_SECTION: string;

export type MockServer = {
  listen(port: number, host: string, callback?: () => void): unknown;
  close(callback?: () => void): unknown;
  address(): { port: number } | string | null;
};

/** `DROP=3,8` → [3, 8]；空 / 没设 / 不是整数的都丢掉 */
export function parseDrop(value: string | undefined): number[];

/** `MODELS=a,b` → ["a", "b"]；空或未设默认 `["mock-word"]` */
export function parseModels(value: string | undefined): string[];

export function createMock(options?: {
  delay?: number;
  bad?: boolean;
  /** 中文输入仍回中文词条，模拟没按提示词来的模型 */
  untranslated?: boolean;
  /** 截屏翻译的回复里故意漏掉这些编号（重发也漏） */
  drop?: number[];
  /** 截屏翻译的每个回复（补问也是）里最后一项都少一个 `}`、换行接 `]`（译文完整；真实模型偶尔这样写，这里是最坏情形） */
  unclosedLast?: boolean;
  /** 学习笔记的回复不是 JSON，测「没有生成」 */
  badStudy?: boolean;
  /** 长文单次响应最多回这么多字符，超出按 finish_reason=length 截断，测自动续译 */
  longLimit?: number;
  /** `GET /v1/models` 返回的模型名列表，默认 `["mock-word"]` */
  models?: string[];
  log?: string | null;
}): MockServer;
