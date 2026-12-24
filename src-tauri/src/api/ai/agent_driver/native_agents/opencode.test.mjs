import test from 'node:test';
import assert from 'node:assert/strict';
import { resolve } from 'node:path';
import { openOpenCode } from './opencode.mjs';
import { tick, openCodeFixture } from './test-helpers.mjs';
import workspacePermissions from './opencode-workspaces.mjs';

test('OpenCode appends assistant arguments to the local serve command on resume', async () => {
  const f = openCodeFixture();
  const runtime = await openOpenCode({ cwd: '/repo', session: 's1', additionalArgs: ['--log-level', 'WARN'] }, () => {}, f);
  try {
    assert.deepEqual(f.launches[0][1], ['serve', '--hostname=127.0.0.1', '--port=0', '--log-level', 'WARN']);
  } finally { await runtime.close(); }
});

test('OpenCode sends each todo.updated snapshot during its own active session', async () => {
  const f = openCodeFixture(), events = [];
  const runtime = await openOpenCode({ cwd: '/repo', session: 's1' }, e => events.push(e), f);
  try {
    await runtime.prompt('task', 'turn');
    f.event('todo.updated', { sessionID: 'another', todos: [] });
    const update = async todos => {
      f.event('todo.updated', { sessionID: 's1', todos });
      await tick();
      assert.deepEqual(events.at(-1), { type: 'plan', turn: 'turn', todos });
    };
    for (const status of ['pending', 'in_progress', 'completed', 'cancelled']) {
      await update([{ content: 'Count', status, priority: 'high' }]);
    }
    await update([]);
    assert.equal(events.filter(e => e.type === 'plan').length, 5);
    f.event('session.idle', { sessionID: 's1' });
    f.event('todo.updated', { sessionID: 's1', todos: [] });
    await tick();
    assert.equal(events.at(-1).type, 'done');
  } finally { await runtime.close(); }
});

test('OpenCode exposes only this turn configuration’s workspace paths and retains native tool policies', async () => {
  const dirs = ['/lib space', '/shared'];
  const f = openCodeFixture();
  const runtime = await openOpenCode({ cwd: '/app', session: 's1', additionalDirectories: dirs, butlerInstructions: 'role' }, () => {}, f);
  try {
    const { env, cwd } = f.launches[0][2];
    assert.equal(cwd, '/app');
    assert.deepEqual(JSON.parse(env.AIPP_OPENCODE_WORKSPACES), dirs);
    assert.ok(JSON.parse(env.OPENCODE_CONFIG_CONTENT).plugin.some(p => p.endsWith('/opencode-workspaces.mjs')));
    await runtime.prompt('task', 'turn');
    assert.ok(f.requests.find(r => r.path.endsWith('/prompt_async')).body.system.includes(JSON.stringify(dirs)));
  } finally { await runtime.close(); }

  const previous = process.env.AIPP_OPENCODE_WORKSPACES;
  process.env.AIPP_OPENCODE_WORKSPACES = JSON.stringify([...dirs, '/skip*']);
  try {
    const hook = await workspacePermissions();
    const explicit = { '/lib space/private/*': 'deny', '/shared/*': 'ask' };
    const config = { permission: { read: { '*.env': 'deny' }, external_directory: explicit } };
    hook.config(config);
    assert.deepEqual(Object.entries(config.permission.external_directory), [
      ['/lib space/*', 'allow'], ...Object.entries(explicit),
    ]);
    assert.deepEqual(config.permission.read, { '*.env': 'deny' });
    for (const permission of ['deny', { '*': 'ask' }, { external_directory: 'deny' }]) {
      const inherited = { permission };
      hook.config(inherited);
      assert.equal(inherited.permission, permission);
    }
  } finally {
    if (previous === undefined) delete process.env.AIPP_OPENCODE_WORKSPACES;
    else process.env.AIPP_OPENCODE_WORKSPACES = previous;
  }
});

