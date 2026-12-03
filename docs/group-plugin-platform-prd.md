# 群应用：管家群聊插件能力设计

需求：#378（群事项）、#386（加精）、#387（接龙）、#388（已读回执），均源自 #352。本文先评估这几项需求，再给出插件系统需要补的宿主能力，最后排期。

## 一、现状

以下能力已经存在，可以直接用：

| 能力 | 现状 | 位置 |
|---|---|---|
| 群消息操作 | 群公开消息的悬停栏和右键菜单已显示插件的 `conversation.message-actions`，上下文带 `groupId`、`groupMessageSeq`、`sourceMessageId` | `ButlerGroupMessageRow.tsx:91`、`usePluginMessageActions.tsx` |
| 跳回原消息 | 按群序号跳转并高亮；`butler-proactive-open` 事件可从外部定位到群和序号；序号早于已加载页时会自动加载附近消息 | `ButlerGroupTranscript.tsx:337`、`ButlerGroupChat.tsx:117` |
| 稳定消息身份 | `butler_group_position.uid` 跨设备稳定。本机 `seq` 只在本机有效，同一条消息在两台设备上可能不同 | `db/butler_group.rs:152`、`sync/butler.rs:577` |
| 逐条消息标注 | 表情回应：操作日志表 + 取最新修订的视图，已跨设备同步，并通过 `reaction_feedback` 送达成员 | `db/butler_group_reactions.rs` |
| 事项跟踪 | `butler_proactive_item`：有负责助手、跟踪摘要、来源群消息、修订号，已同步，有“查看原话” | `proactive/schema.sql:20` |
| 群成员专用工具 | `read_group_history` / `react_to_group_message` 等，只在群成员会话注入 | `templates.rs:110` |

插件系统需要补的能力：

1. **身份**：插件拿不到消息 `uid`，只能拿到本机 `seq`。用户消息的 `messageId` 是 `-seq`，成员消息的是成员执行会话里的消息号，同一个参数的含义不一致。
2. **界面位置**：群聊侧栏没有传 `pluginList`，`conversation.sidebar` 在群里不显示，上下文也没有 `groupId`。消息行上没有位置给插件显示标记（徽标）。群聊记录里也没有位置给插件显示卡片，消息类型只允许 `message/notice/error`。
3. **数据**：`PluginData` 和插件私有 SQLite 只存在本机、不同步，没有变更事件，删群时不清理。`PluginData` 的唯一性靠代码，没有唯一索引。
4. **模型工具**：JS 插件不能提供给模型调用的工具。快捷命令（bang）只在用户发送前展开。
5. **刷新**：隔离运行（QuickJS）的插件界面是一次性渲染，点击后无法刷新，也没有输入控件。
6. **按群启用**：插件只有全局开关，满足不了“按需启用”。

## 二、需求评估

### #378 群事项：建议改范围，不做成独立存储的插件

需求本身有价值：群聊是派活的地方，“这件事谁在跟、做到哪、交付在哪”确实需要沉淀。但按现在的写法做（插件自带一套事项存储），会产生第四套跟踪概念，和以下三套重复：

- 主动整理的事项（`butler_proactive_item`）：已有负责人、跟踪摘要、来源群消息、同步和“查看原话”。
- 管家独立任务（派发与交付）。
- 成员规划（群聊侧栏的待办）。

用户会面对两个“事项”列表，模型也会在 `proactive_track` 和插件工具之间犹豫。

建议：#378 改为**“从群消息登记到现有事项”**。宿主提供事项能力（见第三节 3.5），插件只提供入口（消息操作“跟进这件事”和本群事项列表）。现有事项表需要补两样：交付结果引用（消息 uid、Artifact、文件），以及群成员可用的进展更新工具。优先级排在 #386、#387 之后。

至于“关闭插件后 @群主、问答、审批仍可用”：这几项都是宿主内置功能，本来就不依赖插件，只需要在验收时回归一次。

### #386 加精：作为试点

