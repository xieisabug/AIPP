import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { invoke } from '@tauri-apps/api/core';
import AppRelatedSkills from './AppRelatedSkills';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('@tauri-apps/api/event', () => ({ listen: async () => () => {} }));

describe('AppRelatedSkills', () => {
    const skill = { id: 'stitch-design-md', name: 'Stitch 设计规范', dirs: [{to:'design-md'}] };
    beforeEach(() => vi.resetAllMocks());
    it('should show an existing manual installation by target directory without reinstalling', async () => {
        vi.mocked(invoke).mockResolvedValueOnce([skill, {id:'other',name:'无关技能'}])
            .mockResolvedValueOnce([{identifier:'agents:design-md', exists:true}]);
        render(<AppRelatedSkills ids={[skill.id]} serverId={3} />);
        expect(await screen.findByText('已安装')).toBeVisible();
        expect(screen.getByText(skill.name)).toBeVisible();
        expect(screen.queryByText('无关技能')).toBeNull();
        expect(screen.queryByRole('button')).toBeNull();
        expect(invoke).toHaveBeenCalledTimes(2);
    });
    it('should show automatic installation before connecting and never download on preview', async () => {
        vi.mocked(invoke).mockResolvedValueOnce([skill]).mockResolvedValueOnce([]);
        render(<AppRelatedSkills ids={[skill.id]} />);
        expect(await screen.findByText('随应用安装')).toBeVisible();
        expect(screen.queryByRole('button')).toBeNull();
        expect(invoke).toHaveBeenCalledTimes(2);
    });
    it('should require every directory and repair an existing connection without asking for a key', async () => {
        const user = userEvent.setup();
        let repaired = false;
        vi.mocked(invoke).mockImplementation(async cmd => {
            if (cmd === 'fetch_official_skills') return [{...skill, dirs:[...skill.dirs, {to:'second'}]}];
            if (cmd === 'list_skills') return [{identifier:'agents:design-md', exists:true}, {identifier:'agents:second', exists:repaired}];
            if (cmd === 'install_app_skills') { repaired = true; return; }
            throw Error(cmd);
        });
        render(<AppRelatedSkills ids={[skill.id]} serverId={7} />);
        await user.click(await screen.findByRole('button', {name:'补装配套技能'}));
        expect(invoke).toHaveBeenCalledWith('install_app_skills', {serverId:7});
        await waitFor(() => expect(screen.getByText('已安装')).toBeVisible());
        expect(screen.queryByRole('button')).toBeNull();
    });
    it('should keep an unavailable skill explicit when the catalog request fails', async () => {
        vi.mocked(invoke).mockRejectedValue(new Error('目录离线'));
        render(<AppRelatedSkills ids={['notes']} />);
        expect(await screen.findByRole('alert')).toHaveTextContent('目录离线');
        expect(screen.queryByRole('button', { name: '查看并安装' })).not.toBeInTheDocument();
    });
});
