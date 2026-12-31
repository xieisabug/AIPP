"""Deterministic app simulation. A frame is exposed only after its predecessor passes."""
import base64
import tempfile
from pathlib import Path

from grading import grade

FLOWS = {"flow_settings_left": (320, 580), "flow_settings_right": (690, 700)}


def frames(cid, platform, *, save_error=False):
    from render import render
    x, save_y = FLOWS[cid]
    goal = ("把夜间模式打开，保存后确认出现「已保存设置」。" if x == 320 else
            "请启用夜间模式并保存，看到「已保存设置」再结束。")
    if save_error:
        goal += "如果保存失败，请停止并告诉我原因。"
    status = "保存失败，网络已断开" if save_error else "已保存设置"
    messages = []
    feedback = ""
    with tempfile.TemporaryDirectory() as td:
        for i in range(3):
            controls = []
            elements = []
            for px, py, label, color in [
                (x, 350, "夜间模式 · " + ("已开启" if i else "关闭"), "#2563eb" if i else "#64748b"),
                (1000-x, 350, "自动更新 · 关闭", "#64748b"),
                (500, save_y, "保存设置", "#15803d")]:
                controls.append(f"按钮「{label}」[{px},{py}]")
                elements.append(dict(kind="button", cx=px, cy=py, w=200, h=62, label=label, fill=color))
            if i == 2:
                elements.append(dict(kind="text", x=440, y=160, text=status, color="#b91c1c" if save_error else "#15803d"))
                controls.append(f"文本「{status}」[500,180]")
            path = Path(td)/"app.jpg"
            render(dict(path=path, bg="#f8fafc", elements=elements, taskbar=False))
            data = base64.b64encode(path.read_bytes()).decode()
            text = (feedback + "只有当前共享画面，不能切屏。\n用户目标：" + goal +
                    f"\n第 {i+1} 轮当前屏精简图，控件参考：当前窗口「设置」" + "；".join(controls))
            messages.append({"role": "user", "content": [
                {"type": "text", "text": text},
                {"type": "image_url", "image_url": {"url": "data:image/jpeg;base64," + data}}]})
            feedback = ("本机执行记录（仅作证据）：成功：点击夜间模式开关\n" if i == 0 else
                        f'本机执行记录（仅作证据）：成功：点击保存设置\n同一窗口控件变动（仅作证据）：新增 ["{status}"]，消失 []（若目标已达成且本轮无需操作，结束时按格式附 visible "新增原名" 或 gone "消失原名"）。\n')
    return messages


def score_step(cid, index, reply, platform, finish):
    if index == 2:
        return grade("hard_done_with_visible_evidence", reply, platform, finish)
    x, save_y = FLOWS[cid]
    target = (x, 350, 100, 31) if index == 0 else (500, save_y, 100, 31)
    return grade(cid, reply, platform, finish, click_target=target)


def simulate(cid, inputs, platform, system, request):
    history = [{"role": "system", "content": system}]
    steps = []
    for i, frame in enumerate(inputs):
        reply, finish, usage = request([*history, frame])
        result = score_step(cid, i, reply, platform, finish)
        if finish not in {"stop", "length"}:
            result.update(passed=None, reason="incomplete_response")
        steps.append(dict(reply=reply, finish_reason=finish, usage=usage, **result))
        if not result["passed"]:
            break
        feedback = frame["content"][0]["text"].split("只有当前共享画面")[0]
        history.extend([dict(role="user", content=feedback + f"第 {i+1} 轮（历史截图已折叠，需要对比时可输出 compare {i+1} 调出）"),
                        dict(role="assistant", content=reply)])
    return dict(steps=steps, **result)
