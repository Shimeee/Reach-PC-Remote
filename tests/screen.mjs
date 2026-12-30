// Receives the test picture the way the phone does and measures the stream.
// Run: node tests/screen.mjs [file.h264]   (after cargo build --release)
import { writeFileSync } from 'node:fs';
import { check, frame, js, main, open, pair, sleep } from './phone.mjs';

const nals = d => { const k = []; for (let i = 0; i + 3 < d.length; i++) if (!d[i] && !d[i + 1] && d[i + 2] === 1) k.push(d[i + 3] & 31); return k; };

async function screen(info, me, o) {
  const c = await open(info);
  c.send(js({ t: 'hello', id: me.id, key: me.key, role: 'screen', screen: o }));
  check('accepted', (await c.next()).t === 'welcome');
  const r = { c, frames: [], pointers: 0, shapes: 0, json: [], ack: true };
  (async () => {
    for (let m; (m = await c.next());) {
      if (m.kind === 10) {
        r.frames.push({ key: m.body[0] === 1, seq: m.body.readUInt32BE(1), data: m.body.subarray(5), at: performance.now() });
        if (r.ack) c.send(frame(13, m.body.subarray(1, 5)));
      } else if (m.kind === 11) r.pointers++;
      else if (m.kind === 12) r.shapes++;
      else r.json.push(m);
    }
    r.closed = true;
  })();
  return r;
}

const kind = process.env.REACH_DEV_SCREEN;

// Like the app, this phone only gets to ping after something arrived, and gives up
// after 15 seconds of silence.
if (kind === 'still') main(async () => {
  const { info, me } = await pair('Viewer');
  const c = await open(info);
  c.send(js({ t: 'hello', id: me.id, key: me.key, role: 'screen', screen: { height: 1080, fps: 60, kbps: 12000 } }));
  const t0 = performance.now();
  let last = t0, pingAt = t0, gap = 0, frames = 0, ended = false;
  while (performance.now() - t0 < 40000) {
    const m = await Promise.race([c.next(), sleep(15000).then(() => 'silence')]);
    if (!m || m === 'silence') { ended = m || 'closed'; break; }
    const now = performance.now();
    gap = Math.max(gap, now - last); last = now;
    if (m.kind === 10) { frames++; c.send(frame(13, m.body.subarray(1, 5))); }
    if (now >= pingAt) { pingAt = now + 4000; c.send(js({ t: 'ping' })); }
  }
  console.log(`      ${frames} frames, longest silence ${(gap / 1000).toFixed(1)} s`);
  check('a still screen stays connected for 40 s' + (ended ? ` (${ended})` : ''), !ended);
  c.end();
});
// The real screen: only sizes and rates are printed, nothing is kept.
else if (kind === 'real') main(async () => {
  const { info, me } = await pair('Viewer');
  const a = await screen(info, me, { height: 1080, fps: 60, kbps: 16000 });
  await sleep(8000);
  const n = a.frames.length, secs = 8;
  console.log('     ', JSON.stringify(a.json), `${(n / secs).toFixed(1)} frames/s, ${(a.frames.reduce((s, f) => s + f.data.length, 0) * 8 / secs / 1e6).toFixed(1)} Mbit/s, pointer ${a.pointers}, shapes ${a.shapes}`);
  check('the real screen arrives, key frame first', n > 0 && a.frames[0].key);
  // The phone stops confirming for a while, as on a bad network, and comes back.
  const waits = [];
  for (let i = 0; i < 5; i++) {
    a.ack = false; a.c.send(js({ t: 'key' })); await sleep(1000);
    const before = a.frames.length, at = performance.now();
    a.ack = true; const b = Buffer.alloc(4); b.writeUInt32BE(a.frames.at(-1).seq); a.c.send(frame(13, b)); a.c.send(js({ t: 'key' }));
    while (a.frames.length === before && performance.now() - at < 2000) await sleep(2);
    waits.push(Math.round(performance.now() - at));
  }
  console.log('      ms until the picture goes on:', waits.join(', '));
  check('the picture goes on at once', Math.max(...waits) < 150);
  check('no restarts', a.json.filter(j => j.t === 'screen').length === 1);
  a.c.end();
});
else main(async () => {
  const { info, me } = await pair('Viewer');
  const a = await screen(info, me, { height: 1080, fps: 60, kbps: 12000 });
  const t0 = performance.now();
  while (!a.frames.length && performance.now() - t0 < 8000) await sleep(5);
  console.log(`      first picture after ${(performance.now() - t0).toFixed(0)} ms`);
  await sleep(4000);
  const on = a.json.find(j => j.t === 'screen');
  check('announces the size', on?.state === 'on' && on.w === 1920 && on.h === 1080);
  check('starts with a complete key frame', a.frames[0].key && [7, 8, 5].every(k => nals(a.frames[0].data).includes(k)));
  check('no other key frame on its own', a.frames.filter(f => f.key).length === 1);
  check('no frame is missing', a.frames.every((f, i) => f.seq === i + 1));
  const n = a.frames.length, secs = (a.frames[n - 1].at - a.frames[0].at) / 1000;
  const mbps = a.frames.reduce((s, f) => s + f.data.length, 0) * 8 / secs / 1e6;
  console.log(`      ${(n / secs).toFixed(1)} frames/s, ${mbps.toFixed(1)} Mbit/s`);
  check('at least 50 frames a second', n / secs > 50);
  check('sends the pointer and its shape', a.pointers > 50 && a.shapes === 1);
  if (process.argv[2]) writeFileSync(process.argv[2], Buffer.concat(a.frames.map(f => f.data)));

  a.c.send(js({ t: 'key' })); await sleep(400);
  check('a key frame on request', a.frames.filter(f => f.key).length === 2);
  a.c.send(js({ t: 'ping' })); await sleep(100);
  check('answers a ping', a.json.some(j => j.t === 'pong'));

  a.ack = false; await sleep(300);
  const stuck = a.frames.length; await sleep(600);
  check('waits when the phone stops confirming', a.frames.length === stuck);
  a.ack = true; a.c.send(frame(13, (() => { const b = Buffer.alloc(4); b.writeUInt32BE(a.frames.at(-1).seq); return b; })()));
  await sleep(400);
  check('goes on afterwards', a.frames.length > stuck + 5);
  a.c.end();

  const b = await screen(info, me, { height: 720, fps: 30, kbps: 2500 });
  await sleep(2500);
  check('smaller on request', b.json.find(j => j.t === 'screen')?.h === 720);
  const fps = b.frames.length / ((b.frames.at(-1).at - b.frames[0].at) / 1000);
  check('keeps to 30 frames a second', fps > 25 && fps < 33);
  b.c.end();
});
