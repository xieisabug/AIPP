import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi, afterEach } from 'vitest';
import { invoke } from '@tauri-apps/api/core';

import ImageAttachments from './ImageAttachments';

const platformState = vi.hoisted(() => ({ mobile: false }));
vi.mock('@/hooks/use-platform', () => ({
    useIsMobilePlatform: () => platformState.mobile,
}));
const mobileFiles = vi.hoisted(() => ({ outputMobileFile: vi.fn() }));
vi.mock('@/services/mobileFileService', async (importOriginal) => ({
    ...(await importOriginal<typeof import('@/services/mobileFileService')>()),
    outputMobileFile: mobileFiles.outputMobileFile,
}));

describe('ImageAttachments', () => {
    afterEach(() => {
        vi.clearAllMocks();
        platformState.mobile = false;
    });

    it('should open images through the mobile file service when on mobile', async () => {
        platformState.mobile = true;
        mobileFiles.outputMobileFile.mockResolvedValue({ status: 'opened' });

        render(
            <ImageAttachments
                conversationId={42}
                messageId={101}
                attachments={[
                    {
                        id: 7,
                        attachment_type: 'Image',
                        attachment_url: 'generated-image-1.png',
                        attachment_content: 'data:image/png;base64,Zm9v',
                    },
                ]}
            />
        );

        fireEvent.click(screen.getByRole('button', { name: '点击使用系统默认程序打开图片' }));

        await waitFor(() => {
            expect(mobileFiles.outputMobileFile).toHaveBeenCalledWith('open', expect.any(Uint8Array), 'image.png');
        });
        expect(invoke).not.toHaveBeenCalledWith('open_image', expect.anything());
    });

    it('opens image attachments with the system image command when clicked', async () => {
        vi.mocked(invoke).mockResolvedValue(undefined);

        render(
            <ImageAttachments
                conversationId={42}
                messageId={101}
                attachments={[
                    {
                        id: 7,
                        attachment_type: 'Image',
                        attachment_url: 'generated-image-1.png',
                        attachment_content: 'data:image/png;base64,Zm9v',
                    },
                ]}
            />
        );

        fireEvent.click(screen.getByRole('button', { name: '点击使用系统默认程序打开图片' }));

        await waitFor(() => {
            expect(invoke).toHaveBeenCalledWith('open_image', {
                imageData: 'data:image/png;base64,Zm9v',
                conversationId: '42',
                messageId: '7',
            });
        });
    });

    it('falls back to attachment_url when image content is unavailable', async () => {
        vi.mocked(invoke).mockResolvedValue(undefined);

        render(
            <ImageAttachments
                conversationId={42}
                messageId={101}
                attachments={[
                    {
                        attachment_type: 'Image',
                        attachment_url: 'https://example.com/image.png',
                    },
                ]}
            />
        );

        fireEvent.click(screen.getByRole('button', { name: '点击使用系统默认程序打开图片' }));

        await waitFor(() => {
            expect(invoke).toHaveBeenCalledWith('open_image', {
                imageData: 'https://example.com/image.png',
                conversationId: '42',
                messageId: '101',
            });
        });
    });

    it('does not render an empty attachment list', () => {
        const { container } = render(
            <ImageAttachments
                attachments={[]}
            />
        );

        expect(container).toBeEmptyDOMElement();
    });

    it('renders images in a fixed preview frame to avoid layout shift', () => {
        render(
            <ImageAttachments
                attachments={[
                    {
                        attachment_type: 'Image',
                        attachment_url: 'generated-image-1.png',
                        attachment_content: 'data:image/png;base64,Zm9v',
                    },
                ]}
            />
        );

        expect(screen.getByRole('button', { name: '点击使用系统默认程序打开图片' })).toHaveClass('aspect-[4/3]');
        expect(screen.getByRole('img')).toHaveClass('object-contain');
        expect(screen.getByRole('img')).toHaveClass('h-full');
    });

    it('renders generation placeholders as non-clickable square status cards', () => {
        render(
            <ImageAttachments
                attachments={[{
                    id: 9,
                    attachment_type: 'Image',
                    attachment_url: 'aipp://image-generation/pending/task-1',
                    attachment_content: 'data:image/svg+xml;base64,placeholder',
                }]}
            />
        );

        expect(screen.getByRole('status', { name: '正在生成图片' })).toHaveClass('aspect-square');
        expect(screen.getByText('正在生成中…')).toBeInTheDocument();
        expect(screen.queryByRole('button')).not.toBeInTheDocument();
    });

    it('should flow multiple desktop images horizontally with fixed tiles independent of image dimensions', () => {
        const attachments = [
            ...[1, 2, 3].map(id => ({
                id, attachment_type: 'Image', attachment_url: `shot-${id}.png`,
            })),
            {
                id: 4,
                attachment_type: 'Image',
                attachment_url: 'aipp://image-generation/pending/task-4',
                attachment_content: 'data:image/svg+xml;base64,placeholder',
            },
        ];
        render(<ImageAttachments attachments={attachments} />);

        const buttons = screen.getAllByRole('button', { name: '点击使用系统默认程序打开图片' });
        const pendingCard = screen.getByRole('status', { name: '正在生成图片' });
        const gallery = buttons[0].parentElement!;
        expect(gallery).toHaveClass('flex', 'min-w-0', 'flex-wrap', 'gap-2');
        expect(gallery).not.toHaveClass('grid-cols-2', 'w-[300px]');
        expect([...gallery.children]).toEqual([...buttons, pendingCard]);
        expect(buttons).toHaveLength(3);
        buttons.forEach((button, index) => {
            expect(button).toHaveClass('relative', 'block', 'h-[146px]', 'w-[146px]', 'shrink-0');
            expect(button).not.toHaveClass('aspect-square');
            const image = screen.getByAltText(attachments[index].attachment_url);
            expect(button).toContainElement(image);
            expect(image).toHaveClass('absolute', 'inset-0', 'object-contain');
        });
        expect(pendingCard).toHaveClass('relative', 'h-[146px]', 'w-[146px]', 'shrink-0');
        expect(pendingCard).not.toHaveClass('aspect-square');
    });

    it('should let grid rows shrink when a mobile bubble is narrower than 300px', () => {
        platformState.mobile = true;
        const attachments = [1, 2, 3].map(id => ({
            id, attachment_type: 'Image', attachment_url: `shot-${id}.png`,
        }));
        render(<ImageAttachments attachments={attachments} />);
        const grid = screen.getAllByRole('button')[0].parentElement!;
        expect(grid).toHaveClass('w-full', 'max-w-[300px]', 'grid-cols-2');
        expect(grid).not.toHaveClass('flex-wrap');
        expect(screen.getAllByRole('button')[0]).toHaveClass('aspect-square', 'w-full');
        expect(screen.getAllByRole('img')[0]).not.toHaveClass('absolute');
    });
});

