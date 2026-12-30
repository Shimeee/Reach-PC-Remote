// The phone's screen in a window. Frames in both directions are a length (u32,
// big endian, counting the kind), a kind and a body:
//   from the phone  1 JSON: phone {name}, size {width, height}, control {on, typing, can (be allowed)},
//                     nofield (nothing to type into), bye; pong is only a sign of life.
//                     Reach itself adds gone when the connection is lost
//                   10 picture: 1 for a key frame, number (u32), H.264 (Annex B)
//   to the phone    1 JSON: stop and ping (from Reach itself), key (start over with a key frame), touch {a, x, y},
//                     scroll {x, y, dx, dy}, go {to}, text {s}, press {key}
//                   13 picture number: arrived and ready for the next one
const { invoke, Channel } = window.__TAURI__.core;
const $ = id => document.getElementById(id);
const canvas = $('screen'), pen = canvas.getContext('2d', { alpha: false, desynchronized: true });
let decoder = null, control = false, typing = false, shape = '';

function send(kind, body) {
  const f = new Uint8Array(5 + body.length);
  new DataView(f.buffer).setUint32(0, body.length + 1);
  f[4] = kind;
  f.set(body, 5);
  // One after another: two calls at once may overtake each other.
  send.last = (send.last ?? Promise.resolve()).then(() => invoke('phone_send', f)).catch(() => {});
}
const say = o => send(1, new TextEncoder().encode(JSON.stringify(o)));

function picture(frame) {
  if (canvas.width !== frame.displayWidth || canvas.height !== frame.displayHeight) {
    canvas.width = frame.displayWidth;
    canvas.height = frame.displayHeight;
  }
  pen.drawImage(frame, 0, 0);
  frame.close();
  $('note').textContent = '';
  stats.shown++;
}
const stats = { came: 0, shown: 0 };
window.stats = stats;

function start(sps) {
  stop();
  const codec = 'avc1.' + [...sps.subarray(1, 4)].map(b => b.toString(16).padStart(2, '0')).join('');
  decoder = new VideoDecoder({
    output: picture,
    error: e => { console.error(e); stop(); say({ t: 'key' }); },
  });
  decoder.configure({ codec, optimizeForLatency: true });
}
function stop() {
  if (decoder && decoder.state !== 'closed') decoder.close();
  decoder = null;
}

let config = '';
function video(f) {
  const number = f.slice(2, 6), key = f[1] === 1;
  let data = f.subarray(6);
  const at = key && findSps(data);
  if (at) {
    const sps = inOrder(data.subarray(...at));
    data = new Uint8Array([...data.subarray(0, at[0]), ...sps, ...data.subarray(at[1])]);
    if (!decoder || String(sps) !== config) { config = String(sps); start(sps); }
  }
  if (!decoder) { say({ t: 'key' }); send(13, number); return; }
  stats.came++;
  decoder.decode(new EncodedVideoChunk({ type: key ? 'key' : 'delta', timestamp: new DataView(number.buffer).getUint32(0) * 1000, data }));
  // A slow decoder slows the phone down instead of falling behind.
  if (decoder.decodeQueueSize <= 2) send(13, number);
  else decoder.addEventListener('dequeue', () => send(13, number), { once: true });
}

const heard = {
  phone(m) {
    stop();
    document.title = m.name;
    invoke('phone_title', { name: m.name });
    $('note').textContent = 'Waiting for the picture…';
    clearTimeout(ending);
  },
  size(m) {
    const now = `${m.width}x${m.height}`;
    if (now !== shape) { shape = now; invoke('phone_shape', { width: m.width, height: m.height }); }
  },
  control(m) {
    control = m.on;
    typing = m.typing;
    document.body.classList.toggle('view', !control);
    $('only').hidden = control;
    if (m.can === false) $('only').textContent = 'View only. This version of the phone app only shows the screen.';
  },
  nofield() { hint('Tap a text field on the phone first.'); },
  bye() { invoke('phone_close'); },
  gone() {
    stop();
    release();
    $('note').textContent = 'The connection to the phone was lost. Waiting for it…';
    ending = setTimeout(() => invoke('phone_close'), 30000);
  },
};
let ending = 0;

