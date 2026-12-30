// A phone shows its screen in the real Reach window (its picture is the test
// picture of the development agent). Run: node tests/cast.mjs   (after cargo build --release)
import { check, frame, js, local, main, open, pair, sleep } from './phone.mjs';
import { reach } from './window.mjs';

const until = async (what, ms = 5000) => { for (const end = Date.now() + ms; Date.now() < end; await sleep(50)) { const r = await what(); if (r) return r; } return false; };

main(async () => {
  const { info, me } = await pair('My phone');
  const hello = { t: 'hello', id: me.id, key: me.key };
  const cast = async (seen = []) => {
    const c = await open(info);
    c.send(js({ ...hello, role: 'cast' }));
    const w = await c.next();
    c.welcome = w?.t === 'welcome' && w.pc.cast;
    c.seen = seen;
    (async () => {
      for (let f; (f = await c.next());) {
        if (f.t === 'ping') c.send(js({ t: 'pong' }));
        c.seen.push(f);
      }
      c.over = true;
    })();
    return c;
  };
  const heard = (c, t, more = {}) => until(() => c.seen.find(f => f.t === t && Object.entries(more).every(([k, v]) => f[k] === v)));

  const early = await cast();
  check('without a window the phone is told', early.welcome && await heard(early, 'error', { why: 'window' }) && await until(() => early.over));

  const w = reach();
  try {
    await sleep(1500);
    const c = await cast();
    c.send(js({ t: 'size', width: 1920, height: 1080 }));
    c.send(js({ t: 'control', on: false, typing: false }));
    const p = await w.page();
    check('the window opens by itself', p);
    await until(() => p.run('document.readyState === "complete" && typeof stats === "object"'));
    check('it asks for signs of life', await heard(c, 'ping'));

    // Pictures come from the agent's own test screen and go back to it.
    const v = await open(info);
    v.send(js({ ...hello, role: 'screen', screen: { height: 1080, fps: 60, kbps: 12000 } }));
    await v.next();
    let sent = 0, done = 0;
    const at = new Map(), took = [];
    (async () => { for (let f; (f = await v.next());) if (f.kind === 10) { at.set(f.body.readUInt32BE(1), performance.now()); c.send(frame(10, f.body)); sent++; } })();
    c.seen.push = f => { if (f.kind !== 13) return Array.prototype.push.call(c.seen, f); took.push(performance.now() - at.get(f.body.readUInt32BE(0))); v.send(frame(13, f.body)); done++; };
    await sleep(4000);
    v.end();
    await sleep(500);
    const s = await p.run('stats');
    took.sort((a, b) => a - b);
    console.log(`      ${sent} pictures in 4 s, answered in ${took[took.length >> 1].toFixed(1)} ms (one in twenty over ${took[took.length * 0.95 | 0].toFixed(0)})`);
    check('every picture is shown, none is held back', sent > 150 && s.shown === sent && done === sent);
    check('the window has the shape of the phone', Math.abs(await p.run('innerWidth / (innerHeight - 48)') - 16 / 9) < 0.02);
    check('and its name', await p.run('document.title') === 'My phone');

    // The mouse and keyboard, first without permission.
    const mouse = async (type, x, y, o = {}) => {
      const [W, H] = await p.run('[innerWidth, innerHeight - 48]');
      return p.call('Input.dispatchMouseEvent', { type, x: x * W, y: y * H, button: 'left', clickCount: 1, ...o });
    };
    const key = async (k, o = {}) => { await p.call('Input.dispatchKeyEvent', { type: 'keyDown', key: k, code: k, ...o }); await p.call('Input.dispatchKeyEvent', { type: 'keyUp', key: k, code: k, ...o }); };
    await mouse('mousePressed', 0.5, 0.5); await mouse('mouseReleased', 0.5, 0.5); await key('a');
    await sleep(300);
    check('nothing is sent while the phone allows only watching', !c.seen.some(f => ['touch', 'text'].includes(f.t)) && await p.run('!$("only").hidden'));
    c.send(js({ t: 'control', on: true, typing: true }));
    await until(() => p.run('control'));
    await mouse('mousePressed', 0.25, 0.75); await mouse('mouseMoved', 0.5, 0.5, { buttons: 1 }); await sleep(100); await mouse('mouseReleased', 0.5, 0.5);
    const up = await heard(c, 'touch', { a: 'up' }), touch = c.seen.filter(f => f.t === 'touch'), near = (a, b) => Math.abs(a - b) < 0.01;
    check('a drag arrives in order and in place', up && touch.map(f => f.a).join() === 'down,move,up' && near(touch[0].x, 0.25) && near(touch[0].y, 0.75) && near(up.x, 0.5) && near(up.y, 0.5));
    await mouse('mousePressed', 0.5, 0.5, { button: 'right' });
    check('right click goes back', await heard(c, 'go', { to: 'back' }));
    await p.call('Input.dispatchMouseEvent', { type: 'mouseWheel', x: 200, y: 200, deltaX: 0, deltaY: 90 });
    check('the wheel scrolls', near((await heard(c, 'scroll')).dy, 0.1));
    for (const k of 'مرحبا') await key(k);
    await key('Enter'); await key('Escape'); await key('a', { modifiers: 2, code: 'KeyA' });
    check('typing, also in Arabic', await heard(c, 'press', { key: 'SelectAll' }) && c.seen.filter(f => f.t === 'text').map(f => f.s).join('') === 'مرحبا' && c.seen.some(f => f.key === 'Enter'));
    check('nothing went wrong in the page', p.errors.length === 0 || console.log(p.errors));

    // The same phone comes back while its old connection still looks alive.
    const again = await cast();
    check('a phone that comes back takes the place of its old connection', await heard(again, 'ping') && await until(() => c.over) && !again.over);
    again.send(js({ t: 'bye' }));
    check('the window closes when the phone stops', await Promise.race([p.closed.then(() => true), sleep(4000)]));

    // The old window needs a moment to go.
    await sleep(700);
    const third = await cast(), q = await w.page();
    await until(() => q.run('typeof stats === "object" && document.title === "My phone"'));
    await q.run('invoke("phone_close")').catch(() => {});
    check('closing the window stops the phone', await heard(third, 'stop'));
    third.end();
    await sleep(800);

    const fourth = await cast();
    await heard(fourth, 'ping');
    await local({ cmd: 'remove', id: me.id });
    check('removing the phone ends it at once', await until(() => fourth.over, 1500));
  } finally { await w.stop(); }
});
