import { z } from "zod";
import { detectLang } from "./schema";

/**
 * 查词时用户把英文写错了（recieve、discuss about）：模型在词条前面多给一个 `correction`，
 * 词条本身解析的是改正后的写法（提示词见 system-word-en.txt）。
 *
 * 和 `kind` 一样，这是模型与前端之间的附加字段，不进冻结的 WordEntry 契约：zod 会把它从词条里丢掉，由这里单独取。
 */
export type Correction = { corrected: string; explanation: string };

const correctionSchema = z.object({
  corrected: z.string().trim().min(1).max(64),
  explanation: z.string().trim().max(300).catch(""),
});

const flat = (text: string) => text.trim().replace(/\s+/g, " ").toLowerCase();

/** 没写错、不是英文输入、改了等于没改（只差大小写或空格）都返回 null */
export function parseCorrection(query: string, value: unknown): Correction | null {
  if (detectLang(query) !== "en" || !value || typeof value !== "object") return null;
  const parsed = correctionSchema.safeParse((value as Record<string, unknown>).correction);
  if (!parsed.success) return null;
  if (detectLang(parsed.data.corrected) !== "en" || flat(parsed.data.corrected) === flat(query)) return null;
  return parsed.data;
}
