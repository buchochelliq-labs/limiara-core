import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {FeatureReads, REREAD_EVERY_MS} from './featureReads';
import {HOLD_AFTER_MS, HOLD_MS} from './revalidation';

/** The longest a read takes: `loadWorkspaceNavigation` ends it then. */
const READ_MS = 30_000;
type Host = 'good' | 'slow' | 'silent' | 'locked' | 'broken' | 'denied';
type Step = Exclude<Host, 'good'> | 'leave' | 'return' | 'unmount';
const steps: readonly Step[] = ['slow', 'silent', 'locked', 'broken', 'denied', 'leave', 'return', 'unmount'];
const refusals = {locked: {status: 409, code: 'storage.workspace_locked'}, broken: {status: 503}, denied: {status: 403}};

/** The shell and its host, with what must hold checked every half second. */
function shell() {
  let host: Host = 'good';
  let front = true;
  let shown: 'nothing' | 'loading' | 'pages' | 'gone' = 'nothing';
  let covered = false;
  /** Time in front: in all, and when the reads since the last good answer went out and failed. */
  let time = 0;
  let sentAt: number | undefined;
  let failedAt: number | undefined;
  let loadingFor = 0;
  let asked = 0;
  const reads = new FeatureReads<string>({
    read: (workspace, signal) => new Promise((resolve, reject) => {
      asked += 1;
      if (shown === 'pages') sentAt ??= time;
      const fail = (reason: unknown) => { if (!signal.aborted && shown === 'pages') failedAt ??= time; reject(reason); };
      signal.addEventListener('abort', () => reject(new Error('ended')));
      if (host === 'good') setTimeout(() => resolve(workspace), 50);
      else if (host === 'slow') setTimeout(() => resolve(workspace), 25_000);
      else if (host === 'silent') setTimeout(() => fail(new Error('no answer')), READ_MS);
      else { const refusal = refusals[host]; setTimeout(() => fail(refusal), 50); }
    }),
    inFront: () => front,
    answered: () => { shown = 'pages'; sentAt = undefined; failedAt = undefined; },
    gone: () => { shown = 'gone'; sentAt = undefined; failedAt = undefined; },
    locked: now => { covered = now; },
  });
  const open = (workspace: string) => { shown = 'loading'; sentAt = undefined; failedAt = undefined; loadingFor = 0; reads.open(workspace); };
  const pass = async (ms: number) => {
    for (let gone = 0; gone < ms; gone += 500) {
      await vi.advanceTimersByTimeAsync(500);
      if (front) time += 500;
      loadingFor = shown === 'loading' ? loadingFor + 500 : 0;
      if (loadingFor > READ_MS + 500) throw new Error('it loads for ever');
      if (shown === 'pages' && failedAt !== undefined && time - failedAt > HOLD_MS + 500) throw new Error('pages past their time');
      if (shown === 'pages' && sentAt !== undefined && time - sentAt > HOLD_AFTER_MS + HOLD_MS + 500) throw new Error('pages past their time without an answer');
      if (covered && shown !== 'pages') throw new Error('a cover over nothing');
    }
  };
  const move = (to: boolean) => { front = to; reads.moved(); };
  return {
    open, pass, move,
    answers: (next: Host) => { host = next; },
    again: () => reads.again(),
    renew: () => reads.renew(),
    stop: () => { shown = 'nothing'; reads.stop(); },
    get shown() { return shown; }, get covered() { return covered; }, get asked() { return asked; },
  };
}

/** Three steps each, in every order, with repeats. */
const sequences = steps.flatMap(one => steps.flatMap(two => steps.map(three => [one, two, three] as const)));

describe('reading the features of a workspace', () => {
  beforeEach(() => { vi.useFakeTimers(); });
  afterEach(() => { vi.useRealTimers(); });

  describe.each(['first load', 'switch', 're-read'] as const)('from a %s', from => {
    it.each([[1_000], [12_000], [40_000]])('never sticks, never shows pages too long and always recovers, with %i ms between any three steps', async wait => {
      for (const sequence of sequences) {
        const app = shell();
        try {
          if (from !== 'first load') { app.open('a'); await app.pass(1_000); expect(app.shown).toBe('pages'); }
          const [first, ...rest] = sequence;
          const act = (step: Step) => {
            if (step === 'leave') app.move(false);
            else if (step === 'return') app.move(true);
            else if (step === 'unmount') app.stop();
            else app.answers(step);
          };
          act(first);
          if (first !== 'unmount') { if (from === 're-read') app.again(); else app.open('b'); }
          await app.pass(wait);
          for (const step of rest) { act(step); await app.pass(wait); }
          if ((sequence as readonly Step[]).includes('unmount')) {
            const asked = app.asked;
            await app.pass(READ_MS * 3);
            expect(app.asked).toBe(asked);
            expect(app.shown).toBe('nothing');
            expect(app.covered).toBe(false);
          } else {
            app.answers('good');
            await app.pass(READ_MS + REREAD_EVERY_MS + 1_000);
            expect(app.shown).toBe('pages');
            expect(app.covered).toBe(false);
          }
        } catch (reason) {
          throw new Error(`${from}: ${sequence.join(', ')}: ${String(reason)}`);
        } finally {
          app.stop();
        }
        vi.clearAllTimers();
      }
    }, 120_000);
  });

  it.each([['good', 'pages'], ['slow', 'pages'], ['broken', 'gone'], ['denied', 'gone'], ['silent', 'gone']] as const)('takes the %s answer of the load itself after the app left and came back', async (host, shown) => {
    for (const from of ['first load', 'switch']) {
      const app = shell();
      if (from === 'switch') { app.open('a'); await app.pass(1_000); }
      app.answers(host);
      const asked = app.asked;
      app.open('b');
      app.move(false);
      app.move(true);
      await vi.advanceTimersByTimeAsync(READ_MS + 10);
      expect(app.asked - asked, from).toBeGreaterThan(0);
      expect(app.shown, from).toBe(shown);
      app.stop();
    }
  });

  it('takes no answer for a workspace that another has replaced', async () => {
    const answered = vi.fn();
    const reads = new FeatureReads<string>({read: workspace => new Promise(resolve => { setTimeout(() => resolve(workspace), workspace === 'a' ? 200 : 100); }), inFront: () => true, answered, gone: vi.fn(), locked: vi.fn()});
    reads.open('a');
    reads.open('b');
    await vi.advanceTimersByTimeAsync(1_000);
    expect(answered.mock.calls).toEqual([['b', true]]);
    reads.stop();
    expect(vi.getTimerCount()).toBe(0);
  });

  it('gives the pages the same time however often the app leaves and comes back', async () => {
    const app = shell();
    app.open('a');
    await app.pass(1_000);
    app.answers('silent');
    app.again();
    for (let index = 0; index < 16; index += 1) { app.move(false); await app.pass(60_000); app.move(true); await app.pass(5_000); }
    expect(app.shown).toBe('gone');
  });

  it('reads at once, in place of a read that is out, when what they are asked in changed', async () => {
    const app = shell();
    app.renew();
    expect(app.asked).toBe(0);
    app.answers('slow');
    app.open('a');
    app.answers('good');
    app.renew();
    expect(app.asked).toBe(2);
    await app.pass(500);
    expect(app.shown).toBe('pages');
    app.stop();
  });
});
