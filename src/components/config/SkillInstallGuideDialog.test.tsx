import { act, fireEvent, render, screen } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import type { OfficialSkill } from '@/data/Skill';
import SkillInstallGuideDialog from './SkillInstallGuideDialog';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('sonner', () => ({ toast: { error: vi.fn() } }));

const entry: OfficialSkill = {
    id: 'grill-me', name: 'Grill Me', description: '',
    source: { type: 'github', repo: 'mattpocock/skills', ref: 'main' },
};
const preview = {
    source: entry.source,
    skills: [{ from: 'skills/grill-me', to: 'grill-me', display_name: 'grill-me', metadata: { tags: [] }, will_replace: true }],
};

describe('SkillInstallGuideDialog', () => {
    beforeEach(() => { vi.mocked(invoke).mockReset(); });

    it('should skip the source tabs while loading and retry in place when preview fails', async () => {
        vi.mocked(invoke).mockRejectedValueOnce('读取超时').mockResolvedValueOnce(preview);
        const close = vi.fn();
        render(<SkillInstallGuideDialog isOpen initialSkill={entry} onClose={close} />);
        expect(screen.getByRole('status')).toHaveTextContent('Grill Me');
        expect(screen.queryByRole('tablist')).not.toBeInTheDocument();
        const retry = await screen.findByRole('button', { name: '使用代理重试' });
        expect(screen.queryByRole('tablist')).not.toBeInTheDocument();
        fireEvent.click(retry);
        expect(await screen.findByRole('checkbox', { name: 'grill-me' })).not.toBeChecked();
        expect(invoke).toHaveBeenLastCalledWith('inspect_skill_archive_source', { source: entry.source, dirs: null, useProxy: true });
        fireEvent.click(screen.getByRole('button', { name: '取消' }));
        expect(close).toHaveBeenCalledOnce();
        expect(invoke).toHaveBeenCalledTimes(2);
    });

    it('should ignore a late preview when the user closes and opens the generic installer', async () => {
        let finish!: (value: typeof preview) => void;
        const pending = new Promise<typeof preview>(resolve => { finish = resolve; });
        vi.mocked(invoke).mockReturnValueOnce(pending).mockResolvedValueOnce([entry]);
        const close = vi.fn();
        const { rerender } = render(<SkillInstallGuideDialog isOpen initialSkill={entry} onClose={close} />);
        fireEvent.click(screen.getByText('关闭', { selector: 'button' }));
        rerender(<SkillInstallGuideDialog isOpen={false} onClose={close} />);
        rerender(<SkillInstallGuideDialog isOpen onClose={close} />);
        await act(async () => { finish(preview); await pending; });
        expect(screen.getByRole('tab', { name: '推荐来源' })).toBeVisible();
        expect(screen.getByRole('tab', { name: '仓库 / ZIP' })).toBeVisible();
        expect(screen.getByRole('tab', { name: '手动安装' })).toBeVisible();
        expect(screen.getByRole('button', { name: '预览并选择' })).toBeVisible();
    });

    it('should explain a missing download source when opening an incomplete entry', () => {
        render(<SkillInstallGuideDialog isOpen initialSkill={{ ...entry, source: null }} onClose={vi.fn()} />);
        expect(screen.getByRole('alert')).toHaveTextContent('缺少可用的下载源');
        expect(screen.queryByRole('tablist')).not.toBeInTheDocument();
        expect(invoke).not.toHaveBeenCalled();
    });
});
