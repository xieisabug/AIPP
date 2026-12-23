"use strict";
const $ = id => document.getElementById(id);
const params = new URLSearchParams(location.search);
const port = Number(params.get("port"));
const desktop = Number.isInteger(port) && port >= 1024 && port <= 65535 &&
    ["state", "challenge"].every(k => /^[a-zA-Z0-9_-]{43}$/.test(params.get(k) || ""));
const admin = !desktop && params.has("admin");
const titles = {password:"登录 AIPP", register:"注册 AIPP", login:"验证码登录", reset:"重置密码", invite:"接受邀请"};
let mode, config, user;

function el(tag, text, className) {
    const node = document.createElement(tag);
    if (text != null) node.textContent = text;
    if (className) node.className = className;
    return node;
}

function button(text, task, style) {
    const node = el("button", text, style);
    node.type = "button";
    node.onclick = task;
    return node;
}

function report(text = "", error = false) {
    const node = $("confirm").open ? $("feedback") : $("notice");
    node.classList.toggle("error", error);
    node.textContent = text;
    if (error) node.scrollIntoView({block:"nearest"});
}

async function api(path, body) {
    const response = await fetch("/member/" + path, body === undefined ? {} : {
        method:"POST", headers:{"Content-Type":"application/json"}, body:JSON.stringify(body)
    });
    const data = await response.json().catch(() => { throw Error("服务暂时不可用，请稍后重试"); });
    if (!response.ok) {
        const error = Error(typeof data.detail === "string" ? data.detail : "请检查输入后重试");
        error.status = response.status;
        throw error;
    }
    return data;
}

function bind(id, task) {
    const target = $(id);
    const form = target.tagName === "FORM";
    target.addEventListener(form ? "submit" : "click", async event => {
        event.preventDefault();
        const control = form ? target.querySelector("button:not([type=button])") : target;
        if (control.disabled) return;
        report();
        control.disabled = true;
        control.setAttribute("aria-busy", "true");
        if ($("confirm").open) $("cancel").disabled = true;
        try {
            await task();
        } catch (error) {
            report(error instanceof TypeError ? "无法连接服务，请检查网络后重试" : error.message, true);
        } finally {
            control.disabled = false;
            control.removeAttribute("aria-busy");
            $("cancel").disabled = false;
        }
    });
}

function show(id) {
    for (const page of ["auth", "profile", "grant", "admin", "adminPanel"]) $(page).hidden = page !== id;
    const centered = $(id).classList.contains("auth");
    document.body.classList.toggle("centered", centered);
    $("bar").hidden = centered;
    $("sectionName").textContent = admin ? "管理后台" : "账号与同步";
    $("personal").hidden = !admin;
    document.title = $(id).querySelector("h1").textContent + " · AIPP";
    report();
}

function login(action) {
    mode = action;
    $("title").textContent = action === "password" && admin ? "登录管理后台" : titles[action];
    $("note").textContent = action === "invite" ? "使用受邀邮箱和一次性邀请码创建账号。" :
        admin ? "登录后，请验证管理员身份。" :
        desktop ? "登录后，确认授权这台设备使用同步服务。" : "管理你的同步空间和已登录设备";
    $("submitText").textContent = ({register:"注册并登录", reset:"更新密码并登录", invite:"设置密码并登录"})[mode] || "登录";
    $("passLabel").hidden = $("password").disabled = mode === "login";
    $("password").autocomplete = mode === "password" ? "current-password" : "new-password";
    $("passwordName").textContent = mode === "password" ? "密码" : "设置新密码";
    $("password").placeholder = mode === "password" ? "请输入密码" : "至少 10 个字符";
    $("password").value = $("code").value = "";
    reveal(false);
    $("codeLabel").hidden = $("code").disabled = mode === "password";
    $("code").required = mode !== "password";
    $("codeName").textContent = mode === "invite" ? "一次性邀请码" : "邮箱验证码";
    $("mail").hidden = mode === "invite";
    $("actions").replaceChildren();
    if (!config.mail && !config.registration && mode === "password") $("actions").append("已收到邀请？");
    for (const key of Object.keys(titles)) {
        if (key === mode || (key === "register" && !config.registration) ||
            (!config.mail && ["login","reset"].includes(key))) continue;
        const label = key === "password" ? "返回密码登录" : titles[key];
        $("actions").append(button(label, () => login(key), "link"));
    }
    show("auth");
}

