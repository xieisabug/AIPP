import { RequestRejected, jsonLines, probeModels, lightText } from './common.mjs';
import { openPi } from './pi.mjs';
import { loginCursor, openCursor } from './cursor.mjs';
import { openOpenCode } from './opencode.mjs';
import { antigravitySignedIn, openAcpNative } from './acp-native.mjs';
import { detect, npmCli, run, runtime as nodeRuntime } from './tools.mjs';

const drivers = { pi: openPi, cursor: openCursor, opencode: openOpenCode,
  kiro: (config, emit) => openAcpNative('kiro', config, emit),
  antigravity: (config, emit) => openAcpNative('antigravity', config, emit) };

let wake, reportsPromptStart = false;
const emit = event => {
  if (event.type === 'wake') {
    let finish;
    const done = new Promise(resolve => { finish = resolve; });
    wake = { turn: event.turn, done, finish };
  }
  process.stdout.write(`${JSON.stringify(event)}\n`);
  if (event.type === 'done' && wake && wake.turn === event.turn) {
    wake.finish();
    wake = undefined;
  }
};
console.log = (...args) => console.error(...args);
let runtime, initializing = false, fatal = false;
const fail = error => { if (!fatal) { fatal = true; emit({ type: 'fatal', error: error.message }); } };
jsonLines(process.stdin, request => {
  void (async () => {
    if (fatal) throw new Error('Native agent bridge has failed');
    let data;
    if (request.type === 'antigravity_login_status') {
      data = await antigravitySignedIn(request.config);
    } else if (request.type === 'login') {
      if (request.driver === 'cursor') data = await loginCursor(request.config, emit);
      else if (request.driver === 'antigravity') {
        const login = await drivers.antigravity({ ...request.config, login: true }, emit);
        try {
          data = { authenticated: true };
          if (!request.config.logout) {
            try { data.models = await login.models(); }
            catch (error) { data.model_error = error.message; }
          }
        } finally { await login.close(); }
      } else throw new Error(`Browser login is not supported by ${request.driver}`);
    } else if (request.type === 'antigravity_efforts') {
      const probe = await drivers.antigravity({ ...request.config, probe: true }, emit);
      try { data = await probe.effortLevels(); }
      finally { await probe.close(); }
    } else if (request.type === 'detect') {
      data = { node: nodeRuntime(), commands: await detect(request.commands || [], { firstWorking: request.firstWorking }) };
    } else if (request.type === 'exec') {
      const command = request.tool === 'npm' ? npmCli() : request.command;
      if (!command) throw new Error('exec request omitted its command');
      data = await run(command, request.args || [], { timeout: request.timeout || 600000,
        onOutput: text => emit({ type: 'log', id: request.id, text }) });
    } else if (request.type === 'light_text') {
      data = await lightText(drivers[request.driver], request.config, request.text);
    } else if (request.type === 'probe') {
      const open = drivers[request.driver];
      if (!open) throw new Error(`Unknown native agent driver '${request.driver}'`);
      await probeModels(open, request.config, emit, models => emit({ type: 'response', id: request.id, ok: true, data: models }));
      return;
    } else if (request.type === 'init') {
      if (runtime || initializing) throw new Error('Native agent bridge already initialized');
      initializing = true;
      const open = drivers[request.driver];
      if (!open) throw new Error(`Unknown native agent driver '${request.driver}'`);
      reportsPromptStart = request.driver === 'pi' || request.driver === 'opencode';
      runtime = await open(request.config, emit);
      data = { session: runtime.session, config_options: runtime.configOptions,
        prompt_capabilities: runtime.promptCapabilities, load_session_supported: runtime.canLoad, session_resume_supported: runtime.canResume };
    } else {
      if (!runtime) throw new Error('Native agent bridge is not initialized');
      switch (request.type) {
        case 'prompt':
          while (wake) await wake.done;
          if (reportsPromptStart) emit({ type: 'prompt_started', turn: request.turn });
          await runtime.prompt(request.text, request.turn, request.images, request.documents, request.hasImagePaths);
          break;
        case 'steer': await runtime.steer(request.turn, request.text, request.images); break;
        case 'cancel': await runtime.cancel(); break;
        case 'config': await runtime.configure(request.key, request.value); break;
        case 'reply': await runtime.reply(request.request_id, request.value); break;
        case 'answer': await runtime.answer(request.request_id, request.answers); break;
        case 'models': data = await runtime.models(); break;
        case 'close': await runtime.close(); process.exit(0); break;
        default: throw new Error(`Unknown bridge request '${request.type}'`);
      }
    }
    emit({ type: 'response', id: request.id, ok: true, data });
  })().catch(error => emit({ type: 'response', id: request.id, ok: false, error: error.message,
    config_rejected: request.type === 'config' && error instanceof RequestRejected }));
}, fail, 64);
process.stdin.on('end', () => { void runtime?.close().finally(() => process.exit(0)); });
process.on('uncaughtException', fail);
process.on('unhandledRejection', fail);
