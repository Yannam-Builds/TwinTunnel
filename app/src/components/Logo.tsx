// The TwinTunnel mark, on nothing: two interlocking tunnel shapes.
export function Logo({ className }: { className?: string }) {
  return (
    <svg viewBox="266 266 722 722" className={className} aria-hidden>
      <g fill="currentColor" transform="translate(627 627) scale(1.1) translate(-627 -627)">
        <path d="M303 454 384 372H785V513H686V471H410V772H303Z" />
        <path d="M462 612 539 534H887L951 598V882H842V635H567V882H462Z" />
      </g>
    </svg>
  )
}