it('shows file names for a path-only turn and leaves embedded text to the message body', () => {
    const attachments = [
        { attachment_type: 'Text', attachment_url: 'C:\\tmp\\说明.txt' },
        { attachment_type: 'PDF', attachment_url: '/tmp/报告.pdf' },
        { attachment_type: 'File', attachment_url: '/tmp/archive.zip' },
    ];
    const view = render(<ImageAttachments attachments={attachments} messageContent="" />);
    for (const name of ['说明.txt', '报告.pdf', 'archive.zip']) expect(screen.getByText(name)).toBeInTheDocument();
    view.rerender(<ImageAttachments attachments={attachments} messageContent={'<fileattachment name="C:\\tmp\\说明.txt">正文</fileattachment>'} />);
    expect(screen.queryByText('说明.txt')).toBeNull();
});

it('keeps mixed files in order and labels only available previews', async () => {
    const files = [
        { attachment_type: 'File', attachment_url: '/tmp/美妆.7z' },
        { attachment_type: 'File', attachment_url: '/tmp/表格.xlsx' },
        { attachment_type: 'PDF', attachment_url: '/tmp/报告.pdf' },
        { attachment_type: 'Excel', attachment_url: '/tmp/旧表.xls' },
    ].map((file, i) => ({ ...file, id: i + 1 }));
    const preview = vi.fn();
    window.addEventListener('aipp:open-office-preview', preview, { once: true });
    vi.mocked(invoke).mockRejectedValue('示例文件');
    render(<ImageAttachments attachments={files} conversationId={11} />);
    const archive = screen.getByRole('link', { name: /美妆/ });
    const excel = screen.getByRole('button', { name: /表格.xlsx/ });
    const pdf = screen.getByRole('link', { name: /报告.pdf/ });
    const legacy = screen.getByRole('button', { name: /旧表.xls/ });
    expect([...archive.parentElement!.children]).toEqual([archive, excel, pdf, legacy]);
    expect(archive.querySelector('svg')).toHaveClass('lucide-file-archive');
    expect(archive).not.toHaveTextContent('打开预览');
    expect(legacy).not.toHaveTextContent('打开预览');
    expect(excel).toHaveTextContent('打开预览');
    expect(pdf).toHaveTextContent('打开预览');
    fireEvent.click(excel);
    expect(preview.mock.calls[0][0].detail).toMatchObject({ source: { attachmentId: 2 }, conversationId: 11 });
    fireEvent.click(legacy);
    expect(invoke).toHaveBeenCalledWith('open_office_file_externally', { source: { attachmentId: 4, localPath: '/tmp/旧表.xls' } });
    fireEvent.click(archive);
    expect(invoke).toHaveBeenCalledWith('reveal_chat_file', { path: '/tmp/美妆.7z', conversationId: 11 });
    fireEvent.click(pdf);
    expect(await screen.findByRole('dialog', { name: '报告.pdf' })).toBeVisible();
    await waitFor(() => expect(invoke).toHaveBeenCalledWith('open_chat_preview_file', { path: '/tmp/报告.pdf', conversationId: 11 }));
});

it('omits the preview hint when the attachment has no local preview route', () => {
    render(<ImageAttachments attachments={[
        { id: 8, attachment_type: 'PDF', attachment_url: 'aipp-remote:/远端.pdf' },
        { attachment_type: 'Text', attachment_url: '历史.txt' },
    ]} />);
    expect(screen.getByText('历史.txt')).toBeVisible();
    expect(screen.getByRole('button', { name: /远端.pdf/ })).not.toHaveTextContent('打开预览');
    expect(screen.queryByText(/打开预览/)).toBeNull();
});
