/** Listens to a microphone for a level meter; nothing is kept. Returns the way to stop. */
export function hears(id, onLevel) {
  let over = false, stream;
  (async () => {
    stream = await navigator.mediaDevices.getUserMedia({ audio: id && id !== 'default' ? { deviceId: { exact: id } } : true });
    if (over) return stream.getTracks().forEach(t => t.stop());
    const reader = new MediaStreamTrackProcessor({ track: stream.getAudioTracks()[0] }).readable.getReader();
    for (let peak = 0, shown = 0; !over;) {
      const { value, done } = await reader.read();
      if (done) break;
      const pcm = new Float32Array(value.numberOfFrames);
      value.copyTo(pcm, { planeIndex: 0, format: 'f32-planar' });
      value.close();
      peak = Math.max(peak * 0.9, ...pcm.map(Math.abs));
      if (performance.now() - shown > 60) { onLevel(peak); shown = performance.now(); }
    }
  })().catch(e => console.warn('no level: ' + e));
  return () => { over = true; stream?.getTracks().forEach(t => t.stop()); };
}
