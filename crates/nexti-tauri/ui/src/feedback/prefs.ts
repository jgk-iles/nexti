// Study feedback preferences: sound level, the run ladder, the end-of-session
// screen and motion. A local, per-device choice (like the autoplay mute), not
// collection data, so it never syncs and never touches scheduling.

export type SoundLevel = 0 | 1 | 2; // off, soft, full

export interface FeedbackPrefs {
  sound: SoundLevel;
  run: boolean;
  finish: boolean;
  reduceMotion: boolean;
}

const KEY = 'nexti.feedback';
const DEFAULTS: FeedbackPrefs = { sound: 1, run: true, finish: true, reduceMotion: false };

export function feedbackPrefs(): FeedbackPrefs {
  try {
    return { ...DEFAULTS, ...JSON.parse(localStorage.getItem(KEY) || '{}') };
  } catch {
    return { ...DEFAULTS };
  }
}

export function setFeedbackPrefs(patch: Partial<FeedbackPrefs>): FeedbackPrefs {
  const next = { ...feedbackPrefs(), ...patch };
  try { localStorage.setItem(KEY, JSON.stringify(next)); } catch { /* private mode: keep defaults */ }
  applyMotionClass();
  return next;
}

/** True when animation should be cut to fades: the app setting or the OS's. */
export function reducedMotion(): boolean {
  return feedbackPrefs().reduceMotion || matchMedia('(prefers-reduced-motion: reduce)').matches;
}

/** Mirror the app's reduce-motion choice as a class on <html> for the CSS. */
export function applyMotionClass(): void {
  document.documentElement.classList.toggle('reduce-motion', feedbackPrefs().reduceMotion);
}
