import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { emit } from '@tauri-apps/api/event';
import MessageItem from './MessageItem';
import type { AgentActivityEvent, Message } from '@/data/Conversation';
import {
    getMessageItemRenderCount,
    resetMessageItemRenderCounts,
} from '@/utils/messageItemRenderStats';

const messageActionButtonCalls = vi.hoisted(() => [] as Array<{ messageContent?: string }>);
const antiLeakageState = vi.hoisted(() => ({
    enabled: false,
    isRevealed: true,
}));

const markdownMountCounts = vi.hoisted(() => new Map<string, number>());

vi.mock('./UnifiedMarkdown', async () => {
    const { useEffect } = await import('react');
    return {
        default: ({ children }: { children: React.ReactNode }) => {
            useEffect(() => {
                const key = String(children);
                markdownMountCounts.set(key, (markdownMountCounts.get(key) ?? 0) + 1);
            }, []);
            return <div>{children}</div>;
        },
    };
});

vi.mock('./ReasoningMessage', () => ({
    default: () => <div>reasoning</div>,
}));

vi.mock('./message-item/ErrorMessage', () => ({
    default: ({ content }: { content: string }) => <div>{content}</div>,
}));

vi.mock('./message-item/MessageActionButtons', () => ({
    default: (props: { messageContent?: string }) => {
        messageActionButtonCalls.push(props);
        return null;
    },
}));

vi.mock('./message-item/ImageAttachments', () => ({
    default: ({ attachments }: { attachments?: Array<{ attachment_url?: string }> }) => (
        <div data-testid="image-attachments">
            {(attachments ?? []).map((attachment) => attachment.attachment_url).join(',')}
        </div>
    ),
}));

vi.mock('./RawTextRenderer', () => ({
    default: ({ content }: { content: string }) => <div>{content}</div>,
}));

vi.mock('./magicui/shine-border', () => ({
    ShineBorder: () => <span data-testid="shine-border" />,
}));

vi.mock('@/hooks/useCopyHandler', () => ({
    useCopyHandler: () => ({
        copyIconState: 'copy',
        handleCopy: vi.fn(),
    }),
}));

vi.mock('@/hooks/useCustomTagParser', () => ({
    useCustomTagParser: () => ({
        parseCustomTags: (content: string) => content,
    }),
}));

vi.mock('@/hooks/useMarkdownConfig', async () => {
    const { createContext } = await import('react');
    return {
        MarkdownStreamingContext: createContext(false),
        useMarkdownConfig: () => ({}),
    };
});

vi.mock('@/hooks/useMcpToolCallProcessor', () => ({
    useMcpToolCallProcessor: () => ({
        processContent: (_content: string, element: React.ReactNode) => element,
    }),
}));

vi.mock('@/hooks/useDisplayConfig', () => ({
    useDisplayConfig: () => ({
        isUserMessageMarkdownEnabled: true,
        isShowThinking: true,
    }),
}));

vi.mock('@/hooks/useFeishuDebugResend', () => ({
    useFeishuDebugResend: () => ({
        pendingMessageId: null,
        resendMessageToFeishuDebug: vi.fn(),
    }),
}));

vi.mock('@/contexts/AntiLeakageContext', () => ({
    useAntiLeakage: () => ({
        enabled: antiLeakageState.enabled,
        isRevealed: antiLeakageState.isRevealed,
    }),
}));

function createMessage(overrides: Partial<Message> = {}): Message {
    return {
        id: 1,
        conversation_id: 1,
        message_type: 'response',
        content: '',
        llm_model_id: null,
        created_time: new Date('2026-04-24T00:00:00Z'),
        start_time: new Date('2026-04-24T00:00:00Z'),
        finish_time: new Date('2026-04-24T00:00:01Z'),
        token_count: 0,
        input_token_count: 0,
        output_token_count: 0,
        regenerate: null,
        attachment_list: [],
        ...overrides,
    };
}

