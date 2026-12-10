import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { createServer, request } from 'node:http';
import { connect } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

import { HOOK_LIMITS, HookLimiter, LIMITS, Registry, addressOf, computerOf, digest, forward, hookHeaders, hookOf, respond, send } from '../relay.mjs';

const CONFIG = { host: 'octo-relay.marujo.dev', zone: 'octo.marujo.dev' };
const ID = '0123456789abcdef0123456789abcdef';
const OTHER = 'fedcba9876543210fedcba9876543210';
const TOKEN = 'a'.repeat(64);
const THIEF = 'b'.repeat(64);
const TUNNEL = 'https://quiet-river-sound-lamp.trycloudflare.com';
const MOVED = 'https://smoke-test-new-name.trycloudflare.com';
const HOME = `${ID}.octo.marujo.dev`;
const SERVER = fileURLToPath(new URL('../server.mjs', import.meta.url));

function put(registry, { id = ID, token = TOKEN, url = TUNNEL, from = '203.0.113.7', now = 1000, host = CONFIG.host } = {}) {
  return respond(registry, CONFIG, {
    method: 'PUT',
    host,
    target: `/v1/computers/${id}`,
    authorization: `Bearer ${token}`,
    from,
    now,
    body: JSON.stringify({ url }),
  });
}

function get(registry, host, target = '/') {
  return respond(registry, CONFIG, { method: 'GET', host, target, from: '198.51.100.1', now: 5000, body: '' });
}

test('a computer gets one address that never changes and follows its tunnel', () => {
  const registry = new Registry();
  const first = put(registry);
  assert.equal(first.status, 201);
  assert.deepEqual(JSON.parse(first.body), { address: `https://${HOME}` });
  assert.deepEqual(first.record, { id: ID, hash: digest(TOKEN), url: TUNNEL, at: 1000 });
  assert.equal(get(registry, HOME, '/ws').headers.Location, `${TUNNEL}/ws`);
  const moved = put(registry, { url: MOVED, now: 9000 });
  assert.equal(moved.status, 200);
  assert.deepEqual(JSON.parse(moved.body), { address: `https://${HOME}` });
  assert.equal(moved.record.url, MOVED);
  const answer = get(registry, HOME.toUpperCase() + ':443', '/ws');
  assert.equal(answer.status, 307);
  assert.equal(answer.headers.Location, `${MOVED}/ws`);
  assert.equal(answer.headers['Cache-Control'], 'no-store');
});

test('telling the same tunnel again writes nothing', () => {
  const registry = new Registry();
  put(registry);
  const again = put(registry, { now: 1001 });
  assert.equal(again.status, 200);
  assert.equal(again.record, undefined);
});

test('nobody else can take or move the address of a computer', () => {
  const registry = new Registry();
  put(registry);
  const stolen = put(registry, { token: THIEF, url: MOVED, now: 9000 });
  assert.equal(stolen.status, 403);
  assert.equal(stolen.record, undefined);
  assert.equal(get(registry, HOME).headers.Location, `${TUNNEL}/`);
});

test('only a trycloudflare tunnel, a full id and a full token are accepted', () => {
  const registry = new Registry();
  for (const url of [
    'https://evil.example.com',
    'http://quiet-river.trycloudflare.com',
    'https://quiet-river.trycloudflare.com/path',
    'https://quiet-river.trycloudflare.com.evil.example.com',
    'https://api.trycloudflare.com@evil.example.com',
    'https://a.b.trycloudflare.com',
    'https://quiet-river.trycloudflare.com\r\nSet-Cookie: a=b',
    '',
  ]) {
    assert.equal(put(registry, { url }).status, 400, url);
  }
  assert.equal(put(registry, { id: 'abc' }).status, 400);
  assert.equal(put(registry, { id: ID.toUpperCase() }).status, 400);
  assert.equal(put(registry, { token: 'short' }).status, 400);
  assert.equal(put(registry, { token: 'A'.repeat(64) }).status, 400);
  const junk = respond(registry, CONFIG, {
    method: 'PUT',
    host: CONFIG.host,
    target: `/v1/computers/${ID}`,
    authorization: `Bearer ${TOKEN}`,
    from: '203.0.113.7',
    now: 1,
    body: 'not json',
  });
  assert.equal(junk.status, 400);
  assert.equal(registry.size, 0);
});

