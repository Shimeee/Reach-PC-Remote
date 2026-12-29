// Plays the phone against a development agent, which only logs input and power.
// Run: node tests/protocol.mjs   (after cargo build --release)
import { check, frame, js, local, main, once, open, out, sleep } from './phone.mjs';

main(async () => {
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
  c.send(frame(99, Buffer.from([1, 2, 3])));
  c.send(js({ t: 'volume' }));
  const v = await c.next();
  check('an unknown kind is skipped, and the volume can be read', v.t === 'volume' && v.v === 0.5 && v.mute === false);
  c.send(js({ t: 'volume', v: 0.25, mute: true }));
  check('the volume can be changed', JSON.stringify(await c.next()) === '{"mute":true,"t":"volume","v":0.25}');
  c.send(js({ t: 'timer', a: 'shutdown', secs: 3600, force: true }));
  const tm = await c.next();
  check('a timer is set', tm.a === 'shutdown' && tm.left > 3590);
  const again = await open(info);
  again.send(js({ t: 'hello', id: me.id, key: me.key }));
  check('a phone that connects later sees it', (await again.next()).pc.timer.a === 'shutdown');
  again.end();
  c.send(js({ t: 'timer' }));
  check('and it can be cancelled', !(await c.next()).a);
  c.send(js({ t: 'timer', a: 'sleep', secs: 1 })); await c.next(); await sleep(2300);
  check('a timer goes off once', out.split('timer Sleep').length === 2);
  c.send(js({ t: 'ping' }));
  check('and the phone hears that it is over', JSON.stringify((await c.next()).timer) === '{"t":"timer"}');
  const t0 = performance.now(); c.send(js({ t: 'ping' })); await c.next();
  console.log(`      ping ${(performance.now() - t0).toFixed(1)} ms`);
  await sleep(100);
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
});