function reveal(visible) {
    $("password").type = visible ? "text" : "password";
    $("reveal").setAttribute("aria-pressed", visible);
    $("reveal").setAttribute("aria-label", visible ? "隐藏密码" : "显示密码");
}
$("reveal").onclick = () => reveal($("password").type === "password");

bind("mail", async () => {
    if (!$("email").reportValidity()) return;
    await api("mail", {email:$("email").value, action:mode});
    report("邮件已发送，请在 10 分钟内填写验证码。");
});
bind("credentials", async () => {
    await api("login", {email:$("email").value, password:$("password").value,
        code:$("code").value.trim(), action:mode});
    $("credentials").reset();
    reveal(false);
    await profile();
});
bind("approve", async () => {
    if (!desktop) return;
    const result = await api("authorize", {challenge:params.get("challenge"), device:params.get("device"), name:params.get("name")});
    const callback = new URL("http://127.0.0.1:" + port + "/aipp");
    callback.searchParams.set("code", result.code);
    callback.searchParams.set("state", params.get("state"));
    location.replace(callback.href);
});
for (const id of ["signout", "switch", "switchAdmin"]) {
    bind(id, async () => {
        await api("logout", {});
        location.reload();
    });
}

function bytes(n) {
    if (n < 1000) return n + " B";
    const scale = n >= 1e9 ? 3 : n >= 1e6 ? 2 : 1;
    return Number((n / 1000 ** scale).toFixed(2)) + ["", " KB", " MB", " GB"][scale];
}
function date(value, time = true) {
    const stamp = typeof value === "number" ? value * 1000 : value.replace(/Z|\+00:00$/, "") + "Z";
    return new Date(stamp).toLocaleString("zh-CN", {dateStyle:"medium", timeStyle:time ? "short" : undefined});
}
function plan(row) {
    if (row.expires === -1) return ["永久会员", "permanent"];
    return row.expires * 1000 > Date.now() ? ["限时会员", "paid"] : ["普通账号", "free"];
}
function usage(row, meter) {
    meter.max = row.capacity || 1;
    meter.value = row.used;
    meter.setAttribute("aria-label", "云端用量");
    return " / " + bytes(row.capacity);
}

async function profile() {
    user = await api("me");
    if (admin) {
        $("adminEmail").textContent = user.email;
        return directory();
    }
    if (desktop) {
        $("grantEmail").textContent = user.email;
        $("device").textContent = params.get("name");
        show("grant");
        return;
    }
    $("who").textContent = user.email;
    const [name, tier] = plan(user);
    $("plan").textContent = name + (tier === "paid" ? " · " + date(user.expires, false) + " 到期" : "");
    $("used").replaceChildren(el("strong", bytes(user.used)), usage(user, $("meter")));
    $("usageNote").textContent = user.used >= user.capacity ? "已达到容量上限，无法新增云端数据。" :
        "剩余 " + bytes(user.capacity - user.used) + (user.archives.length ? " · 用量包含历史空间" : "");
    $("deviceTitle").textContent = user.devices.length + " / " + (user.limit || "不限");
    $("devices").replaceChildren();
    if (!user.devices.length) $("devices").append(el("p", "暂无设备，请在 AIPP 中登录并开启同步。", "empty"));
    for (const device of user.devices) {
        const row = el("div", null, "row entry");
        const name = el("b", device.name);
        name.append(el("small", device.seen ? "最近活动 " + date(device.seen) : "暂无活动"));
        row.append(name, button("移除", () => prepare("remove", device)));
        $("devices").append(row);
    }
    $("archives").replaceChildren();
    for (const archived of user.archives) {
        const row = el("div", null, "row entry");
        row.append(date(archived.archived) + " · " + bytes(archived.used), button("切回此空间", () => prepare("restart", archived)));
        $("archives").append(row);
    }
    show("profile");
}

