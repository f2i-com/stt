// Passes the microphone to the page in blocks of 1,024 samples. This is the same tap that
// stt.listen() uses. It is a file here so a page can record without allowing blob: scripts.
class SpeechDemoTap extends AudioWorkletProcessor {
  constructor() {
    super();
    this.buffer = new Float32Array(1024);
    this.fill = 0;
    this.port.onmessage = ({ data }) => {
      if (!data.drain) return;
      this.send();
      // The same port as the audio, so the reply can't overtake it.
      this.port.postMessage("drained");
    };
  }
  send() {
    if (!this.fill) return;
    const out = this.buffer.slice(0, this.fill);
    this.port.postMessage(out, [out.buffer]);
    this.fill = 0;
  }
  process([input]) {
    const channel = input?.[0];
    if (channel) {
      for (let i = 0; i < channel.length; i++) {
        this.buffer[this.fill++] = channel[i];
        if (this.fill === this.buffer.length) this.send();
      }
    }
    return true;
  }
}
registerProcessor("speech-demo-tap", SpeechDemoTap);
