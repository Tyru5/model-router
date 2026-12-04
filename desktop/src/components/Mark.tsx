// The model-router mark (docs/assets/model-router-icon.png) as inline SVG.
export function Mark({
  size = 22,
  upper = "#83A8C2",
  lower = "#DCE5EA",
  line = "#4FD1C5",
  start = "#EEF2F3",
  end = "#4FD1C5",
}: {
  size?: number;
  upper?: string;
  lower?: string;
  line?: string;
  start?: string;
  end?: string;
}) {
  return (
    <svg width={size} height={size} viewBox="0 0 100 100" aria-hidden="true">
      <path d="M22 50 C36 26 40 22 46 22 C56 22 64 42 78 50" fill="none" stroke={upper} strokeWidth="7.5" />
      <path d="M22 50 C36 58 46 76 56 76 C64 76 70 62 78 50" fill="none" stroke={lower} strokeWidth="7.5" />
      <path d="M22 50 H78" stroke={line} strokeWidth="7.5" />
      <circle cx="22" cy="50" r="9" fill={start} />
      <circle cx="78" cy="50" r="9" fill={end} />
    </svg>
  );
}
