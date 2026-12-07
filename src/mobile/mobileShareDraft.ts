export interface SharedTextPayload {
    text?: string;
    subject?: string;
}

/**
 * Append incoming shared text/subject to an existing unsent draft without overwriting it (#253).
 */
export function mergeSharedTextIntoDraft(
    existingDraft: string,
    share: SharedTextPayload,
): string {
    const rawText = (share.text ?? "").trim();
    const rawSubject = (share.subject ?? "").trim();

    let incoming = rawText;
    if (rawSubject) {
        if (!incoming) {
            incoming = rawSubject;
        } else if (!incoming.includes(rawSubject)) {
            incoming = `${rawSubject}\n${incoming}`;
        }
    }

    if (!incoming) {
        return existingDraft;
    }

    if (!existingDraft.trim()) {
        return incoming;
    }

    const separator = existingDraft.endsWith("\n") ? "\n" : "\n\n";
    return `${existingDraft}${separator}${incoming}`;
}
