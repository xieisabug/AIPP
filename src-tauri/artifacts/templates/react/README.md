# AIPP React 预览模板

AIPP 将用户代码写入 `src/UserComponent.tsx`。默认导出 React 组件，也兼容名为 `UserComponent` 的导出。可通过 `@/components/ui` 下的模块使用内置组件。使用 Tailwind CSS 4，`@/` 指向 `src/`。

在模板副本中运行 `bun install --frozen-lockfile` 和 `bun run dev`。预览只监听本机，桌面端按实例指定端口。AIPP 启动前会把 `artifacts/runtime/aipp-console.js` 复制到副本的 `public/` 下，用于收集预览错误。

修改依赖后用 Bun 和 pnpm 分别刷新锁文件。运行 `bun run type-check` 和 `bun run build` 检查默认示例。实际预览通过 Vite 转译用户组件，不要求用户代码先通过类型检查。
