# 工作区与 Git 工作树

工作区指定助手本轮在哪个目录工作。Git 工作树让同一仓库的不同分支各自拥有检出目录。切换分支会改变当前目录的内容，切换工作树改变会话使用的目录，新开对话还会创建新的会话身份。

## 目录归属和会话状态

| 场景 | 读取和写入位置 | 行为 |
| --- | --- | --- |
| 创建对话前 | `get_assistant_workspaces_preview` | 展示助手的默认工作区，选择本次会话的主目录和通道支持的附加目录 |
| 已有会话 | `get_conversation_workspaces_info`、`update_conversation_workspaces` | 在助手默认值上应用会话覆盖。主目录锁定后，侧栏引导在工作树中开新对话。附加目录按通道能力调整 |
| 群聊 | `get_group_workspace_overview`、`assign_group_member_workspace` | 按成员执行会话绑定。`replace_slot` 替换对应目录，`add_additional` 仅限支持多目录的通道。分配时单独记录该会话是否信任目录 |
| 新开对话 | `fork_conversation_with_worktree` | 保留原会话，复用助手并绑定新的主目录。选择「带入当前对话摘要」时，取最近最多 6 条用户或助手消息，每条截取可见正文前 400 字，按原顺序写入交接内容。未选时省略这一步 |

界面见[会话工作区](../../src/components/chat-sidebar/AgentWorkspacePanel.tsx)和[创建弹窗](../../src/components/workspace/WorktreeCreateDialog.tsx)。[工作树 API](../../src-tauri/src/api/worktree_api.rs)负责解析和写入，[workspace_db.rs](../../src-tauri/src/db/workspace_db.rs)保存工作树与会话覆盖。通道原生沙箱和审批仍取决于[助手配置](./03-助手系统.md)。

## 创建、落库与失败恢复

1. 「设置 → 运行环境与预览 → Git 工作树」保存 `worktree` 配置。默认位置模板为 `{repo_parent}/{repo}.worktrees/{branch}`，默认分支前缀为 `aipp/`。`preview_worktree_path` 给出预览，创建时重新检查仓库、分支名和路径。
2. `create_git_worktree` 找到主仓库。检出已有分支时要求本地存在。新建分支且启用远程起点、基准不为 `HEAD` 时尝试抓取 `origin`。抓取失败时记录 `fetch_note` 并尝试本地基准，排查时要核对实际起点。
3. 创建期间用 Git 工作树锁保护目标。启用复制时按主仓库根目录的 `.worktreeinclude` 选择路径。分支冲突、路径冲突和复制失败要分别检查。
4. 工作树记录、可选的会话绑定和本次群成员分配在同一个 SQLite 事务内写入。磁盘操作发生在事务之外，写库失败时调用 `rollback_worktree_on_disk` 尝试清理。核查磁盘目录、Git 工作树列表和数据库三处状态，区分已有分支和本次新建分支。

## 移除工作树与解除绑定

[群工作区](../../src/components/butler/ButlerGroupWorkspaceTab.tsx)在确认框中提示未提交文件和使用该工作树的成员。若 `dirty_files > 0`，确认后会传入 `force=true`，未提交内容可能丢失。移除工作树保留 Git 分支。

1. `remove_git_worktree` 优先按传入的记录 ID 查询，未传 ID 时按路径查询。记录提供仓库根目录，移除目标仍取请求路径，调用方需保证二者对应。
2. 目标存在时执行 `git worktree remove [--force] -- <目标>`。无记录时先从现有目录识别主仓库。Git 报错则返回，保留数据库记录。
3. 目录已丢失但仍有记录时尝试 `git worktree prune`，忽略该命令的失败并继续清理。目录和记录均不存在时返回错误。
4. `workspace_db::delete_worktree_record` 先删除所有引用该工作树 ID 的 `conversation_workspace` 行，再删除 `git_worktree`。覆盖项恢复继承，附加项移除。检查其他会话的引用，不能只看当前群。

文件系统操作与数据库清理分步完成。失败后分别核对 `git worktree list`、实际目录、分支和成员工作区。目录已经删除时先确认记录状态，避免重复强制移除。

## 分支、提交与验证

普通分支切换、生成提交信息、提交和推送走 [agent_workspace_api.rs](../../src-tauri/src/api/agent_workspace_api.rs)，交互细节见 [Agent 侧栏](./04-模型与提供商/Agent与ACP.md)。界面提交会执行 `git add -A`，核对范围时要包含未跟踪文件。提交成功后推送失败，应检查本地领先数和远程状态。

[工作树单测](../../src-tauri/src/api/worktree_api.rs)覆盖 Git 列表解析、命名冲突和复制路径约束。[侧栏测试](../../src/components/chat-sidebar/AgentWorkspacePanel.test.tsx)与实际 Git 验收分开。用临时仓库核对新建和已有分支、锁定会话的两种交接方式、单目录成员拒绝追加，以及分配失败后的回滚。
