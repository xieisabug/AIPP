import { forwardRef, type ButtonHTMLAttributes, type CSSProperties, type ReactNode } from 'react';

interface CircleButtonProps extends Omit<ButtonHTMLAttributes<HTMLButtonElement>, 'children'> {
    primary?: boolean;
    size?: 'mini' | 'small' | 'medium' | 'large';
    icon: ReactNode;
    onClick?: React.MouseEventHandler<HTMLButtonElement>;
    className?: string;
    type?: 'submit' | 'button';
    style?: CSSProperties;
    disabled?: boolean;
    title?: string;
    'aria-label'?: string;
    'aria-pressed'?: boolean;
    dataThemeSlot?: string;
    dataAippSlot?: string;
    dataState?: string;
    customVisual?: boolean;
}

const CircleButton = forwardRef<HTMLButtonElement, CircleButtonProps>(({
    primary,
    icon,
    type,
    className,
    size,
    title,
    'aria-label': ariaLabel,
    dataThemeSlot,
    dataAippSlot,
    dataState,
    customVisual,
    ...rest
}, ref) => {
    const sizeClasses = {
        mini: 'h-6 w-6 rounded-[12px]',
        small: 'h-8 w-8 rounded-2xl',
        medium: 'h-8 w-8 rounded-2xl',
        large: 'h-14 w-14 rounded-[28px]'
    };

    return <button
        {...rest}
        ref={ref}
        className={`fixed border border-primary flex items-center justify-center cursor-pointer disabled:cursor-not-allowed disabled:opacity-55 ${primary && !customVisual ? 'border-0 bg-action' : ''} ${customVisual ? 'border-0 bg-transparent overflow-visible' : 'aipp-icon-button'} ${sizeClasses[size || 'medium']} ${className || ''}`}
        type={type || 'button'}
        title={title ?? ariaLabel}
        data-theme-slot={dataThemeSlot}
        data-aipp-slot={dataAippSlot}
        {...(dataState !== undefined ? { "data-state": dataState } : {})}
        data-custom-visual={customVisual ? "true" : undefined}
        aria-label={ariaLabel ?? title}
    >
        {icon}
    </button>;
});

CircleButton.displayName = 'CircleButton';

export default CircleButton;
