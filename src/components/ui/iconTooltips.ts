const SHOW_DELAY = 200;
const SKIP_DELAY = 300;
const GAP = 6;

function iconTarget(target: EventTarget | null): Element | null {
    if (!(target instanceof Element)) return null;
    const node = target.closest(
        '[title], .aipp-icon-button, button[aria-label], [role="button"][aria-label], [role="menuitem"][aria-label], [role="img"][aria-label]',
    );
    if (!node || node.matches("iframe, input, textarea, select")) return null;
    if (node.closest('[data-slot="tooltip-trigger"], [data-slot="hover-card-trigger"]')) return null;
    if (node.matches('.aipp-icon-button, [role="img"]')) return node;

    // 包括没有使用 Button 的图标、状态点和带快捷键的图文操作。纯文本截断仍用原有提示。
    if (!node.textContent?.trim() || node.matches('[role="menuitem"][title]')) return node;
    if (node.hasAttribute("title") && node.querySelector('svg, img, [role="img"]')) return node;
    return null;
}

function position(tip: HTMLElement, anchor: Element) {
    const rect = anchor.getBoundingClientRect();
    // 56px 高的实时协助浮条中，为长说明预留换行空间。
    if (innerHeight <= 80) {
        const available = Math.max(rect.left, innerWidth - rect.right) - 2 * GAP;
        tip.style.maxWidth = `${Math.max(39, available)}px`;
        if (tip.scrollHeight > tip.clientHeight) tip.style.maxWidth = "";
    } else {
        tip.style.maxWidth = "";
    }
    const { width, height } = tip.getBoundingClientRect();
    let left = rect.left + (rect.width - width) / 2;
    let top = rect.top - height - GAP;
    if (top < GAP) {
        top = rect.bottom + GAP;
        // 实时协助浮条等矮窗口上下都放不下时，优先使用空间较多的一侧。
        if (top + height > innerHeight - GAP) {
            left = rect.left > innerWidth - rect.right ? rect.left - width - GAP : rect.right + GAP;
            top = rect.top + (rect.height - height) / 2;
        }
    }
    tip.style.left = `${Math.max(GAP, Math.min(left, innerWidth - width - GAP))}px`;
    tip.style.top = `${Math.max(GAP, Math.min(top, innerHeight - height - GAP))}px`;
}

/** 每个窗口只挂一个提示层。通过事件委托同时覆盖长消息列表、Portal 和插件插入的按钮。 */
export function installIconTooltips() {
    const tip = document.createElement("div");
    tip.id = "aipp-icon-tooltip";
    tip.setAttribute("role", "tooltip");
    tip.className = [
        "pointer-events-none fixed z-[2147483647] w-max max-w-[min(24rem,calc(100vw-12px))]",
        "max-h-[calc(100vh-12px)] overflow-hidden rounded-md border bg-popover px-3 py-1.5",
        "text-xs whitespace-pre-wrap [overflow-wrap:anywhere] text-popover-foreground shadow-md",
        "[@media(max-height:80px)]:p-0.5 [@media(max-height:80px)]:text-[11px] [@media(max-height:80px)]:leading-[12px]",
    ].join(" ");

    let anchor: Element | null = null;
    let title: string | null = null;
    let timer: number | undefined;
    let skipUntil = 0;
    let keyboard = false;

    function hide() {
        window.clearTimeout(timer);
        if (!tip.isConnected) return;
        skipUntil = performance.now() + SKIP_DELAY;
        tip.remove();
        if (anchor?.getAttribute("aria-describedby") === tip.id) anchor.removeAttribute("aria-describedby");
    }

    function leave() {
        const pendingTitle = observer.takeRecords().some(change => change.attributeName === "title");
        observer.disconnect();
        hide();
        if (anchor && title && !pendingTitle) anchor.setAttribute("title", title);
        anchor = null;
    }

    function show() {
        if (!anchor?.isConnected) return;
        const text = title || anchor.getAttribute("aria-label");
        if (!text) return hide();
        tip.textContent = text;
        if (!tip.isConnected) document.body.append(tip);
        if (!anchor.hasAttribute("aria-describedby") && text !== anchor.getAttribute("aria-label")) {
            anchor.setAttribute("aria-describedby", tip.id);
        }
        position(tip, anchor);
    }

    // 仅在鼠标停留期间屏蔽 WebView 原生提示。按钮切换状态时跟随最新文案，离开时不写回旧值。
    function readTitle() {
        if (!anchor) return;
        title = anchor.getAttribute("title");
        if (title) {
            anchor.setAttribute("title", "");
            // 忽略自身清空 title 的记录，保留调用方主动清空文案的语义。
            observer.takeRecords();
        }
    }

    const observer = new MutationObserver((changes) => {
        if (!anchor?.isConnected) return leave();
        if (!changes.some(change => change.type === "attributes")) return;
        if (changes.some(change => change.attributeName === "title")) readTitle();
        if (tip.isConnected) show();
    });

    function enter(node: Element, fromKeyboard: boolean) {
        if (node === anchor) {
            keyboard = fromKeyboard;
            if (keyboard) show();
            return;
        }
        leave();
        anchor = node;
        keyboard = fromKeyboard;
        readTitle();
        observer.observe(node, { attributes: true, attributeFilter: ["title", "aria-label"] });
        // 虚拟列表回收行或弹窗卸载时可能没有 pointerout，只观察目标到根的直接父子关系。
        for (let parent = node.parentElement; parent; parent = parent.parentElement) {
            observer.observe(parent, { childList: true });
        }
        if (keyboard || performance.now() < skipUntil) show();
        else timer = window.setTimeout(show, SHOW_DELAY);
    }

    const listeners = new AbortController();
    const options = { capture: true, signal: listeners.signal };
    document.addEventListener("pointerover", event => {
        if (event.pointerType === "touch" || event.buttons) return;
        const node = iconTarget(event.target);
        if (node) enter(node, false);
        else if (keyboard) leave();
    }, options);
    document.addEventListener("pointerout", event => {
        if (event.pointerType === "touch" || !anchor) return;
        if (event.relatedTarget instanceof Node && anchor.contains(event.relatedTarget)) return;
        leave();
    }, options);
    document.addEventListener("focusin", event => {
        if (!(event.target instanceof HTMLElement) || !event.target.matches(":focus-visible")) return;
        const node = iconTarget(event.target);
        if (node === event.target) enter(node, true);
    }, options);
    document.addEventListener("focusout", () => {
        if (keyboard) leave();
    }, options);
    document.addEventListener("keydown", event => {
        if (event.key === "Escape") hide();
    }, options);
    document.addEventListener("pointerdown", hide, options);
    document.addEventListener("pointercancel", leave, options);
    document.addEventListener("scroll", hide, options);
    window.addEventListener("resize", hide, options);
    window.addEventListener("blur", leave, { signal: listeners.signal });
    return () => {
        listeners.abort();
        leave();
    };
}
