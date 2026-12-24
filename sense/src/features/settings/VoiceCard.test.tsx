import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import speechRs from "../../../src-tauri/src/commands/speech.rs?raw";
import settingsView from "./SettingsView.tsx?raw";
import { VoiceCard } from "./VoiceCard";
import voiceCard from "./VoiceCard.tsx?raw";

describe("设置页的朗读声音", () => {
  const html = renderToStaticMarkup(<VoiceCard />);

  it("三个声音加试听，写明要花钱", () => {
    expect(html.match(/role="radio"/g)).toHaveLength(3);
    expect(html).toContain('aria-label="试听朗读声音"');
    expect(html).toContain("从余额里扣");
    expect(settingsView).toContain("<VoiceCard />");
  });

  it("声音的代码和 Rust 里的一致", () => {
    const ids = Array.from(voiceCard.matchAll(/id: "(\w+)"/g), (match) => match[1]);
    expect(speechRs).toContain('const SYSTEM: &str = "system";');
    expect(speechRs).toContain(`const VOICES: &[&str] = &["${ids[0]}", "${ids[1]}", SYSTEM];`);
    expect(ids[2]).toBe("system");
  });
});