it('should interleave ordinary reasoning and tool operations before response text at their original positions', () => {
    const activities: AgentActivityEvent[] = [
        { conversation_id: 1, response_message_id: 1, agent_kind: 'pi', item_id: 'tool', order: 1, sequence: 2, content_offset: 0,
            kind: 'command', title: 'echo hi', status: 'success' },
        { conversation_id: 1, response_message_id: 1, agent_kind: 'pi', item_id: 'thought', order: 0, sequence: 100, content_offset: 0,
            kind: 'reasoning', output: 'thought text', status: 'success' },
    ];
    const { container } = render(<MessageItem message={createMessage({ content: 'final answer' })} agentActivities={activities} />);
    const text = container.textContent!;
    expect(text.indexOf('reasoning')).toBeLessThan(text.indexOf('echo hi'));
    expect(text.indexOf('echo hi')).toBeLessThan(text.indexOf('final answer'));
    expect(container.querySelector('[data-agent-activity-list]')?.textContent).not.toContain('reasoning');
});

it('shows completed tool calls before the error that interrupted the turn', () => {
    const activity: AgentActivityEvent = {
        conversation_id: 1, response_message_id: 1, agent_kind: 'pi', item_id: 'tool', sequence: 2,
        kind: 'command', title: 'echo hi', status: 'success',
    };
    const message = createMessage({ message_type: 'error', content: '本轮执行中断' });
    const { container } = render(<MessageItem message={message} agentActivities={[activity]} />);
    expect(screen.getByText('本轮执行中断')).toBeInTheDocument();
    expect(container.querySelector('[data-agent-activity-list]')).toHaveTextContent('echo hi');
    expect(container.textContent!.indexOf('echo hi')).toBeLessThan(container.textContent!.indexOf('本轮执行中断'));
});

describe('DeepSeek historical responses', () => {
    it('should render each saved server call as a web tool card that focuses its own sources', async () => {
        const url = 'https://example.org/source';
        const metadata = { deepseek_web: {
            server_tool_calls: [{ calls: [
                { action: { type: 'search', queries: ['首条', '次条'] }, sources: [{ url, title: '资料' }] },
                { action: { type: 'open_page', url }, page: { url, title: '资料页' } },
            ] }],
            annotations: [{ url_citation: { url, title: '资料', start_index: 0, end_index: 2 } }],
        } };
        const { container } = render(<MessageItem mergedMode message={createMessage({ id: 19, content: '甲😀乙', metadata_json: JSON.stringify(metadata) })} />);
        const cards = container.querySelectorAll('[data-aipp-slot="web-tool-card"]');
        expect([...cards].map(card => card.getAttribute('data-web-tool-kind'))).toEqual(['search', 'read']);
        expect(screen.getByText('首条、次条')).toBeInTheDocument();
        expect(screen.getByText('搜索完成')).toBeInTheDocument();
        expect(screen.getByText('资料页')).toBeInTheDocument();
        expect(screen.getByText('example.org')).toHaveAttribute('title', url);
        expect(screen.getByText('甲😀[⁽¹⁾](<https://example.org/source>)乙')).toBeInTheDocument();
        expect(screen.queryByRole('button', { name: '来源 1' })).not.toBeInTheDocument();
        await userEvent.click(screen.getAllByRole('button', { name: '在侧栏中查看来源' })[0]);
        expect(emit).toHaveBeenCalledWith('sidebar-focus-context', { id: 'deepseek-web-19-0-0', conversationId: 1 });
    });

    it('should show live server calls as running until the reply settles', () => {
        const events = [
            { type: 'call_started', step: 0, call: { index: 0, action: { type: 'search', queries: ['实时'] } } },
            { type: 'call_started', step: 0, call: { index: 1, action: { type: 'open_page', url: 'https://example.org/p' } } },
            { type: 'call_completed', step: 0, call: { index: 1, status: 'completed', page: { url: 'https://example.org/p', title: '已读页' } } },
        ];
        const metadata_json = JSON.stringify({ deepseek_web: { events } });
        const { unmount } = render(<MessageItem mergedMode message={createMessage({ id: 21, content: '', finish_time: null, metadata_json })} />);
        expect(screen.getByText('搜索中')).toBeInTheDocument();
        expect(screen.getByText('阅读完成')).toBeInTheDocument();
        // 停止或出错后（finish_time 已写入）仍未完成的调用不再转圈；重新挂载以避开状态徽章的退出动画
        unmount();
        render(<MessageItem mergedMode message={createMessage({ id: 21, content: '', metadata_json })} />);
        expect(screen.queryByText('搜索中')).not.toBeInTheDocument();
        expect(screen.getByText('搜索失败')).toBeInTheDocument();
    });

    it('should replace filtered text with the muted provider notice', () => {
        render(<MessageItem message={createMessage({ content: '未完成的正文', metadata_json: '{"deepseek_filtered":true}' })} />);
        expect(screen.queryByText('未完成的正文')).not.toBeInTheDocument();
        expect(screen.getByText('DeepSeek 已停止回答此问题。')).toHaveClass('text-muted-foreground');
    });
});

