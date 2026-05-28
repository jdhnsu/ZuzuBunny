type ZuzuLogoProps = {
  className?: string;
};

export function ZuzuLogo({ className }: ZuzuLogoProps) {
  return (
    <svg
      className={className}
      viewBox="0 0 48 48"
      fill="none"
      xmlns="http://www.w3.org/2000/svg"
      aria-hidden="true"
    >
      {/* Left ear */}
      <ellipse cx="17" cy="10" rx="5.5" ry="10" fill="#f0a050" />
      <ellipse cx="17" cy="10" rx="3" ry="7" fill="#fbb4c8" />

      {/* Right ear */}
      <ellipse cx="31" cy="10" rx="5.5" ry="10" fill="#f0a050" />
      <ellipse cx="31" cy="10" rx="3" ry="7" fill="#fbb4c8" />

      {/* Head */}
      <ellipse cx="24" cy="22" rx="13" ry="11.5" fill="#f0a050" />

      {/* Left eye */}
      <circle cx="19" cy="20" r="3" fill="#2d1b0e" />
      <circle cx="20" cy="18.5" r="1.2" fill="white" />

      {/* Right eye */}
      <circle cx="29" cy="20" r="3" fill="#2d1b0e" />
      <circle cx="30" cy="18.5" r="1.2" fill="white" />

      {/* Nose */}
      <ellipse cx="24" cy="24.5" rx="1.8" ry="1.3" fill="#e88a9a" />

      {/* Mouth */}
      <path
        d="M21 26.5c1.5 2 4.5 2 6 0"
        stroke="#c06040"
        strokeWidth="1.2"
        strokeLinecap="round"
        fill="none"
      />

      {/* Body */}
      <ellipse cx="24" cy="37" rx="11" ry="8" fill="#f0a050" />

      {/* Left arm */}
      <ellipse cx="15" cy="35" rx="4" ry="3" fill="#e89040" transform="rotate(-15 15 35)" />

      {/* Right arm */}
      <ellipse cx="33" cy="35" rx="4" ry="3" fill="#e89040" transform="rotate(15 33 35)" />

      {/* Box */}
      <rect x="18" y="30" width="16" height="12" rx="1.5" fill="#d4a574" />
      <rect x="18" y="30" width="16" height="3" rx="1.5" fill="#c49060" />

      {/* Files in box */}
      <rect x="20" y="28" width="8" height="8" rx="1" fill="#2563eb" />
      <rect x="22" y="27" width="7" height="7" rx="1" fill="white" />
      <line x1="24" y1="29" x2="28" y2="29" stroke="#d1d5db" strokeWidth="0.8" />
      <line x1="24" y1="31" x2="27" y2="31" stroke="#d1d5db" strokeWidth="0.8" />

      {/* Tail */}
      <circle cx="12" cy="38" r="3" fill="#fde8c8" />
    </svg>
  );
}
