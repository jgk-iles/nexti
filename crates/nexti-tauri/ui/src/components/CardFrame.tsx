// A card in a sandboxed iframe (allow-scripts, no same-origin) loaded from
// the nexti:// card shell, which has a CSP that blocks all network access.
// The frame is told what to show with postMessage: `message` is posted when
// the frame is ready and whenever it changes identity, so callers keep it
// stable between renders. Keep a CardFrame mounted at the same place in the
// tree: a moved or remounted iframe reloads and flashes blank.
import { useEffect, useRef } from 'react';
import { useStore, type CardMessage } from '../store';
import { frameKey, handleKey } from '../actions/keys';

interface Props {
  title: string;
  message: CardMessage | null;
  /** Called with the frame's window once it loads, and null on unmount. */
  onWindow?: (w: Window | null) => void;
  /** Text typed into a {{type:}} box. */
  onTyped?: (value: string) => void;
  /** The frame says it is (re)loaded and ready for a card. */
  onReady?: () => void;
}

export function CardFrame({ title, message, onWindow, onTyped, onReady }: Props) {
  const base = useStore((s) => s.base);
  const ref = useRef<HTMLIFrameElement>(null);
  const ready = useRef(false);
  const latest = useRef({ message, onTyped, onReady });
  latest.current = { message, onTyped, onReady };

  useEffect(() => {
    const frame = ref.current!;
    onWindow?.(frame.contentWindow);
    const onMessage = (e: MessageEvent) => {
      if (e.source !== frame.contentWindow || !e.data) return;
      const d = e.data as { type: string; key?: string; ctrl?: boolean; value?: unknown };
      if (d.type === 'ready') {
        ready.current = true;
        if (latest.current.onReady) latest.current.onReady();
        else if (latest.current.message) frame.contentWindow?.postMessage(latest.current.message, '*');
      } else if (d.type === 'typed') {
        latest.current.onTyped?.(String(d.value || ''));
      } else if (d.type === 'key' && d.key) {
        handleKey(frameKey(d.key, !!d.ctrl));
      }
    };
    window.addEventListener('message', onMessage);
    return () => {
      window.removeEventListener('message', onMessage);
      onWindow?.(null);
    };
  }, []);

  useEffect(() => {
    if (ready.current && message) ref.current?.contentWindow?.postMessage(message, '*');
  }, [message]);

  return <iframe ref={ref} title={title} sandbox="allow-scripts" src={`${base}/card.html`} />;
}
