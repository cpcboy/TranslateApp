import { useEffect, useState } from "react";
import { cn } from "../../lib/cn";
import { api, type SpeechVoice } from "../../lib/ipc";
import { useSpeech } from "../../lib/speech";
import { SpeakButton } from "../lookup/SpeakButton";

const VOICES: Array<{ id: SpeechVoice; label: string }> = [
  { id: "stella", label: "Stella · 女声" },
  { id: "tide", label: "Tide · 男声" },
  { id: "system", label: "系统语音 · 免费" },
];

/** 设置页里的「朗读声音」：选一个，当场试听。 */
export function VoiceCard() {
  const [voice, setVoice] = useState<SpeechVoice | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    api.speechVoice().then(setVoice, (err) => setError(String(err)));
  }, []);

  const choose = async (next: SpeechVoice) => {
    useSpeech.getState().stop(); // 正在试听的是上一个声音
    try {
      setVoice(await api.setSpeechVoice(next));
      setError(null);
    } catch (err) {
      setError(String(err));
    }
  };

  return (
    <div className="rounded-lg border border-line px-4 py-3">
      <div className="flex items-center justify-between gap-3">
        <span className="text-[13.5px] tracking-[0.08em] text-muted">朗读声音</span>
        <SpeakButton text="你好，这是朗读的声音。Hello, this is how I sound." lang="zh" label="试听朗读声音" caption="试听" />
      </div>
      <div role="radiogroup" aria-label="朗读声音" className="mt-2.5 flex flex-wrap gap-2">
        {VOICES.map(({ id, label }) => (
          <button
            key={id}
            type="button"
            role="radio"
            aria-checked={voice === id}
            onClick={() => void choose(id)}
            className={cn(
              "rounded-md border px-3.5 py-2 text-[14px]",
              voice === id
                ? "border-acc/60 bg-[rgba(255,82,48,0.12)] text-paper"
                : "border-line text-muted hover:border-line-strong hover:text-paper",
            )}
          >
            {label}
          </button>
        ))}
      </div>
      {error && <p className="mt-2 text-[13px] leading-relaxed text-[#f6b09b]">{error}</p>}
      <p className="mt-2 text-[13px] leading-relaxed text-subtle">
        Stella 和 Tide 是 DeepSeek 合成的真人声音，用你填的 DeepSeek Key，按字数从余额里扣：一条例句约一两分钱，长文更多。
        当前服务不是 DeepSeek，或者遇到它不会念的语言（法语、德语、西班牙语等），会用系统语音。
      </p>
    </div>
  );
}
