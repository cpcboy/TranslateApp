/**
 * 边收边放：Rust 推来一片片声音，按先后无缝接着放。
 * 用 Web Audio 而不是 <audio>：不用等整段到齐，也不用给 CSP 开 blob: 口子。
 */

/** 接口回的声音：16 位、单声道、每秒 24000 个采样（Rust 已经核对过响应头） */
export const SAMPLE_RATE = 24_000;
/** 没有存货时，新来的一片晚这么多秒开始，给后面的片留一点余地 */
const LEAD_SECONDS = 0.08;
/** 该在放却这么久没动，就是放不出来（声音设备没了、系统不让放） */
const STALL_MS = 3_000;

export const sleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

/** 声音收到了，但放不出来 */
export class PlaybackStalled extends Error {}

export class PcmPlayer {
  private context: AudioContext | null = null;
  private readonly sources = new Set<AudioBufferSourceNode>();
  /** 已经排好的声音放到什么时候（AudioContext 的时钟，秒） */
  private endsAt = 0;

  /** 打开声音。要在用户点击的当下叫：等声音到了再开，系统可能不让放 */
  open(): void {
    this.context ??= new AudioContext({ sampleRate: SAMPLE_RATE });
    this.context.resume().catch(() => {
      // 真放不出来，waitUntilLeft 会发现时钟不走
    });
  }

  push(pcm: ArrayBuffer): void {
    const context = this.context;
    if (!context || pcm.byteLength === 0) return;
    const samples = new Int16Array(pcm);
    const buffer = context.createBuffer(1, samples.length, SAMPLE_RATE);
    const channel = buffer.getChannelData(0);
    for (let index = 0; index < samples.length; index += 1) channel[index] = samples[index] / 32_768;

    const source = context.createBufferSource();
    source.buffer = buffer;
    source.connect(context.destination);
    source.onended = () => this.sources.delete(source);
    this.sources.add(source);
    const startAt = this.endsAt > context.currentTime ? this.endsAt : context.currentTime + LEAD_SECONDS;
    source.start(startAt);
    this.endsAt = startAt + buffer.duration;
  }

  /** 排好还没放完的，有多少秒 */
  left(): number {
    return this.context ? Math.max(0, this.endsAt - this.context.currentTime) : 0;
  }

  /** 等到只剩 `seconds` 秒没放（0 = 放完）；中途被 `stop` 也会返回，调用方自己看还算不算数 */
  async waitUntilLeft(seconds: number): Promise<void> {
    let clock = -1;
    let movedAt = Date.now();
    while (this.left() > seconds) {
      const now = this.context?.currentTime ?? 0;
      if (now !== clock) {
        clock = now;
        movedAt = Date.now();
      } else if (Date.now() - movedAt >= STALL_MS) {
        throw new PlaybackStalled();
      }
      await sleep(Math.min(500, Math.max(20, (this.left() - seconds) * 1_000)));
    }
  }

  /** 停下并清空。顺手让声音设备歇着：一直开着会耗电，也会拦着 Mac 睡眠 */
  stop(): void {
    for (const source of this.sources) {
      source.onended = null;
      source.stop();
    }
    this.sources.clear();
    this.endsAt = 0;
    this.context?.suspend().catch(() => {});
  }
}