describe('MessageItem attachment updates', () => {
    it.each([false, true])("keeps usage in the info panel in merged mode %s", (mergedMode) => {
        const message = createMessage({ token_count: 55, ttft_ms: 2212,
            metadata_json: JSON.stringify({ opencode_go: { allowance: 0.00000927 } }),
        });
        render(<MessageItem message={message} mergedMode={mergedMode} />);
        expect(screen.queryByLabelText("回复用量")).not.toBeInTheDocument();
        expect(screen.queryByText(/额度扣减/)).not.toBeInTheDocument();
    });

    it('re-renders when the same message receives image attachments later', () => {
        const { rerender } = render(<MessageItem message={createMessage()} />);

        expect(screen.getByTestId('image-attachments')).toHaveTextContent('');

        rerender(
            <MessageItem
                message={createMessage({
                    attachment_list: [
                        {
                            id: 10,
                            attachment_type: 'Image',
                            attachment_url: 'generated-image-1.png',
                            attachment_content: 'data:image/png;base64,Zm9v',
                        },
                    ],
                })}
            />
        );

        expect(screen.getByTestId('image-attachments')).toHaveTextContent(
            'generated-image-1.png'
        );
    });
});

describe('MessageItem large message preview', () => {
    beforeEach(() => {
        messageActionButtonCalls.length = 0;
        antiLeakageState.enabled = false;
        antiLeakageState.isRevealed = true;
    });

    it('keeps historical plain large response fully rendered', () => {
        const largeContent = Array.from(
            { length: 260 },
            (_, index) => `large response line ${index}`,
        ).join('\n');

        render(<MessageItem message={createMessage({ content: largeContent })} />);

        expect(screen.queryByText('展开完整内容')).not.toBeInTheDocument();
        expect(screen.queryByText('收起完整内容')).not.toBeInTheDocument();
        expect(screen.getByText(/large response line 259/)).toBeInTheDocument();
    });

    it('keeps historical tool result content rendered without an outer preview gate', () => {
        const content = ['tool result line 0', 'tool result line 1'].join('\n');

        render(
            <MessageItem
                message={createMessage({
                    content,
                    message_type: 'tool_result',
                })}
            />,
        );

        expect(screen.queryByText('展开完整内容')).not.toBeInTheDocument();
        expect(screen.queryByText('收起完整内容')).not.toBeInTheDocument();
        expect(screen.getByText(/tool result line 1/)).toBeInTheDocument();
        expect(messageActionButtonCalls.at(-1)?.messageContent).toBe(content);
    });

    it('does not add an outer preview gate for MCP payload messages', () => {
        const hiddenPayload = 'x'.repeat(5200);
        const mcpContent = [
            `<!-- MCP_TOOL_CALL:${JSON.stringify({
                call_id: 1751,
                tool_name: 'write_file',
                parameters: hiddenPayload,
            })} -->`,
            'visible assistant tail',
        ].join('\n');

        render(<MessageItem message={createMessage({ content: mcpContent })} />);

        expect(screen.queryByText('展开完整内容')).not.toBeInTheDocument();
        expect(screen.queryByText('收起完整内容')).not.toBeInTheDocument();
        expect(screen.getByText((content) => content.includes(hiddenPayload))).toBeInTheDocument();
        expect(screen.getByText(/visible assistant tail/)).toBeInTheDocument();
    });

    it('does not leak original preview metadata while anti-leakage masking is active', () => {
        antiLeakageState.enabled = true;
        antiLeakageState.isRevealed = false;
        const secretContent = `${'secret-value-line\n'.repeat(900)}hidden-final-line`;

        render(
            <MessageItem
                message={createMessage({
                    content: secretContent,
                    message_type: 'tool_result',
                    large_message_preview: {
                        lineCount: 261,
                        payloadCharCount: secretContent.length,
                        contentHash: 'sha256:secret',
                        reason: 'tool_result',
                        shouldPreview: true,
                        summary: '大型工具结果已折叠',
                        previewText: 'secret-value from backend metadata',
                    },
                })}
            />,
        );

        expect(screen.queryByText('展开完整内容')).not.toBeInTheDocument();
        expect(screen.queryByText('收起完整内容')).not.toBeInTheDocument();
        expect(screen.queryByText(/secret-value/)).not.toBeInTheDocument();
        expect(screen.queryByText(/hidden-final-line/)).not.toBeInTheDocument();
    });
});

