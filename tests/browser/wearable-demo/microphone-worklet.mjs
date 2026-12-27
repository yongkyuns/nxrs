// AudioWorklet receives mono audio at the AudioContext's 16 kHz sample rate.
// Limit outstanding messages to eight blocks. A stalled receiver fails the
// capture instead of silently skipping samples or growing an unbounded queue.
class MicrophoneBlocks extends AudioWorkletProcessor {
  constructor() {
    super();
    this.block = new Int16Array(320);
    this.used = 0;
    this.offset = 0;
    this.credits = 8;
    this.port.onmessage = () => { this.credits++; };
  }

  process(inputs) {
    const samples = inputs[0]?.[0];
    if (!samples) return true;
    for (const sample of samples) {
      this.block[this.used++] = Math.round(Math.max(-1, Math.min(32767 / 32768, sample)) * 32768);
      if (this.used === this.block.length) {
        if (this.credits === 0) {
          this.port.postMessage({fault: 'Microphone receiver stalled'});
          return false;
        }
        this.credits--;
        this.port.postMessage({offset: this.offset, samples: this.block}, [this.block.buffer]);
        this.offset += 320;
        this.block = new Int16Array(320);
        this.used = 0;
      }
    }
    return true;
  }
}

registerProcessor('microphone-blocks', MicrophoneBlocks);
