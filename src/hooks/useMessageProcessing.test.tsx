import { renderHook } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { Message, StreamEvent } from "@/data/Conversation";
import { useMessageGroups } from "@/hooks/useMessageGroups";
import { getAskTurn, useMessageProcessing } from "@/hooks/useMessageProcessing";

function makeMessage(
    id: number,
    messageType: Message["message_type"],
    createdTime: string,
    generationGroupId: string | null = null,
): Message {
    return {
        id,
        conversation_id: 1,
        message_type: messageType,
        content: `${messageType}-${id}`,
        llm_model_id: null,
        created_time: new Date(createdTime),
        start_time: null,
        finish_time: null,
        token_count: 0,
        input_token_count: 0,
        output_token_count: 0,
        generation_group_id: generationGroupId,
        parent_group_id: null,
        parent_id: null,
        regenerate: null,
    };
}

function makeGenerationGroups(messages: Message[]): Map<string, any> {
    const groups = new Map<string, any>();
    for (const message of messages) {
        if (!message.generation_group_id) {
            continue;
        }
        groups.set(message.generation_group_id, {
            versions: [
                {
                    versionId: message.generation_group_id,
                    messages: messages.filter(
                        (candidate) =>
                            candidate.generation_group_id === message.generation_group_id,
                    ),
                    timestamp: new Date(message.created_time),
                },
            ],
        });
    }
    return groups;
}

describe("useMessageProcessing ordering", () => {
    const messages = [
        makeMessage(1, "user", "2024-01-01T00:00:00.000Z"),
        makeMessage(2, "response", "2024-01-01T00:00:01.000Z", "g1"),
        makeMessage(3, "response", "2024-01-01T00:00:02.000Z", "g2"),
        makeMessage(4, "reasoning", "2024-01-01T00:00:02.000Z", "g2"),
        makeMessage(5, "response", "2024-01-01T00:00:02.000Z", "g3"),
        makeMessage(6, "reasoning", "2024-01-01T00:00:02.000Z", "g4"),
    ];

    it("keeps chronological order when no generation groups are provided", () => {
        const { result } = renderHook(() =>
            useMessageProcessing({
                messages,
                streamingMessages: new Map(),
                conversation: undefined,
                generationGroups: new Map(),
                groupRootMessageIds: new Map(),
                getMessageVersionInfo: () => ({ shouldShow: true }),
            }),
        );

        expect(result.current.allDisplayMessages.map((message) => message.id)).toEqual([
            1, 2, 4, 3, 5, 6,
        ]);
    });

    it("keeps the same order in the grouped display path", () => {
        const generationGroups = makeGenerationGroups(messages);
        const groupRootMessageIds = new Map<string, number>([
            ["g1", 2],
            ["g2", 3],
            ["g3", 5],
            ["g4", 6],
        ]);

        const { result } = renderHook(() =>
            useMessageProcessing({
                messages,
                streamingMessages: new Map(),
                conversation: undefined,
                generationGroups,
                groupRootMessageIds,
                getMessageVersionInfo: () => ({ shouldShow: true }),
            }),
        );

        expect(result.current.allDisplayMessages.map((message) => message.id)).toEqual([
            1, 2, 4, 3, 5, 6,
        ]);
    });

    it("keeps Butler user and error messages after filtering the system prompt", () => {
        const butlerMessages = [
            makeMessage(9990, "system", "2026-07-18T12:26:29.268Z"),
            makeMessage(9991, "user", "2026-07-18T12:26:29.282Z"),
            makeMessage(
                9992,
                "error",
                "2026-07-18T12:26:43.940Z",
                "89703fd7-bac3-4744-804a-8b6d087a56a1",
            ),
        ];
        const groupMergeMap = new Map<string, string>();

        const { result } = renderHook(() => {
            const initial = useMessageProcessing({
                messages: butlerMessages,
                streamingMessages: new Map(),
                conversation: undefined,
                generationGroups: new Map(),
                groupRootMessageIds: new Map(),
                getMessageVersionInfo: () => ({ shouldShow: true }),
            });
            const groups = useMessageGroups({
                allDisplayMessages: initial.combinedMessagesForGrouping,
                groupMergeMap,
            });

            return useMessageProcessing({
                messages: butlerMessages,
                streamingMessages: new Map(),
                conversation: undefined,
                generationGroups: groups.generationGroups,
                groupRootMessageIds: groups.groupRootMessageIds,
                getMessageVersionInfo: groups.getMessageVersionInfo,
            });
        });

        expect(result.current.allDisplayMessages.map((message) => message.id)).toEqual([
            9991, 9992,
        ]);
    });
});

 describe("previous preparation errors", () => {
    it("should keep the foreground error until a reply to that turn arrives", () => {
        const question = makeMessage(1, "user", "2024-01-01");
        const error = makeMessage(2, "error", "2024-01-01");
        const delivery = { ...makeMessage(4, "response", "2024-01-01"), metadata_json: '{"origin":"butler_proactive","role":"result"}' };
        const trigger = { ...makeMessage(3, "user", "2024-01-01"), metadata_json: '{"origin":"butler_proactive","role":"trigger"}' };
        const { result, rerender } = renderHook((messages: Message[]) => useMessageProcessing({
            messages, streamingMessages: new Map(), generationGroups: new Map(),
            groupRootMessageIds: new Map(), getMessageVersionInfo: () => null,
        }), { initialProps: [question, error, delivery] });
        expect(result.current.allDisplayMessages[1].isSupersededError).toBe(false);
        rerender([question, error, trigger, delivery]);
        expect(result.current.allDisplayMessages[1].isSupersededError).toBe(false);
        rerender([question, error, trigger, delivery, makeMessage(5, "response", "2024-01-01")]);
        expect(result.current.allDisplayMessages[1].isSupersededError).toBe(true);
    });

    it("should fold only ungrouped errors followed by reply content in the same turn", () => {
        const messages = [
            makeMessage(1, "user", "2024-01-01"),
            makeMessage(2, "error", "2024-01-01"),
            makeMessage(3, "user", "2024-01-02"),
            makeMessage(4, "error", "2024-01-02"),
            makeMessage(5, "error", "2024-01-02", "failed-version"),
            makeMessage(7, "error", "2024-01-02"),
        ];
        const props = {
            messages, streamingMessages: new Map(), generationGroups: new Map(),
            groupRootMessageIds: new Map(), getMessageVersionInfo: () => ({ shouldShow: true }),
        };
        const { result, rerender } = renderHook((input) => useMessageProcessing(input), { initialProps: props });
        expect(result.current.allDisplayMessages.find(m => m.id === 4)?.isSupersededError).toBe(false);
        rerender({ ...props, streamingMessages: new Map([[6, {
            message_id: 6, message_type: "response", content: "新的回复", is_done: false,
        }]]) });
        const errors = result.current.allDisplayMessages.filter(m => m.message_type === "error");
        expect(errors.map(m => [m.id, m.isSupersededError])).toEqual([[2, false], [4, true], [5, false], [7, false]]);
    });
 });

