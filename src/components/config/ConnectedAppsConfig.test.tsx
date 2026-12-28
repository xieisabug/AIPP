import { describe, it, expect, vi, beforeEach } from 'vitest';
import { act, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { invoke } from '@tauri-apps/api/core';
import { openUrl } from '@tauri-apps/plugin-opener';
import ConnectedAppsConfig from './ConnectedAppsConfig';
import { useIsMobilePlatform } from '@/hooks/use-platform';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => {}) }));
vi.mock('@tauri-apps/plugin-opener', () => ({ openUrl: vi.fn() }));
vi.mock('@/hooks/use-platform', () => ({ useIsMobilePlatform: vi.fn(() => false) }));
vi.mock('./MCPConfig', () => ({ default: ({ initialServerId }: { initialServerId: number }) => <div>管理实例 {initialServerId}</div> }));
vi.mock('./MCPServerDialog', () => ({ default: ({ isOpen, initialConfig }: { isOpen: boolean; initialConfig?: { transport_type?: string } }) => isOpen ? <div>编辑 MCP {initialConfig?.transport_type}</div> : null }));
vi.mock('./JSONImportDialog', () => ({ default: () => null }));

const builtin = { id: 7, name: '搜索工具', description: '搜索网页', command: 'aipp:search', is_builtin: true, is_enabled: true, transport_type: 'stdio' };
const legacy = { id: 8, name: '公司知识库', description: '已有配置', command: null, is_builtin: false, is_enabled: true, transport_type: 'http' };
const definition = { id: 'notes', name: '笔记服务', version: '1', publisher: 'Example', category: '效率', description: '笔记', notice: '', platforms: ['windows'], fields: [], connection: { transport: 'http', url: 'https://example.com/mcp', auth: 'none' } };

