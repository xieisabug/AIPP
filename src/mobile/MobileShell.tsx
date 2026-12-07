import { lazy, Suspense, useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { toast } from "sonner";
import LoadingScreen from "../components/LoadingScreen";
import { useColdStartHolding } from "../hooks/useColdStartReveal";
import { useMobileResume } from "../hooks/useMobileResume";
import {
    MOBILE_INCOMING_INTENT_EVENT,
    markMobileWebViewReady,
    setBackGestureInterceptEnabled,
    takePendingMobileIntents,
} from "../services/mobileNativeService";
import { isKeyboardCompact, isKeyboardOpen } from "./keyboardViewport";
import {
    enqueueMobileConversationTarget,
    enqueueMobileNewChat,
    enqueueMobileShare,
} from "./mobileIntentQueue";
import {
    cancelMobileConfigNavigation,
    hasMobileBackHandlers,
    isMobileRoute,
    MobilePreview,
    MobileRoute,
    navigateMobile,
    navigateMobileConfig,
    runMobileBackHandlers,
    subscribeMobileBackHandlersChanged,
} from "./navigation";

const Chat = lazy(() => import("./MobileEnvironmentChat"));
const Config = lazy(() => import("../windows/ConfigWindow"));
const Collections = lazy(() => import("./MobileCollections"));
const Preview = lazy(() => import("./MobileArtifactPreview"));

const OPEN_PANEL_SELECTOR =
    '[role="dialog"][data-state="open"], [role="alertdialog"][data-state="open"], [role="menu"][data-state="open"], [role="listbox"][data-state="open"], [data-mobile-panel]';

declare global {
    interface Window { __aippMobileBack?: () => boolean }
}

function hasVisibleOpenPanel(): boolean {
    const panels = document.querySelectorAll<HTMLElement>(OPEN_PANEL_SELECTOR);
    return Array.from(panels).some((node) => node.getClientRects().length > 0);
}

/** Keep visited pages mounted: streams, drafts and unsaved forms belong to the session. */
export default function MobileShell() {
    const [stack, setStack] = useState<MobileRoute[]>(["chat_ui"]);
    const [visited, setVisited] = useState<MobileRoute[]>(["chat_ui"]);
    const [preview, setPreview] = useState<MobilePreview | null>(null);
    const shellRef = useRef<HTMLDivElement>(null);
    const stackRef = useRef(stack);
    const keyboardOpenRef = useRef(false);
    const lastInterceptRef = useRef<boolean | null>(null);
    const handledIntentIdsRef = useRef<Set<string>>(new Set());
    const pageRefs = useRef(new Map<MobileRoute, HTMLDivElement>());
    const positions = useRef(new Map<MobileRoute, { element: HTMLElement; top: number; left: number }[]>());
    const capturePosition = () => {
        const route = stackRef.current.at(-1)!;
        const page = pageRefs.current.get(route);
        if (page) positions.current.set(route, Array.from(page.querySelectorAll<HTMLElement>("*")).filter(element => element.scrollHeight > element.clientHeight || element.scrollWidth > element.clientWidth).map(element => ({ element, top: element.scrollTop, left: element.scrollLeft })));
    };
    stackRef.current = stack;

    const syncPredictiveBackState = useCallback(() => {
        const currentRoute = stackRef.current.at(-1) ?? "chat_ui";
        const canConsume =
            stackRef.current.length > 1 ||
            keyboardOpenRef.current ||
            hasVisibleOpenPanel() ||
            hasMobileBackHandlers(currentRoute);
        if (lastInterceptRef.current !== canConsume) {
            lastInterceptRef.current = canConsume;
            void setBackGestureInterceptEnabled(canConsume);
        }
    }, []);

    // Release Android 12+ SplashScreen as soon as MobileShell paints its first frame (#257).
    useEffect(() => {
        const frame = requestAnimationFrame(() => {
            void markMobileWebViewReady();
        });
        return () => cancelAnimationFrame(frame);
    }, []);

    // Unified Android incoming intent consumer (#251 notification tap, #253 share, #257 shortcuts).
    const drainIncomingIntents = useCallback(async () => {
        try {
            const intents = await takePendingMobileIntents();
            for (const intent of intents) {
                if (!intent?.intentId || handledIntentIdsRef.current.has(intent.intentId)) {
                    continue;
                }
                handledIntentIdsRef.current.add(intent.intentId);
                if (handledIntentIdsRef.current.size > 200) {
                    const first = handledIntentIdsRef.current.values().next().value;
                    if (first) handledIntentIdsRef.current.delete(first);
                }

                switch (intent.kind) {
                    case "open_conversation":
                        navigateMobile("chat_ui");
                        enqueueMobileConversationTarget({
                            intentId: intent.intentId,
                            conversationId: intent.conversationId,
                            notificationKind: intent.notificationKind,
                        });
                        break;
                    case "shortcut":
                        if (intent.target === "new_chat") {
                            navigateMobile("chat_ui");
                            enqueueMobileNewChat();
                        } else if (intent.target === "collections") {
                            navigateMobile("collections");
                        } else if (intent.target === "tasks") {
                            navigateMobileConfig("mobile-tasks");
                        }
                        break;
                    case "share":
                        navigateMobile("chat_ui");
                        enqueueMobileShare({
                            phase: "complete",
                            intentId: intent.intentId,
                            text: intent.text ?? "",
                            subject: intent.subject ?? "",
                            pendingItems: [],
                            files: Array.isArray(intent.files) ? intent.files : [],
                            errors: Array.isArray(intent.errors) ? intent.errors : [],
                            unsupportedMimeTypes: Array.isArray(intent.unsupportedMimeTypes)
                                ? intent.unsupportedMimeTypes
                                : [],
                        });
                        break;
                    case "share_start":
                        navigateMobile("chat_ui");
                        enqueueMobileShare({
                            phase: "start",
                            intentId: intent.intentId,
                            batchId: intent.batchId,
                            text: intent.text ?? "",
                            subject: intent.subject ?? "",
                            pendingItems: Array.isArray(intent.pendingItems) ? intent.pendingItems : [],
                            files: [],
                            errors: [],
                            unsupportedMimeTypes: [],
                        });
                        break;
                    case "share_ready":
                        navigateMobile("chat_ui");
                        enqueueMobileShare({
                            phase: "ready",
                            intentId: intent.intentId,
                            batchId: intent.batchId,
                            text: "",
                            subject: "",
                            pendingItems: [],
                            files: Array.isArray(intent.files) ? intent.files : [],
                            errors: Array.isArray(intent.errors) ? intent.errors : [],
                            unsupportedMimeTypes: Array.isArray(intent.unsupportedMimeTypes)
                                ? intent.unsupportedMimeTypes
                                : [],
                        });
                        break;
                    case "invalid":
                        toast.error(intent.reason || "不支持的快捷入口或分享内容");
                        break;
                }
            }
        } catch (error) {
            console.warn("[MobileShell] failed to drain incoming intents:", error);
        }
    }, []);

    useEffect(() => {
        void drainIncomingIntents();
        const onIncomingIntent = () => {
            void drainIncomingIntents();
        };
        window.addEventListener(MOBILE_INCOMING_INTENT_EVENT, onIncomingIntent);
        return () => {
            window.removeEventListener(MOBILE_INCOMING_INTENT_EVENT, onIncomingIntent);
        };
    }, [drainIncomingIntents]);

    useMobileResume(() => {
        void drainIncomingIntents();
    }, "mobile-shell-intents");

    useEffect(() => {
        // Add a stricter mobile frame policy without relaxing the app's CSP.
        // In particular, component frames must not navigate to local services.
        const framePolicy = document.createElement("meta");
        framePolicy.httpEquiv = "Content-Security-Policy";
        framePolicy.content = "frame-src 'self' aipp-office: http://aipp-office.localhost aipp-preview: http://aipp-preview.localhost";
        document.head.append(framePolicy);
        const navigate = (event: Event) => {
            const route = (event as CustomEvent).detail;
            if (!isMobileRoute(route)) return;
            capturePosition();
            setVisited(previous => previous.includes(route) ? previous : [...previous, route]);
            const previous = stackRef.current;
            stackRef.current = route === "chat_ui" ? ["chat_ui"] : previous.at(-1) === route ? previous : [...previous, route];
            setStack(stackRef.current);
            syncPredictiveBackState();
        };
        window.addEventListener("aipp:mobile-navigate", navigate);
        const showPreview = (event: Event) => {
            const detail = (event as CustomEvent<MobilePreview>).detail;
            if (!detail || typeof detail.language !== "string" || typeof detail.code !== "string") return;
            setPreview(previous => previous?.language === detail.language && previous.code === detail.code && previous.title === detail.title && previous.collectionId === detail.collectionId && previous.conversationId === detail.conversationId ? previous : detail);
            navigate(new CustomEvent("aipp:mobile-navigate", { detail: "preview" }));
        };
        window.addEventListener("aipp:mobile-preview", showPreview);
        const pop = () => {
            if (stackRef.current.length <= 1) return false;
            if (stackRef.current.at(-1) === "config") cancelMobileConfigNavigation();
            capturePosition();
            stackRef.current = stackRef.current.slice(0, -1);
            setStack(stackRef.current);
            syncPredictiveBackState();
            return true;
        };
        const popPage = () => { pop(); };
        window.addEventListener("aipp:mobile-pop", popPage);
        window.__aippMobileBack = () => {
            // Radix Popover/Dialog/Sheet use role=dialog; Select uses role=listbox; menus use role=menu.
            // Radix DismissableLayer handles Escape on the document (capture), so a bubbling event closes the top layer.
            const panels = document.querySelectorAll<HTMLElement>(OPEN_PANEL_SELECTOR);
            const panel = Array.from(panels).filter(node => node.getClientRects().length > 0).at(-1);
            if (panel) {
                panel.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", code: "Escape", bubbles: true }));
                return true;
            }
            if (runMobileBackHandlers(stackRef.current.at(-1)!)) return true;
            if (stackRef.current.length <= 1) return false;
            return pop();
        };
        const unsubscribeHandlers = subscribeMobileBackHandlersChanged(syncPredictiveBackState);
        const observer = new MutationObserver(() => {
            syncPredictiveBackState();
        });
        observer.observe(document.body, {
            subtree: true,
            childList: true,
            attributes: true,
            attributeFilter: ["data-state", "data-mobile-panel", "hidden"],
        });
        syncPredictiveBackState();
        return () => {
            framePolicy.remove();
            observer.disconnect();
            unsubscribeHandlers();
            window.removeEventListener("aipp:mobile-navigate", navigate);
            window.removeEventListener("aipp:mobile-preview", showPreview);
            window.removeEventListener("aipp:mobile-pop", popPage);
            delete window.__aippMobileBack;
        };
    }, [syncPredictiveBackState]);

    // Android WebView can pan the visual viewport instead of resizing the layout viewport
    // when the IME opens. Keep the mobile shell inside the visible viewport in that case.
    // Owner decision: MobileShell owns viewport geometry (height + translateY). While the
    // shell transform is active, force --aipp-keyboard-inset-bottom to 0 on the shell so
    // chat composer / sticky footers do not double-lift. Document-level CSS var remains
    // for pages that are not under an active shell keyboard offset.
    useEffect(() => {
        const viewport = window.visualViewport;
        const shell = shellRef.current;
        if (!viewport || !shell) return;
        const update = () => {
            const keyboardOpen = isKeyboardOpen(window.innerHeight, viewport.height);
            keyboardOpenRef.current = keyboardOpen;
            shell.style.height = keyboardOpen ? `${viewport.height}px` : "";
            shell.style.transform = keyboardOpen ? `translateY(${viewport.offsetTop}px)` : "";
            if (keyboardOpen) {
                shell.style.setProperty("--aipp-keyboard-inset-bottom", "0px");
                shell.dataset.aippShellKeyboardOffset = "true";
            } else {
                shell.style.removeProperty("--aipp-keyboard-inset-bottom");
                delete shell.dataset.aippShellKeyboardOffset;
            }
            if (isKeyboardCompact(window.innerHeight, viewport.height)) {
                shell.dataset.aippKeyboardCompact = "true";
            } else {
                delete shell.dataset.aippKeyboardCompact;
            }
            syncPredictiveBackState();
        };
        viewport.addEventListener("resize", update);
        viewport.addEventListener("scroll", update);
        update();
        return () => {
            viewport.removeEventListener("resize", update);
            viewport.removeEventListener("scroll", update);
            shell.style.removeProperty("--aipp-keyboard-inset-bottom");
            delete shell.dataset.aippShellKeyboardOffset;
            delete shell.dataset.aippKeyboardCompact;
        };
    }, [syncPredictiveBackState]);
    const curtainHolding = useColdStartHolding();
    const current = stack.at(-1);
    useLayoutEffect(() => {
        const restore = () => positions.current.get(current!)?.forEach(({ element, top, left }) => {
            element.scrollTop = top; element.scrollLeft = left;
        });
        restore();
        const frame = requestAnimationFrame(restore);
        return () => cancelAnimationFrame(frame);
    }, [current]);
    useEffect(() => {
        syncPredictiveBackState();
    }, [current, syncPredictiveBackState]);
    return <div ref={shellRef} className="h-screen overflow-hidden" data-aipp-mobile-shell>
        {visited.map(route => <div key={route} ref={element => { if (element) pageRefs.current.set(route, element); else pageRefs.current.delete(route); }} hidden={current !== route} className="h-full">
            <Suspense fallback={route === "chat_ui" && curtainHolding ? null : <LoadingScreen title={route === "chat_ui" ? "正在准备你的 AI 助手" : "正在打开页面"} />}>
                {route === "chat_ui" ? <Chat /> : route === "config" ? <Config /> : route === "collections" ? <Collections /> : preview && <Preview preview={preview} />}
            </Suspense>
        </div>)}
    </div>;
}
