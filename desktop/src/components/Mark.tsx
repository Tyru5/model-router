import { useId } from "react";

// The Model Router icon tile (site/icon.svg; the bundle icon, desktop/src-tauri/icons/icon.svg, adds Apple's margin).
export function Mark({ size = 22 }: { size?: number }) {
  const id = useId();
  return (
    <svg width={size} height={size} viewBox="0 0 64 64" aria-hidden="true">
      <defs>
        <linearGradient id={`${id}t`} x1="0" y1="0" x2="0" y2="1">
          <stop offset="0" stopColor="#232823" />
          <stop offset="1" stopColor="#111411" />
        </linearGradient>
        <radialGradient id={`${id}g`} cx=".5" cy=".5" r=".5">
          <stop offset="0" stopColor="#54B879" stopOpacity=".16" />
          <stop offset="1" stopColor="#54B879" stopOpacity="0" />
        </radialGradient>
      </defs>
      <rect width="64" height="64" rx="14" fill={`url(#${id}t)`} />
      <rect x=".5" y=".5" width="63" height="63" rx="13.5" fill="none" stroke="#878B86" strokeOpacity=".25" />
      <ellipse cx="32" cy="32" rx="25.6" ry="19.4" fill={`url(#${id}g)`} />
      <g fill="none" strokeWidth="4.6" strokeLinecap="round">
        <path d="M14 32C19 32 21 17.5 29 17.5C38 17.5 42 32 50 32" stroke="#9CA49C" />
        <path d="M14 32C22 32 27 46.5 35 46.5C43 46.5 45 32 50 32" stroke="#E1E7E0" />
        <path d="M14 32H50" stroke="#54B879" />
      </g>
      <circle cx="14" cy="32" r="5.6" fill="#F6FFF5" />
      <circle cx="50" cy="32" r="5.6" fill="#54B879" />
    </svg>
  );
}