test('an address only answers with a redirect and keeps the path the phone asked for', () => {
  const registry = new Registry();
  put(registry);
  assert.equal(get(registry, HOME, '/ws?x=1').headers.Location, `${TUNNEL}/ws?x=1`);
  assert.equal(get(registry, HOME, '/a b').headers.Location, `${TUNNEL}/`);
  assert.equal(get(registry, HOME, '//evil.example.com').headers.Location, `${TUNNEL}//evil.example.com`);
  assert.equal(get(registry, HOME, `/${'a'.repeat(LIMITS.targetLength)}`).headers.Location, `${TUNNEL}/`);
  assert.equal(get(registry, HOME, '/x\r\nSet-Cookie: a=b').headers.Location, `${TUNNEL}/`);
  assert.equal(get(registry, `${OTHER}.octo.marujo.dev`).status, 404);
  assert.equal(put(registry, { host: HOME }).status, 307, 'an address never registers anything');
});

test('the certificate question is answered yes only for a computer that exists', () => {
  const registry = new Registry();
  put(registry);
  assert.equal(get(registry, 'octo-relay:8080', `/ask?domain=${HOME}`).status, 200);
  assert.equal(get(registry, 'octo-relay:8080', `/ask?domain=${OTHER}.octo.marujo.dev`).status, 404);
  assert.equal(get(registry, 'octo-relay:8080', '/ask?domain=mail.marujo.dev').status, 404);
  assert.equal(get(registry, 'octo-relay:8080', `/ask?domain=${ID}.octo.example.com`).status, 404);
  assert.equal(get(registry, 'octo-relay:8080', '/ask').status, 404);
  assert.equal(get(registry, CONFIG.host, `/ask?domain=${HOME}`).status, 404, 'the question is not public');
  assert.equal(get(registry, 'octo-relay:8080', '/health').status, 200);
  assert.equal(get(registry, CONFIG.host, '/health').body, 'octo-relay');
  assert.equal(get(registry, CONFIG.host, '/').status, 404);
  assert.equal(get(registry, CONFIG.host, `/v1/computers/${ID}`).status, 405);
});

test('one network cannot flood the service with new computers, and the list stays bounded', () => {
  const limits = { ...LIMITS, newcomers: 2, computers: 3, addresses: 2 };
  const registry = new Registry(limits);
  const id = index => String(index).padStart(32, '0');
  assert.equal(put(registry, { id: id(1) }).status, 201);
  assert.equal(put(registry, { id: id(2) }).status, 201);
  assert.equal(put(registry, { id: id(3) }).status, 429);
  assert.equal(put(registry, { id: id(1), url: MOVED, now: 5000 }).status, 200, 'a known computer is never limited');
  assert.equal(put(registry, { id: id(3), from: '203.0.113.8' }).status, 201);
  assert.equal(put(registry, { id: id(4), from: '203.0.113.9' }).status, 503);
  const later = 1000 + limits.newcomerWindowMs;
  const next = new Registry(limits);
  put(next, { id: id(1), from: 'a' });
  put(next, { id: id(2), from: 'b' });
  assert.equal(put(next, { id: id(3), from: 'c' }).status, 429, 'the list of networks is bounded too');
  assert.equal(put(next, { id: id(3), from: 'c', now: later }).status, 201, 'and frees itself a day later');
});

test('a tunnel that moves twice in a moment is asked to wait', () => {
  const registry = new Registry();
  put(registry);
  assert.equal(put(registry, { url: MOVED, now: 1000 + LIMITS.moveGapMs - 1 }).status, 429);
  assert.equal(put(registry, { url: MOVED, now: 1000 + LIMITS.moveGapMs }).status, 200);
});

test('saved computers come back and junk in the file is skipped', () => {
  const registry = new Registry();
  assert.equal(registry.restore({ id: ID, hash: digest(TOKEN), url: TUNNEL, at: 7 }), true);
  assert.equal(registry.restore({ id: OTHER, hash: 'nope', url: TUNNEL, at: 7 }), false);
  assert.equal(registry.restore({ id: OTHER, hash: digest(TOKEN), url: 'https://evil.example.com', at: 7 }), false);
  assert.equal(registry.restore(null), false);
  assert.deepEqual(registry.records(), [{ id: ID, hash: digest(TOKEN), url: TUNNEL, at: 7 }]);
  assert.equal(put(registry, { url: MOVED, now: 9000 }).status, 200);
});

