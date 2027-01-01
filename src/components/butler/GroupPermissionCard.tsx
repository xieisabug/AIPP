import { AcpPermissionDialog, OperationPermissionDialog, type AcpPermissionRequest, type OperationPermissionRequest } from "@/components/OperationPermissionDialog";
import { useAcpDecision, useOperationDecision } from "@/hooks/useOperationPermission";
import type { ReactNode } from "react";

export interface GroupPermission {
    key: string;
    conversation: number;
    atTail?: boolean;
    content: ReactNode;
}

export function GroupOperationCard({ request, remove }: { request: OperationPermissionRequest; remove: (id: string) => void }) {
    const decision = useOperationDecision(request, remove);
    return <OperationPermissionDialog request={request} inline isOpen isSubmitting={decision.isSubmitting}
        errorMessage={decision.decisionError} onDecision={decision.handleDecision} />;
}

export function GroupAgentCard({ request, remove }: { request: AcpPermissionRequest; remove: (id: string) => void }) {
    const decision = useAcpDecision(request, remove);
    return <AcpPermissionDialog request={request} inline isOpen isSubmitting={decision.isSubmitting}
        errorMessage={decision.decisionError} onDecision={decision.handleDecision} />;
}