describe("useMessageProcessing stream-only messages", () => {
    it("should place a just-sent user message after the previous turn's late reply", () => {
        // The previous reply finished long after its question (+30s).
        const messages = [
            makeMessage(1, "user", "2024-01-01T00:00:00.000Z"),
            makeMessage(2, "reasoning", "2024-01-01T00:00:20.000Z", "g1"),
            makeMessage(3, "response", "2024-01-01T00:00:30.000Z", "g1"),
        ];
        // ask_ai emits a message_update for the user message before message_add's reload lands.
        const streamingMessages = new Map<number, StreamEvent>([
            [4, { message_id: 4, message_type: "user", content: "新的问题", is_done: false } as unknown as StreamEvent],
        ]);

        const { result } = renderHook(() => useMessageProcessing({
            messages,
            streamingMessages,
            conversation: undefined,
            generationGroups: new Map(),
            groupRootMessageIds: new Map(),
            getMessageVersionInfo: () => ({ shouldShow: true }),
        }));

        expect(result.current.allDisplayMessages.map((message) => message.id)).toEqual([1, 2, 3, 4]);
    });
});

describe("getAskTurn", () => {
    const selectAskAnswer = (messages: Message[]) => getAskTurn(messages).answer;
    const row = (id: number, type: string) => makeMessage(id, type, "2026-12-17T00:00:00Z");
    it("should show only this answer without exposing sent, queued or failed prompts", () => {
        const first = row(5, "response");
        const last = row(7, "response");
        const messages: Message[] = [
            row(1, "user"), row(2, "response"), row(3, "user"), row(4, "reasoning"), first,
            { ...row(6, "user"), content: "Tool execution results:\n内部结果" }, last,
            row(-1, "user"), { ...row(-2, "user"), sendStatus: "failed" },
        ];
        expect(selectAskAnswer(messages)).toEqual([first, last]);
        expect(messages[2].content).toBe("user-3");
        expect(selectAskAnswer([...messages, row(8, "user")])).toEqual([]);
        expect(selectAskAnswer([...messages, row(8, "user"), row(9, "response")])).toEqual([row(9, "response")]);
    });

    it("should keep actionable plans and errors when there is no answer text", () => {
        const plan = row(2, "agent_plan");
        const error = row(3, "error");
        expect(selectAskAnswer([row(1, "user"), plan, error])).toEqual([plan, error]);
    });
});
