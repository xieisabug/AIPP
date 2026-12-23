import { afterEach, expect, it, vi } from "vitest";
import { fireEvent, screen, waitFor } from "@testing-library/dom";
import page from "../../sync-server/app/web/member.html?raw";
import script from "../../sync-server/app/web/member.js?raw";

const byId = (id: string) => document.getElementById(id)!;

function mount(url: string, routes: Record<string, unknown>) {
    history.replaceState(null, "", url);
    document.body.innerHTML = page.split(/<body[^>]*>/)[1].split("</body>")[0];
    const request = vi.fn(async (path: string, _init?: RequestInit) => {
        const key = path.split("?")[0];
        const data = routes[key];
        return new Response(JSON.stringify(data ?? {}), { status: data ? 200 : 401 });
    });
    // The member portal is a standalone script, served without the desktop bundler.
    new Function("fetch", script)(request);
    return request;
}

afterEach(() => {
    history.replaceState(null, "", "/");
    document.body.replaceChildren();
});

it("should show only password and invitation entry points when mail is disabled", async () => {
    mount("/", { "/member/config": { registration: false, mail: false } });
    fireEvent.click(await screen.findByText("接受邀请"));
    expect(byId("codeLabel")).toBeVisible();
    expect(byId("mail")).not.toBeVisible();
    fireEvent.click(screen.getByText("返回密码登录"));
    expect(byId("codeLabel")).not.toBeVisible();
});

it("should show only the confirmation when a desktop device requests access", async () => {
    const nonce = "a".repeat(43);
    mount("/?name=Laptop&device=A&port=15555&state=" + nonce + "&challenge=" + nonce, {
        "/member/config": {},
        "/member/me": { email: "me@example.org" },
    });
    await waitFor(() => expect(byId("grant")).toBeVisible());
    expect(byId("device")).toHaveTextContent("Laptop");
    expect(byId("profile")).not.toBeVisible();
    expect(byId("adminPanel")).not.toBeVisible();
});

it("should preview and submit the extension from the current expiry when adding membership days", async () => {
    const expires = Math.floor(Date.now() / 1000) + 10 * 86400;
    const email = "member@example.org";
    const requests = mount("/member?admin=1", {
        "/member/config": {},
        "/member/me": { email: "admin@example.org" },
        "/member/admin/directory": {
            rows: [{ email, expires, enabled: true, created: 1700000000, used: 0, capacity: 100, devices: 0 }],
            size: 12, page: 1, total: 1,
        },
        "/member/admin/accounts": {},
    });
    fireEvent.click(await screen.findByText("管理"));
    fireEvent.click(screen.getByText("90"));
    const expected = new Date((expires + 90 * 86400) * 1000);
    expect(byId("effect")).toHaveTextContent(expected.toLocaleString("zh-CN", {dateStyle:"medium", timeStyle:"short"}));
    fireEvent.input(byId("reason"), { target: { value: "trial" } });
    fireEvent.submit(byId("manage"));
    const change = requests.mock.calls.find(([path]) => path === "/member/admin/accounts");
    expect(JSON.parse(String(change?.[1]?.body))).toEqual({ email, action: "grant", days: 90, reason: "trial" });
    await waitFor(() => expect(byId("notice")).toHaveTextContent("已完成"));
});