test('the address and the host of a computer mirror each other', () => {
  assert.equal(addressOf(ID, CONFIG.zone), `https://${HOME}`);
  assert.equal(computerOf(HOME, CONFIG.zone), ID);
  assert.equal(computerOf(`${ID}.octo.evil.dev`, CONFIG.zone), null);
  assert.equal(computerOf('octo.marujo.dev', CONFIG.zone), null);
  assert.equal(computerOf('relay.octo.marujo.dev', CONFIG.zone), null);
  assert.equal(computerOf(`x.${ID}.octo.marujo.dev`, CONFIG.zone), null);
});

function start(data) {
  return new Promise((resolve, reject) => {
    const child = spawn(process.execPath, [SERVER], {
      env: { ...process.env, PORT: '0', RELAY_DATA: data },
      stdio: ['ignore', 'pipe', 'inherit'],
    });
    let seen = '';
    child.stdout.on('data', chunk => {
      seen += chunk;
      const line = seen.split('\n').find(text => text.includes('"listening"'));
      if (line) resolve({ child, port: JSON.parse(line).port });
    });
    child.on('exit', code => reject(new Error(`the relay stopped with ${code}`)));
  });
}

function stop(child) {
  return new Promise(resolve => {
    child.removeAllListeners('exit');
    child.on('exit', resolve);
    child.kill();
  });
}

function call(port, { method = 'GET', host, path = '/', token, body }) {
  return new Promise((resolve, reject) => {
    const headers = { Host: host };
    if (token) headers.Authorization = `Bearer ${token}`;
    const sent = request({ port, host: '127.0.0.1', method, path, headers }, response => {
      let text = '';
      response.on('data', chunk => (text += chunk));
      response.on('end', () => resolve({ status: response.statusCode, headers: response.headers, body: text }));
    });
    sent.on('error', reject);
    sent.end(body);
  });
}

function upgrade(port, host) {
  return new Promise((resolve, reject) => {
    const socket = connect(port, '127.0.0.1', () => {
      socket.write(
        `GET /ws HTTP/1.1\r\nHost: ${host}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n`,
      );
    });
    let text = '';
    socket.on('data', chunk => (text += chunk));
    socket.on('end', () => resolve(text));
    socket.on('error', reject);
  });
}

test('the running service registers, redirects a phone socket and remembers after a restart', async () => {
  const folder = mkdtempSync(join(tmpdir(), 'octo-relay-'));
  const data = join(folder, 'computers.jsonl');
  let relay = await start(data);
  try {
    const body = JSON.stringify({ url: TUNNEL });
    const created = await call(relay.port, { method: 'PUT', host: CONFIG.host, path: `/v1/computers/${ID}`, token: TOKEN, body });
    assert.equal(created.status, 201);
    assert.deepEqual(JSON.parse(created.body), { address: `https://${HOME}` });
    const socket = await upgrade(relay.port, HOME);
    assert.match(socket, /^HTTP\/1\.1 307 Temporary Redirect\r\n/);
    assert.match(socket, new RegExp(`\r\nLocation: ${TUNNEL}/ws\r\n`));
    assert.match(socket, /\r\nConnection: close\r\n/);
    const page = await call(relay.port, { host: HOME, path: '/' });
    assert.equal(page.status, 307);
    assert.equal(page.headers.location, `${TUNNEL}/`);
    const large = await call(relay.port, {
      method: 'PUT',
      host: CONFIG.host,
      path: `/v1/computers/${OTHER}`,
      token: TOKEN,
      body: JSON.stringify({ url: TUNNEL, pad: 'x'.repeat(4096) }),
    });
    assert.equal(large.status, 413);
    await stop(relay.child);
    assert.equal(readFileSync(data, 'utf8').trim().split('\n').length, 1);
    relay = await start(data);
    const after = await call(relay.port, { host: HOME, path: '/ws' });
    assert.equal(after.headers.location, `${TUNNEL}/ws`);
    const stolen = await call(relay.port, {
      method: 'PUT',
      host: CONFIG.host,
      path: `/v1/computers/${ID}`,
      token: THIEF,
      body: JSON.stringify({ url: MOVED }),
    });
    assert.equal(stolen.status, 403);
  } finally {
    await stop(relay.child);
    rmSync(folder, { recursive: true, force: true });
  }
});