function receipt(id, code) {
    const copy = button("复制到剪贴板", async () => {
        try {
            await navigator.clipboard.writeText(code);
            copy.textContent = "已复制";
        } catch {
            copy.textContent = "请手动选择上方内容复制";
        }
    });
    $(id).replaceChildren(el("code", code), copy);
}
bind("transition", async () => {
    $("transitionCode").replaceChildren();
    const password = $("transitionPass").value;
    $("transition").reset();
    const data = await api("transition-code", {password, current:user.space, confirm:user.email});
    receipt("transitionCode", data.code);
});

function openDialog(form, title, note) {
    $("operationTitle").textContent = title;
    $("operationNote").textContent = note;
    $("feedback").textContent = "";
    $("erase").hidden = form !== "erase";
    $("manage").hidden = form !== "manage";
    $("confirm").showModal();
}
$("cancel").onclick = () => $("confirm").close();
$("confirm").oncancel = event => { if ($("cancel").disabled) event.preventDefault(); };
$("confirm").onclose = () => {
    $("erase").reset();
    $("manage").reset();
    $("receipt").replaceChildren();
};
let operation, subject;
function prepare(action, target = null) {
    operation = action;
    subject = target;
    const remove = action === "remove";
    const clear = action === "clear";
    $("emailLabel").hidden = $("confirmEmail").disabled = remove;
    $("passwordLabel").hidden = $("confirmPassword").disabled = remove;
    $("operationSubmit").textContent = remove ? "确认移除" : clear ? "确认清空" : "确认切换";
    $("operationSubmit").classList.toggle("risk", clear || remove);
    if (remove) return openDialog("erase", "移除设备？", target.name + " 将停止同步，设备上的资料保留。");
    if (clear) return openDialog("erase", "永久清空当前空间？", "当前空间的云端内容将永久删除。历史空间和本机资料保留，所有设备退出登录。");
    openDialog("erase", target ? "切回 " + date(target.archived) + " 的空间？" : "保留当前空间并重新开始？",
        "本机内容保留，所有设备退出登录。当前空间会归档并继续占用额度。请在独立本地资料中连接新空间，恢复旧空间仍需原密钥。");
}
$("clear").onclick = () => prepare("clear");
$("restart").onclick = () => prepare("restart");
bind("erase", async () => {
    if (operation === "remove") {
        await api("remove", {device:subject.id});
        $("confirm").close();
        return profile();
    }
    const body = {confirm:$("confirmEmail").value, password:$("confirmPassword").value, current:user.space, restore:subject?.id || null};
    $("confirmPassword").value = "";
    await api(operation, body);
    $("confirm").close();
    user = null;
    for (const id of ["devices", "archives", "transitionCode", "who"]) $(id).replaceChildren();
    $("transition").reset();
    login("password");
    report(operation === "clear" ? "已清空当前空间并退出所有设备。" : "已切换空间，请重新登录。");
});

const labels = {
    invite:"生成邀请码", "revoke-invite":"撤销邀请", grant:"增加会员天数", permanent:"设为永久会员",
    cancel:"取消会员", freeze:"冻结账号", unfreeze:"解冻账号", "admin-code":"生成管理码"
};
const columns = {
    accounts:["账号", "会员类型", "云端用量", "设备与最近活动", "操作"],
    invites:["受邀邮箱", "有效期至", "操作"],
    history:["目标邮箱", "操作", "原因", "操作人", "时间"]
};
let view = "accounts";
let page = 1;
let revision = 0;
let searchTimer;

function accountCells(row) {
    const [tier, kind] = plan(row);
    const identity = el("div", null, "identity");
    const email = el("div", row.email);
    email.append(el("small", row.email === user.email ? "当前账号" : date(row.created, false) + " 加入"));
    identity.append(el("span", row.email[0].toUpperCase(), "avatar"), email);
    const status = el("div");
    status.append(el("span", row.enabled ? tier : "已冻结", "pill " + (row.enabled ? kind : "frozen")));
    if (!row.enabled) status.append(el("small", tier));
    if (kind === "paid") status.append(el("small", date(row.expires, false) + " 到期"));
    const progress = el("progress");
    const capacity = el("div", bytes(row.used) + usage(row, progress));
    capacity.append(progress);
    const devices = el("div", row.devices + " 台设备");
    devices.append(el("small", row.seen ? date(row.seen) : "暂无活动"));
    return [identity, status, capacity, devices, button("管理", () => manage("account", row))];
}

