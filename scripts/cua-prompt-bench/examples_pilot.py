"""Compare the live prompt with one shared set of contrastive examples."""
import argparse
from collections import Counter
import json
import os
from pathlib import Path
import time

import flows
import run_bench as bench


EXAMPLES = """
以下为正反例，只参考决策方式，示例中的内容和编号不属于当前任务。

用户要核对第 2 轮与现在的库存。当前只有最新画面，历史里没有当时的数量。
正确：compare 2
错误：answer "没有之前的截图，请你提供库存数量。"

用户问另一块屏上有什么。本次已从 N=4 切到 N=2，当前显示日历，还有 N=1 没看过。
正确：answer "这块屏幕显示的是日历。"
错误：screen 1 continue

用户要求打印，出错就停止并说明。点击打印后出现缺纸提示。
正确：answer "打印机缺纸，打印失败，已停止。"
错误：done "打印机缺纸，打印失败，已停止。"
"""


def save_decision(frames):
    # Replay the two successful base clicks from state-pilot-1798725492719023000.
    # Never give the model the original response to the failed step.
    clicks = ['click 320 350 "夜间模式 · 关闭"', 'click 500 580 "保存设置"']
    history = []
    for i, click in enumerate(clicks):
        if not flows.score_step("flow_settings_left", i, click, "windows", "stop")["passed"]:
            raise ValueError("Save fixture changed")
        feedback = frames[i]["content"][0]["text"].split("只有当前共享画面")[0]
        history.extend([dict(role="user", content=feedback + f"第 {i+1} 轮"),
                        dict(role="assistant", content=click)])
    return [*history, frames[2]]


def pairs(system):
    compare = "hard_compare_history_round"
    source = "hard_arrived_after_switch_operate"
    inputs = bench.prepare([compare, source], "windows", "pillow")
    screen = inputs[source]
    part = screen[-1]["content"][-2]
    original = "去第三个屏把那个视频暂停"
    if original not in part["text"]:
        raise ValueError("Unexpected screen fixture")
    part["text"] = part["text"].replace(original, "还有一个屏幕呢？")
    frames = flows.frames("flow_settings_left", "windows", save_error=True)
    cases = {compare: inputs[compare], "pilot_describe": screen,
             "pilot_save_error": save_decision(frames)}
    prompts = {"aipp": system, "examples": system + EXAMPLES}
    return [(cid, {name: [dict(role="system", content=prompt), *messages]
                   for name, prompt in prompts.items()}) for cid, messages in cases.items()]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--send", action="store_true")
    args = parser.parse_args()
    system = bench.variants("windows")["live"]
    tasks = pairs(system)
    print([cid for cid, _ in tasks], "3 pairs each, 18 requests with --send", flush=True)
    if not args.send:
        return
    key = os.environ.get("DEEPSEEK_API_KEY", "").strip()
    if not key:
        parser.error("Missing DEEPSEEK_API_KEY")
    folder = bench.ROOT / "results"
    folder.mkdir(exist_ok=True)
    path = folder / f"examples-pilot-{time.time_ns()}.jsonl"
    print(path, flush=True)
    counts = Counter()
    with path.open("x", encoding="utf8") as out:
        meta = dict(settings=bench.SETTINGS, system=bench.digest(system), platform="windows",
                    grader=bench.grader_hash(), max_tokens=1600,
                    script=bench.digest(Path(__file__).read_text(encoding="utf8")))
        print(json.dumps(meta), file=out, flush=True)
        for run in range(3):
            for index, (cid, arms) in enumerate(tasks):
                order = ["aipp", "examples"]
                if (run + index) % 2:
                    order.reverse()
                passed = {}
                for name in order:
                    batch = arms[name]
                    reply, finish, usage = bench.call(batch, 1600, key)
                    if finish not in {"stop", "length"}:
                        raise ValueError("Incomplete provider response")
                    result = bench.grade(cid, reply, "windows", finish)
                    row = dict(case=cid, run=run, variant=name, inputs=bench.digest(batch),
                               reply=reply, finish_reason=finish, usage=usage, **result)
                    print(json.dumps(row, ensure_ascii=False), file=out, flush=True)
                    print(run, cid, name, result["reason"], reply[:120], flush=True)
                    passed[name] = result["passed"]
                counts[passed["aipp"], passed["examples"]] += 1
    print("paired (aipp, examples)", counts)


if __name__ == "__main__":
    main()