const HOOK_ID = 'abcdef0123456789abcdef0123456789';
const SPEAKS = { method: 'POST', host: HOME, target: `/hook/${HOOK_ID}` };

function known() {
  const registry = new Registry();
  put(registry);
  return registry;
}

function fake(answer) {
  const seen = [];
  const transport = async (url, options) => {
    seen.push({ url, ...options });
    if (answer instanceof Error) throw answer;
    return answer;
  };
  return { seen, transport };
}

function hook(overrides = {}) {
  return { headers: { 'content-type': 'application/json' }, raw: Buffer.from('{"a":1}'), now: 10000, ...overrides };
}

test('only a POST to /hook/<32 hex> on the address of a computer is a webhook', () => {
  assert.deepEqual(hookOf(SPEAKS, CONFIG), { computer: ID, hook: HOOK_ID });
  assert.deepEqual(hookOf({ ...SPEAKS, target: `/hook/${HOOK_ID}?x=1` }, CONFIG), { computer: ID, hook: HOOK_ID });
  for (const change of [
    { method: 'GET' },
    { method: 'PUT' },
    { host: CONFIG.host },
    { host: 'octo.marujo.dev' },
    { target: '/hook/' },
    { target: '/hook/abc' },
    { target: `/hook/${HOOK_ID.toUpperCase()}` },
    { target: `/hook/${HOOK_ID}/more` },
    { target: `/other/${HOOK_ID}` },
    { target: `/hook/..%2F${HOOK_ID}` },
  ]) {
    assert.equal(hookOf({ ...SPEAKS, ...change }, CONFIG), null, JSON.stringify(change));
  }
});

test('a webhook is forwarded to the tunnel of the computer and its answer comes back', async () => {
  const upstream = fake({ status: 202, headers: { 'content-type': 'application/json' }, body: Buffer.from('{"run":5}') });
  const answer = await forward(known(), new HookLimiter(), hook(), hookOf(SPEAKS, CONFIG), upstream.transport);
  assert.equal(answer.status, 202);
  assert.equal(answer.body.toString(), '{"run":5}');
  assert.equal(answer.headers['content-type'], 'application/json');
  assert.equal(answer.headers['Cache-Control'], 'no-store');
  assert.equal(upstream.seen.length, 1);
  assert.equal(upstream.seen[0].url, `${TUNNEL}/hook/${HOOK_ID}`);
  assert.equal(upstream.seen[0].method, 'POST');
  assert.equal(upstream.seen[0].body.toString(), '{"a":1}');
  assert.equal(upstream.seen[0].timeoutMs, 15000);
});

test('the destination only comes from the registered tunnel and never from the request', async () => {
  const registry = known();
  const upstream = fake({ status: 202, headers: {}, body: Buffer.alloc(0) });
  const evil = {
    headers: { host: 'evil.example.com', 'x-forwarded-host': 'evil.example.com', location: 'https://evil.example.com', 'x-original-url': 'https://evil.example.com/x' },
    raw: Buffer.alloc(0),
    now: 1,
  };
  await forward(registry, new HookLimiter(), evil, hookOf(SPEAKS, CONFIG), upstream.transport);
  assert.equal(upstream.seen[0].url, `${TUNNEL}/hook/${HOOK_ID}`);
  assert.deepEqual(Object.keys(upstream.seen[0].headers), ['x-octo-relay']);
  const unknown = await forward(registry, new HookLimiter(), hook(), { computer: OTHER, hook: HOOK_ID }, upstream.transport);
  assert.equal(unknown.status, 404);
  assert.equal(upstream.seen.length, 1, 'a computer that is not registered is never called');
});