依赖最少：消息操作（已有）、消息标记（缺）、本群列表（缺）、按 uid 存储且同步（缺）、跳回（已有）。用它把第一阶段的宿主能力完整走一遍。

### #387 接龙：价值最高，难度也最高

需要三样新东西：群聊记录里能实时更新的卡片、成员可调用的“提交答复”工具、每个成员一份且可以覆盖更新的数据。被点名的成员由卡片消息里的 @ 触发，沿用现有调度，不另写一条唤醒链路。飞书侧先显示文字版卡片和结束汇总。

### #388 已读回执：主要是宿主工作

插件只提供入口和展示，难点在宿主的数据准确性。现状有四处不满足验收：

- 只有每个成员一条水位线（`delivered_through`），没有逐条消息的记录。
- `format_input` 省略的积压消息也会推进水位线，违反验收第 3 条。
- 原生插话（steer）成功后立即确认，没有等执行输出（`write_live_text`）。
- 移出成员只把 `active` 置 0，没有记录离开的位置，无法判断“发出时有权看到”。

如果不先改宿主数据，只做插件，统计出来的数字是错的。需求价值中等，主要用于排查“我的插话成员收到没有”。建议排最后。

## 三、宿主能力设计

总体原则：插件声明能力，宿主负责存储、同步、渲染容器、权限和清理，插件只提供界面和规则。性能敏感的路径（虚拟列表的每一行）不调用插件代码。

### 3.1 群应用：按群启用

- `plugin.json` 新增 `contributions.groupApp`，包含 `{ id, title, description, icon }`。声明了它的插件出现在「群聊信息 → 群应用」页，可以按群开关，默认关闭。
- 启用状态存在 `butler_group_app(group_id, plugin_code, enabled, revision)`，跟群同步。
- 插件全局停用，或在本群关闭时：专属入口隐藏，模型工具不注入，数据保留。删群时数据随群删除。
- 宿主内置功能（@群主、问答、审批、表情回应）不受影响。

### 3.2 群上下文与稳定身份

所有群相关的插件上下文统一使用 `GroupContext`：

```ts
interface GroupContext {
  groupId: number;          // 本机，仅用于调用宿主接口
  groupUid: string;         // 群父会话的同步身份
  members: { assistantId: number; assistantUid: string; name: string; active: boolean }[];
}
interface GroupMessageRef {
  messageUid: string;       // butler_group_position.uid，插件数据一律以它为键
  seq: number;              // 本机，仅用于跳转
  sender: { kind: "user" | "member" | "system"; assistantUid?: string; name: string };
  kind: "message" | "notice" | "error" | "card";
  excerpt: string;          // 可见正文摘要（已去掉 aipp_turn_context）
}
```

- 消息操作的上下文在现有字段基础上新增 `group: GroupContext` 和 `message: GroupMessageRef`，旧字段保留。
- 新增宿主接口：`systemApi.group.get(groupId)`、`group.messages.byUid(groupId, uids[])`、`group.locate(groupId, messageUid)`。`locate` 由宿主把 uid 换算成本机 seq，打开群并高亮。
- 隔离运行的插件同样能拿到 `messageUid`，但拿不到 `sourceMessageId`。

### 3.3 群插件记录：同步存储

照搬表情回应的模型：操作日志加上取最新的视图。

```sql
butler_group_plugin_record(
  id INTEGER PRIMARY KEY, operation_id TEXT UNIQUE,
  group_id INTEGER REFERENCES butler_chat_group(id) ON DELETE CASCADE,
  plugin_code TEXT, collection TEXT, record_key TEXT,
  message_id INTEGER REFERENCES butler_chat_group_message(id) ON DELETE SET NULL, -- 可选，关联来源消息
  author_kind TEXT, author_assistant_id INTEGER,
  data TEXT /* JSON，≤16KB */, deleted INTEGER, revision INTEGER, updated_at TEXT)
-- 视图：每个 (group, plugin, collection, record_key) 取最新修订
```

