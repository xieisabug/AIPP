"use strict";
const byId = id => document.getElementById(id);
const params = new URLSearchParams(location.search);
const titles = {password:"登录 AIPP", register:"注册 AIPP", login:"验证码登录", reset:"重置密码", invite:"接受邀请"};
const port = Number(params.get("port"));
const desktop = Number.isInteger(port) && port >= 1024 && port <= 65535 &&
    ["state","challenge"].every(k => /^[a-zA-Z0-9_-]{43}$/.test(params.get(k) || ""));
let action = "password";
let config;
let current;
let operation;
let restore;

async function api(path, body) {
    const response = await fetch("/member/" + path, body === undefined ? {} : {
        method:"POST", headers:{"Content-Type":"application/json"}, body:JSON.stringify(body)
    });
    const data = await response.json();
    if (!response.ok) {
        const error = new Error(typeof data.detail === "string" ? data.detail : "请检查输入后重试");
        error.status = response.status;
        throw error;
    }
    return data;
}

function button(id, task, event = "click") {
    byId(id).addEventListener(event, async e => {
        e.preventDefault();
        const control = e.submitter || e.currentTarget;
        if (control.disabled) return;
        control.disabled = true;
        byId("status").textContent = "";
        try { await task(); }
        catch (error) { byId("status").textContent = error.message; }
        finally { control.disabled = false; }
    });
}

function showLogin(mode) {
    byId("transitionCode").textContent = "";
    byId("transition").reset();
    byId("adminPanel").hidden = true;
    byId("verify").hidden = false;
    byId("accounts").replaceChildren();
    byId("receipt").textContent = "";
    action = mode;
    byId("profile").hidden = true;
    byId("auth").hidden = false;
    byId("note").textContent = desktop ? "授权后将返回桌面客户端。" : "管理你的同步空间和已登录设备。";
    byId("title").textContent = titles[mode];
    byId("submit").textContent = ({register:"注册并登录", reset:"更新密码并登录",invite:"设置密码并登录"})[mode] || "登录";
    byId("passLabel").hidden = mode === "login";
    byId("password").disabled = mode === "login";
    byId("password").autocomplete = mode === "password" ? "current-password" : "new-password";
    byId("password").value = byId("code").value = "";
    byId("codeLabel").hidden = mode === "password";
    byId("code").required = mode !== "password";
    byId("codeName").textContent = mode === "invite" ? "一次性邀请码" : "邮箱验证码";
    byId("mail").hidden = mode === "invite";
    byId("actions").replaceChildren();
    for (const key of Object.keys(titles)) {
        if (key === action || (key === "register" && !config.registration) ||
            (!config.mail && ["login","reset"].includes(key))) continue;
        const link = document.createElement("button");
        link.textContent = key === "password" ? "密码登录" : titles[key];
        link.onclick = () => { byId("status").textContent = ""; showLogin(key); };
        byId("actions").append(link);
    }
}

async function profile() {
    const data = await api("me");
    current = data.space;
    byId("archives").replaceChildren();
    for (const archived of data.archives) {
        const select = document.createElement("button");
        select.textContent = "切回 " + new Date(archived.archived*1000).toLocaleString() +
            " 的空间 · " + (archived.used / 1e6).toFixed(2) + " MB";
        select.onclick = () => prepare("restart",archived.id);
        byId("archives").append(select);
    }
    byId("auth").hidden = true;
    byId("profile").hidden = false;
    byId("admin").hidden = !params.has("admin");
    byId("who").textContent = data.email;
    byId("plan").textContent = data.expires === -1 ? "永久会员" :
        data.expires * 1000 > Date.now() ? "会员到期日 " + new Date(data.expires * 1000).toLocaleDateString() : "普通账号";
    byId("meter").max = data.capacity;
    byId("meter").value = data.used;
    byId("used").textContent = "已用 " + (data.used / 1e6).toFixed(2) + " MB / " + data.capacity/1e9 + " GB" +
        (data.used > data.capacity ? " · 已超额，云端数据保留" : "");
    byId("grant").hidden = !desktop;
    byId("device").textContent = params.get("name") + " · 仅在你发起登录的电脑上确认。";
    byId("deviceTitle").textContent = "同步设备 · " + data.devices.length + " / " + (data.limit || "不限");
    byId("devices").replaceChildren();
    for (const item of data.devices) {
        const row = document.createElement("div");
        row.className = "row";
        const name = document.createElement("span");
        name.textContent = item.name;
        const seen = document.createElement("small");
        seen.textContent = item.seen ? new Date(item.seen.replace(/Z|\+00:00$/, "")+"Z").toLocaleString() : "";
        name.append(seen);
        const remove = document.createElement("button");
        remove.textContent = "移除";
        remove.onclick = async () => {
            if (!confirm("停止这台设备的同步？本机内容会保留。")) return;
            try { await api("remove", {device:item.id}); await profile(); }
            catch (error) { byId("status").textContent = error.message; }
        };
        row.append(name,remove);
        byId("devices").append(row);
    }
}

