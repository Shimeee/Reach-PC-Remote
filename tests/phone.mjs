// A stand-in for the phone and a development agent for it to talk to.
import { spawn } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createHash } from 'node:crypto';
import { connect as pipe } from 'node:net';
import tls from 'node:tls';
import assert from 'node:assert/strict';

const exe = join(import.meta.dirname, '../target/release/reach-host.exe');
export const dir = mkdtempSync(join(tmpdir(), 'reach-e2e-'));
export const agent = spawn(exe, ['agent', '--dev', dir]);
export let out = '';
agent.stdout.on('data', d => (out += d));
agent.stderr.on('data', d => process.stderr.write(d));
export const sleep = ms => new Promise(r => setTimeout(r, ms));

export const local = msg => new Promise((ok, no) => {
  const p = pipe('\\\\.\\pipe\\reach-host-dev', () => p.write(JSON.stringify(msg) + '\n'));
  let b = '';
  p.on('error', no);
  p.on('data', d => { b += d; if (b.includes('\n')) { p.destroy(); ok(JSON.parse(b)); } });
});

export const frame = (kind, body) => {
  const b = Buffer.alloc(5 + body.length);
  b.writeUInt32BE(body.length + 1); b[4] = kind; body.copy(b, 5);
  return b;
};
export const js = o => frame(1, Buffer.from(JSON.stringify(o)));

export function open(info) {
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
        const n = buf.readUInt32BE(), kind = buf[4], body = buf.subarray(5, 4 + n);
        const m = kind === 1 ? JSON.parse(body) : { kind, body: Buffer.from(body) };
        buf = buf.subarray(4 + n);
        wait.length ? wait.shift()(m) : got.push(m);
      }
    });
    s.on('close', () => wait.splice(0).forEach(r => r(null)));
    s.on('error', no);
  });
}
export const once = async (info, msg) => { const c = await open(info); c.send(js(msg)); const r = await c.next(); c.end(); return r; };

const checks = [];
export const check = (name, ok) => { checks.push([name, !!ok]); console.log(ok ? 'ok   ' : 'FAIL ', name); };
const guard = setTimeout(() => { console.log('FAIL  timed out\n' + out); agent.kill(); process.exit(1); }, 50000);

/** Runs a test and always stops the agent afterwards. */
export async function main(test) {
  try {
    for (let i = 0; i < 50; i++) { try { await local({ cmd: 'status' }); break; } catch { await sleep(100); } }
    await test();
  } catch (e) { check(e.stack, false); }
  clearTimeout(guard);
  agent.kill();
  await sleep(200);
  rmSync(dir, { recursive: true, force: true });
  const bad = checks.filter(c => !c[1]).length;
  console.log(bad ? `${bad} FAILED` : `all ${checks.length} passed`);
  process.exit(bad ? 1 : 0);
}

export async function pair(name) {
  const q = new URL((await local({ cmd: 'pair' })).pairing.code).searchParams;
  const info = { p: +q.get('p'), f: q.get('f') };
  return { info, me: await once(info, { t: 'pair', token: q.get('t'), name }) };
}
