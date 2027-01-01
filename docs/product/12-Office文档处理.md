# Office 文档处理

| 入口 | 交给查看器的内容 | 输出 |
| --- | --- | --- |
| [打开附件](#office-附件预览) | Word、Excel 或 PowerPoint 文件 | 本机只读预览 |
| [选区交给助手](#office-选区交给-ai-修改330) | 原文定位、用户建议和本会话引用 | `office_edit` 返回新副本及后续修改用的引用 |
| [手动编辑](#office-编辑与另存副本331) | 用户在 BetterOffice 中的修改 | 另存副本 |

文件引用和操作权限由宿主核对，具体编辑由查看器执行。排查时把预览安装、选区定位、引用校验和副本落盘分开检查。

## Office 附件预览
- 可添加 .docx / .xlsx / .pptx 附件（桌面单个上限 32 MiB，Android 20 MiB），登记时校验 OOXML 结构，发送给普通模型时提取可读文字
- 点击输入框附件、消息里的 Office 附件或上下文列表中的 Office 文件，打开统一的只读预览窗口：Word 分页、Excel 切换工作表、PowerPoint 切换幻灯片
- 预览窗口右上角的操作只显示图标，鼠标悬停时显示操作名称。编辑时点击眼睛图标退出编辑，点击保存图标另存副本。
- 桌面聊天中，单击指向本机 .docx、.xlsx 或 .pptx 文件的链接即可打开预览。Ctrl+左键（macOS 也支持 Command+左键）用系统默认程序打开。
- Office 文件在本机预览。文件损坏、加密、超过大小限制或读取失败时，预览窗口会显示原因。单击聊天里的旧版 .doc/.xls/.ppt 链接会在文件管理器中定位该文件。
- 预览依赖「Office 文档预览」插件，首次预览时自动下载（约 42 MB）并显示进度

## Office 选区交给 AI 修改（#330）
- 在预览里选中内容：Word 拖选正文文字；Excel 拖选单元格区域（带工作表名与 A1 地址，最多附 50 行 × 20 列显示值）；PowerPoint 只读预览没有形状选择，以当前显示的幻灯片为选区
- 支持修改的会话预览底部常驻「AI 修改」。拖选后在鼠标松开的位置填写本处意见，点「确定」添加编号建议，点「取消」放弃。单个单元格、当前幻灯片或键盘选区也可用「给选区加建议」。点击建议查看或编辑，点叉删除，其他建议保留原编号。
- 可以只发总意见、只发若干建议或一起发送。填写总意见时附上文件正文，沿用 Office 附件文字提取的大小限制；只发建议时只附各处选区。同一条消息共用一个文件引用，请助手合并修改并生成一份副本。
- 预览从哪个会话打开就只发到那个会话（该会话不在当前窗口显示时不提供此入口）；未指明会话的入口（输入框附件、上下文列表）发到当前窗口正在显示的会话
- 发送时校验文件仍是打开预览时那一份（SHA-256 一致），不一致提示「文件已被修改」并可重新加载；通过后登记文件引用 `ofr_…`（`office_file_ref`，绑定会话），消息末尾附 `<officeselection refid=… file=… location=… excerpt=…>` 块：模型读块内完整原文，气泡只显示文件卡片（点击按引用打开文件）。发送不读取也不清空输入框里的草稿、附件与引用
- 助手用 `office_edit` 修改（见 [内置工具](#office-文档工具office_edit)），成功后对话里出现文件成果卡：文件名、格式、大小与「原文件未改动」，可预览、用外部应用打开、另存为；执行中、失败（附原因）、文件已删除都有明确状态，只有文件写好并登记后按钮才可用
- 成果卡就是这份副本唯一的记录（工具调用结果 + 引用表），不另建交付物中心；删除会话时一并删除它的副本目录

## Office 编辑与另存副本（#331）
- 预览窗口「编辑」进入 BetterOffice 编辑器（带工具栏），「另存副本」或 Ctrl/Cmd+S 保存；没有覆盖原文件的入口，未保存就退出或关闭会先确认
- 另存先说明格式限制（来自 #328 验证：Word 显示用开源字体代替但保留原字体名、宏/ActiveX 不可编辑；Excel 数据透视表/VBA/外部链接不可编辑；PowerPoint 动画与切换不播放但保留），不承诺完全无损
- 桌面：系统另存对话框，默认放在原文件旁边、名为「原名（副本）」并自动避开同名；原文件在应用数据目录（附件、AI 副本）时默认放到下载目录。写入先写同目录临时文件并落盘再重命名；手动编辑若选择原文件（含同卷改名、移动后仍为同一文件，或指向该文件的别名）则拒绝写入，保留编辑并提示重新选择。已通过工具预览打开并进入编辑的文档，不会因为预览链接在编辑期间过期而失去另存能力。其他目标已存在时返回 `target_exists`，界面二次确认「覆盖」后才替换。取消、无权限或文件被占用、磁盘空间不足、目录不存在都会说明原因，原文件与已有目标保持原样、不留临时文件
- Android：系统创建文档（SAF，不会覆盖同名文件），只有返回 `saved` 才提示「已保存到本地」；「分享」单独调起系统分享，提示结果需在目标应用确认；超过 32 MiB 明确拒绝
- 选区、编辑与 AI 修改需要插件 0.2.0（查看器协议 2）；只预览时 0.1.1 仍可用，用到这些功能时自动更新

## Office 文档工具（office_edit）
- 在「我的应用 → 操作工具 → 工具」中与 `edit_file` 一起管理，可单独启停。启用后对所有会话类型注入，动态加载模式下也直接可调用。工具免审核、自动运行，只读取用户交给助手的文件，结果写成新副本。
- AIPP 启动时登记此工具，实际编辑由 Office 预览插件执行。首次打开 Office 预览时，AIPP 会按需尝试安装插件；编辑需要启用支持编辑的插件版本。
- 参数：`ref`（用户消息 `<officeselection>` 里的引用号，或上一次结果的 `output_ref`，可在副本上继续改）、`edits`（1–50 步，全部成功才保存）、可选 `output_name`
- 步骤：Word `replace_text{find, replace, paragraph?}` / `replace_paragraph{paragraph, text}` / `insert_paragraphs_after{paragraph, paragraphs[]}`；Excel `set_cells{sheet, range, values}`（按输入方式写，`=` 开头为公式，引擎自动重算）；PowerPoint `replace_text{slide?, find, replace}`。不支持的步骤类型直接报 `unsupported_edit` 并列出可用类型
- 只认本会话的引用（其他会话的引用按不存在处理），不接受文件路径；源文件指纹与登记时不一致报 `stale_reference`，不修改任何文件。定位用原文：找不到、出现多次（`ambiguous_target`）、原文对不上都拒绝，不猜位置；替换文字沿用原位置格式
- 执行在应用窗口里完成：广播 `office-edit-request`，任一窗口 `claim_office_edit_job` 认领（只有一个能认领），读取任务源字节，在隐藏的查看器 iframe 里用 BetterOffice `applyEdits`（`expectVersion` 守卫）修改并保存，字节交回后端；15 秒内无窗口认领报 `no_window`，5 分钟未完成报 `timeout`
- 后端校验 OOXML 与格式后原子写入 `<应用数据>/office_outputs/<会话>/<引用号>/原名（AI 修改）.ext`，登记产物引用后返回 `output_ref`、文件名、大小、SHA-256；原文件从不改动

## Office 文档预览插件
- 官方插件 `office-preview-plugin`（BetterOffice 0.5.1，Apache-2.0；内置简中与拉丁开源字体，OFL-1.1），zip 约 42 MB，不打入主安装包
- 两种安装方式：插件中心手动安装；或首次预览 Office 文件时由预览界面自动下载安装（`install_office_preview_plugin`），通过 `plugin_install_progress` 事件显示下载/校验/解压进度，完成后自动开始预览。多个预览同时触发时只下载一次；失败后 60 秒内不自动重试，界面提供「重新下载」
- 用户在插件中心停用后，预览界面提示「启用并预览」，不会自动重新启用
- `plugin.json` 的 `runtime.type` 为 `viewer`：宿主窗口不注入插件脚本（`dist/main.js` 仅为占位入口），全部代码只在 `aipp-office://` iframe 中运行；移动端兼容检查把 `viewer` 视同 `js`
- 查看器从 `aipp-office://` 协议加载插件内 `dist/viewer`（同源 Worker + WASM，严格 CSP，不访问外网）；宿主经 `read_authorized_office_file` 读取已授权文件的原始字节（二进制 IPC，不经 base64）后用 postMessage 转交，过期渲染结果按 requestId 丢弃
- 下载地址与 SHA-256 由 aipp-helper `/api/plugins` 下发；目录不可达时回退到固定 GitHub Release 地址。单个插件可用 `plugin-<code>-v<版本>` 标签单独发布
- 0.2.0 起查看器协议为 2（`viewer-ready` 带 `protocol`）：`view` 模式上报选区（`aipp-office:selection`，只含工作表名/A1、幻灯片序号、原文等稳定定位，不含会话级 id），`edit` 模式手动编辑（`dirty`、宿主发 `save-request` 取字节、Ctrl+S 转 `save-shortcut`），`job` 模式执行 `office_edit` 的修改任务（`edit-job` → `edit-result`）。宿主要求：预览 ≥ 0.1.1（`OFFICE_PLUGIN_REQUIRED_VERSION`），选区/编辑/AI 修改 ≥ 0.3.0（`OFFICE_PLUGIN_EDIT_VERSION`，状态字段 `editSupported`，`install_office_preview_plugin` 传 `requireEdit` 时一并更新）

- 0.3.0 查看器协议为 3。拖选结束后 `selection` 附 iframe 内的鼠标坐标。宿主将其换算为弹窗位置，保存各处建议和总意见。翻页等自动选区变动只更新当前选区。

## 实现与回归

- [引用登记](../../src-tauri/src/db/office_refs.rs)和[工具调用](../../src-tauri/src/mcp/builtin_mcp/office.rs)核对会话与文件指纹。跨会话使用引用应被拒绝，登记后修改原文件应得到 `stale_reference`。
- [执行窗口](../../src/services/officeEditRunner.ts)认领同一次编辑请求。多窗口下核对只有一份结果，原文件保持不变。
- [手动另存](../../src-tauri/src/api/office_save.rs)检查同名文件冲突、用户取消和写入失败。分别打开原文与副本核对内容。