describe('MessageItem user message folding', () => {
    beforeEach(() => {
        antiLeakageState.enabled = false;
        antiLeakageState.isRevealed = true;
    });

    it('keeps a 300-character user message fully visible', () => {
        const content = '用'.repeat(300);

        render(
            <MessageItem
                message={createMessage({ content, message_type: 'user' })}
            />,
        );

        expect(screen.getByText(content)).toBeInTheDocument();
        expect(screen.queryByRole('button', { name: '展开' })).not.toBeInTheDocument();
    });

    it('shows only the first 300 characters until the user expands the message', async () => {
        const user = userEvent.setup();
        const visibleContent = '前'.repeat(300);
        const hiddenContent = '这是折叠后的内容';
        const content = `${visibleContent}${hiddenContent}`;

        render(
            <MessageItem
                message={createMessage({ content, message_type: 'user' })}
            />,
        );

        expect(screen.getByText(`${visibleContent}…`)).toBeInTheDocument();
        expect(screen.queryByText(content)).not.toBeInTheDocument();

        await user.click(screen.getByRole('button', { name: '展开' }));

        expect(screen.getByText(content)).toBeInTheDocument();
        expect(screen.getByRole('button', { name: '收起' })).toHaveAttribute('aria-expanded', 'true');

        await user.click(screen.getByRole('button', { name: '收起' }));

        expect(screen.getByText(`${visibleContent}…`)).toBeInTheDocument();
    });
});

describe('MessageItem streaming overlay handoff (LeaderAI #149)', () => {
    it('keeps longer overlay content when is_done flips before messages[] catches up', () => {
        const message = createMessage({ id: 149, content: 'Hello wor' });
        render(
            <MessageItem
                message={message}
                streamEvent={{
                    message_id: 149,
                    message_type: 'response',
                    content: 'Hello world!',
                    is_done: true,
                }}
            />,
        );

        expect(screen.getByText('Hello world!')).toBeInTheDocument();
        expect(screen.queryByText('Hello wor')).not.toBeInTheDocument();
    });
});