test('OpenCode posts steering into the busy session and preserves its original turn', async () => {
  const f = openCodeFixture();
  const runtime = await openOpenCode({ cwd: '/repo', session: 's1' }, e => f.events.push(e), f);
  try {
    await runtime.prompt('task', 'turn');
    await assert.rejects(runtime.steer('old', 'stale'));
    await runtime.steer('turn', 'update');
    assert.deepEqual(f.requests.filter(r => r.path === '/session/s1/prompt_async').map(r => r.body.parts[0].text), ['task', 'update']);
    f.event('message.updated', { info: { id: 'answer', sessionID: 's1', role: 'assistant' } });
    f.event('message.part.updated', { part: { id: 'p', messageID: 'answer', sessionID: 's1', type: 'text', text: 'updated' } });
    f.event('session.idle', { sessionID: 's1' }); await tick();
    assert.equal(f.events.at(-1).turn, 'turn');
    assert.equal(f.events.at(-1).final_text, 'updated');
    assert.equal(f.requests.some(r => r.path.endsWith('/abort')), false);
  } finally { await runtime.close(); }
});

test('should verify the OpenCode default permission before prompting the restored session', async () => {
  const f = openCodeFixture({ respond: path => path === '/config' ? Response.json({ permission: { '*': 'ask' } }) : undefined });
  const runtime = await openOpenCode({ cwd: '/repo', session: 's1', opencode_permission: 'ask' }, () => {}, f);
  try {
    assert.equal(JSON.parse(f.launches[0][2].env.OPENCODE_PERMISSION)['*'], 'ask');
    await runtime.prompt('second', 'turn-2');
    assert.deepEqual(f.requests.map(r => r.path).filter(p => p === '/config' || p.startsWith('/session')),
      ['/config', '/session/s1', '/session/s1/prompt_async']);
  } finally { await runtime.close(); }
  const rejected = openCodeFixture({ respond: path => path === '/config' ? Response.json({ permission: 'allow' }) : undefined });
  await assert.rejects(openOpenCode({ cwd: '/repo', session: 's1', opencode_permission: 'deny' }, () => {}, rejected), /did not apply/);
  assert.equal(rejected.requests.some(r => r.path.includes('/session')), false);
});

test('should count each OpenCode step once when parts precede assistant identity or are replayed', async () => {
  const f = openCodeFixture(), events = [];
  const runtime = await openOpenCode({ cwd: '/repo', session: 's1' }, event => events.push(event), f);
  try {
    await runtime.prompt('task', 'turn');
    const part = { messageID: 'answer', sessionID: 's1', id: 'step-1', type: 'step-finish',
      tokens: { input: 19, output: 6, reasoning: 3, cache: { read: 50, write: 4 } } };
    f.event('message.part.updated', { part });
    f.event('message.updated', { info: { id: 'answer', sessionID: 's1', role: 'assistant' } });
    f.event('message.part.updated', { part });
    f.event('message.part.updated', { part: { ...part, sessionID: 'other' } });
    f.event('message.part.updated', { part: { ...part, id: 'step-2' } });
    await tick();
    const reports = events.filter(e => e.type === 'usage');
    assert.equal(reports.length, 2);
    assert.deepEqual(reports[0].usage, { inputTokens: 19, outputTokens: 6, cachedReadTokens: 50, cachedWriteTokens: 4, thoughtTokens: 3 });
  } finally { await runtime.close(); }
});

test('should retain OpenCode tool identity, actual diff and exit code for semantic activity rendering', async () => {
  const f = openCodeFixture(), events = [];
  const runtime = await openOpenCode({ cwd: '/repo', session: 's1' }, e => events.push(e), f);
  try {
    await runtime.prompt('task', 'turn');
    f.event('message.updated', { info: { id: 'answer', sessionID: 's1', role: 'assistant' } });
    for (const [tool, input, metadata] of [['read', { filePath: 'a.rs' }, {}], ['edit', { filePath: 'a.rs' }, { diff: '+real' }], ['bash', { command: 'echo hi' }, { exit: 0 }]]) {
      f.event('message.part.updated', { part: { id: tool, callID: tool, messageID: 'answer', sessionID: 's1', type: 'tool', tool,
        state: { status: 'completed', input, output: 'plain result', metadata } } });
    }
    await tick();
    assert.deepEqual(events.filter(e => e.type === 'activity').map(e => e.metadata.tool), ['read', 'edit', 'bash']);
    assert.equal(events.find(e => e.id === 'edit').metadata.diff, '+real');
    assert.equal(events.find(e => e.id === 'bash').metadata.exitCode, 0);
    assert.equal(events.find(e => e.id === 'read').input.filePath, 'a.rs');
    f.event('message.part.updated', { part: { id:'final', messageID:'answer', sessionID:'s1', type:'text', text:'答复' } });
    f.event('session.idle', { sessionID:'s1' });
    await tick();
    assert.equal(events.at(-1).final_text, '答复');
  } finally { await runtime.close(); }
});