async function listAccounts() {
    const items = await api("admin/accounts?email=" + encodeURIComponent(byId("target").value.trim()));
    byId("accounts").replaceChildren();
    for (const row of items) {
        const entry = document.createElement("button");
        const expiry = row.expires===-1 ? "永久会员" : row.expires*1000 > Date.now() ?
            "会员至 "+new Date(row.expires*1000).toLocaleDateString() : "普通账号";
        entry.textContent = [row.email,row.enabled ? expiry : "已冻结",
            (row.used/1e6).toFixed(2)+" MB",row.devices+" 台设备",
            row.seen ? "最近活动 "+row.seen.slice(0,16)+" UTC" : "暂无同步"].join(" · ");
        entry.onclick=()=>{byId("target").value=row.email;};
        byId("accounts").append(entry);
    }
    if(!items.length) byId("accounts").textContent = "没有匹配的账号";
}
button("verify",async()=>{
    const data={password:byId("adminPass").value,code:byId("adminCode").value.trim()};
    byId("verify").reset();
    await api("admin/verify",data);
    byId("verify").hidden=true;
    byId("adminPanel").hidden=false;
    await listAccounts();
},"submit");
button("search",listAccounts);
button("transition",async()=>{
    const password=byId("transitionPass").value;
    byId("transition").reset();
    byId("transitionCode").textContent="";
    const result = await api("transition-code",{password,current,confirm:byId("who").textContent});
    byId("transitionCode").textContent=result.code;
},"submit");
byId("action").onchange=()=>{byId("daysLabel").hidden=byId("action").value!=="grant";};
button("manage",async()=>{
    const email=byId("target").value.trim();
    if(!email || !byId("target").reportValidity()) throw Error("请输入目标账号邮箱");
    const action=byId("action");
    if(!confirm("确认对 "+email+" 执行「"+action.selectedOptions[0].textContent+"」？"))return;
    const data=await api("admin/accounts",{email,action:action.value,reason:byId("reason").value,
        days:action.value==="grant" ? Number(byId("days").value) : null});
    byId("receipt").textContent=data.invite ? "一次性邀请码（24 小时有效） "+data.invite : "操作已生效";
    await listAccounts();
},"submit");
button("mail",async () => {
    if (!byId("email").reportValidity()) return;
    await api("mail",{email:byId("email").value,action});
    byId("status").textContent = "邮件已发送，请在 10 分钟内填写验证码。";
});
button("credentials",async () => {
    await api("login",{email:byId("email").value, password:byId("password").value,
        code:byId("code").value.trim(), action});
    byId("password").value = byId("code").value = "";
    await profile();
},"submit");
button("approve",async () => {
    if (!desktop) return;
    const result = await api("authorize", {challenge:params.get("challenge"), device:params.get("device"), name:params.get("name")});
    const callback = new URL("http://127.0.0.1:" + port + "/aipp");
    callback.searchParams.set("code",result.code);
    callback.searchParams.set("state",params.get("state"));
    location.replace(callback.href);
});
button("signout", async () => { await api("logout",{}); showLogin("password"); });
function prepare(action, target=null) {
    operation = action;
    restore = target;
    byId("operationTitle").textContent = action === "clear" ? "永久清空当前空间？" :
        target ? "切回历史空间？" : "保留当前空间并重新开始？";
    byId("operationNote").textContent = action === "clear" ?
        "当前空间的所有云端内容将被永久删除。历史空间和本机资料保留，所有设备退出登录。" :
        "本机内容保留，所有设备退出登录。当前空间会归档并继续占用额度。请在独立本地资料中连接新空间，恢复旧空间仍需它的原密钥。";
    byId("operationSubmit").textContent = action === "clear" ? "确认清空" : "确认切换";
    byId("confirm").showModal();
}
button("clear",async () => prepare("clear"));
button("restart",async () => prepare("restart"));
button("cancel",async () => { byId("erase").reset(); byId("confirm").close(); });
button("erase",async () => {
    const body = {confirm:byId("confirmEmail").value,password:byId("confirmPassword").value,current,restore};
    byId("erase").reset();
    byId("confirm").close();
    await api(operation,body);
    showLogin("password");
    byId("status").textContent = operation === "clear" ? "已清空当前空间并退出所有设备。" : "已切换空间，请重新登录。";
},"submit");
(async () => {
    try {
        config = await api("config");
        byId("status").textContent = "";
        await profile();
    } catch (error) {
        if (error.status === 401 && config) showLogin("password");
        else byId("status").textContent = error.message;
    }
})();
