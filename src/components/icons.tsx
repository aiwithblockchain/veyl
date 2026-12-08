import type { ReactNode } from "react";

interface IconProps {
  size?: number;
  className?: string;
}

function base(size: number, className: string | undefined, children: ReactNode) {
  return (
    <svg
      className={className}
      viewBox="0 0 16 16"
      width={size}
      height={size}
      fill="none"
      stroke="currentColor"
      strokeWidth="1.4"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden
    >
      {children}
    </svg>
  );
}

export function IconClose({ size = 14, className }: IconProps) {
  return base(size, className, <path d="M4 4l8 8M12 4l-8 8" />);
}

export function IconPlus({ size = 16, className }: IconProps) {
  return base(size, className, <path d="M8 3.5v9M3.5 8h9" />);
}

export function IconChevronLeft({ size = 16, className }: IconProps) {
  return base(size, className, <path d="M9.5 4 5.5 8l4 4" />);
}

export function IconChevronRight({ size = 16, className }: IconProps) {
  return base(size, className, <path d="M6.5 4 10.5 8l-4 4" />);
}

export function IconList({ size = 16, className }: IconProps) {
  return base(
    size,
    className,
    <>
      <path d="M3 4.5h10M3 8h10M3 11.5h10" />
    </>,
  );
}

export function IconSliders({ size = 16, className }: IconProps) {
  return base(
    size,
    className,
    <>
      <path d="M3 5h10M3 11h10" />
      <circle cx="6" cy="5" r="1.6" />
      <circle cx="10" cy="11" r="1.6" />
    </>,
  );
}

export function IconPencil({ size = 14, className }: IconProps) {
  return base(
    size,
    className,
    <>
      <path d="M10.5 3.5 12.5 5.5 6 12H4v-2z" />
      <path d="M9.5 4.5 11.5 6.5" />
    </>,
  );
}

export function IconTrash({ size = 14, className }: IconProps) {
  return base(
    size,
    className,
    <>
      <path d="M3.5 4.5h9M6.5 4.5V3.5h3v1M5 4.5l.6 8h4.8l.6-8" />
      <path d="M7 7v3.5M9 7v3.5" />
    </>,
  );
}

export function IconKey({ size = 16, className }: IconProps) {
  return base(
    size,
    className,
    <>
      <circle cx="5.5" cy="6" r="2.5" />
      <path d="M7.4 8.2l5.1 5.1M10.4 11.2l1.6-1.6M12 12.8l1.6-1.6" />
    </>,
  );
}

export function IconConsole({ size = 16, className }: IconProps) {
  return base(
    size,
    className,
    <>
      <rect x="2.5" y="3.5" width="11" height="7.5" rx="1.2" />
      <path d="M6 13.5h4M8 11v2.5" />
    </>,
  );
}

export function IconServer({ size = 16, className }: IconProps) {
  return base(
    size,
    className,
    <>
      <rect x="3" y="3" width="10" height="4.2" rx="1" />
      <rect x="3" y="8.8" width="10" height="4.2" rx="1" />
      <path d="M5.2 5.1h.01M5.2 10.9h.01" />
    </>,
  );
}

/** 节点组：三个节点连成一个组。 */
export function IconGroups({ size = 16, className }: IconProps) {
  return base(
    size,
    className,
    <>
      <circle cx="8" cy="4" r="1.6" />
      <circle cx="3.8" cy="11.6" r="1.6" />
      <circle cx="12.2" cy="11.6" r="1.6" />
      <path d="M6.7 5.2 5 10M9.3 5.2 11 10M5.4 11.6h5.2" />
    </>,
  );
}

/** 手机：圆角矩形 + 底部横线；不画任何品牌标志。 */
export function IconPhone({ size = 16, className }: IconProps) {
  return base(
    size,
    className,
    <>
      <rect x="4.5" y="2.5" width="7" height="11" rx="1.6" />
      <path d="M7 11.2h2" />
    </>,
  );
}

/** 重新生成：缺口的圆 + 箭头，与左栏「同步」用同一套画法。 */
export function IconRefresh({ size = 16, className }: IconProps) {
  return base(size, className, <path d="M13 8a5 5 0 1 1-1.46-3.54M13 3v3.2H9.8" />);
}

/** 复制：两张叠放的纸，上面那张只留顶边与左边。 */
export function IconCopy({ size = 14, className }: IconProps) {
  return base(
    size,
    className,
    <>
      <rect x="5.6" y="5.6" width="8.4" height="8.4" rx="1.4" />
      <path d="M11 2.6H4.2a1.6 1.6 0 0 0-1.6 1.6v6.8" />
    </>,
  );
}

/** 复制成功：勾。与复制图标同尺寸，替换时按钮不跳。 */
export function IconCheck({ size = 14, className }: IconProps) {
  return base(size, className, <path d="M3.6 8.6l3 3L12.4 4.6" />);
}
