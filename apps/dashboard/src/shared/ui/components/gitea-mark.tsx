/** A cup of tea, for Gitea and for Forgejo, which speaks the same API. */
export function GiteaMark({ className }: { className?: string }) {
  return (
    <svg
      viewBox="0 0 24 24"
      className={className}
      aria-hidden="true"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.8"
      strokeLinecap="round"
      strokeLinejoin="round"
    >
      <path d="M3 8h14v6a5 5 0 0 1-5 5H8a5 5 0 0 1-5-5V8Z" />
      <path d="M17 9.5h1.5a2.75 2.75 0 0 1 0 5.5H17" />
      <path d="M9 8v3.5M7.5 11.5h3v3h-3zM8 2.5v2.5M12 2.5v2.5" />
    </svg>
  );
}