test('only a short list of headers goes through, hop-by-hop ones never do, and the relay marks the call', () => {
  const sent = hookHeaders({
    'content-type': 'application/json',
    'user-agent': 'GitHub-Hookshot',
    'x-github-event': 'push',
    'x-github-delivery': 'd1',
    'x-hub-signature-256': 'sha256=ab',
    'stripe-signature': 't=1,v1=ab',
    'x-request-id': 'r1',
    authorization: 'Bearer abc',
    connection: 'keep-alive, x-secret',
    'keep-alive': 'timeout=5',
    'transfer-encoding': 'chunked',
    upgrade: 'websocket',
    te: 'trailers',
    trailer: 'x',
    'proxy-authorization': 'Basic x',
    'proxy-connection': 'keep-alive',
    host: 'evil.example.com',
    cookie: 'a=b',
    'x-forwarded-for': '203.0.113.9',
    'content-length': '999',
    'x-secret': 'leak',
  });
  assert.deepEqual(Object.keys(sent).sort(), [
    'authorization',
    'content-type',
    'stripe-signature',
    'user-agent',
    'x-github-delivery',
    'x-github-event',
    'x-hub-signature-256',
    'x-octo-relay',
    'x-request-id',
  ]);
  assert.equal(sent['x-octo-relay'], '1');
  assert.equal(hookHeaders({ 'x-octo-relay': '0', 'content-type': 'a\r\nx-evil: 1' })['x-octo-relay'], '1');
  assert.equal(hookHeaders({ 'content-type': 'a\r\nx-evil: 1' })['content-type'], undefined);
});

test('a computer is limited per minute, told how long to wait, and the others are not affected', async () => {
  const registry = known();
  put(registry, { id: OTHER, token: THIEF });
  const upstream = fake({ status: 202, headers: {}, body: Buffer.alloc(0) });
  const limiter = new HookLimiter();
  for (let call = 0; call < HOOK_LIMITS.perMinute; call += 1) {
    const answer = await forward(registry, limiter, hook({ now: 1000 + call }), hookOf(SPEAKS, CONFIG), upstream.transport);
    assert.equal(answer.status, 202);
  }
  const slowed = await forward(registry, limiter, hook({ now: 21000 }), hookOf(SPEAKS, CONFIG), upstream.transport);
  assert.equal(slowed.status, 429);
  assert.equal(slowed.headers['Retry-After'], '40');
  assert.equal(upstream.seen.length, HOOK_LIMITS.perMinute, 'a limited call is not forwarded');
  const other = await forward(registry, limiter, hook(), { computer: OTHER, hook: HOOK_ID }, upstream.transport);
  assert.equal(other.status, 202);
  const later = await forward(registry, limiter, hook({ now: 1000 + HOOK_LIMITS.windowMs + 29 }), hookOf(SPEAKS, CONFIG), upstream.transport);
  assert.equal(later.status, 202, 'the minute passes');
});

test('the limiter does not grow without bound', () => {
  const limiter = new HookLimiter({ ...HOOK_LIMITS, tracked: 3 });
  for (let at = 0; at < 20; at += 1) limiter.allow(`computer-${at}`, at * HOOK_LIMITS.windowMs);
  assert.ok(limiter.hits.size <= 4, `${limiter.hits.size}`);
});

test('a computer that is offline or slow is answered quickly and without its details', async () => {
  const registry = known();
  const hookOfIt = hookOf(SPEAKS, CONFIG);
  const refused = Object.assign(new Error('connect ECONNREFUSED 10.0.0.1:443'), { name: 'TypeError' });
  const offline = await forward(registry, new HookLimiter(), hook(), hookOfIt, fake(refused).transport);
  assert.equal(offline.status, 503);
  assert.doesNotMatch(offline.body, /10\.0\.0\.1|ECONNREFUSED/);
  const edge = await forward(registry, new HookLimiter(), hook(), hookOfIt, fake({ status: 530, headers: {}, body: Buffer.from('error code: 1033') }).transport);
  assert.equal(edge.status, 503, 'the edge answers 530 when the tunnel has no computer behind it');
  assert.doesNotMatch(edge.body, /1033/);
  const slow = await forward(registry, new HookLimiter(), hook(), hookOfIt, fake(Object.assign(new Error('timed out'), { name: 'TimeoutError' })).transport);
  assert.equal(slow.status, 504);
  const odd = await forward(registry, new HookLimiter(), hook(), hookOfIt, fake({ status: 302, headers: {}, body: Buffer.alloc(0) }).transport);
  assert.equal(odd.status, 502, 'a redirect from the tunnel is not followed or passed on');
});

