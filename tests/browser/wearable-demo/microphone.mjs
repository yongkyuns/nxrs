const constraints = {audio: {channelCount: 1, echoCancellation: false,
  noiseSuppression: false, autoGainControl: false}, video: false};
const release = stream => stream?.getTracks().forEach(track => track.stop());

// Own browser microphone resources independently of the Rust recorder. A
// permission check takes place on source selection; each actual recording
// opens its own stream. Closing/replacing a session invalidates late callbacks.
export class Microphone {
  constructor(onStart, onBlock, onFault) {
    this.onStart = onStart;
    this.onBlock = onBlock;
    this.onFault = onFault;
    this.context = null;
    this.session = null;
    this.generation = 0;
  }

  async enable() {
    this.close();
    const context = new AudioContext({sampleRate: 16000});
    this.context = context;
    try {
      if (context.sampleRate !== 16000) throw new Error('16 kHz audio is unavailable');
      await context.resume();
      if (this.context !== context) return false;
      const permission = await navigator.mediaDevices.getUserMedia(constraints);
      release(permission);
      if (this.context !== context) return false;
      await context.audioWorklet.addModule(new URL('./microphone-worklet.mjs', import.meta.url));
      return this.context === context;
    } catch (error) {
      if (this.context !== context) return false;
      this.close();
      throw error;
    }
  }

  async start(session) {
    if (this.session === session) return;
    this.stop();
    this.session = session;
    const generation = this.generation;
    const current = () => this.generation === generation;
    const fail = message => {
      if (!current()) return;
      this.stop();
      this.onFault(session, message);
    };
    const context = this.context;
    if (!context) {
      fail('Microphone source is unavailable');
      return;
    }
    try {
      await context.resume();
      if (!current()) return;
      const stream = await navigator.mediaDevices.getUserMedia(constraints);
      if (!current()) {
        release(stream);
        return;
      }
      this.stream = stream;
      for (const track of stream.getAudioTracks()) {
        track.onended = () => fail('Microphone disconnected');
        track.onmute = () => fail('Microphone interrupted');
        if (track.muted) { fail('Microphone input is muted'); return; }
      }
      this.source = context.createMediaStreamSource(stream);
      const node = new AudioWorkletNode(context, 'microphone-blocks', {
        numberOfInputs: 1, numberOfOutputs: 1, channelCount: 1, outputChannelCount: [1],
      });
      this.node = node;
      node.onprocessorerror = () => fail('Microphone processing failed');
      node.port.onmessage = ({data}) => {
        if (!current()) return;
        if (data.fault) { fail(data.fault); return; }
        if (this.onBlock(session, data.offset, data.samples)) node.port.postMessage('accepted');
        else this.stop();
      };
      if (!this.onStart(session)) { this.stop(); return; }
      this.source.connect(node);
      node.connect(context.destination); // The worklet emits silence.
    } catch (error) {
      fail(error.message);
    }
  }

  stop() {
    this.generation++;
    this.session = null;
    if (this.node) {
      this.node.port.onmessage = null;
      this.node.port.close();
      this.node.disconnect();
      this.node = null;
    }
    this.source?.disconnect();
    this.source = null;
    release(this.stream);
    this.stream = null;
  }

  close() {
    this.stop();
    if (this.context) {
      this.context.close().catch(() => {});
      this.context = null;
    }
  }
}
