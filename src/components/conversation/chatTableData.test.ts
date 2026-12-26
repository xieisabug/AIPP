import { expect, it } from "vitest";
import { copyTableRange, encodeTable } from "./chatTableData";

const snapshot = {
    title: "测试",
    widths: [140, 190, 220],
    rows: [
        ["编号", "说明", "内容"],
        ["001", '有,引号"和\n换行', "=1+1"],
        ["-3", "列\t内", "  @SUM(A1)"],
    ],
};

it("should keep tabs and line breaks inside cells and escape formula text on copy", () => {
    const text = copyTableRange(snapshot.rows, { top: 1, bottom: 2, left: 0, right: 2 });
    expect(text).toBe(`001\t"有,引号""和\n换行"\t'=1+1\n-3\t"列\t内"\t'  @SUM(A1)`);
});

it("should export UTF-8 CSV with a BOM and quoted multiline cells", async () => {
    const csv = await encodeTable(snapshot, "csv");
    expect([...csv.slice(0, 3)]).toEqual([239, 187, 191]);
    expect(new TextDecoder().decode(csv)).toBe(
        `编号,说明,内容\r\n001,"有,引号""和\n换行",'=1+1\r\n-3,"列\t内",'  @SUM(A1)`,
    );
});

it("should build an XLSX archive and reject oversized cells without truncation", async () => {
    const xlsx = await encodeTable(snapshot, "xlsx");
    expect([...xlsx.slice(0, 4)]).toEqual([80, 75, 3, 4]);
    await expect(encodeTable({ ...snapshot, rows: [["x".repeat(32768)]] }, "xlsx")).rejects.toThrow("CSV");
});