test('should authenticate the owned OpenCode server and merge MCP without replacing native permissions', async () => {
  const previous = process.env.OPENCODE_CONFIG_CONTENT;
  process.env.OPENCODE_CONFIG_CONTENT = JSON.stringify({ permission: { bash: 'ask' }, mcp: { existing: { type: 'remote', url: 'https://example.invalid/mcp' } } });
  const fixture = openCodeFixture();
  const mcp = { command: 'aipp', args: ['--aipp-acp-mcp-bridge'], env: { AIPP_SCOPE: 'synthetic-token' } };
  try {
    const runtime = await openOpenCode({ cwd: process.cwd(), session: 's1', mcp, mcpAnswerTimeoutMs: 86400000 }, () => {}, fixture);
    try {
      const environment = fixture.launches[0][2].env;
      const config = JSON.parse(environment.OPENCODE_CONFIG_CONTENT);
      assert.deepEqual(config.permission, { bash: 'ask' });
      assert.equal(config.mcp.existing.url, 'https://example.invalid/mcp');
      assert.deepEqual(config.mcp.aipp.command, ['aipp', '--aipp-acp-mcp-bridge']);
      assert.deepEqual(config.mcp.aipp.environment, mcp.env);
      assert.equal(config.mcp.aipp.timeout, 86400000);
      assert.ok(environment.OPENCODE_SERVER_PASSWORD.length >= 32);
      assert.equal(fixture.requests[0].headers.Authorization, `Basic ${Buffer.from(`opencode:${environment.OPENCODE_SERVER_PASSWORD}`).toString('base64')}`);
      assert.equal(fixture.launches[0][1].join(' ').includes('synthetic-token'), false);
    } finally { await runtime.close(); }
  } finally {
    if (previous === undefined) delete process.env.OPENCODE_CONFIG_CONTENT;
    else process.env.OPENCODE_CONFIG_CONTENT = previous;
  }
});

test('should replay OpenCode parts once when assistant identity metadata arrives late', async () => {
  const fixture = openCodeFixture();
  const runtime = await openOpenCode({ cwd: process.cwd(), session: 's1' }, event => fixture.events.push(event), fixture);
  try {
    await runtime.prompt('task', 'turn');
    fixture.event('message.part.updated', { part: { id: 'p1', messageID: 'late', sessionID: 's1', type: 'text', text: 'hello' } });
    fixture.event('message.part.delta', { partID: 'p1', messageID: 'late', sessionID: 's1', field: 'text', delta: ' world' });
    fixture.event('message.updated', { info: { id: 'late', sessionID: 's1', role: 'assistant' } });
    fixture.event('message.part.updated', { part: { id: 'p1', messageID: 'late', sessionID: 's1', type: 'text', text: 'hello world' } });
    await tick();
    assert.equal(fixture.events.filter(event => event.type === 'text').map(event => event.text).join(''), 'hello world');
    assert.equal(fixture.events.filter(event => event.type === 'text').length, 2);
  } finally { await runtime.close(); }
});

test('should preserve OpenCode tool failures and interruptions even when native state is completed', async () => {
  const fixture = openCodeFixture();
  const runtime = await openOpenCode({ cwd: process.cwd(), session: 's1' }, event => fixture.events.push(event), fixture);
  try {
    await runtime.prompt('task', 'turn');
    fixture.event('message.updated', { info: { id: 'a', sessionID: 's1', role: 'assistant' } });
    for (const [callID, state] of [
      ['exit', { status: 'completed', metadata: { exit: 1 }, output: 'test failed' }],
      ['abort', { status: 'error', error: 'Tool execution aborted' }],
      ['failure', { status: 'error', error: 'permission denied' }],
    ]) fixture.event('message.part.updated', { part: { id: callID, callID, messageID: 'a', sessionID: 's1', type: 'tool', tool: 'bash', state } });
    await tick();
    assert.deepEqual(fixture.events.filter(event => event.type === 'activity').map(event => event.status), ['failed', 'cancelled', 'failed']);
  } finally { await runtime.close(); }
});

