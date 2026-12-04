import { createElement, type ReactNode } from 'react';
import { newQuickJSWASMModuleFromVariant, newVariant } from 'quickjs-emscripten-core';
import release from '@jitl/quickjs-wasmfile-release-sync';
import wasmUrl from '@jitl/quickjs-wasmfile-release-sync/wasm?url';
import { hasPluginPermission } from './pluginPermissions';
import guestSource from './isolatedGuest.js?raw';

type Method = (...args: never[]) => unknown;
export type PluginMethods = Map<string, Method>;
type PluginIdentity = { pluginId: number; code: string; name: string; permissions: string[] };
const tags = new Set(['section','div','p','span','strong','small','button','ul','li','h2','h3','code','pre','label','br']);
const encode = (value: unknown) => JSON.stringify(value ?? null);

let enginePromise: ReturnType<typeof newQuickJSWASMModuleFromVariant> | undefined;
function loadEngine() {
    enginePromise ??= newQuickJSWASMModuleFromVariant(newVariant(release, { wasmLocation: wasmUrl }))
        .catch(error => { enginePromise = undefined; throw error; });
    return enginePromise;
}

export async function startIsolatedPlugin(plugin: PluginIdentity, source: string, methods: PluginMethods) {
    const engine = await loadEngine();
    const vm = engine.newContext();
    vm.runtime.setMemoryLimit(24 * 1024 * 1024);
    vm.runtime.setMaxStackSize(512 * 1024);
    let deadline = 0;
    vm.runtime.setInterruptHandler(() => Date.now() > deadline);
    const runs = new Map<number, { finish: (value: unknown) => void; fail: (error: Error) => void }>();
    let nextRun = 0;
    let openForms = 0;

    function evaluate(js: string): unknown {
        if (!vm.alive) throw Error('插件已停止');
        deadline = Date.now() + 300;
        return vm.unwrapResult(vm.evalCode(js)).consume(handle => vm.dump(handle));
    }

    function pump() {
        const end = Date.now() + 300;
        deadline = end;
        for (;;) {
            const result = vm.runtime.executePendingJobs(16);
            if (result.error) throw Error(result.error.consume(handle => String(vm.dump(handle))));
            if (result.value < 16) return;
            if (Date.now() >= end) throw Error('插件执行超时');
        }
    }

    function stop(error = Error('插件已停止')) {
        for (const run of runs.values()) run.fail(error);
        runs.clear();
        if (vm.alive) vm.dispose();
    }

    function run(js: string, interactive = false): Promise<unknown> {
        const id = ++nextRun;
        return new Promise((resolve, reject) => {
            const timeout = () => {
                if (interactive && openForms > 0) timer = setTimeout(timeout, 60_000);
                else stop(Error('插件响应超时'));
            };
            let timer = setTimeout(timeout, 60_000);
            runs.set(id, { finish(value) { clearTimeout(timer); resolve(value); }, fail(error) { clearTimeout(timer); reject(error); } });
            try {
                evaluate(`Promise.resolve(${js}).then(v=>hostFinish(${id},true,JSON.stringify(v??null)),e=>hostFinish(${id},false,String(e)));void 0`);
                pump();
            } catch (error) { stop(error instanceof Error ? error : Error(String(error))); }
        });
    }

    // Guest requests select from a fixed map. No host objects, callable references or IPC commands cross the boundary.
    vm.newFunction('hostRequest', (token, name, payload) => {
        const id = vm.getNumber(token);
        const methodName = vm.getString(name);
        const method = methods.get(methodName);
        const args: never[] = JSON.parse(vm.getString(payload));
        void Promise.resolve().then(() => {
            if (!vm.alive || !method || !Array.isArray(args)) throw Error('该操作未授权');
            if (methodName !== "ui.form") return method(...args);
            openForms++;
            return Promise.resolve().then(() => method(...args)).finally(() => openForms--);
        }).then(value => settle(true, value), error => settle(false, String(error)));
        function settle(ok: boolean, value: unknown) {
            if (!vm.alive) return;
            try { evaluate(`settleRequest(${encode(id)},${ok},${encode(ok ? encode(value) : String(value))})`); pump(); }
            catch (error) { stop(Error(String(error))); }
        }
    }).consume(fn => vm.setProp(vm.global, 'hostRequest', fn));
    vm.newFunction('hostFinish', (token, success, value) => {
        const id = vm.getNumber(token);
        const task = runs.get(id);
        if (!task) return;
        const text = vm.getString(value);
        if (vm.dump(success) === true) task.finish(JSON.parse(text));
        else task.fail(Error(text));
        runs.delete(id);
    }).consume(fn => vm.setProp(vm.global, 'hostFinish', fn));

    function safeNode(node: unknown, depth = 0): ReactNode {
        if (node == null || typeof node === 'boolean') return null;
        if (typeof node === 'string' || typeof node === 'number') return node;
        if (depth > 32) throw Error('插件界面层级过多');
        if (Array.isArray(node)) return node.map((child, key) => createElement('span', { key }, safeNode(child, depth + 1)));
        const item = node as { type: string; children?: unknown[]; click?: number; title?: string; disabled?: boolean };
        if (!tags.has(item.type)) throw Error('隔离插件不支持此界面元素：' + item.type);
        const props = {
            title: typeof item.title === 'string' ? item.title : undefined,
            disabled: item.disabled === true,
            onClick: typeof item.click === 'number' ? () => { void run(`clicks.get(${encode(item.click)})?.()`, true).catch(e => console.error(e)); } : undefined,
        };
        return createElement(item.type, props, ...(item.children ?? []).map(child => safeNode(child, depth + 1)));
    }

    function allowedContext(context?: Record<string, unknown>) {
        // Host view contexts can include message text. Only send it with conversation.read.
        const input: Record<string, unknown> = {};
        for (const key of ['conversationId','messageId','assistantId','groupId','groupMessageSeq','messageUid','cardType','activeTheme','messageType']) {
            const value = context?.[key];
            if (typeof value === 'string' || typeof value === 'number') input[key] = value;
        }
        if (hasPluginPermission(plugin.permissions, 'group.records') && Array.isArray(context?.records)) input.records = context.records;
        if (hasPluginPermission(plugin.permissions, 'conversation.read') && typeof context?.messageContent === 'string') {
            input.messageContent = context.messageContent;
        }
        return input;
    }

    function render(method: string, id: string, context?: Record<string, unknown>) {
        const input = allowedContext(context);
        const json = evaluate(`render(${encode(method)},${encode(id)},${encode(input)})`);
        return safeNode(JSON.parse(String(json)));
    }
    try {
        evaluate(guestSource);
        evaluate(source);
        await run(`start(${encode(plugin.code)},${encode(plugin.name)},${plugin.pluginId},${encode([...methods.keys()])})`);
        const hookNames = JSON.parse(String(evaluate('JSON.stringify([...hooks.keys()])'))) as string[];
        return {
            stop, hookNames,
            hook: (name: string, context: unknown) => run(`hooks.get(${encode(name)})(${encode(context)})`),
            instance: {
                config: () => ({ name: plugin.name, type: [] }),
                onPluginLoad() {},
                onCommand: async (command, context) => { await run("instance.onCommand(" + encode(command) + "," + encode(allowedContext(context)) + ")", true); },
                renderView: (id: string, context?: Record<string, unknown>) => render('renderView', id, context),
                renderAction: (id: string, context?: Record<string, unknown>) => render('renderAction', id, context),
                renderSlot: (id: string, context?: Record<string, unknown>) => render('renderSlot', id, context),
            } satisfies AippPlugin,
        };
    } catch (error) { stop(); throw error; }
}
