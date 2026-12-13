class LowLatencyPcmProcessor extends AudioWorkletProcessor {
  constructor() {
    super();
    this.capacity = 48000 * 2; // max 1s stereo ring buffer
    this.buffer = new Float32Array(this.capacity);
    this.readIdx = 0;
    this.writeIdx = 0;
    this.count = 0;

    this.port.onmessage = (ev) => {
      const pcm16 = new Int16Array(ev.data);
      // Drop oldest samples if buffer exceeds ~40ms (3840 samples) to prevent audio lag buildup
      const maxBuffered = 3840;
      if (this.count + pcm16.length > maxBuffered) {
        const drop = this.count + pcm16.length - maxBuffered;
        const actualDrop = Math.min(drop, this.count);
        this.readIdx = (this.readIdx + actualDrop) % this.capacity;
        this.count -= actualDrop;
      }

      for (let i = 0; i < pcm16.length; i++) {
        this.buffer[this.writeIdx] = pcm16[i] / 32768.0;
        this.writeIdx = (this.writeIdx + 1) % this.capacity;
        if (this.count < this.capacity) {
          this.count += 1;
        } else {
          this.readIdx = (this.readIdx + 1) % this.capacity;
        }
      }
    };
  }

  process(_inputs, outputs) {
    const out = outputs[0];
    if (!out || out.length < 2) return true;
    const left = out[0];
    const right = out[1];

    for (let i = 0; i < left.length; i++) {
      if (this.count >= 2) {
        left[i] = this.buffer[this.readIdx];
        this.readIdx = (this.readIdx + 1) % this.capacity;
        right[i] = this.buffer[this.readIdx];
        this.readIdx = (this.readIdx + 1) % this.capacity;
        this.count -= 2;
      } else {
        left[i] = 0;
        right[i] = 0;
      }
    }
    return true;
  }
}

registerProcessor('low-latency-pcm', LowLatencyPcmProcessor);