const page = new Channel();
page.onmessage = data => {
  const f = new Uint8Array(data);
  if (f[0] === 10) video(f);
  else if (f[0] === 1) {
    const m = JSON.parse(new TextDecoder().decode(f.subarray(1)));
    heard[m.t]?.(m);
  }
};
document.body.classList.add('view');
invoke('phone_open', { page });

// The mouse is a finger. Places are parts of the screen, from 0 to 1.
let down = false, move = null;
function place(e) {
  const r = canvas.getBoundingClientRect();
  const by = Math.min(r.width / canvas.width, r.height / canvas.height);
  const w = canvas.width * by, h = canvas.height * by;
  return { x: (e.clientX - r.left - (r.width - w) / 2) / w, y: (e.clientY - r.top - (r.height - h) / 2) / h };
}
const inside = p => p.x >= 0 && p.x <= 1 && p.y >= 0 && p.y <= 1;
const clamp = p => ({ x: Math.min(1, Math.max(0, p.x)), y: Math.min(1, Math.max(0, p.y)) });
function release() {
  if (down) say({ t: 'touch', a: 'cancel', x: 0, y: 0 });
  down = false;
  move = null;
}
canvas.addEventListener('pointerdown', e => {
  if (!control || e.button !== 0) return;
  const p = place(e);
  if (!inside(p)) return;
  down = true;
  canvas.setPointerCapture(e.pointerId);
  say({ t: 'touch', a: 'down', ...p });
});
canvas.addEventListener('pointermove', e => {
  if (!down) return;
  // At most one place per picture on the monitor.
  if (!move) requestAnimationFrame(() => { if (down && move) say({ t: 'touch', a: 'move', ...move }); move = null; });
  move = clamp(place(e));
});
canvas.addEventListener('pointerup', e => {
  if (!down || e.button !== 0) return;
  down = false;
  move = null;
  say({ t: 'touch', a: 'up', ...clamp(place(e)) });
});
canvas.addEventListener('pointercancel', release);
canvas.addEventListener('contextmenu', e => e.preventDefault());
canvas.addEventListener('mousedown', e => { if (e.button === 2 && control) say({ t: 'go', to: 'back' }); });

let wheel = null;
canvas.addEventListener('wheel', e => {
  e.preventDefault();
  if (!control || down) return;
  const p = place(e);
  if (!inside(p)) return;
  const by = e.deltaMode === 1 ? 33 : 1;
  if (!wheel) {
    wheel = { t: 'scroll', ...p, dx: 0, dy: 0 };
    // Turns of the wheel that belong together become one swipe.
    setTimeout(() => { say(wheel); wheel = null; }, 60);
  }
  wheel.dx += e.deltaX * by / 900;
  wheel.dy += e.deltaY * by / 900;
}, { passive: false });

document.querySelector('nav').addEventListener('click', e => {
  const to = e.target.closest('button')?.dataset.go;
  if (to) say({ t: 'go', to });
  // Enter and Space belong to the phone, not to the button pressed last.
  document.activeElement?.blur();
});

const keys = ['Enter', 'Backspace', 'Delete', 'ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown', 'Tab'];
document.addEventListener('keydown', e => {
  if (!control || e.isComposing) return;
  // AltGr counts as Ctrl and Alt together but writes a letter.
  const letter = [...e.key].length === 1;
  if ((e.ctrlKey || e.metaKey) && !(letter && e.getModifierState('AltGraph'))) {
    if (e.code === 'KeyA') { e.preventDefault(); say({ t: 'press', key: 'SelectAll' }); }
    else if (e.code !== 'KeyV') e.preventDefault();
    return;
  }
  if (e.altKey && !letter) return;
  if (e.key === 'Escape') say({ t: 'go', to: 'back' });
  else if (e.key === 'Home') say({ t: 'go', to: 'home' });
  else if (keys.includes(e.key)) say({ t: 'press', key: e.key });
  else if (letter) say({ t: 'text', s: e.key });
  else return;
  e.preventDefault();
  if (!typing && e.key !== 'Escape' && e.key !== 'Home') hint('Typing needs Android 13 or newer on the phone.');
});
document.addEventListener('paste', e => {
  const s = e.clipboardData.getData('text/plain').slice(0, 20000);
  if (control && s) say({ t: 'text', s });
});
function hint(text) {
  $('note').textContent = text;
  setTimeout(() => { if ($('note').textContent === text) $('note').textContent = ''; }, 3000);
}
