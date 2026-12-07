// Study sounds, synthesised with Web Audio: no audio files, nothing to load.
//
// Every sound in a review is half of a phrase on one root note. Showing the
// answer (or the typed-answer verdict) plays the first half; the rating
// completes it. The root is the current rung of the run ladder: each Good or
// Easy steps up a ten-note pentatonic scale, Hard holds, Again drops back to
// the bottom, and ten in a row plays a flourish and starts again.
//
// Ratings all sound in key and none is harsh: Again is a soft low tap, Hard a
// single note, Good adds a fifth, Easy a fifth and an octave. Sounds never
// wait on anything and never block input.
import { feedbackPrefs } from './prefs';

/** C major pentatonic from C5: ten rungs, as MIDI note numbers. */
export const LADDER = [72, 74, 76, 79, 81, 84, 86, 88, 91, 93];
/** The root when the run ladder is off. */
export const FIXED_ROOT = 84;

let ctx: AudioContext | null = null;
let master: GainNode | null = null;

function audio(): AudioContext | null {
  const level = feedbackPrefs().sound;
  if (!level) return null;
  try {
    if (!ctx) {
      ctx = new AudioContext();
      master = ctx.createGain();
      const lowpass = ctx.createBiquadFilter();
      lowpass.type = 'lowpass';
      lowpass.frequency.value = 5200;
      master.connect(lowpass).connect(ctx.destination);
    }
    if (ctx.state === 'suspended') void ctx.resume();
    master!.gain.value = level === 1 ? 0.5 : 1;
    return ctx;
  } catch {
    return null;
  }
}

const hz = (note: number) => 440 * Math.pow(2, (note - 69) / 12);

interface Voice { at?: number; dur?: number; gain?: number; type?: OscillatorType; harmonics?: number }

/** One soft bell-like note: a sine with a little 2nd and 3rd harmonic. */
function tone(note: number, { at = 0, dur = 0.4, gain = 0.06, type = 'sine', harmonics = 0.18 }: Voice = {}): void {
  const a = audio();
  if (!a || !master) return;
  const start = a.currentTime + at;
  for (const [mult, amp] of [[1, 1], [2, harmonics], [3, harmonics * 0.3]] as const) {
    if (!amp) continue;
    const osc = a.createOscillator();
    const env = a.createGain();
    osc.type = type;
    osc.frequency.value = hz(note) * mult;
    env.gain.setValueAtTime(0, start);
    env.gain.linearRampToValueAtTime(gain * amp, start + 0.006);
    env.gain.exponentialRampToValueAtTime(0.0001, start + dur / mult);
    osc.connect(env).connect(master);
    osc.start(start);
    osc.stop(start + dur + 0.05);
  }
}

/** Showing the answer of a card with nothing typed: the root, quietly. */
export function revealSound(root: number): void {
  tone(root, { dur: 0.3, gain: 0.035, harmonics: 0.1 });
}

export type Verdict = 'correct' | 'accent' | 'typo' | 'wrong';

/** The typed-answer verdict, as the first half of the phrase. */
export function verdictSound(verdict: Verdict, root: number): void {
  if (verdict === 'correct') {
    tone(root, { dur: 0.4 });
    tone(root + 4, { at: 0.08, dur: 0.6, harmonics: 0.15 }); // major third: Good adds the fifth
  } else if (verdict === 'wrong') {
    tone(root - 12, { dur: 0.2, gain: 0.05, type: 'triangle', harmonics: 0 });
  } else {
    tone(root, { dur: 0.4, gain: 0.055 });
    tone(root + 2, { at: 0.08, dur: 0.5, gain: 0.045, harmonics: 0.12 }); // open, resolves on Good
  }
}

/** The rating, completing the phrase on the same root. */
export function ratingSound(rating: number, root: number): void {
  if (rating === 1) {
    tone(root - 12, { dur: 0.16, type: 'triangle', harmonics: 0 });
  } else if (rating === 2) {
    tone(root, { dur: 0.32, harmonics: 0.1 });
  } else {
    tone(root, { dur: 0.5, gain: 0.065 });
    tone(root + 7, { at: 0.05, dur: 0.5, gain: 0.05, harmonics: 0.12 });
    if (rating === 4) tone(root + 12, { at: 0.1, dur: 0.7, gain: 0.045, harmonics: 0.1 });
  }
}

/** Ten in a row: a run up the ladder and a soft chord. */
export function flourish(): void {
  LADDER.forEach((n, i) => tone(n, { at: i * 0.045, dur: 0.35, gain: 0.045, harmonics: 0.12 }));
  [84, 88, 91, 96].forEach((n) => tone(n, { at: 0.5, dur: 1.3, gain: 0.04, harmonics: 0.1 }));
}

/** The end of a session: one rising chord. */
export function finishChord(): void {
  [60, 67, 72, 76, 79, 83].forEach((n, i) => tone(n, { at: i * 0.07, dur: 1.8, gain: 0.05, harmonics: 0.12 }));
}

/** A short sample at the current level, for the settings menu. */
export function preview(): void {
  ratingSound(3, FIXED_ROOT);
}
