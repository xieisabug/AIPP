import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { Suspense, lazy, useEffect, useMemo, useState } from "react";
import "./App.css";
import "./mobile/mobile.css";
import { useIsMobilePlatform } from "./hooks/use-platform";
import { useVisualViewportInsets } from "./hooks/useVisualViewportInsets";
import { ColdStartProvider, ColdStartSuspense } from "./hooks/useColdStartReveal";
import MobileShell from "./mobile/MobileShell";
import LoadingScreen from "./components/LoadingScreen";
import { Toaster } from "./components/ui/sonner.tsx";
import { ConfirmHost } from "./components/common/ConfirmHost";
import { installIconTooltips } from "./components/ui/iconTooltips";
import { startOfficeEditRunner } from "./services/officeEditRunner";

// Office 预览窗口只在打开时才需要，懒加载避免增加首屏体积
const OfficePreviewModal = lazy(() => import("./components/office/OfficePreviewModal"));
const ReleaseNotice = lazy(() => import("./components/ReleaseNotes"));

// 按需加载各个窗口，避免一次性打包全部页面导致移动端首屏加载过慢
const windowLoaders: Record<string, () => Promise<{ default: React.ComponentType<any> }>> = {
    cua_bar: () => import("./windows/CuaBarWindow"),
    cua_overlay: () => import("./windows/CuaOverlayWindow"),
    ...(import.meta.env.DEV ? {
        cua_test: () => import("./windows/CuaTestWindow"),
    } : {}),
    onboarding: () => import("./windows/OnboardingWindow"),
    ask: () => import("./windows/AskWindow"),
    config: () => import("./windows/ConfigWindow"),
    chat_ui: () => import("./windows/ChatUIWindow"),
    butler_experiment: () => import("./windows/ButlerExperimentWindow"),
    artifact_preview: () => import("./windows/ArtifactPreviewWindow"),
    plugin: () => import("./windows/PluginWindow"),
    schedule: () => import("./windows/ScheduleWindow"),
    artifact_collections: () => import("./windows/ArtifactCollectionsWindow"),
    artifact: () => import("./windows/ArtifactWindow"),
    sidebar: () => import("./windows/SidebarWindow"),
};

const COLD_START_WINDOW_LABELS = new Set(["chat_ui", "butler_experiment", "ask"]);

function resolveInitialWindowLabel(): string {
    try {
        const win = getCurrentWebviewWindow();
        if (win?.label) {
            return win.label;
        }
    } catch (err) {
        console.error("Failed to get current webview window label, fallback to chat_ui", err);
    }
    return "chat_ui";
}

function App() {
    const isMobilePlatform = useIsMobilePlatform();
    useEffect(installIconTooltips, []);
    useVisualViewportInsets(isMobilePlatform);
    const [winLabel] = useState<string>(resolveInitialWindowLabel);

    // 助手的 office_edit 在应用窗口里的 Office 组件中执行；任一窗口认领即可
    const cua = winLabel.startsWith("cua_");
    useEffect(() => {
        if (!cua) return startOfficeEditRunner();
    }, [cua]);

    const WindowComponent = useMemo(() => {
        const loader = windowLoaders[winLabel]
            ?? (winLabel.startsWith("cua_overlay_") ? windowLoaders.cua_overlay : undefined);
        return loader ? lazy(loader) : null;
    }, [winLabel]);

    const coldStartEnabled = isMobilePlatform || COLD_START_WINDOW_LABELS.has(winLabel);
    if (cua && WindowComponent) {
        return <Suspense fallback={null}><WindowComponent /></Suspense>;
    }

    return (
        <ColdStartProvider enabled={coldStartEnabled}>
            <ColdStartSuspense fallback={<LoadingScreen />}>{isMobilePlatform ? <MobileShell /> : WindowComponent ? <WindowComponent /> : <div>未知窗口类型: {winLabel}</div>}</ColdStartSuspense>
            <Suspense fallback={null}>
                <OfficePreviewModal />
            </Suspense>
            {!isMobilePlatform && COLD_START_WINDOW_LABELS.has(winLabel) && (
                <Suspense fallback={null}><ReleaseNotice /></Suspense>
            )}
            <Toaster richColors />
            <ConfirmHost />
        </ColdStartProvider>
    );
}

export default App;
