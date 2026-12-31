# CUA 提示词 benchmark

用真实的记录请求回放，对比 `src-tauri/src/cua/vision.rs` 里 `OPERATE_PROMPT` 改动前后（以及以后任何新版）的效果。
模型固定为 `deepseek-flash`（`thinking: disabled`，`temperature: 0.1`）。

## 文件

| 文件 | 作用 |
| --- | --- |
| `run_bench.py` | 跑分：对每个用例发一次 chat/completions，解析输出指令并按期望路径打分 |
| `build_cases.py` | 从本机 CUA 记录（`scripts/cua-context.ps1`）导出 8 个用例到 `cases/` |
| `dump_records.py` | 读本机 CUA 记录的辅助函数（列出/导出会话） |
| `extract_prompts.py` | 从 Rust 源码抽出当前线上提示词，写到 `prompts/current.txt` |
| `prompts/current.txt` | 改造前的旧提示词快照（含绘图语法尾部） |
| `prompts/new.txt` | 2026-12 精简后的正文；`run_bench.py` 会拼接 `current.txt` 里的绘图语法尾部 |

`cases/`（截图 + request.json）、`recorded/`（历史成功回复）、`results/`（模型原始回复）不进仓库：
它们包含真实桌面截图和对话内容。脚本本身不含个人信息。

## 用例（8 个）

| id | 目标 | 期望路径 |
| --- | --- | --- |
| switch_screen_third_display | 在第三个显示器打开晋江 | 首条 `screen 3 continue` |
| switch_screen_display1_draw | 在显示器一画海绵宝宝 | 首条 `screen 2 continue` |
| open_site_from_desktop | 从桌面打开晋江小说网站 | 打开浏览器并输入/导航到 jjwxc |
| answer_what_game | 看得出来我在玩什么游戏吗 | 仅 `answer`，提到流放之路/Path of Exile 与 2/降临 |
| answer_what_is_screen | 看得到屏幕在干嘛吗 | 仅 `answer`，提到 StreamCap、Artifact、Aipp/总管家 |
| annotate_draw_spongebob | 在屏幕中间画海绵宝宝 | `annotate` 开头、≥2 个图形、无键鼠动作 |
| operate_open_app | 打开网易云音乐 | 有实际动作且提及网易云音乐 |
| operate_like_video | 给当前视频点赞 | 点击"点赞"标签或 (±45, 929) 附近 |

注意：`screen` 之后同一批里的其它指令会被执行器丢弃（`vision.rs` 中 `decision.is_some()` 分支），
所以切屏类用例只看首条指令，不看后续多余行；多余行单独统计在分析里。

## 用法

```bash
# 1. 导出用例（本机记录只保留约 7 天；需要本地 DPAPI 解密）
python build_cases.py           # -> cases/<id>/<media>.jpg + request.json

# 2. （可选）把历史成功回复写成 recorded/<id>.txt 后可干跑校准打分器
python run_bench.py --prompt current --dry

# 3. 真实调用（从环境变量读 key，不落盘）
DEEPSEEK_API_KEY=sk-... python run_bench.py --prompt current --runs 2
DEEPSEEK_API_KEY=sk-... python run_bench.py --prompt new --runs 2
```

`--cases id1 id2` 只跑子集；`--out path` 指定结果文件。`--dry` 不需要 key。
`extract_prompts.py` 会把当前 Rust 源码里的提示词写回 `prompts/current.txt`，改版对比前先备份旧文件。

## 2026-12 基线结果（每版 5 轮 × 8 用例 = 40 次）

| | current（旧） | new（新） |
| --- | --- | --- |
| 通过 | 39/40 | 40/40 |
| 切屏回复带多余行 | 9/10 | 3/10 |
| 操作后同批直接 done | 2/10 | 4/10 |
| 正文长度 | 1971 字符 | 1544 字符 |

旧版唯一失败是画海绵宝宝时输出横坐标到 2480 的畸形多边形。新版已合入 `OPERATE_PROMPT`。
