// Connects from "outside": through the tunnel, by public key, over the internet.
// Run: node tests/far.mjs [relay]   (after cargo build --release -p reach-host -p far-phone)
// With "relay" the two sides never go direct, like behind the strictest routers.
// REACH_DEV_SCREEN=busy shows a picture that is hard to compress.
// A second word is a relay to try in place of the PC's own.
import { spawn } from 'node:child_process';
import { once as event } from 'node:events';
import { join } from 'node:path';
import { check, dir, frame, js, local, main, once, open, pair, sleep } from './phone.mjs';
import { mkdirSync, writeFileSync } from 'node:fs';

const relayed = process.argv[2] === 'relay';
const exe = join(import.meta.dirname, '../target/release/far-phone.exe');
const tunnels = [];

async function tunnel(far) {
  const p = spawn(exe, [far.id, far.relay, ...(relayed ? ['relay'] : [])]);
  tunnels.push(p);
  p.stderr.on('data', d => process.stderr.write(d));
  const [line] = await event(p.stdout, 'data');
  const [id, port] = String(line).trim().split(' ');
  return { id, port: +port };
}
const limit = (p, ms) => Promise.race([p, sleep(ms).then(() => 'late')]);
const ready = async () => { for (let i = 0; i < 100; i++) { const s = await local({ cmd: 'status' }); if (s.far.ready) return s; await sleep(150); } throw Error('never ready'); };