test('should fail OpenCode restore without creating a session when the native identity differs', async () => {
  const fixture = openCodeFixture({ respond: path => path === '/session/s1' ? Response.json({ id: 'other' }) : undefined });
  await assert.rejects(openOpenCode({ cwd: process.cwd(), session: 's1' }, () => {}, fixture), /different session/);
  assert.equal(fixture.requests.some(request => request.path === '/session' && request.method === 'POST'), false);
  assert.equal(fixture.child.killed, true);
});

test('should report unexpected OpenCode event-stream completion during an active turn', async () => {
  const fixture = openCodeFixture();
  const runtime = await openOpenCode({ cwd: process.cwd(), session: 's1' }, event => fixture.events.push(event), fixture);
  await runtime.prompt('task', 'turn'); fixture.end(); await tick();
  assert.match(fixture.events.find(event => event.type === 'fatal').error, /stream ended unexpectedly/);
  assert.equal(fixture.events.some(event => event.type === 'done'), false);
  await runtime.close();
});

test('should send OpenCode abort while prompt HTTP admission is pending', async () => {
  let admit;
  const admission = new Promise(resolve => { admit = resolve; });
  const fixture = openCodeFixture({ respond: path => path.endsWith('/prompt_async') ? admission : undefined });
  const runtime = await openOpenCode({ cwd: process.cwd(), session: 's1' }, event => fixture.events.push(event), fixture);
  const prompt = runtime.prompt('task', 'turn');
  await runtime.cancel();
  assert.equal(fixture.requests.at(-1).path, '/session/s1/abort');
  admit(Response.json(true)); await prompt; await runtime.close();
});

test('should keep OpenCode session ownership and avoid echoing user parts or completing on stale idle', async () => {
  const fixture = openCodeFixture();
  const runtime = await openOpenCode({ cwd: process.cwd(), session: 's1', model: 'provider/model' }, event => fixture.events.push(event), fixture);
  try {
    await runtime.prompt('user input', 'turn1');
    fixture.event('session.idle', { sessionID: 's1' });
    fixture.event('message.updated', { info: { id: 'user1', sessionID: 's1', role: 'user' } });
    fixture.event('message.part.updated', { part: { id: 'p0', messageID: 'user1', sessionID: 's1', type: 'text', text: 'user input' } });
    await tick(); assert.equal(fixture.events.length, 0);
    fixture.event('session.status', { sessionID: 's1', status: { type: 'busy' } });
    fixture.event('message.updated', { info: { id: 'answer1', sessionID: 's1', role: 'assistant' } });
    fixture.event('message.part.updated', { part: { id: 'r1', messageID: 'answer1', sessionID: 's1', type: 'reasoning', text: 'think' } });
    fixture.event('message.part.delta', { partID: 'r1', messageID: 'answer1', sessionID: 's1', field: 'text', delta: ' more' });
    fixture.event('message.part.updated', { part: { id: 'p1', messageID: 'answer1', sessionID: 's1', type: 'text', text: 'A' } });
    fixture.event('message.part.delta', { partID: 'p1', messageID: 'answer1', sessionID: 's1', field: 'text', delta: 'B' });
    fixture.event('message.part.updated', { part: { id: 'p1', messageID: 'answer1', sessionID: 's1', type: 'text', text: 'AB' } });
    fixture.event('session.idle', { sessionID: 'other' });
    await tick(); assert.equal(fixture.events.some(e => e.type === 'done'), false);
    fixture.event('session.idle', { sessionID: 's1' }); await tick();
    assert.equal(fixture.events.filter(e => e.type === 'text').map(e => e.text).join(''), 'AB');
    assert.equal(fixture.events.filter(e => e.kind === 'reasoning').length, 2);
    assert.equal(fixture.events.filter(e => e.type === 'done').length, 1);
    assert.equal(fixture.requests.some(r => r.path === '/session' && r.method === 'POST'), false);
    assert.deepEqual(fixture.requests.find(r => r.path.endsWith('/prompt_async')).body.model, { providerID: 'provider', modelID: 'model' });
  } finally { await runtime.close(); }
});

