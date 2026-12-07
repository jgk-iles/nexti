// Small shared pieces: key hints and icons.
import type { ReactNode } from 'react';

export const Kbd = ({ k }: { k: string }) => <span className="kbd">{k}</span>;

/** "Ctrl Enter" as two keys with a space between. */
export function Keys({ keys }: { keys: string }) {
  return <>{keys.split(' ').flatMap((p, i) => (i ? [' ', <Kbd key={i} k={p} />] : [<Kbd key={i} k={p} />]))}</>;
}

export function Icon({ children }: { children: ReactNode }) {
  return <svg viewBox="0 0 24 24" aria-hidden="true">{children}</svg>;
}

export const ChevronDown = () => <Icon><path d="M6 9l6 6 6-6" /></Icon>;
export const ChevronRight = () => <Icon><path d="M9 6l6 6-6 6" /></Icon>;
export const ChevronLeft = () => <Icon><path d="M15 6l-6 6 6 6" /></Icon>;
