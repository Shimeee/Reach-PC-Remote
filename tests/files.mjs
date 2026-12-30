// Moves files and clipboard text like the phone, in a test folder.
// Run: node tests/files.mjs   (after cargo build --release)
import { execFileSync } from 'node:child_process';
import { createHash, randomBytes } from 'node:crypto';
import { closeSync, existsSync, mkdirSync, openSync, readFileSync, readdirSync, statSync, truncateSync, writeFileSync, writeSync } from 'node:fs';
import { join } from 'node:path';
import { check, dir, frame, js, local, main, open, pair, sleep } from './phone.mjs';

const root = join(dir, 'files');
const sha = b => createHash('sha256').update(b).digest('hex');

main(async () => {
  const { info, me } = await pair('Mover');
  const line = async () => {
    const c = await open(info);
    c.send(js({ t: 'hello', id: me.id, key: me.key, role: 'files' }));
    const hi = await c.next();
    if (hi.t !== 'welcome' || !hi.pc.files) throw Error('not welcome');
    return c;
  };
  const ask = async o => { const c = await line(); c.send(js(o)); const r = await c.next(); c.end(); return r; };
  const id = () => randomBytes(8).toString('hex');
  const put = async (name, data, o = {}) => {
    const c = await line();
    c.send(js({ t: 'put', name, size: data.length, id: o.id ?? id() }));
    const r = await c.next();
    if (r.t !== 'ready') { c.end(); return r; }
    const stop = o.stopAt ?? data.length;
    for (let i = r.have; i < stop; i += 65536) c.send(frame(30, data.subarray(i, Math.min(stop, i + 65536))));
    if (o.stopAt) { await sleep(400); c.end(); return r; }
    c.send(js(o.last ?? { t: 'end', size: data.length }));
    const s = await c.next(); c.end();
    return { ...s, have: r.have };
  };
  const get = async (path, o = {}) => {
    const c = await line();
    c.send(js({ t: 'get', path, ...o }));
    const h = await c.next(), parts = [];
    if (h.t !== 'file') { c.end(); return h; }
    let n = 0;
    for (let m; (m = await c.next()) && m.kind === 30;) { parts.push(m.body); n += m.body.length; if (n >= o.stopAt) break; }
    c.end();
    return { ...h, data: Buffer.concat(parts) };
  };

  // ---- clipboard ----
  const c = await line();
  c.send(js({ t: 'clip' }));
  check('an empty clipboard says so', (await c.next()).why === 'empty');
  c.send(js({ t: 'copy', s: 'أهلاً\nسطر ثاني 😀' })); await c.next();
  c.send(js({ t: 'clip' }));
  check('text goes there and back', (await c.next()).s === 'أهلاً\nسطر ثاني 😀');
  c.send(js({ t: 'nonsense' }));
  check('an unknown request is refused, and the line stays', (await c.next()).why === 'unsupported');
  c.send(js({ t: 'ping' }));
  check('answers a ping', (await c.next()).t === 'pong');
  c.end();

  // ---- small files, names, folders ----
  mkdirSync(join(root, 'صور')); writeFileSync(join(root, 'b.txt'), 'b'); writeFileSync(join(root, 'A.txt'), 'aa');
  execFileSync('attrib', ['+h', join(root, 'b.txt')]);
  const top = (await ask({ t: 'list' })).items[0].p;
  const l = await ask({ t: 'list', path: top });
  check('lists folders first, without hidden files', JSON.stringify(l.items.map(i => i.n)) === '["صور","A.txt"]' && l.items[0].d && l.items[1].s === 2);
  check('stays in the test folder', (await ask({ t: 'list', path: 'C:\\Windows' })).why === 'refused');
  check('a missing file says so', (await get(join(top, 'none'))).why === 'gone');
  const small = Buffer.from('hello');
  const names = [];
  for (const n of ['رسالة.txt', 'رسالة.txt', '..\\..\\out.txt', 'nul.txt', 'a:b.txt']) names.push((await put(n, small)).name);
  check('safe names, and nothing is replaced', JSON.stringify(names) === '["رسالة.txt","رسالة (1).txt","out.txt","_nul.txt","a_b.txt"]' && !existsSync(join(dir, 'out.txt')));
  check('an empty file both ways', (await put('empty', Buffer.alloc(0))).t === 'saved' && (await get(join(top, 'empty'))).data.length === 0);

  // ---- big ones, cut off and continued ----
  const big = randomBytes(200e6), want = sha(big);
  let t0 = performance.now();
  await put('big.bin', big);
  const up = big.length / (performance.now() - t0) / 1000;
  check('200 MB to the PC is the same', sha(readFileSync(join(root, 'big.bin'))) === want);
  t0 = performance.now();
  const back = await get(join(top, 'big.bin'));
  console.log(`      ${up.toFixed(0)} MB/s to the PC, ${(big.length / (performance.now() - t0) / 1000).toFixed(0)} MB/s back`);
  check('200 MB back is the same', sha(back.data) === want);

  const part = big.subarray(0, 20e6), pid = id();
  await put('cut.bin', part, { id: pid, stopAt: 9e6 }); await sleep(300);
  check('a cut upload leaves no finished file', !existsSync(join(root, 'cut.bin')) && readdirSync(root).some(n => n.endsWith('.part')));
  const on = await put('cut.bin', part, { id: pid });
  check(`goes on where it stopped (${(on.have / 1e6).toFixed(1)} MB)`, on.have > 1e6 && on.t === 'saved' && sha(readFileSync(join(root, 'cut.bin'))) === sha(part));
  const half = await get(join(top, 'cut.bin'), { stopAt: 5e6 });
  const rest = await get(join(top, 'cut.bin'), { from: half.data.length, m: half.m });
  check('a cut download goes on too', sha(Buffer.concat([half.data, rest.data])) === sha(part));
  check('but not when the file changed', (await get(join(top, 'cut.bin'), { from: 5e6, m: half.m - 10 })).why === 'changed');
  check('a wrong size is refused', (await put('short.bin', small, { last: { t: 'end', size: 99 } })).why === 'changed');
  check('a cancelled upload is dropped', (await put('no.bin', small, { last: { t: 'drop' } })).t === 'dropped');

  // Wi-Fi hangs: the phone starts again while the PC still holds the old line, and
  // what waited in the network arrives late.
  const oid = id(), old = await line();
  old.send(js({ t: 'put', name: 'late.bin', size: part.length, id: oid })); await old.next();
  for (let i = 0; i < 4e6; i += 65536) old.send(frame(30, part.subarray(i, Math.min(4e6, i + 65536))));
  await sleep(300);
  const fresh = put('late.bin', part, { id: oid });
  await sleep(300);
  for (let i = 4e6; i < 5e6; i += 65536) old.send(frame(30, part.subarray(i, Math.min(5e6, i + 65536))));
  await sleep(300); old.end();
  const late = await fresh;
  check(`an old connection cannot spoil the file (${late.t} from ${(late.have / 1e6).toFixed(1)} MB)`, late.t === 'saved' && sha(readFileSync(join(root, 'late.bin'))) === sha(part));
  check('no parts are left behind', !readdirSync(root).some(n => n.endsWith('.part')) && !existsSync(join(root, 'short.bin')));

  // Takes 5 GB only on paper.
  const huge = join(root, 'huge.bin'), size = 5e9;
  writeFileSync(huge, ''); execFileSync('fsutil', ['sparse', 'setflag', huge]); truncateSync(huge, size);
  const fd = openSync(huge, 'r+'); writeSync(fd, 'the end', size - 7); closeSync(fd);
  const m = Math.floor(statSync(huge).mtimeMs / 1000);
  const tail = await get(join(top, 'huge.bin'), { from: size - 1000, m });
  check('more than 4 GB', tail.size === size && tail.data.length === 1000 && tail.data.subarray(-7).toString() === 'the end');

  // ---- several at once, and a removed phone ----
  const many = await Promise.all([1, 2, 3, 4].map(i => put(`p${i}.bin`, big.subarray(i * 1e6, i * 1e6 + 8e6))));
  check('four at once', many.every(r => r.t === 'saved') && [1, 2, 3, 4].every(i => sha(readFileSync(join(root, `p${i}.bin`))) === sha(big.subarray(i * 1e6, i * 1e6 + 8e6))));
  await sleep(500);
  const running = execFileSync('tasklist', ['/v', '/fo', 'csv', '/fi', 'imagename eq reach-host.exe']).toString().split('\n').length;
  const w = await line(); w.send(js({ t: 'ping' })); await w.next();
  const more = execFileSync('tasklist', ['/v', '/fo', 'csv', '/fi', 'imagename eq reach-host.exe']).toString().split('\n').length;
  check('helpers end with their connection', more === running + 1);
  await local({ cmd: 'remove', id: me.id });
  await Promise.race([w.closed, sleep(3000).then(() => { throw Error('still connected'); })]);
  check('removing the phone cuts it off', true);
});