test('what the computer refuses is passed on as it is', async () => {
  for (const status of [400, 401, 404, 409, 411, 413, 429]) {
    const answer = await forward(known(), new HookLimiter(), hook(), hookOf(SPEAKS, CONFIG), fake({ status, headers: { 'retry-after': '5' }, body: Buffer.from('no') }).transport);
    assert.equal(answer.status, status);
    assert.equal(answer.body.toString(), 'no');
  }
});

test('the real sender never follows a redirect, keeps the answer small and gives up on a slow computer', async () => {
  const seen = [];
  const upstream = createServer((incoming, outgoing) => {
    const chunks = [];
    incoming.on('data', chunk => chunks.push(chunk));
    incoming.on('end', () => {
      seen.push({ url: incoming.url, headers: incoming.headers, body: Buffer.concat(chunks).toString() });
      if (incoming.url === '/redirect') return outgoing.writeHead(307, { Location: 'http://127.0.0.1:1/' }).end();
      if (incoming.url === '/big') return outgoing.writeHead(202).end('x'.repeat(100000));
      if (incoming.url === '/slow') return;
      outgoing.writeHead(202, { 'Content-Type': 'application/json', 'Set-Cookie': 'a=b' }).end('{"run":1}');
    });
  });
  await new Promise(resolve => upstream.listen(0, '127.0.0.1', resolve));
  const base = `http://127.0.0.1:${upstream.address().port}`;
  try {
    const ok = await send(`${base}/ok`, { method: 'POST', headers: { 'x-octo-relay': '1' }, body: Buffer.from('{"a":1}') });
    assert.equal(ok.status, 202);
    assert.equal(ok.body.toString(), '{"run":1}');
    assert.deepEqual(ok.headers, { 'content-type': 'application/json' });
    assert.equal(seen[0].headers['x-octo-relay'], '1');
    assert.equal(seen[0].body, '{"a":1}');
    assert.equal((await send(`${base}/redirect`, { method: 'POST', headers: {}, body: Buffer.alloc(0) })).status, 307);
    assert.equal(seen.filter(call => call.url === '/redirect').length, 1);
    const big = await send(`${base}/big`, { method: 'POST', headers: {}, body: Buffer.alloc(0), limit: 4096 });
    assert.ok(big.body.length <= 4096 + 65536);
    await assert.rejects(send(`${base}/slow`, { method: 'POST', headers: {}, body: Buffer.alloc(0), timeoutMs: 150 }), { name: 'TimeoutError' });
  } finally {
    upstream.closeAllConnections();
    await new Promise(resolve => upstream.close(resolve));
  }
});

test('the running service refuses a large webhook, ignores other methods and never answers for an unknown computer with a redirect', async () => {
  const folder = mkdtempSync(join(tmpdir(), 'octo-relay-'));
  const relay = await start(join(folder, 'computers.jsonl'));
  try {
    const registered = await call(relay.port, { method: 'PUT', host: CONFIG.host, path: `/v1/computers/${ID}`, token: TOKEN, body: JSON.stringify({ url: TUNNEL }) });
    assert.equal(registered.status, 201);
    const large = await call(relay.port, { method: 'POST', host: HOME, path: `/hook/${HOOK_ID}`, body: 'x'.repeat(HOOK_LIMITS.bodyBytes + 1) });
    assert.equal(large.status, 413);
    const unknown = await call(relay.port, { method: 'POST', host: `${OTHER}.octo.marujo.dev`, path: `/hook/${HOOK_ID}`, body: '{}' });
    assert.equal(unknown.status, 404);
    const phone = await call(relay.port, { host: HOME, path: `/hook/${HOOK_ID}` });
    assert.equal(phone.status, 307, 'only a POST is forwarded, everything else keeps redirecting');
    assert.equal(phone.headers.location, `${TUNNEL}/hook/${HOOK_ID}`);
  } finally {
    await stop(relay.child);
    rmSync(folder, { recursive: true, force: true });
  }
});
