// The panel, the hidden recorder and the service worker talk over one channel; the recorder keeps the state.
export const channel = new BroadcastChannel('opr');
export const say = (to, message) => channel.postMessage({ to, ...message });
