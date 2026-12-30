// The real Reach window, watched and used through its debugging port. It runs
// beside the installed one and only talks to the development agent.
import { spawn } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { sleep } from './phone.mjs';

const port = 9333;
export function reach({ build = 'release', env = {} } = {}) {
  const data = mkdtempSync(join(tmpdir(), 'reach-window-'));
  const app = spawn(join(import.meta.dirname, `../target/${build}/Reach.exe`), [], {
    env: { ...process.env, ...env, REACH_DEV: '1', WEBVIEW2_USER_DATA_FOLDER: data, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port}` },
  });
  return {
    app,
    async page(ms = 10000, name = 'phone') {
      for (const end = Date.now() + ms; Date.now() < end; await sleep(100)) {
        const list = await fetch(`http://127.0.0.1:${port}/json`).then(r => r.json()).catch(() => []);
        const t = list.find(t => t.url.endsWith(name === 'index' ? '/' : `/${name}.html`));
        if (t) return connect(t.webSocketDebuggerUrl);
      }
      return null;
    },
    async stop() {
      app.kill();
      for (let i = 0; i < 20; i++) { await sleep(200); try { rmSync(data, { recursive: true, force: true }); return; } catch {} }
    },
  };
}

async function connect(url) {
  const ws = new WebSocket(url), wait = new Map(), errors = [];
  let n = 0;
  await new Promise((ok, no) => { ws.onopen = ok; ws.onerror = no; });
  const closed = new Promise(r => (ws.onclose = () => { r(); for (const w of wait.values()) w({ result: { exceptionDetails: { exception: { description: 'the window closed' } } } }); }));
  ws.onmessage = e => {
    const m = JSON.parse(e.data);
    if (m.id) { wait.get(m.id)?.(m); wait.delete(m.id); }
    else if (m.method === 'Runtime.exceptionThrown') errors.push(m.params.exceptionDetails.exception?.description);
    else if (m.method === 'Runtime.consoleAPICalled') errors.push(m.params.args.map(a => a.description ?? a.value).join(' '));
  };
  const call = (method, params = {}) => new Promise(r => { wait.set(++n, r); ws.send(JSON.stringify({ id: n, method, params })); });
  await call('Runtime.enable');
  return {
    call, closed, errors,
    run: async s => { const r = await call('Runtime.evaluate', { expression: s, awaitPromise: true, returnByValue: true }); if (r.result.exceptionDetails) throw Error(r.result.exceptionDetails.exception?.description); return r.result.result.value; },
    shot: async () => Buffer.from((await call('Page.captureScreenshot', { format: 'png' })).result.data, 'base64'),
  };
}
