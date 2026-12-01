// Plays the mono samples posted by main.js from a ring buffer. Underruns
// output silence; when more than MAX_QUEUE samples are waiting (the page
// ran ahead, e.g. after a stall) the oldest are dropped to keep latency low.
// A 'flush' message drops everything queued (after loading a save state).
const CAPACITY = 1 << 15;

class NesAudio extends AudioWorkletProcessor {
  constructor() {
    super();
    this.ring = new Float32Array(CAPACITY);
    this.read = 0;
    this.size = 0;
    this.maxQueue = Math.round(sampleRate * 0.12);
    this.port.onmessage = (e) => {
      if (e.data === 'flush') this.size = 0;
      else this.push(e.data);
    };
  }

  push(samples) {
    for (let i = 0; i < samples.length; i++) {
      if (this.size === CAPACITY) break;
      this.ring[(this.read + this.size) % CAPACITY] = samples[i];
      this.size++;
    }
    if (this.size > this.maxQueue) {
      const drop = this.size - this.maxQueue;
      this.read = (this.read + drop) % CAPACITY;
      this.size -= drop;
    }
  }

  process(_inputs, outputs) {
    const out = outputs[0];
    const frames = out[0].length;
    for (let i = 0; i < frames; i++) {
      let s = 0;
      if (this.size > 0) {
        s = this.ring[this.read];
        this.read = (this.read + 1) % CAPACITY;
        this.size--;
      }
      for (const channel of out) channel[i] = s;
    }
    return true;
  }
}

registerProcessor('nes-audio', NesAudio);
