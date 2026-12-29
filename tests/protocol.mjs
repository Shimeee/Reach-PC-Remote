// Plays the phone against a development agent, which only logs input and power.
// Run: node tests/protocol.mjs   (after cargo build --release)
import { spawn } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createHash } from 'node:crypto';
import { connect as pipe } from 'node:net';
import tls from 'node:tls';
import assert from 'node:assert/strict';

const exe = join(import.meta.dirname, '../target/release/reach-host.exe');
const dir = mkdtempSync(join(tmpdir(), 'reach-e2e-'));
const agent = spawn(exe, ['agent', '--dev', dir]);
let out = '';
agent.stdout.on('data', d => (out += d));
agent.stderr.on('data', d => process.stderr.write(d));
const sleep = ms => new Promise(r => setTimeout(r, ms));

const local = msg => new Promise((ok, no) => {
  const p = pipe('\\\\.\\pipe\\reach-host-dev', () => p.write(JSON.stringify(msg) + '\n'));
  let b = '';
  p.on('error', no);
  p.on('data', d => { b += d; if (b.includes('\n')) { p.destroy(); ok(JSON.parse(b)); } });
});

const frame = (kind, body) => {
  const b = Buffer.alloc(5 + body.length);
  b.writeUInt32BE(body.length + 1); b[4] = kind; body.copy(b, 5);
  return b;
};
const js = o => frame(1, Buffer.from(JSON.stringify(o)));

function open(info) {
  return new Promise((ok, no) => {
    const s = tls.connect({ host: '127.0.0.1', port: info.p, rejectUnauthorized: false }, () => {
      const print = createHash('sha256').update(s.getPeerCertificate().raw).digest('base64url');
      assert.equal(print, info.f, 'certificate matches the QR code');
      ok(c);
    });
    let buf = Buffer.alloc(0); const got = []; const wait = [];
    const c = {
      send: b => s.write(b), end: () => s.destroy(), closed: new Promise(r => s.on('close', r)),
      next: () => got.length ? Promise.resolve(got.shift()) : new Promise(r => wait.push(r)),
    };
    s.on('data', d => {
      buf = Buffer.concat([buf, d]);
      while (buf.length >= 4 && buf.length >= 4 + buf.readUInt32BE()) {
        const n = buf.readUInt32BE(), m = JSON.parse(buf.subarray(5, 4 + n));
        buf = buf.subarray(4 + n);
        wait.length ? wait.shift()(m) : got.push(m);
      }
    });
    s.on('close', () => wait.splice(0).forEach(r => r(null)));
    s.on('error', no);
  });
}
const once = async (info, msg) => { const c = await open(info); c.send(js(msg)); const r = await c.next(); c.end(); return r; };

const checks = [];
const check = (name, ok) => { checks.push([name, !!ok]); console.log(ok ? 'ok   ' : 'FAIL ', name); };
const guard = setTimeout(() => { console.log('FAIL  timed out\n' + out); agent.kill(); process.exit(1); }, 40000);

try {
  for (let i = 0; i < 50; i++) { try { await local({ cmd: 'status' }); break; } catch { await sleep(100); } }
  check('no code before pairing is opened', (await local({ cmd: 'status' })).pairing === null);
  const st = await local({ cmd: 'pair' });
  const q = new URL(st.pairing.code).searchParams;
  const info = { p: +q.get('p'), f: q.get('f') };
  check('the code lists an address', q.get('a').split(',')[0].split('.').length === 4);

  check('a wrong code is refused', (await once(info, { t: 'pair', token: 'x', name: 'Bad' })).t === 'denied');
  check('a wrong try burns the code', (await once(info, { t: 'pair', token: q.get('t'), name: 'Late' })).t === 'denied');

  const q2 = new URL((await local({ cmd: 'pair' })).pairing.code).searchParams;
  const me = await once(info, { t: 'pair', token: q2.get('t'), name: 'هاتفي' });
  check('the right code pairs', me.t === 'paired' && me.key.length > 40);
  check('the reply has a MAC to wake', /^([0-9A-F]{2}:){5}[0-9A-F]{2}$/.test(me.pc.macs[0]));
  check('a code works once', (await once(info, { t: 'pair', token: q2.get('t'), name: 'Again' })).t === 'denied');
  check('a wrong key is refused', (await once(info, { t: 'hello', id: me.id, key: 'nope' })).t === 'denied');

  const c = await open(info);
  c.send(js({ t: 'hello', id: me.id, key: me.key }));
  check('the saved key is accepted', (await c.next()).t === 'welcome');
  const mv = Buffer.alloc(4); mv.writeInt16BE(-7, 0); mv.writeInt16BE(300, 2);
  c.send(frame(2, mv)); c.send(frame(3, mv));
  c.send(js({ t: 'button', b: 'left', down: true }));
  c.send(js({ t: 'text', s: 'أهلا Reach' }));
  c.send(js({ t: 'key', k: 'c', mods: ['ctrl'] }));
  c.send(js({ t: 'key', k: 'bogus' }));
  check('an unknown key is reported', (await c.next()).t === 'error');
  c.send(js({ t: 'from-the-future' }));
  check('an unknown message does not end the session', (await c.next()).why === 'unsupported');
  c.send(js({ t: 'power', a: 'shutdown' }));
  check('power is acknowledged', (await c.next()).t === 'done');
  const t0 = performance.now(); c.send(js({ t: 'ping' })); await c.next();
  console.log(`      ping ${(performance.now() - t0).toFixed(1)} ms`);
  const phones = (await local({ cmd: 'status' })).phones;
  check('the PC shows one connected phone', phones.length === 1 && phones[0].connected && phones[0].name === 'هاتفي');

  // Removing another phone in the middle of a message must not disturb this one.
  const q3 = new URL((await local({ cmd: 'pair' })).pairing.code).searchParams;
  const other = await once(info, { t: 'pair', token: q3.get('t'), name: 'Other' });
  const half = js({ t: 'ping' });
  c.send(half.subarray(0, 9)); await sleep(100);
  await local({ cmd: 'remove', id: other.id }); await sleep(100);
  c.send(half.subarray(9));
  check('removing another phone leaves this one alone', (await c.next())?.t === 'pong');

  await local({ cmd: 'remove', id: me.id });
  await Promise.race([c.closed, sleep(3000).then(() => { throw Error('still connected'); })]);
  check('removing a phone cuts it off', true);
  check('a removed phone cannot return', (await once(info, { t: 'hello', id: me.id, key: me.key })).t === 'denied');
  await sleep(200);
  for (const want of ['Move(-7, 300)', 'Scroll(-7, 300)', 'Button(Left, true)', 'Text("أهلا Reach")', '[Ctrl]', 'power Shutdown', 'ReleaseAll'])
    check('logged ' + want, out.includes(want));
} catch (e) { check(e.message, false); }
clearTimeout(guard);
agent.kill();
await sleep(200);
rmSync(dir, { recursive: true, force: true });
const bad = checks.filter(c => !c[1]).length;
console.log(bad ? `${bad} FAILED` : `all ${checks.length} passed`);
process.exit(bad ? 1 : 0);
