import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import AskWindowPrepare from "./AskWindowPrepare";

describe("新会话操作提示", () => {
    it("桌面直接显示三种输入快捷键及附件提示", () => {
        render(<AskWindowPrepare isMobile={false} />);
        for (const [key, action] of [["@", "选择助手"], ["/", "使用技能"], ["!", "快捷命令"]]) {
            expect(screen.getByText(key).closest("span")).toHaveTextContent(action);
        }
        expect(screen.getByText("可直接拖入或粘贴文件和图片")).toBeVisible();
        expect(screen.queryByRole("button")).not.toBeInTheDocument();
    });

    it("手机只提示可用的附件操作", () => {
        render(<AskWindowPrepare isMobile />);
        expect(screen.getByText(/添加文件或拍照/)).toHaveTextContent("点 + 添加文件或拍照");
        expect(screen.queryByText("快捷命令")).not.toBeInTheDocument();
    });
});