describe('MessageItem streaming markdown blocks', () => {
    it('should keep closed blocks mounted when the stream finishes', () => {
        markdownMountCounts.clear();
        const content = 'first block\n\nsecond block';
        const message = createMessage({ id: 31, content: '' });
        const { rerender } = render(
            <MessageItem
                message={message}
                streamEvent={{ message_id: 31, message_type: 'response', content, is_done: false }}
            />,
        );

        expect(screen.getByText('first block')).toBeInTheDocument();
        expect(screen.getByText('second block')).toBeInTheDocument();

        rerender(
            <MessageItem
                message={{ ...message, content }}
                streamEvent={{ message_id: 31, message_type: 'response', content, is_done: true }}
            />,
        );

        expect(markdownMountCounts.get('first block')).toBe(1);
        expect(markdownMountCounts.get('second block')).toBe(1);
    });

    it('should render historical messages as a single markdown document', () => {
        markdownMountCounts.clear();
        render(<MessageItem message={createMessage({ id: 32, content: 'one\n\ntwo' })} />);

        expect(markdownMountCounts.get('one\n\ntwo')).toBe(1);
    });
});

const stablePlanAction = () => undefined;

describe('MessageItem render stability', () => {
    it('does not render a historical message again when only the tail content changes', () => {
        resetMessageItemRenderCounts();
        const history = createMessage({ id: 11, content: 'earlier answer' });
        const { rerender } = render(
            <>
                <MessageItem
                    message={history}
                    onContinueAgentPlan={stablePlanAction}
                    onApproveAgentPlan={stablePlanAction}
                />
                <MessageItem
                    message={createMessage({ id: 12, content: 'partial' })}
                    onContinueAgentPlan={stablePlanAction}
                    onApproveAgentPlan={stablePlanAction}
                />
            </>,
        );
        const historyRenders = getMessageItemRenderCount(11);

        rerender(
            <>
                <MessageItem
                    message={history}
                    onContinueAgentPlan={stablePlanAction}
                    onApproveAgentPlan={stablePlanAction}
                />
                <MessageItem
                    message={createMessage({ id: 12, content: 'partial plus a token' })}
                    onContinueAgentPlan={stablePlanAction}
                    onApproveAgentPlan={stablePlanAction}
                />
            </>,
        );

        expect(getMessageItemRenderCount(11)).toBe(historyRenders);
        expect(getMessageItemRenderCount(12)).toBeGreaterThan(historyRenders);
    });

    it('renders again when the plan callback identity changes', () => {
        resetMessageItemRenderCounts();
        const history = createMessage({ id: 21, content: 'earlier answer' });
        const { rerender } = render(
            <MessageItem message={history} onContinueAgentPlan={stablePlanAction} />,
        );
        const renders = getMessageItemRenderCount(21);

        rerender(
            <MessageItem message={history} onContinueAgentPlan={() => undefined} />,
        );

        expect(getMessageItemRenderCount(21)).toBeGreaterThan(renders);
    });
});

it('labels obsolete goal output without rewriting the answer', () => {
    const message = createMessage({content: '原始资料', metadata_json: JSON.stringify({end_reason: 'goal_superseded'})});
    render(<MessageItem message={message} />);
    expect(screen.getByRole('note')).toHaveTextContent('旧目标的历史回复，不是当前结果');
    expect(message.content).toBe('原始资料');
});
it('labels a late streamed old-goal answer before reload', () => {
    render(<MessageItem message={createMessage()} streamEvent={{message_id: 1, message_type: 'response', content: '旧结果', is_done: true, end_reason: 'goal_superseded'}} />);
    expect(screen.getByRole('note')).toHaveTextContent('旧目标的历史回复，不是当前结果');
});
it('updates the old-goal label even when stream text has not changed', () => {
    const message = createMessage();
    const streamEvent = {message_id: 1, message_type: 'response' as const, content: '资料', is_done: false};
    const {rerender} = render(<MessageItem message={message} streamEvent={streamEvent} />);
    expect(screen.queryByRole('note')).not.toBeInTheDocument();
    rerender(<MessageItem message={message} streamEvent={{...streamEvent, end_reason: 'goal_superseded'}} />);
    expect(screen.getByRole('note')).toBeInTheDocument();
});

