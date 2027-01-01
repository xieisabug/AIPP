import { Component, lazy, Suspense, type ComponentType, type ReactNode } from "react";
import { Card, CardContent } from "@/components/ui/card";

const UserComponent = lazy(async () => {
  // Older artifacts can export a named component instead of a default export.
  const module: { default?: ComponentType; UserComponent?: ComponentType } = await import("./UserComponent");
  const component = module.default ?? module.UserComponent;
  if (!component) throw new Error("请默认导出组件，或导出名为 UserComponent 的组件。");
  return { default: component };
});

class PreviewBoundary extends Component<{ children: ReactNode }> {
  state = { error: "" };

  static getDerivedStateFromError(error: unknown) {
    return { error: error instanceof Error ? error.message || error.name : String(error) || "未知错误" };
  }

  componentDidCatch(error: unknown) {
    console.error("组件预览失败", error);
  }

  render() {
    if (!this.state.error) return this.props.children;
    return (
      <Card role="alert" className="bg-red-50 border-red-200">
        <CardContent className="text-center text-red-600">
          <h1 className="font-bold mb-2">组件预览失败</h1>
          <p className="break-words">{this.state.error}</p>
        </CardContent>
      </Card>
    );
  }
}

export function App() {
  return (
    <div className="container mx-auto p-4 sm:p-8">
      <div className="component-preview">
        <PreviewBoundary>
          <Suspense fallback={<p role="status" className="text-center">加载组件中…</p>}>
            <UserComponent />
          </Suspense>
        </PreviewBoundary>
      </div>
    </div>
  );
}

export default App;
