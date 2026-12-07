// The pairing chat, shared by the Pair screen and the Add screen's panel:
// messages, tool calls, plans, permission requests and the composer.
import { useLayoutEffect, useRef, useState, type KeyboardEvent, type Ref } from 'react';
import { answerPermission } from '../actions/pair';
import type { Entry, PairView, PermissionView } from '../types';

export function EntryView({ e }: { e: Entry }) {
  switch (e.kind) {
    case 'user': return <div className="msg user">{e.text}</div>;
    // Rendered from markdown in Rust; raw HTML from the agent arrives escaped.
    case 'agent': return <div className="msg agent" dangerouslySetInnerHTML={{ __html: e.html }} />;
    case 'thought': return <div className="msg thought">{e.text}</div>;
    case 'tool': {
      const mark = e.status === 'completed' ? '✓' : e.status === 'failed' ? '✗' : '…';
      const times = e.repeats > 1 ? ` ×${e.repeats}` : '';
      return <div className={'msg tool ' + e.status}><span className="mark">{mark}</span>{e.title + times}</div>;
    }
    case 'plan': return <div className="msg plan">Plan<ol>{e.steps.map((s, i) => <li key={i}>{s}</li>)}</ol></div>;
    default: return <div className="msg notice">{(e as { text?: string }).text}</div>;
  }
}

export function Permission({ req }: { req: PermissionView }) {
  return (
    <div className="permission">
      <div>{req.title}</div>
      <div className="choices">
        {req.choices.map((c) => (
          <button key={c.id} className={c.kind.startsWith('allow') ? 'btn primary' : 'btn'} onClick={() => answerPermission(c.id)}>
            {c.label}
          </button>
        ))}
        <button className="btn" onClick={() => answerPermission(null)}>Cancel</button>
      </div>
    </div>
  );
}

/** The chat log; stays scrolled to the bottom while you are at the bottom. */
export function ChatLog({ pair, className = 'chat' }: { pair: PairView; className?: string }) {
  const ref = useRef<HTMLDivElement>(null);
  const atBottom = useRef(true);
  useLayoutEffect(() => {
    const el = ref.current;
    if (el && atBottom.current) el.scrollTop = el.scrollHeight;
  });
  return (
    <div ref={ref} className={className}
      onScroll={(e) => { const c = e.currentTarget; atBottom.current = c.scrollHeight - c.scrollTop - c.clientHeight < 40; }}>
      {pair.entries.map((e, i) => <EntryView key={i} e={e} />)}
      {pair.permission ? <Permission req={pair.permission} /> : null}
    </div>
  );
}

interface ComposerProps {
  placeholder: string;
  disabled: boolean;
  sendDisabled: boolean;
  /** Send the text; resolve true when it was taken (the box then clears). */
  onSend: (text: string) => boolean | Promise<boolean>;
  inputRef?: Ref<HTMLTextAreaElement>;
  autoFocus?: boolean;
}

export function Composer({ placeholder, disabled, sendDisabled, onSend, inputRef, autoFocus }: ComposerProps) {
  const [text, setText] = useState('');
  const ta = useRef<HTMLTextAreaElement | null>(null);
  const grow = () => {
    const el = ta.current;
    if (el) { el.style.height = 'auto'; el.style.height = el.scrollHeight + 'px'; }
  };
  useLayoutEffect(grow, [text]);
  useLayoutEffect(() => {
    if (autoFocus && !disabled && document.activeElement !== ta.current) ta.current?.focus();
  });
  const send = async () => {
    const value = text;
    if (await onSend(value)) setText('');
  };
  const onKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing) { e.preventDefault(); send(); }
  };
  return (
    <div className="composer">
      <textarea
        ref={(el) => {
          ta.current = el;
          if (typeof inputRef === 'function') inputRef(el);
          else if (inputRef) (inputRef as { current: HTMLTextAreaElement | null }).current = el;
        }}
        rows={1} placeholder={placeholder} disabled={disabled} value={text}
        onChange={(e) => setText(e.target.value)} onKeyDown={onKeyDown}
      />
      <button className="btn primary" disabled={sendDisabled} onClick={send}>Send</button>
    </div>
  );
}