describe('MessageItem queued message actions', () => {
    const queued = (queue_kind: string) => createMessage({
        id: -5, message_type: 'user', content: '[用户回答已恢复的问题]', finish_time: null,
        metadata_json: JSON.stringify({ queue_status: 'queued', queue_kind, queue_id: 5 }),
    });

    it('should let a stuck interrupt message be sent now', async () => {
        const user = userEvent.setup();
        const sendNow = vi.fn();
        render(<MessageItem message={queued('interrupt')} onQueuedMessageSendNow={sendNow} onQueuedMessagePromote={vi.fn()} />);

        await user.click(screen.getByRole('button', { name: '打断消息' }));
        expect(screen.queryByRole('menuitem', { name: '提升为打断消息' })).not.toBeInTheDocument();
        await user.click(screen.getByRole('menuitem', { name: '立即发送' }));

        expect(sendNow).toHaveBeenCalledWith(5);
    });

    it('keeps a claimed interrupt shining and cancellable until delivery', async () => {
        const user = userEvent.setup();
        const cancel = vi.fn();
        const message = queued('interrupt');
        const {rerender} = render(<MessageItem message={message} onQueuedMessageCancel={cancel} />);
        expect(screen.getByTestId('shine-border')).toBeInTheDocument();
        const claimed = { ...message, metadata_json: JSON.stringify({queue_kind:'interrupt',queue_id:5,queue_status:'dispatching'}) };
        rerender(<MessageItem message={claimed} onQueuedMessageCancel={cancel} />);
        expect(screen.getByTestId('shine-border')).toBeInTheDocument();
        await user.click(screen.getByRole('button', {name:'取消插队'}));
        expect(cancel).toHaveBeenCalledWith(5);
        rerender(<MessageItem message={{...message,id:8,metadata_json:'{"delivered_interrupt":true}'}} shouldShowShineBorder />);
        expect(screen.queryByTestId('shine-border')).toBeNull();
        expect(screen.queryByRole('button', {name:'取消插队'})).toBeNull();
    });

    it('keeps a paused interrupt available for cancellation without a running indicator', () => {
        const message = { ...queued('interrupt'), metadata_json:'{"queue_kind":"interrupt","queue_id":5,"queue_status":"paused"}' };
        render(<MessageItem message={message} onQueuedMessageCancel={vi.fn()} />);
        expect(screen.getByText('插队已暂停')).toBeVisible();
        expect(screen.queryByTestId('shine-border')).toBeNull();
        expect(screen.getByRole('button', {name:'取消插队'})).toBeEnabled();
    });

    it('should offer both send now and promote for a normal queued message', async () => {
        const user = userEvent.setup();
        const promote = vi.fn();
        render(<MessageItem message={queued('normal')} onQueuedMessageSendNow={vi.fn()} onQueuedMessagePromote={promote} />);

        await user.click(screen.getByRole('button', { name: '排队消息' }));
        expect(screen.getByRole('menuitem', { name: '立即发送' })).toBeInTheDocument();
        await user.click(screen.getByRole('menuitem', { name: '提升为打断消息' }));

        expect(promote).toHaveBeenCalledWith(5);
    });
});

it('groups embedded text with registered files and preserves the saved user message', () => {
    const content = '请核对附件\n<fileattachment name="a.txt">附件内容</fileattachment>\n<fileattachment name="旧记录.txt">旧内容</fileattachment>';
    const message = createMessage({ message_type: 'user', content, attachment_list: [
        { id: 1, attachment_type: 'File', attachment_url: '美妆.7z' },
        { id: 2, attachment_type: 'Text', attachment_url: 'a.txt' },
    ] });
    render(<MessageItem message={message} />);
    expect(screen.getByTestId('image-attachments').textContent).toBe('美妆.7z,a.txt,旧记录.txt');
    expect(screen.getByText('请核对附件')).toBeVisible();
    expect(screen.queryByText(/附件内容|旧内容/)).toBeNull();
    expect(messageActionButtonCalls.at(-1)?.messageContent).toBe(content);
});