main(async () => {
  try {
    const { info, me } = await pair('Mine');
    check('off by default, and nothing is said about it', me.pc.far === null && (await local({ cmd: 'status' })).far.on === false);
    await local({ cmd: 'far', on: true });
    const { far } = (await ready()).pc;
    check('turned on, the PC has an address', /^[0-9a-f]{64}$/.test(far.id) && far.relay.startsWith('https://'));

    // The relay a phone remembers may not be the PC's any more.
    if (process.argv[3]) far.relay = process.argv[3];
    const t = await tunnel(far), out = { ...info, p: t.port };
    const hello = { t: 'hello', id: me.id, key: me.key };
    const refused = await limit(once(out, hello).catch(() => null), 15000);
    check('a phone that was never connected at home is turned away, even with the right key', refused === null);

    const home = await once(info, { ...hello, far: t.id });
    check('connecting at home makes it known', home.pc.far.id === far.id && (await local({ cmd: 'status' })).phones[0].far);
    let t0 = performance.now();
    const c = await open(out);
    c.send(js(hello));
    check('and then it gets in from outside', (await c.next())?.t === 'welcome');
    console.log(`      connected in ${(performance.now() - t0).toFixed(0)} ms`);
    check('but not with a wrong key', (await once(out, { ...hello, key: 'x' }))?.t === 'denied');
    const other = await pair('Other');
    const show = await open(out); show.send(js({ ...hello, role: 'cast' }));
    await show.next();
    check('nor show its own screen from outside', await Promise.race([show.closed.then(() => true), sleep(2000)]));
    check('nor as another phone', (await once(out, { t: 'hello', id: other.me.id, key: other.me.key }))?.t === 'denied');
    const code = new URL((await local({ cmd: 'pair' })).pairing.code).searchParams.get('t');
    check('nobody pairs from outside', (await once(out, { t: 'pair', token: code, name: 'Far' }).catch(() => null)) === null);
    check('and trying does not use up the code', (await local({ cmd: 'status' })).pairing !== null);

    await sleep(relayed ? 0 : 1500);
    const trips = [];
    for (let i = 0; i < 15; i++) { t0 = performance.now(); c.send(js({ t: 'ping' })); await c.next(); trips.push(performance.now() - t0); }
    trips.sort((a, b) => a - b);
    const way = (await local({ cmd: 'status' })).phones.find(p => p.name === 'Mine').way;
    console.log(`      ${way}, a ping takes ${trips[7].toFixed(0)} ms`);
    check('the PC knows the way it came', way === (relayed ? 'relay' : 'direct'));

    // Sound, compressed.
    const s = await open(out);
    s.send(js({ ...hello, role: 'audio', codec: 'aac' }));
    await s.next();
    let bytes = 0, n = 0;
    t0 = performance.now();
    while (performance.now() - t0 < 3000) { const f = await s.next(); if (f?.kind === 21) { bytes += f.body.length; n++; } }
    const kbps = bytes * 8 / (performance.now() - t0);
    console.log(`      sound: ${kbps.toFixed(0)} kbit/s, ${(n / 3).toFixed(0)} packets a second`);
    check('compressed sound arrives in time', n > 125 && kbps < 130);

    // The picture beside the sound, and a file beside both: clicks must stay quick.
    const v = await open(out);
    v.send(js({ ...hello, role: 'screen', screen: { height: 1080, fps: 30, kbps: 6000 } }));
    await v.next();
    let frames = 0, size = null, video = 0, first = 0;
    const asked = performance.now();
    const watch = (async () => { for (let f; (f = await v.next());) { if (f.t === 'screen') size = f.h; if (f.kind === 10) { first ||= performance.now() - asked; frames++; video += f.body.length; v.send(frame(13, f.body.subarray(1, 5))); } } })();
    await limit(watch, 5000);
    mkdirSync(join(dir, 'files'), { recursive: true });
    writeFileSync(join(dir, 'files', 'big.bin'), Buffer.alloc(3e6, 7));
    const g = await open(out);
    g.send(js({ ...hello, role: 'files' })); await g.next();
    g.send(js({ t: 'list', path: '' }));
    const places = await g.next(); g.end();
    const d = await open(out);
    d.send(js({ ...hello, role: 'files' })); await d.next();
    d.send(js({ t: 'get', path: join(places.items[0].p, 'big.bin'), from: 0, m: 0 }));
    let got = 0;
    const load = (async () => { for (let f; (f = await d.next());) { if (f.kind === 30) got += f.body.length; if (f.t === 'end') return; } })();
    await sleep(1000);
    const busy = [];
    const a = frames, b = video; t0 = performance.now();
    while (performance.now() - t0 < 5000) { const at = performance.now(); c.send(js({ t: 'ping' })); await c.next(); busy.push(performance.now() - at); await sleep(150); }
    busy.sort((x, y) => x - y);
    const secs = (performance.now() - t0) / 1000;
    console.log(`      first picture after ${(first / 1000).toFixed(1)} s; ${size}p, ${((frames - a) / secs).toFixed(0)} fps, ${((video - b) * 8 / 1000 / secs).toFixed(0)} kbit/s; file: ${(got / 1000).toFixed(0)} kB; busy ping ${busy[busy.length >> 1].toFixed(0)} ms, worst ${busy.at(-1).toFixed(0)}`);
    check('the picture fits the way', size === (relayed ? 720 : 1080) && frames - a > (!relayed ? 60 : process.env.REACH_DEV_SCREEN ? 3 : 15));
    check('the file moves along', got > 20000);
    check('clicks stay quick beside all of it', busy[busy.length >> 1] < trips[7] + 200);
    if (!relayed) check('the whole file arrives', (await limit(load, 10000)) !== 'late' && got === 3e6);
    d.end(); s.end(); v.end();

    await local({ cmd: 'remove', id: me.id });
    check('removing the phone on the PC cuts it off', (await limit(c.closed, 5000)) !== 'late');
    check('and it stays out', (await limit(once(out, hello).catch(() => null), 15000)) === null);
    await local({ cmd: 'far', on: false });
    await sleep(1500);
    const end = await local({ cmd: 'status' });
    check('turned off, the address is gone', !end.far.on && !end.far.ready && end.pc.far === null);
  } finally {
    tunnels.forEach(p => p.kill());
  }
});
