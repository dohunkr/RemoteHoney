export class LowLatencyAudioPipeline {
  private ctx: AudioContext | null = null;
  private node: AudioWorkletNode | null = null;

  async init(): Promise<void> {
    if (this.ctx) return;
    const ctx = new AudioContext({
      sampleRate: 48000,
      latencyHint: 'interactive',
    });
    await ctx.audioWorklet.addModule('/audio-worklet.js');
    const node = new AudioWorkletNode(ctx, 'low-latency-pcm', {
      numberOfInputs: 0,
      numberOfOutputs: 1,
      outputChannelCount: [2],
    });
    node.connect(ctx.destination);
    this.ctx = ctx;
    this.node = node;
  }

  async resume(): Promise<void> {
    if (this.ctx && this.ctx.state === 'suspended') {
      await this.ctx.resume();
    }
  }

  pushPacket(buf: ArrayBuffer): void {
    if (!this.node || buf.byteLength <= 1) return;
    const view = new Uint8Array(buf);
    if (view[0] !== 0x02) return;
    const pcmCopy = buf.slice(1);
    this.node.port.postMessage(pcmCopy, [pcmCopy]);
  }

  destroy(): void {
    this.node?.disconnect();
    this.node = null;
    void this.ctx?.close();
    this.ctx = null;
  }
}