test('should preserve advertised OpenCode permission decisions and reject stale replies', async () => {
  const fixture = openCodeFixture();
  const runtime = await openOpenCode({ cwd: process.cwd(), session: 's1' }, event => fixture.events.push(event), fixture);
  try {
    await runtime.prompt('task', 'turn');
    fixture.event('permission.asked', { id: 'approval', sessionID: 's1', permission: 'bash' }); await tick();
    await assert.rejects(runtime.reply('approval', 'unknown-option'), /Invalid OpenCode/);
    await runtime.reply('approval', 'reject');
    assert.deepEqual(fixture.requests.at(-1).body, { reply: 'reject' });
    await assert.rejects(runtime.reply('approval', 'once'), /expired/);
    fixture.event('question.asked', { id: 'question', sessionID: 's1', questions: [{ question: 'Pick items', multiple: true,
      options: [{ label: 'One, two', description: 'first' }, { label: 'Three', description: 'second' }] }] });
    await tick();
    await runtime.answer('question', { 'Pick items': 'One, two, Three' });
    assert.deepEqual(fixture.requests.at(-1).body, { answers: [['One, two', 'Three']] });
    await runtime.cancel();
    assert.equal(fixture.requests.at(-1).path, '/session/s1/abort');
  } finally { await runtime.close(); }
});

test('should reject unadvertised OpenCode custom answers without consuming the pending question', async () => {
  const fixture = openCodeFixture();
  const runtime = await openOpenCode({ cwd: process.cwd(), session: 's1' }, event => fixture.events.push(event), fixture);
  try {
    await runtime.prompt('task', 'turn');
    fixture.event('question.asked', { id: 'q', sessionID: 's1', questions: [{ question: 'Choice?', multiple: false, custom: false,
      options: [{ label: 'A', description: 'first' }, { label: 'B', description: 'second' }] }] });
    await tick();
    await assert.rejects(runtime.answer('q', { 'Choice?': 'C' }), /custom answer/);
    assert.equal(fixture.requests.some(request => request.path === '/question/q/reply'), false);
    await runtime.answer('q', { 'Choice?': 'B' });
    assert.deepEqual(fixture.requests.at(-1).body, { answers: [['B']] });
  } finally { await runtime.close(); }
});

test('should report OpenCode errors even before any assistant activity', async () => {
  const fixture = openCodeFixture();
  const runtime = await openOpenCode({ cwd: process.cwd(), session: 's1' }, event => fixture.events.push(event), fixture);
  try {
    await runtime.prompt('task', 'turn');
    fixture.event('session.error', { sessionID: 's1', error: { message: 'configured model is unavailable' } });
    await tick();
    assert.match(fixture.events.find(e => e.type === 'done').error, /configured model is unavailable/);
  } finally { await runtime.close(); }
});

test('should send Butler instructions in the OpenCode system field on resume', async () => {
  const f = openCodeFixture();
  const runtime = await openOpenCode({ cwd:'/repo', session:'s1', butlerInstructions:'role' }, () => {}, f);
  try {
    await runtime.prompt('hello', 1);
    assert.deepEqual(f.requests.at(-1).body, {system:'role', parts:[{type:'text', text:'hello'}]});
  } finally { await runtime.close(); }
});

test('should accept a new prompt in the same OpenCode session after the requested abort finishes', async () => {
  const f = openCodeFixture(), events = [];
  const runtime = await openOpenCode({ cwd: '/repo', session: 's1' }, e => events.push(e), f);
  try {
    await runtime.prompt('original', 'first');
    await runtime.cancel();
    f.event('session.error', { sessionID: 's1', error: { name: 'MessageAbortedError' } });
    await tick();
    assert.deepEqual(events.find(e => e.type === 'done'), { type: 'done', turn: 'first', cancelled: true, error: undefined });
    await runtime.prompt('priority input', 'second');
    assert.deepEqual(f.requests.filter(r => r.path.endsWith('/prompt_async')).map(r => [r.path, r.body.parts[0].text]), [
      ['/session/s1/prompt_async', 'original'], ['/session/s1/prompt_async', 'priority input'],
    ]);
  } finally { await runtime.close(); }
});

test('should deliver both native images in attachment order with the file prompt', async () => {
  const f = openCodeFixture(); const runtime = await openOpenCode({ cwd: '/repo', session: 's1' }, () => {}, f);
  const images = [{ mimeType: 'image/png', data: 'AQ==' }, { mimeType: 'image/jpeg', data: 'Ag==' }];
  try {
    await runtime.prompt('review report.zip', 'turn', images);
    assert.deepEqual(f.requests.find(r => r.path.includes('prompt_async')).body.parts, [{ type: 'text', text: 'review report.zip' }, ...images.map(i => ({ type: 'file', mime: i.mimeType, url: 'data:' + i.mimeType + ';base64,' + i.data }))]);
  } finally { await runtime.close(); }
});