function cells(row) {
    if (view === "history") return [row.email, labels[row.action] || row.action, row.reason, row.actor, date(row.created)];
    if (view === "accounts") return accountCells(row);
    const actions = el("div", null, "row");
    actions.append(button("重新生成", () => manage("invite", row)),
        button("撤销", () => manage("revoke-invite", row), "danger"));
    return [row.email, date(row.expires), actions];
}

function renderDirectory(data) {
    const table = el("table");
    const headings = columns[view];
    const header = table.createTHead().insertRow();
    for (const name of headings) header.append(el("th", name));
    const body = table.createTBody();
    for (const item of data.rows) {
        const row = body.insertRow();
        cells(item).forEach((value, i) => {
            const cell = row.insertCell();
            cell.dataset.label = headings[i];
            cell.append(value);
        });
    }
    const empty = $("search").value || $("filter").value !== "all" ? "没有符合条件的结果" :
        {invites:"暂无待接受的邀请", accounts:"暂无账号", history:"暂无操作记录"}[view];
    $("accounts").replaceChildren(data.total ? table : el("p", empty, "empty"));
    page = data.page;
    const pages = Math.ceil(data.total / data.size) || 1;
    $("total").textContent = "共 " + data.total + " 条";
    $("page").textContent = page + " / " + pages;
    $("prev").disabled = page === 1;
    $("next").disabled = page === pages;
}

function requireOperator() {
    revision++;
    clearTimeout(searchTimer);
    $("accounts").replaceChildren();
    $("confirm").close();
    show("admin");
}

async function directory(number = 1) {
    clearTimeout(searchTimer);
    const request = ++revision;
    const query = new URLSearchParams({view, page:number, search:$("search").value.trim(), status:$("filter").value});
    $("accounts").replaceChildren(el("p", "正在加载…", "empty"));
    $("prev").disabled = $("next").disabled = true;
    $("page").textContent = $("total").textContent = "";
    for (const tab of document.querySelectorAll("[data-view]")) tab.setAttribute("aria-pressed", tab.dataset.view === view);
    $("filter").hidden = view !== "accounts";
    $("search").placeholder = view === "accounts" ? "搜索账号邮箱" : view === "invites" ? "搜索受邀邮箱" : "搜索目标邮箱";
    try {
        const data = await api("admin/directory?" + query);
        if (request !== revision) return;
        show("adminPanel");
        renderDirectory(data);
    } catch (error) {
        if (request !== revision) return;
        if ([401,403].includes(error.status)) {
            const expired = !$("adminPanel").hidden;
            requireOperator();
            if (expired) report("管理授权已过期，请重新验证。", true);
            return;
        }
        $("accounts").replaceChildren(el("p", "列表加载失败，请刷新重试。", "empty"));
        if ($("adminPanel").hidden) show("admin");
        report(error.message, true);
    }
}

bind("verify", async () => {
    const data = {password:$("adminPass").value, code:$("adminCode").value.trim()};
    $("verify").reset();
    await api("admin/verify", data);
    await directory();
});
for (const tab of document.querySelectorAll("[data-view]")) {
    tab.onclick = () => {
        view = tab.dataset.view;
        $("filter").value = "all";
        $("search").value = "";
        directory();
    };
}
$("search").oninput = () => {
    clearTimeout(searchTimer);
    searchTimer = setTimeout(() => directory(), 250);
};
$("filter").onchange = () => directory();
$("reload").onclick = () => directory(page);
$("prev").onclick = () => directory(page - 1);
$("next").onclick = () => directory(page + 1);
$("invite").onclick = () => manage("invite");

