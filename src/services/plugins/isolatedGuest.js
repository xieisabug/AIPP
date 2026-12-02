// This source runs inside QuickJS. Only JSON strings cross into the application.
globalThis.window = globalThis;
const requests = new Map();
let nextRequest = 0;
function hostCall(method, args) {
    const id = ++nextRequest;
    return new Promise((resolve,reject) => {
        requests.set(id,{resolve,reject});
        hostRequest(id,method,args);
    });
}
function settleRequest(id,ok,value) {
    const pending = requests.get(id);
    if (!pending) return;
    requests.delete(id);
    if (ok) pending.resolve(value); else pending.reject(Error(value));
}
const hooks = new Map();
const clicks = new Map();
let nextClick = 0;
let instance;
const api = { hooks: {
    register(name, fn) { hooks.set(name, fn); },
    unregister(name) { hooks.delete(name); },
} };

function expose(method) {
    const parts = method.split(".");
    const key = parts.pop();
    let target = api;
    for (const part of parts) target = target[part] ??= {};
    target[key] = async (...args) => JSON.parse(await hostCall(method, JSON.stringify(args)));
}

window.React = {
    createElement(type, props, ...children) {
        if (typeof type === "function") return type({ ...props, children });
        if (typeof type !== "string") throw Error("此组件不支持隔离运行");
        const node = { type, children: children.flat(Infinity), title: props?.title, disabled: props?.disabled };
        if (typeof props?.onClick === "function") {
            node.click = ++nextClick;
            clicks.set(node.click, props.onClick);
        }
        return node;
    },
};
api.ui = { Button: "button", Card: "section", CardTitle: "strong", CardContent: "div", Badge: "span" };
function start(code, name, id, methods) {
    methods.forEach(expose);
    api.pluginCode = code;
    api.pluginId = id;
    const pascal = value => value.replace(/(^|[-_\s]+)([a-zA-Z0-9])/g, (_, __, c) => c.toUpperCase()).replace(/[^a-zA-Z0-9]/g, "");
    const Ctor = [code, pascal(code), pascal(code)+"Plugin", pascal(name), pascal(name)+"Plugin", "SamplePlugin"]
        .map(key => window[key]?.default ?? window[key]).find(v => typeof v === "function");
    if (!Ctor) throw Error("插件入口未导出构造函数");
    instance = new Ctor();
    return instance.onPluginLoad?.(api);
}
function render(method, id, context) {
    if (typeof instance[method] !== "function") throw Error("插件未实现 "+method);
    return JSON.stringify(instance[method](id, context) ?? null);
}