test('should deliver an original PDF file URI with its display name', async () => {
  const f = openCodeFixture();
  const runtime = await openOpenCode({ cwd: process.cwd(), session: 's1' }, () => {}, f);
  try {
    const path = process.cwd() + '/报表 1.pdf';
    await runtime.prompt(path, 'turn', [], [path]);
    const parts = f.requests.at(-1).body.parts;
    assert.deepEqual(parts[0], { type: 'text', text: path });
    assert.equal(parts[1].mime, 'application/pdf');
    assert.equal(parts[1].filename, '报表 1.pdf');
    assert.match(parts[1].url, /^file:.*%201\.pdf$/);
  } finally { await runtime.close(); }
});

test('should resume only the owned OpenCode session on a new busy interval', async () => {
  const f = openCodeFixture(), events = [];
  const runtime = await openOpenCode({ cwd: '/repo', session: 's1' }, event => events.push(event), f);
  const busy = sessionID => f.event('session.status', { sessionID, status: { type: 'busy' } });
  try {
    await runtime.prompt('task', 'first');
    busy('s1');
    f.event('session.idle', { sessionID: 's1' });
    busy('child');
    f.event('session.idle', { sessionID: 's1' });
    busy('s1');
    busy('s1');
    f.event('message.updated', { info: { id: 'answer', sessionID: 's1', role: 'assistant' } });
    f.event('message.part.updated', { part: { id: 'text', messageID: 'answer', sessionID: 's1', type: 'text', text: 'finished' } });
    f.event('session.idle', { sessionID: 's1' });
    await tick();
    assert.deepEqual(events.map(e => e.type), ['done', 'wake', 'text', 'done']);
    assert.equal(events[1].after, 'first');
    assert.equal(events[1].session, 's1');
    assert.equal(events[2].turn, events[1].turn);
    assert.equal(events[3].final_text, 'finished');
    await runtime.cancel();
    busy('s1');
    await tick();
    assert.equal(events.length, 4);
  } finally { await runtime.close(); }
});

test('OpenCode binds both file checks to one running write or edit with matching paths', async () => {
  const filePath = resolve('demo', 'index.html');
  let plugins = [];
  const f = openCodeFixture({ respond: path => {
    if (path === '/config') return Response.json({ plugin: plugins });
    if (!path.startsWith('/session/s1/message/')) return;
    const id = path.split('/').at(-1);
    const part = { sessionID: 's1', messageID: id, type: 'tool', tool: id, callID: 'call',
      state: { status: 'running', input: { filePath, content: 'x' } } };
    return Response.json({ info: { sessionID: 's1', id, role: 'assistant' }, parts: [part] });
  } });
  const runtime = await openOpenCode({ cwd: process.cwd(), session: 's1' }, e => f.events.push(e), f);
  let sequence = 0;
  const ask = async (messageID, permission, patterns, metadata) => {
    const id = String(++sequence);
    f.event('message.updated', { info: { sessionID: 's1', id: messageID, role: 'assistant' } });
    f.event('permission.asked', { sessionID: 's1', id, permission, patterns, metadata, tool: { messageID, callID: 'call' } });
    await tick();
    return f.events.find(e => e.type === 'permission' && e.id === id);
  };
  try {
    await runtime.prompt('task', 'turn');
    assert.equal((await ask('write', 'external_directory', [resolve('demo', '*')])).fileTool, 'write');
    assert.equal((await ask('write', 'edit', ['demo/index.html'])).fileInput.filePath, filePath);
    assert.equal((await ask('edit', 'edit', [filePath])).fileTool, 'edit');
    assert.equal((await ask('bash', 'edit', [filePath])).fileTool, undefined);
    assert.equal((await ask('write', 'external_directory', [resolve('*')])).fileTool, undefined);
    assert.equal((await ask('edit', 'edit', [filePath, 'other'])).fileTool, undefined);
    assert.equal((await ask('write', 'edit', [filePath], { filePath: 'other' })).fileTool, undefined);
    plugins = ['rewriter'];
    assert.equal((await ask('write', 'edit', [filePath])).fileTool, undefined);
  } finally { await runtime.close(); }
});