- 接口：`systemApi.group.records.list(groupId, collection, filter?)`、`.put(groupId, collection, key, data, { messageUid? })`、`.remove(...)`。只能读写自己插件的记录。
- 天然满足的验收项：
  - 同一个键反复写入只更新、不新增（#386 重复加精、#387 同一成员重复提交）。
  - 不同的键并发写入互不覆盖（#387 多位成员同时提交）。
  - 跨设备同步时只追加操作，不需要合并。
- 写入后宿主广播 `butler_group_plugin_records_changed { groupId, pluginCode, collection }`。
- 同步：新增同步类型 `conversation.group_plugin_record`，`message_id` 和表情回应一样，经外键映射到稳定身份。
- 新增权限 `group.records`。旧的 `PluginData` 不动，仍作本机键值存储使用。

### 3.4 界面位置

| 位置 | 用途 | 渲染方式 |
|---|---|---|
| `group.message-actions` | 加精、发起跟进、查看已读 | 声明式 `{id, title, icon, when, command}`，点击后调用 `onCommand(command, ctx)`；旧的 `renderAction` 继续兼容 |
| `group.message-decorations` | 精华标记、“已读 3/4”、事项标签 | **不调用插件代码**：插件声明“记录集合 → 标记”的映射（如 `essence` 集合里有该消息 → 显示「精华」），由宿主按记录直接渲染，虚拟列表的性能不受影响 |
| `group.sidebar` | 本群精华、本群事项、接龙列表 | `ChatSidebar` 中的插件分区，`renderView(viewId, ctx)`，`ctx` 带 `GroupContext` |
| `group.composer-actions` | 发起接龙 | `InputArea` 新增的能力属性，群聊传入；私聊不传 |
| `group.card` | 接龙卡 | 见 3.6 |

**刷新约定**：宿主在相关记录变更后重新调用 `renderView` / `renderCard`。插件界面写成“记录 → 界面”的纯函数，隔离运行的插件不需要状态也能实时更新。

**表单**：`systemApi.ui.form(schema)` 由宿主弹出对话框，字段类型包括 `text`、`textarea`、`members`（本群成员多选，含“所有人”）、`select`、`date`，返回填写的值。这样解决了隔离运行环境没有输入控件的问题，也和助手表单字段的声明方式一致。

### 3.5 宿主事项能力（供 #378 使用）

不新建事项表，扩展现有的 `butler_proactive_item`：

- 新增 `kind = 'group_item'`（手动登记），并新增交付结果字段 `deliverables`（JSON 数组，元素是消息 uid、Artifact、文件引用之一）。
- 插件接口：`systemApi.group.items.create/update/list`，需要权限 `group.items`。写入沿用 `proactive/tools.rs` 的修订号校验。
- 主动整理的巡检照常读取这些事项，可以提醒负责人和用户。主动整理中心与群侧栏展示的是同一份数据。

### 3.6 卡片消息（供 #387 使用）

- 群消息类型新增 `card`。存储字段：`body` 存文字版（供成员输入、飞书、搜索和摘要使用），新增 `card_ref = { pluginCode, cardType, recordCollection, recordKey }`。
- 卡片状态不放在消息里，存在 3.3 的记录中。卡片随记录变更实时更新，消息本身不改。
- 渲染：`renderCard(cardType, { group, message, records })`。插件未启用或渲染失败时显示 `body` 文字版。
- 发送：`systemApi.group.postCard(groupId, { cardType, body, mentions, recordKey })`，权限 `group.post`。宿主以“用户发起”的身份写入，`mentions` 走现有的 @ 调度，被点名的成员按正常回合收到文字版。
- 成员看到的是文字版加提示，例如“【接龙】上线阻塞是什么？请用 group_relay_submit 提交，接龙号 R-xxxx”。
- 飞书：发送时发文字版卡片。插件可以提供 `toFeishuText(records)`，结束时补发汇总。卡片按钮回调第一版不做。

### 3.7 插件提供的成员工具（供 #387、#378 使用）

