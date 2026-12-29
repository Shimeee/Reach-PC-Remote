// Listens to the made-up sound the way the phone does.
// Run: node tests/sound.mjs   (after cargo build --release)
import { check, js, main, open, pair, sleep } from './phone.mjs';

main(async () => {
  const { info, me } = await pair('Listener');
  const c = await open(info);
  c.send(js({ t: 'hello', id: me.id, key: me.key, role: 'audio' }));
  const hi = await c.next();
  check('accepted, and the PC says it has sound', hi.t === 'welcome' && hi.pc.audio === true);
  const got = [], t0 = performance.now();
  (async () => { for (let m; (m = await c.next());) if (m.kind === 20) got.push({ at: performance.now(), pcm: m.body }); })();
  const ping = setInterval(() => c.send(js({ t: 'ping' })), 4000);
  await sleep(5000);
  clearInterval(ping); c.end();
  const secs = (got.at(-1).at - got[0].at) / 1000;
  console.log(`      first after ${(got[0].at - t0).toFixed(0)} ms, ${(got.length / secs).toFixed(1)} pieces/s, longest gap ${Math.max(...got.slice(1).map((g, i) => g.at - got[i].at)).toFixed(0)} ms`);
  check('100 pieces of 10 ms a second', Math.abs(got.length / secs - 100) < 2 && got.every(g => g.pcm.length === 1920));
  const all = Buffer.concat(got.map(g => g.pcm));
  // Counts the waves by where the sound crosses zero upwards.
  const hz = side => { let n = 0; for (let i = 4 + side; i + 1 < all.length; i += 4) if (all.readInt16LE(i - 4) < 0 && all.readInt16LE(i) >= 0) n++; return n / (all.length / 4 / 48000); };
  const [l, r] = [hz(0), hz(2)];
  console.log(`      left ${l.toFixed(0)} Hz, right ${r.toFixed(0)} Hz`);
  check('left and right are right, with nothing missing', Math.abs(l - 440) < 2 && Math.abs(r - 880) < 2);
});