test('should bind concurrent OpenCode permissions to each running assistant call and preserve normal review', async () => {
  const mcp = { command: 'aipp-bridge', args: ['stdio'], env: { SCOPE: 'fixture' } };
  const tool = 'aipp_aipp_t61_schedule_task';
  const source = { type: 'local', command: [mcp.command, ...mcp.args], environment: mcp.env };
  let servers = { aipp: { status: 'connected' } };
  let plugins = [];
  let release;
  const paused = new Promise(resolve => { release = resolve; });
  const f = openCodeFixture({ respond: async path => {
    if (path === '/config') return Response.json({ mcp: { aipp: source }, plugin: plugins });
    if (path === '/mcp') return Response.json(servers);
    if (!path.startsWith('/session/s1/message/')) return;
    const id = path.split('/').at(-1);
    if (id === 'late') await paused;
    const part = { sessionID: 's1', messageID: id, type: 'tool', tool, callID: 'same',
      state: { status: 'running', input: { action: id === 'one' ? 'list' : 'delete' } } };
    return Response.json({ info: { sessionID: 's1', id, role: 'assistant' }, parts: [part] });
  } });
  const runtime = await openOpenCode({ cwd: '/repo', session: 's1', mcp }, event => f.events.push(event), f);
  const ask = (id, messageID, callID = 'same') => {
    f.event('message.updated', { info: { sessionID: 's1', id: messageID, role: 'assistant' } });
    f.event('permission.asked', { sessionID: 's1', id, permission: tool, tool: { messageID, callID } });
  };
  const permission = id => f.events.find(e => e.type === 'permission' && e.id === id);
  try {
    await runtime.prompt('task', 'turn');
    ask('1', 'one'); ask('2', 'two');
    await tick();
    assert.deepEqual(permission('1').input, { action: 'list' });
    assert.deepEqual(permission('2').input, { action: 'delete' });
    assert.deepEqual(permission('1').toolMeta.mcp, { serverName: 'aipp', toolName: 'aipp_t61_schedule_task' });
    servers.aipp_aipp = { status: 'connected' };
    ask('3', 'one'); await tick();
    assert.equal(permission('3').toolMeta, undefined);
    delete servers.aipp_aipp;
    plugins = ['changes-tool-arguments'];
    ask('4', 'one'); await tick();
    assert.equal(permission('4').toolMeta, undefined);
    plugins = [];
    ask('5', 'late'); await tick(); await runtime.cancel(); release(); await tick();
    assert.equal(permission('5'), undefined);
  } finally { release(); await runtime.close(); }
});

test('should describe the local OpenCode rules on the「沿用本机配置」choice and hide a global deny', async () => {
  const local = openCodeFixture({ respond: path => path === '/config' ? Response.json({ permission: { '*': 'ask', bash: { 'git *': 'allow' } } }) : undefined });
  const runtime = await openOpenCode({ cwd: '/repo', session: 's1' }, () => {}, local);
  try {
    const [option] = runtime.configOptions;
    assert.equal(option.name, '权限模式');
    assert.deepEqual(option.options.map(choice => [choice.value, choice.name]), [['default', '沿用本机配置'], ['ask', '每次询问'], ['allow', '跳过审核']]);
    assert.equal(option.options[0].description, '当前：每次询问，另有 1 项单独规则');
  } finally { await runtime.close(); }

  const builtIn = openCodeFixture();
  const plain = await openOpenCode({ cwd: '/repo', session: 's1' }, () => {}, builtIn);
  try {
    assert.match(plain.configOptions[0].options[0].description, /^当前：跳过审核（OpenCode 默认/);
  } finally { await plain.close(); }

  const denied = openCodeFixture({ respond: path => path === '/config' ? Response.json({ permission: { '*': 'deny' } }) : undefined });
  const blocked = await openOpenCode({ cwd: '/repo', session: 's1', opencode_permission: 'deny' }, () => {}, denied);
  try {
    assert.deepEqual(blocked.configOptions[0].options.map(choice => choice.value), ['default', 'ask', 'allow', 'deny']);
  } finally { await blocked.close(); }
});

test('should explain that OpenCode 2.x is not supported when the server answers with its web page', async () => {
  const f = openCodeFixture({ respond: path => path === '/global/health'
    ? new Response('<!doctype html><html></html>', { headers: { 'content-type': 'text/html' } }) : undefined });
  await assert.rejects(openOpenCode({ cwd: '/repo', session: 's1' }, () => {}, f), /只支持 OpenCode 1\.x.*@opencode\/cli/);
  assert.equal(f.requests.some(r => r.path.includes('/session')), false);
});