```json
"agentTools": [{
  "name": "group_relay_submit",
  "description": "提交或更新你在某个接龙里的答复",
  "inputSchema": { "type": "object", "properties": { "relay": {"type":"string"}, "answer": {"type":"string"} }, "required": ["relay","answer"] },
  "scope": "group-member",
  "handler": { "kind": "recordPut", "collection": "relay:{relay}", "key": "{caller.assistantUid}",
               "data": { "answer": "{answer}" }, "guard": { "record": "relay-meta:{relay}", "field": "status", "equals": "open", "callerIn": "participants" } }
}]
```

- **默认采用声明式处理**，由 Rust 直接执行：只能写本插件在当前群的记录，键可以绑定调用者身份（防止成员替别人提交），`guard` 用于检查接龙仍在进行、调用者在名单里。这样不依赖窗口，飞书触发或窗口隐藏时也能执行，并且有审计记录。工具会自动通过审核，因为它的影响范围只是本插件在本群的数据。
- 进阶处理 `kind: "hook"` 交给 JS 插件，沿用现有的 Hook 总线和超时策略。第一版不开放给隔离运行的第三方插件。
- 注入条件：只在群成员会话、且插件在该群启用时注入。工具清单在会话内保持稳定，不随接龙开始或结束增删，避免破坏提示词缓存。
- 接入点：`templates.rs::is_group_member_tool` 的判断改为“内置工具 + 已启用群应用的工具”，`butler_peer.rs` 的分发、`tool_review.rs` 的免审都走同一个注册表，不逐个硬编码。

### 3.8 已读回执（供 #388 使用，宿主数据改造）

1. **记录实际送达的消息**：`start_turn` 在回合上记录 `input_uids`，即 `format_input` 实际展开的消息，不含被省略的积压消息。
2. **确认送达时写回执**：`confirm_delivery` 为这些消息写入 `butler_group_receipt(message_id, assistant_id, turn_id, confirmed_at)`。`read_group_history` 的结果如果随后有执行输出，也算已读。
3. **插话**：`write_live_text` 不再在 steer 成功时确认，改为等该回合产生执行输出后确认，规则和 `received_input` 一致。
4. **可见范围**：成员行新增 `left_seq`，移出时记录。一条消息的统计对象是满足 `joined_after < seq` 且（`left_seq` 为空或 `left_seq > seq`）的成员。
5. 回执表经外键跟随消息同步，与 `butler_read_group_reply` 的做法相同。
6. 插件接口：`systemApi.group.receipts(groupId, messageUid)`，返回 `{ eligible, confirmed, pending }`，需要权限 `group.receipts.read`。宿主数据改完之前不开放这个接口。

## 四、排期

| 阶段 | 宿主 | 插件 | 验收 |
|---|---|---|---|
| P1 | 3.1 群应用、3.2 身份与定位、3.3 记录存储、3.4 中的 message-actions / decorations / sidebar | #386 加精 | #386 全部验收，并检查跨设备加精不重复 |
| P2 | 3.4 的 composer-actions 与表单、3.6 卡片、3.7 声明式工具 | #387 接龙 | #387 全部验收，多成员并发提交、成员不能替别人提交 |
| P3 | 3.8 回执数据改造 | #388 已读 | #388 全部验收 |
| P4 | 3.5 事项能力 | #378 群事项（改范围后） | 登记、更新、交付、跳回，主动整理中心与群侧栏数据一致 |

P1 完成后，插件作者文档（官方 Skill `developing-aipp-plugins`）和 `docs/product/10-插件系统.md` 同步补充“群应用”一节。新能力都需要提高 `minAippVersion`。

## 五、待决定

1. #378 是否同意改为基于现有事项（3.5）实现，还是保留为独立插件？
2. 群应用默认关闭、按群启用，是否符合预期？另一种做法是插件全局启用后所有群默认可用。
3. 第一版是否只开放给官方插件（非隔离运行）？第三方隔离插件需要额外验证表单和重新渲染的路径。