function manage(kind, row = null) {
    subject = row;
    $("targetLabel").hidden = $("target").disabled = !!row;
    $("actionLabel").hidden = kind !== "account";
    $("action").replaceChildren();
    const actions = [];
    if (kind === "account") {
        if (row.expires !== -1) actions.push("grant", "permanent");
        else actions.push("");
        if (plan(row)[1] !== "free") actions.push("cancel");
        if (row.email !== user.email) actions.push(row.enabled ? "freeze" : "unfreeze");
    } else {
        actions.push(kind);
    }
    for (const action of actions) {
        const option = el("option", labels[action] || "请选择操作");
        option.value = action;
        $("action").append(option);
    }
    updateEffect();
    const title = kind === "account" ? "管理账号" : !row ? "邀请新用户" : kind === "invite" ? "重新生成邀请码" : "撤销邀请";
    const note = !row ? "创建一次性邀请码后，请自行转交受邀人。" :
        kind === "account" ? row.email + " · " + plan(row)[0] : row.email;
    openDialog("manage", title, note);
}

function updateEffect() {
    const action = $("action").value;
    const days = Number($("days").value);
    const effects = {
        invite:"邀请码 24 小时内有效。同一邮箱的旧邀请码将失效。", "revoke-invite":"撤销后，原邀请码将立即失效。",
        permanent:"会员将长期有效，不再按天计时。", cancel:"立即恢复普通额度，保留已有云端数据。",
        freeze:"立即退出该账号的所有设备并禁止登录，保留云端数据。", unfreeze:"恢复登录权限，设备需要重新登录。"
    };
    if (action === "grant") {
        const until = Math.max(Math.floor(Date.now() / 1000), subject.expires) + days * 86400;
        effects.grant = $("days").validity.valid ? "预计到期时间 " + date(until) : "请输入 1 至 36500 之间的整数。";
    }
    $("daysLabel").hidden = $("days").disabled = action !== "grant";
    for (const item of document.querySelectorAll("#durations button")) item.setAttribute("aria-pressed", Number(item.textContent) === days);
    $("apply").textContent = labels[action] || "确认操作";
    $("apply").classList.toggle("risk", ["freeze", "cancel", "revoke-invite"].includes(action));
    $("effect").hidden = !action;
    $("effect").textContent = effects[action] || "";
}
$("action").onchange = $("days").oninput = updateEffect;
for (const item of document.querySelectorAll("#durations button")) {
    item.onclick = () => {
        $("days").value = item.textContent;
        updateEffect();
    };
}

bind("manage", async () => {
    const action = $("action").value;
    const email = subject?.email || $("target").value.trim();
    const reason = $("reason").value.trim();
    if (!reason) throw Error("请填写操作原因");
    let result;
    try {
        result = await api("admin/accounts", {email, action, reason, days:action === "grant" ? Number($("days").value) : null});
    } catch (error) {
        if ([401,403].includes(error.status)) requireOperator();
        throw error;
    }
    if (result.invite) {
        $("manage").hidden = true;
        $("operationTitle").textContent = "邀请码已生成";
        $("operationNote").textContent = email + " · 24 小时内有效。请立即复制，关闭后无法再次查看。";
        receipt("receipt", result.invite);
    } else {
        $("confirm").close();
    }
    await directory(page);
    if (!result.invite && !$("adminPanel").hidden && !$("notice").textContent) {
        report(email + " · 已完成「" + labels[action] + "」");
        $("notice").scrollIntoView({block:"nearest"});
    }
});

const waves = document.querySelector(".waves");
for (let i = 0; i < 26; i++) {
    const path = document.createElementNS(waves.namespaceURI, "path");
    path.setAttribute("d", "M-20 " + (215+i*11) + " C320 " + (140+i*19) + " 295 " + (690-i*8) +
        " 720 360 S1170 " + (62+i*15) + " 1460 " + (248+i*9));
    waves.append(path);
}
(async () => {
    try {
        config = await api("config");
        await profile();
    } catch (error) {
        if (error.status === 401 && config) login("password");
        else {
            report("无法加载账号信息，请检查网络后重试。", true);
            $("notice").append(button("重新加载", () => location.reload(), "link"));
        }
    }
})();