function response(app=definition, icons={}) {
    const items=[{...app,kind:'app',group:'productivity',source:(app as typeof definition & {plugin_source?:unknown}).plugin_source,...icons}];
    return {data:{version:'1',categories:[{id:'productivity',name:'效率',total:1,items}]}};
}
describe('ConnectedAppsConfig', () => {
    beforeEach(() => {
        vi.clearAllMocks(); vi.unstubAllGlobals();
        vi.mocked(useIsMobilePlatform).mockReturnValue(false);
        const storage=new Map<string,string>();
        vi.stubGlobal('localStorage',{getItem:(k:string)=>storage.get(k)??null,setItem:(k:string,v:string)=>storage.set(k,v)});
        vi.mocked(invoke).mockImplementation(async command => {
            if (command === 'list_connection_checks') return [];
            if (command === 'get_mcp_servers') return [builtin, legacy];
            if (command === 'list_app_connections') return [];
            if (command === 'fetch_agent_plugin_catalog') return {revision:'test',entries:[]};
            if (command === 'get_mcp_server_tools') return [];
            if (command === 'fetch_app_directory') throw new Error('服务端目录暂不可用');
            throw new Error(`Unexpected command: ${command}`);
        });
    });
    it('should open the connection form from the mobile plus and the overview from the row', async () => {
        vi.mocked(useIsMobilePlatform).mockReturnValue(true);
        const app = {...definition, platforms: ['android']};
        const defaults = vi.mocked(invoke).getMockImplementation()!;
        vi.mocked(invoke).mockImplementation(async (cmd, args) => {
            if (cmd === 'fetch_app_directory') return response(app);
            if (cmd === 'get_app_directory_detail') return app;
            return defaults(cmd, args);
        });
        render(<ConnectedAppsConfig />);
        await userEvent.click(await screen.findByRole('button', {name: '连接 笔记服务'}));
        expect(await screen.findByRole('textbox', {name: '连接名称'})).toBeVisible();
        await userEvent.click(screen.getByRole('button', {name: '取消'}));
        expect(screen.queryByRole('textbox', {name: '连接名称'})).toBeNull();
        await userEvent.keyboard('{Escape}');
        await userEvent.click(await screen.findByRole('button', {name: /^笔记服务/}));
        expect(await screen.findByRole('heading', {name: '信息'})).toBeVisible();
        expect(screen.queryByRole('textbox', {name: '连接名称'})).toBeNull();
        expect(vi.mocked(invoke).mock.calls.some(([cmd]) => cmd === 'connect_catalog_app')).toBe(false);
    });
    it('should show fresh local catalogs without network requests until manually refreshed', async () => {
        localStorage.setItem('aipp.directory.v4.false', JSON.stringify({...response(),time:Date.now(),etag:'cached'}));
        render(<ConnectedAppsConfig />);
        expect(await screen.findByText('笔记服务')).toBeInTheDocument();
        expect(vi.mocked(invoke).mock.calls.some(([cmd])=>cmd==='fetch_app_directory')).toBe(false);
        await userEvent.click(screen.getByRole('button',{name:'刷新应用目录和连接'}));
        await waitFor(()=>expect(invoke).toHaveBeenCalledWith('fetch_app_directory',expect.objectContaining({etag:'cached'})));
    });
    it('should retain cached categories when background refresh fails', async () => {
        localStorage.setItem('aipp.directory.v4.false',JSON.stringify({...response(),time:0}));
        render(<ConnectedAppsConfig />);
        expect(await screen.findByText('笔记服务')).toBeInTheDocument();
        expect(await screen.findByRole('status')).toHaveTextContent('正在显示缓存');
    });
    it('should page through a category on scroll and return to the bounded preview', async () => {
        let intersect: (()=>void) | undefined;
        vi.stubGlobal('IntersectionObserver', class {
            constructor(callback:(entries:{isIntersecting:boolean}[])=>void){intersect=()=>callback([{isIntersecting:true}]);}
            observe() {} disconnect() {}
        });
        const defaults=vi.mocked(invoke).getMockImplementation()!;
        const entries=Array.from({length:20},(_,i)=>({...definition,id:String(i),name:'应用'+i,kind:'app',group:'g'}));
        vi.mocked(invoke).mockImplementation(async(cmd,args)=>{
            if(cmd!=='fetch_app_directory')return defaults(cmd,args);
            const params=args as {paged:boolean;cursor?:number};
            return params.paged ? {data:{version:'1',items:entries.slice(params.cursor,(params.cursor??0)+18),next_cursor:params.cursor?null:18}} :
                {data:{version:'1',categories:[{id:'g',name:'示例',total:20,items:entries.slice(0,6)}]}};
        });
        render(<ConnectedAppsConfig />);
        await userEvent.click(await screen.findByRole('button',{name:'示例更多'}));
        expect(await screen.findByText('应用17')).toBeInTheDocument();
        await waitFor(()=>expect(intersect).toBeDefined());
        await act(async()=>{intersect!();intersect!();});
        expect(vi.mocked(invoke).mock.calls.filter(([name,args])=>name==='fetch_app_directory' && (args as {cursor?:number})?.cursor===18)).toHaveLength(1);
        expect(await screen.findByText('应用19')).toBeInTheDocument();
        await userEvent.click(screen.getByRole('button',{name:'返回应用目录'}));
        expect(screen.queryByText('应用19')).toBeNull();
    });

    it('should show the cached official icon when an installed plugin is outside the visible catalog', async () => {
        const source = {repo:'example/extensions', git_ref:'stable', path:'apps/example'};
        const icon = 'https://aipp-helper.xiejingyang.com/agent-plugin-icons/example.png';
        const defaults = vi.mocked(invoke).getMockImplementation()!;
        vi.mocked(invoke).mockImplementation(async (command, args) => {
            if (command === 'list_app_connections') return [{server_id:legacy.id, label:'示例连接', status:'available',
                app_id:'agent-plugin:example:api', definition:{...definition,plugin_source:source}}];
            if (command === 'get_cached_agent_plugin_catalog') return {fetched_at:new Date().toISOString(),catalog:{entries:[{source,icon}]}};
            if (command === 'fetch_agent_plugin_catalog') throw new Error('offline');
            return defaults(command,args);
        });
        render(<ConnectedAppsConfig />);
        await userEvent.click(await screen.findByRole('tab', {name:/我的应用/}));
        const row = await screen.findByRole('button', {name:/示例连接/});
        await waitFor(() => expect(row.querySelector('img')).toHaveAttribute('src',icon));
        expect(invoke).toHaveBeenCalledWith('get_cached_agent_plugin_catalog', {repo:source.repo, gitRef:source.git_ref});
    });
    it('should retain builtins and existing MCP connections when the remote catalog is unavailable', async () => {
        const user = userEvent.setup();
        render(<ConnectedAppsConfig />);
        expect(await screen.findByRole('status')).toHaveTextContent('服务端目录暂不可用');
        await user.click(screen.getByRole('tab', { name: /我的应用/ }));
        expect(await screen.findByText('搜索工具')).toBeInTheDocument();
        expect(await screen.findByText('公司知识库')).toBeInTheDocument();
        await user.click(screen.getByRole('button', { name: /公司知识库/ }));
        await user.click(screen.getByRole('tab', { name: /^工具/ }));
        expect(await screen.findByText('管理实例 8')).toBeInTheDocument();
    });
    it.each([false, true])('should show builtins only in My Apps (mobile: %s)', async mobile => {
        vi.mocked(useIsMobilePlatform).mockReturnValue(mobile);
        const defaults = vi.mocked(invoke).getMockImplementation()!;
        vi.mocked(invoke).mockImplementation(async (command, args) => {
            if (command === 'fetch_app_directory') return (args as { paged: boolean }).paged
                ? { data: { version: '1', items: [], next_cursor: null } }
                : response();
            if (command === 'list_aipp_builtin_templates') return [{ ...builtin, id: 'search' }];
            return defaults(command, args);
        });
        const user = userEvent.setup();
        render(<ConnectedAppsConfig />);
        expect(await screen.findByText('笔记服务')).toBeVisible();
        expect(screen.queryByText('搜索工具')).not.toBeInTheDocument();

        if (mobile) await user.click(screen.getByRole('button', { name: '搜索与筛选' }));
        await user.type(screen.getByRole('textbox', { name: '搜索应用与工具' }), '搜索工具');
        await waitFor(() => expect(invoke).toHaveBeenCalledWith('fetch_app_directory',
            expect.objectContaining({ paged: true, query: '搜索工具' })));
        expect(await screen.findByText('没有匹配的应用。')).toBeVisible();
        expect(screen.queryByRole('button', { name: /^搜索工具/ })).not.toBeInTheDocument();

        await user.click(screen.getByRole('tab', { name: /我的应用/ }));
        await user.click(await screen.findByRole('button', { name: /^搜索工具/ }));
        await user.click(screen.getByRole('tab', { name: /^工具/ }));
        expect(await screen.findByText('管理实例 7')).toBeInTheDocument();
    });
    it('should open the same MCP instance when managing an application from the catalog', async () => {
        vi.mocked(invoke).mockImplementation(async command => {
            if (command === 'list_connection_checks') return [];
            if (command === 'get_mcp_servers') return [{ ...legacy, id: 21, name: '笔记 · 1234' }];
            if (command === 'list_app_connections') return [{ server_id: 21, app_id: 'notes', definition, label: '工作笔记', config: {}, status: 'available', error: null, credential_status: '连接凭据仅在本机加密保存' }];
            if (command === 'fetch_app_directory') return response();
            if (command === 'get_app_directory_detail') return definition;
            return [];
        });
        const user = userEvent.setup();
        render(<ConnectedAppsConfig />);
        await user.click(await screen.findByRole('button', { name: /笔记服务/ }));
        expect(screen.getByRole('heading', {name:'笔记服务 · 工作笔记'})).toBeInTheDocument();
        await user.click(screen.getByRole('tab', { name: /^工具/ }));
        expect(await screen.findByText('管理实例 21')).toBeInTheDocument();
        expect(screen.queryByText('连接凭据仅在本机加密保存')).not.toBeInTheDocument();
        await user.click(screen.getByRole('tab', {name:'连接设置'}));
        expect(screen.getByText('连接凭据仅在本机加密保存')).toBeInTheDocument();
        expect(vi.mocked(invoke).mock.calls.some(([cmd]) => cmd === 'add_mcp_server')).toBe(false);
    });
    it('should distinguish undiscovered tools from zero tools when showing existing connections', async () => {
        const user = userEvent.setup();
        render(<ConnectedAppsConfig />);
        await user.click(screen.getByRole('tab', { name: /我的应用/ }));
        expect(await screen.findByRole('button', { name: /公司知识库/ })).toHaveTextContent('工具未检测');
        expect(screen.getByRole('button', { name: /搜索工具/ })).toHaveTextContent('0 / 0 个工具');
    });
    it('should switch all tools on and off for the selected connection', async () => {
        const defaults = vi.mocked(invoke).getMockImplementation()!;
        let enabled = false;
        vi.mocked(invoke).mockImplementation(async (cmd, args) => {
            if (cmd === 'get_mcp_server_tools' && (args as { serverId: number }).serverId === legacy.id) {
                return [{ tool_name: 'read', is_enabled: enabled }];
            }
            if (cmd === 'set_connection_tools_enabled') {
                enabled = (args as { isEnabled: boolean }).isEnabled;
                return;
            }
            return defaults(cmd, args);
        });
        const user = userEvent.setup();
        render(<ConnectedAppsConfig />);
        await user.click(screen.getByRole('tab', { name: /我的应用/ }));
        await user.click(await screen.findByRole('button', { name: /公司知识库/ }));
        await user.click(await screen.findByRole('tab', { name: /工具/ }));
        for (const [label, value] of [['全部开启', true], ['全部关闭', false]] as const) {
            const button = screen.getByRole('button', { name: label });
            await waitFor(() => expect(button).toBeEnabled());
            await user.click(button);
            expect(invoke).toHaveBeenCalledWith('set_connection_tools_enabled', { serverId: legacy.id, isEnabled: value });
            await waitFor(() => expect(button).toBeDisabled());
        }
    });
    it('should reopen the pending authorization without creating another connection when login is in progress', async () => {
        vi.mocked(invoke).mockImplementation(async command => {
            if (command === 'list_connection_checks') return [];
            if (command === 'get_mcp_servers') return [{ ...legacy, id: 21, is_enabled: false }];
            if (command === 'list_app_connections') return [{ server_id: 21, app_id: 'notes', definition, label: '工作笔记', config: {}, status: 'connecting', error: null }];
            if (command === 'get_app_authorization_url') return 'https://example.com/authorize?state=test';
            return [];
        });
        const user = userEvent.setup();
        render(<ConnectedAppsConfig />);
        await user.click(screen.getByRole('tab', { name: /我的应用/ }));
        await user.click(await screen.findByRole('button', { name: /工作笔记/ }));
        expect(screen.getByRole('note')).toHaveTextContent('等待浏览器授权');
        expect(screen.queryByRole('button', {name:'登录并连接'})).not.toBeInTheDocument();
        await user.click(screen.getByRole('button', { name: '继续授权' }));
        await waitFor(() => expect(openUrl).toHaveBeenCalledWith('https://example.com/authorize?state=test'));
        expect(vi.mocked(invoke).mock.calls.some(([cmd]) => cmd === 'connect_catalog_app')).toBe(false);
    });
    it('should retain quick templates and JSON import when adding a connection', async () => {
        const user = userEvent.setup();
        render(<ConnectedAppsConfig />);
        await user.click(screen.getByRole('button', { name: '添加' }));
        expect(screen.getByRole('menuitem', { name: '从 JSON 导入' })).toBeInTheDocument();
        expect(screen.getByRole('menuitem', { name: 'Stdio MCP 模板' })).toBeInTheDocument();
        await user.click(screen.getByRole('menuitem', { name: 'HTTP MCP 模板' }));
        expect(screen.getByText('编辑 MCP http')).toBeInTheDocument();
    });
    it('should require an explicit choice to skip revocation when remote revocation fails', async () => {
        let status = 'available';
        let error: string | null = null;
        vi.mocked(invoke).mockImplementation(async (command, args) => {
            if (command === 'list_connection_checks') return [];
            if (command === 'get_mcp_servers') return [{ ...legacy, id: 21, is_enabled: status === 'available' }];
            if (command === 'list_app_connections') return [{ server_id: 21, app_id: 'notes', definition, label: '工作笔记', config: {}, status, error }];
            if (command === 'disconnect_app_connection') {
                if ((args as { revokeRemote: boolean }).revokeRemote) {
                    status = 'disconnected'; error = '服务商撤销未完成'; throw new Error(error);
                }
                error = null; return '已删除本机凭据';
            }
            return [];
        });
        const user = userEvent.setup();
        render(<ConnectedAppsConfig />);
        await user.click(screen.getByRole('tab', { name: /我的应用/ }));
        await user.click(await screen.findByRole('button', { name: /工作笔记/ }));
        await user.click(screen.getByRole('tab', { name: '连接设置' }));
        expect(screen.queryByRole('button', { name: '删除凭据，不撤销授权' })).not.toBeInTheDocument();
        await user.click(screen.getByRole('button', { name: '断开连接' }));
        expect(await screen.findByRole('alert')).toHaveTextContent('服务商撤销未完成');
        expect(screen.queryByRole('button', { name: '断开连接' })).not.toBeInTheDocument();
        await user.click(screen.getByRole('button', { name: '删除凭据，不撤销授权' }));
        expect(invoke).toHaveBeenCalledWith('disconnect_app_connection', { serverId: 21, revokeRemote: false });
    });
    it('should remove an existing connection only after confirmation from its overview', async () => {
        let removed = false;
        vi.mocked(invoke).mockImplementation(async command => {
            if (command === 'list_connection_checks') return [];
            if (command === 'get_mcp_servers') return removed ? [] : [{ ...legacy, is_deletable: true }];
            if (command === 'delete_mcp_server') { removed = true; return; }
            return [];
        });
        const user = userEvent.setup();
        render(<ConnectedAppsConfig />);
        await user.click(screen.getByRole('tab', { name: /我的应用/ }));
        await user.click(await screen.findByRole('button', { name: /公司知识库/ }));
        expect(screen.queryByRole('button', {name:'删除连接'})).not.toBeInTheDocument();
        await user.click(screen.getByRole('button', {name:'更多连接操作'}));
        await user.click(screen.getByRole('menuitem', { name: '删除连接' }));
        expect(invoke).not.toHaveBeenCalledWith('delete_mcp_server', expect.anything());
        await user.click(screen.getByRole('button', { name: '确认' }));
        expect(invoke).toHaveBeenCalledWith('delete_mcp_server', { id: 8 });
        await waitFor(() => expect(screen.queryByRole('button', { name: /公司知识库/ })).not.toBeInTheDocument());
        expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument();
    });

    it('should show the installed Stitch skill after a single connection submission', async () => {
        const app = { ...definition, id: 'google-stitch', name: 'Google Stitch', skill_ids: ['stitch-design-md'] };
        const user = userEvent.setup();
        let saved = false;
        let installed = false;
        vi.mocked(invoke).mockImplementation(async command => {
            if (command === 'fetch_app_directory') return response(app);
            if (command === 'get_app_directory_detail') return app;
            if (command === 'fetch_official_skills') return [{ id:'stitch-design-md', name:'Stitch 设计规范', dirs:[{to:'design-md'}] }];
            if (command === 'connect_catalog_app') {
                saved = true;
                return { server_id:8, authorization_url:null };
            }
            if (command === 'install_app_skills') { installed = true; return; }
            if (command === 'list_skills') return installed ? [{identifier:'agents:design-md', exists:true}] : [];
            if (command === 'get_mcp_servers') return saved ? [{...legacy, name:app.name}] : [];
            if (command === 'list_app_connections') return saved ? [{
                server_id:8, app_id:app.id, label:app.name, definition:app, status:'available', config:{},
            }] : [];
            if (command === 'fetch_agent_plugin_catalog') return {revision:'test',entries:[]};
            return [];
        });
        render(<ConnectedAppsConfig />);
        await user.click(await screen.findByRole('button', {name:/^Google Stitch/}));
        expect(await screen.findByText('随应用安装')).toBeVisible();
        expect(installed).toBe(false);
        await user.click(screen.getByRole('button', {name:'连接'}));
        await user.click(await screen.findByRole('button', {name:'保存并验证'}));
        expect(await screen.findByText('已安装')).toBeVisible();
        expect(invoke).toHaveBeenCalledWith('install_app_skills', {serverId:8});
        expect(screen.queryByText('查看并安装')).toBeNull();
        expect(screen.queryByText('补装配套技能')).toBeNull();
    });

    it('should display helper plugin skills directly inside the application overview', async () => {
        const source = {repo:'openai/plugins',git_ref:'main',path:'plugins/notion'};
        const app = {...definition,id:'notion',name:'Notion',plugin_source:source};
        vi.mocked(invoke).mockImplementation(async command => {
            if (command === 'fetch_app_directory') return response(app,{icon:'https://aipp-helper.xiejingyang.com/agent-plugin-icons/light.png',icon_dark:'https://aipp-helper.xiejingyang.com/agent-plugin-icons/dark.png'});
            if (command === 'get_app_directory_detail') return app;
            if (command === 'fetch_agent_plugin_catalog') return {revision:'test',entries:[]};
            if (command === 'inspect_agent_plugin') return {key:'abc',source,revision:'a'.repeat(40),digest:'x',name:'Notion',version:'1',publisher:'Notion',description:'Write documents',servers:[{name:'notion',config:{url:definition.connection.url}}],skills:[{id:'capture',name:'Knowledge capture',description:'Save team knowledge',content:'Instructions',files:[]}],files:[],notices:[],locally_modified:false};
            return [];
        });
        const user = userEvent.setup();render(<ConnectedAppsConfig />);
        await user.click(await screen.findByRole('button',{name:/Notion/}));
        expect(await screen.findByText('Knowledge capture')).toBeInTheDocument();
        expect(screen.getByRole('heading',{name:'应用 1'})).toBeInTheDocument();
        expect(screen.getByRole('heading',{name:'技能 1'})).toBeInTheDocument();
        expect(screen.queryByRole('button',{name:'安装能力包'})).toBeNull();
        expect(screen.getByRole('button',{name:'连接'})).toBeInTheDocument();
        expect(screen.queryByText('此应用未声明配套技能。')).not.toBeInTheDocument();
        expect(screen.queryByRole('textbox',{name:'GitHub 仓库'})).not.toBeInTheDocument();
        expect(screen.queryByRole('button',{name:'查看 Notion 官方能力包与配套 Skills'})).not.toBeInTheDocument();
    });

    it('should resolve a plugin-created connection directly from the unified catalog', async () => {
        const source = {repo:'openai/plugins',git_ref:'main',path:'plugins/notion'};
        const app = {...definition, id:'notion', name:'Notion', plugin_source:source};
        vi.mocked(invoke).mockImplementation(async command => {
            if (command === 'fetch_app_directory') return response(app,{icon:'https://aipp-helper.xiejingyang.com/agent-plugin-icons/light.png',icon_dark:'https://aipp-helper.xiejingyang.com/agent-plugin-icons/dark.png'});
            if (command === 'get_app_directory_detail') return app;
            if (command === 'fetch_agent_plugin_catalog') return {revision:'a',entries:[{name:'Notion',description:'Notes',category:'效率',source,icon:'https://aipp-helper.xiejingyang.com/agent-plugin-icons/light.png',icon_dark:'https://aipp-helper.xiejingyang.com/agent-plugin-icons/dark.png'}]};
            if (command === 'inspect_agent_plugin') return {key:'abc',source,revision:'a'.repeat(40),digest:'x',name:'Notion',version:'1',publisher:'Notion',description:'Notes',servers:[],skills:[],files:[],notices:[],locally_modified:false};
            if (command === 'list_connection_checks') return [];
            if (command === 'get_mcp_servers') return [{...legacy,id:21}];
            if (command === 'list_app_connections') return [{server_id:21,app_id:'agent-plugin:abc:notion',definition:{...app,id:'agent-plugin:abc:notion'},label:'Notion 工作区',status:'available',config:{}}];
            return [];
        });
        const user = userEvent.setup();
        render(<ConnectedAppsConfig />);
        const card = await screen.findByRole('button',{name:/Notion.*笔记/});
        await waitFor(() => expect(card.querySelector('img')?.getAttribute('src')).toContain('/agent-plugin-icons/light.png'));
        expect(card.querySelector('img[src$="dark.png"]')).not.toBeNull();
        await user.click(card);
        expect(screen.getByRole('heading',{name:'Notion 工作区'})).toBeInTheDocument();
        expect(screen.getByRole('tab',{name:'助手授权'})).toBeInTheDocument();
        expect(screen.queryByText('连接外部服务')).not.toBeInTheDocument();
        await user.click(screen.getByRole('tab',{name:/^工具/}));
        expect(await screen.findByText('管理实例 21')).toBeInTheDocument();
    });

    it('should re-authorize an OAuth connection in one click when no secret is needed', async () => {
        const oauth = { ...definition, connection: { ...definition.connection, auth: 'oauth' } };
        vi.mocked(invoke).mockImplementation(async command => {
            if (command === 'list_connection_checks') return [];
            if (command === 'get_mcp_servers') return [{ ...legacy, id: 21, is_enabled: false }];
            if (command === 'list_app_connections') return [{ server_id: 21, app_id: 'notes', definition: oauth, label: '工作笔记', config: { region: 'eu' }, status: 'auth_required', error: 'invalid_grant: refresh token expired' }];
            if (command === 'connect_catalog_app') return { server_id: 21, authorization_url: 'https://example.com/authorize?state=again' };
            return [];
        });
        const user = userEvent.setup();
        render(<ConnectedAppsConfig />);
        await user.click(screen.getByRole('tab', { name: /我的应用/ }));
        await user.click(await screen.findByRole('button', { name: /工作笔记/ }));
        expect(screen.getByRole('alert')).toHaveTextContent('invalid_grant: refresh token expired');
        await user.click(screen.getByRole('button', { name: '重新登录' }));
        await waitFor(() => expect(openUrl).toHaveBeenCalledWith('https://example.com/authorize?state=again'));
        const call = vi.mocked(invoke).mock.calls.find(([cmd]) => cmd === 'connect_catalog_app')!;
        expect(call[1]).toMatchObject({ request: { app_id: 'notes', server_id: 21, label: '工作笔记', values: { region: 'eu' } } });
    });

    it('should ask for the secret again instead of reconnecting silently when the token expired', async () => {
        const pat = { ...definition, connection: { ...definition.connection, auth: 'fields' }, fields: [{ key: 'token', label: 'Token', kind: 'password', required: true, secret: true, header: 'Authorization' }] };
        vi.mocked(invoke).mockImplementation(async command => {
            if (command === 'list_connection_checks') return [];
            if (command === 'get_mcp_servers') return [{ ...legacy, id: 21, is_enabled: false }];
            if (command === 'list_app_connections') return [{ server_id: 21, app_id: 'notes', definition: pat, label: '工作笔记', config: {}, status: 'auth_required', error: '401 Unauthorized' }];
            return [];
        });
        const user = userEvent.setup();
        render(<ConnectedAppsConfig />);
        await user.click(screen.getByRole('tab', { name: /我的应用/ }));
        await user.click(await screen.findByRole('button', { name: /工作笔记/ }));
        await user.click(screen.getByRole('button', { name: '重新登录' }));
        expect(screen.getByLabelText('Token *')).toHaveValue('');
        expect(screen.getByRole('button', { name: '保存并验证' })).toBeInTheDocument();
        expect(vi.mocked(invoke).mock.calls.some(([cmd]) => cmd === 'connect_catalog_app')).toBe(false);
    });

    it('should submit a replacement query credential through the same form when a key is rejected', async () => {
        const maps = { ...definition, connection: { ...definition.connection, auth: 'fields' },
            fields: [{ key: 'api_key', label: 'Key', kind: 'password', required: true, secret: true, query_param: 'key' }] };
        vi.mocked(invoke).mockImplementation(async command => {
            if (command === 'get_mcp_servers') return [{ ...legacy, id: 21, is_enabled: false }];
            if (command === 'list_app_connections') return [{ server_id: 21, app_id: maps.id, definition: maps,
                label: '地图测试', config: {}, status: 'auth_required', error: '服务拒绝了当前凭据' }];
            if (command === 'connect_catalog_app') return { server_id: 21, authorization_url: null };
            return [];
        });
        const user = userEvent.setup();
        render(<ConnectedAppsConfig />);
        await user.click(screen.getByRole('tab', { name: /我的应用/ }));
        await user.click(await screen.findByRole('button', { name: /地图测试/ }));
        await user.click(screen.getByRole('button', { name: '重新填写' }));
        const input = screen.getByLabelText('Key *');
        expect(input).toHaveValue('');
        expect(input).toHaveAttribute('type', 'password');
        await user.type(input, 'new+&=%key');
        await user.click(screen.getByRole('button', { name: '保存并验证' }));
        expect(invoke).toHaveBeenCalledWith('connect_catalog_app', {
            request: expect.objectContaining({ server_id: 21, values: { api_key: 'new+&=%key' } }),
        });
    });

    it('should list connections that need attention first', async () => {
        vi.mocked(invoke).mockImplementation(async command => {
            if (command === 'list_connection_checks') return [];
            if (command === 'get_mcp_servers') return [builtin, legacy, { ...legacy, id: 21, is_enabled: false }];
            if (command === 'list_app_connections') return [{ server_id: 21, app_id: 'notes', definition, label: '工作笔记', config: {}, status: 'auth_required', error: null }];
            return [];
        });
        const user = userEvent.setup();
        render(<ConnectedAppsConfig />);
        await user.click(screen.getByRole('tab', { name: /我的应用/ }));
        await screen.findByRole('button', { name: /工作笔记/ });
        const names = screen.getAllByRole('button').map(button => button.textContent?.match(/工作笔记|搜索工具|公司知识库/)?.[0]).filter(Boolean);
        expect(names).toEqual(['工作笔记', '搜索工具', '公司知识库']);
        expect(screen.getByRole('button', { name: /工作笔记/ })).toHaveTextContent('需要重新登录');
    });

    it('should not report a disabled connection as available on its catalog card', async () => {
        vi.mocked(invoke).mockImplementation(async command => {
            if (command === 'list_connection_checks') return [];
            if (command === 'get_mcp_servers') return [{ ...legacy, id: 21, is_enabled: false }];
            if (command === 'list_app_connections') return [{ server_id: 21, app_id: 'notes', definition, label: '工作笔记', config: {}, status: 'available', error: null }];
            if (command === 'fetch_app_directory') return response();
            if (command === 'get_app_directory_detail') return definition;
            return [];
        });
        render(<ConnectedAppsConfig />);
        const card = await screen.findByRole('button', { name: /笔记服务/ });
        await waitFor(() => expect(card).toHaveTextContent('已停用'));
        expect(card).not.toHaveTextContent('可用');
    });

    it('should explain a credential that did not sync to this device without offering a re-login', async () => {
        const oauth = { ...definition, connection: { ...definition.connection, auth: 'oauth' } };
        vi.mocked(invoke).mockImplementation(async command => {
            if (command === 'list_connection_checks') return [];
            if (command === 'get_mcp_servers') return [{ ...legacy, id: 21, is_enabled: false }];
            if (command === 'list_app_connections') return [{ server_id: 21, app_id: 'notes', definition: oauth, label: '工作笔记', config: {}, status: 'auth_required', error: '连接凭据不存在', credential_on_device: false, credential_sync: 'not_configured' }];
            return [];
        });
        const user = userEvent.setup();
        render(<ConnectedAppsConfig />);
        await user.click(screen.getByRole('tab', { name: /我的应用/ }));
        const row = await screen.findByRole('button', { name: /工作笔记/ });
        expect(row).toHaveTextContent('此设备无凭据');
        await user.click(row);
        expect(screen.getByRole('note')).toHaveTextContent('这台设备没有此连接的凭据');
        expect(screen.queryByRole('button', { name: '重新登录' })).not.toBeInTheDocument();
        expect(screen.queryByRole('button', { name: '测试连接' })).not.toBeInTheDocument();
        expect(vi.mocked(invoke).mock.calls.some(([cmd]) => cmd === 'connect_catalog_app' || cmd === 'verify_app_connection')).toBe(false);
    });
});
