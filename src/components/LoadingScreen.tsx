import logo from "../assets/aipp-startup.svg";
import stillLogo from "../assets/aipp-normal.svg";

/** Shares inline styles with index.html so loading stays centered before JS/CSS arrives. */
export default function LoadingScreen({ title = "正在准备你的 AI 助手" }: { title?: string }) {
    const starting = title === "正在准备你的 AI 助手";
    return (
        <div className={starting ? "aipp-loading-screen aipp-startup-screen" : "aipp-loading-screen"} role="status" aria-live="polite">
            {starting && <picture>
                <source media="(prefers-reduced-motion: reduce)" srcSet={stillLogo} />
                <img className="aipp-startup-logo" src={logo} alt="正在启动 AIPP" />
            </picture>}
            <div className="aipp-loading-spinner" aria-hidden="true" />
            <p className="aipp-loading-title">{title}</p>
            <p className="aipp-loading-description">
                {starting ? "请稍等，马上就能开始对话" : "请稍等，正在准备页面内容"}
            </p>
        </div>
    );
}
