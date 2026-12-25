// @vitest-environment happy-dom
import {act, useState} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {LanguageProvider} from '../i18n/LanguageProvider';
import {afterQuestion, Question} from './Question';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root;
let container: HTMLDivElement;
let clock: number;
beforeEach(() => {
  clock = 0;
  vi.useFakeTimers({toFake: ['setTimeout', 'clearTimeout', 'requestAnimationFrame', 'cancelAnimationFrame']});
  vi.spyOn(performance, 'now').mockImplementation(() => clock);
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => { act(() => root.unmount()); vi.runAllTimers(); container.remove(); vi.useRealTimers(); vi.restoreAllMocks(); });

const behind = vi.fn();
const pressed = vi.fn();
const answers = vi.fn();
function Page() {
  const [asked, setAsked] = useState<Element | null>(null);
  return <LanguageProvider preferred={['en-GB']}>
    <button id="ask" onClick={event => setAsked(event.currentTarget)}>Ask</button>
    <button id="behind" onPointerDown={pressed} onClick={behind}>Behind</button>
    {asked && <Question title="Sure?" confirm="Yes" opener={asked} onConfirm={() => { answers('yes'); setAsked(null); }} onCancel={() => { answers('no'); setAsked(null); }}><p>For good.</p></Question>}
  </LanguageProvider>;
}
/** One press of a mouse or a finger, and whether its press was left alone, so that it may move the focus. */
function press(target: Element, {x = 100, y = 700, held = 0} = {}) {
  const at = {bubbles: true, cancelable: true, clientX: x, clientY: y};
  let free = true;
  act(() => { target.dispatchEvent(new PointerEvent('pointerdown', at)); free = target.dispatchEvent(new MouseEvent('mousedown', {...at, detail: 1})); });
  pass(held);
  act(() => { target.dispatchEvent(new PointerEvent('pointerup', at)); target.dispatchEvent(new MouseEvent('mouseup', {...at, detail: 1})); target.dispatchEvent(new MouseEvent('click', {...at, detail: 1})); });
  return free;
}
/** Time goes by, for the timers and the clock alike. */
function pass(ms: number) { act(() => { clock += ms; vi.advanceTimersByTime(ms); }); }
const key = (target: Element) => act(() => { target.dispatchEvent(new MouseEvent('click', {bubbles: true, cancelable: true, clientX: 100, clientY: 700, detail: 0})); });
const byId = (id: string) => container.querySelector<HTMLElement>(`#${id}`)!;
const answer = (index: number) => container.querySelectorAll<HTMLElement>('dialog .ui-question__answers button')[index]!;
function open() {
  act(() => { root.render(<Page />); });
  key(byId('ask'));
  clock += 1000;
  for (const mock of [behind, pressed, answers]) mock.mockClear();
}

describe('the second press of a double click on an answer', () => {
  it('does not reach the page behind, whatever the answer', () => {
    for (const [index, said] of [[0, 'yes'], [1, 'no']] as const) {
      open();
      press(answer(index));
      expect(answers.mock.calls).toEqual([[said]]);
      expect(container.querySelector('dialog')).toBeNull();
      pass(200);
      expect(press(byId('behind'), {x: 104, y: 697})).toBe(false);
      expect(behind).not.toHaveBeenCalled();
      expect(pressed).not.toHaveBeenCalled();
      pass(2_000);
    }
  });

  it('does not either when it is let go of late', () => {
    open();
    press(answer(0));
    pass(500);
    press(byId('behind'), {held: 900});
    expect(behind).not.toHaveBeenCalled();
    // The one after is the member's own.
    pass(200);
    expect(press(byId('behind'))).toBe(true);
    expect(behind).toHaveBeenCalledTimes(1);
  });

  it('is only that: elsewhere, later and from the keyboard the page answers at once', () => {
    open();
    press(answer(0));
    expect(press(byId('behind'), {x: 100, y: 300})).toBe(true);
    key(byId('behind'));
    expect(behind).toHaveBeenCalledTimes(2);
    pass(700);
    expect(press(byId('behind'))).toBe(true);
    expect(behind).toHaveBeenCalledTimes(3);
  });

  it('holds nothing back after an answer from the keyboard', () => {
    open();
    key(answer(0));
    expect(answers.mock.calls).toEqual([['yes']]);
    expect(press(byId('behind'))).toBe(true);
    expect(behind).toHaveBeenCalledTimes(1);
  });

  it('leaves a question asked right afterwards as answerable as any', () => {
    open();
    press(answer(0));
    key(byId('ask'));
    // In the same place: the rest of the double click answers nothing.
    press(answer(0));
    expect(answers.mock.calls).toEqual([['yes']]);
    expect(container.querySelector('dialog')).not.toBeNull();
    pass(700);
    press(answer(0));
    expect(answers.mock.calls).toEqual([['yes'], ['yes']]);
  });

  it('is held back too when the page the question was on has gone', () => {
    open();
    press(answer(0));
    act(() => { root.render(<button id="next" onClick={behind}>Next page</button>); });
    press(byId('next'));
    expect(behind).not.toHaveBeenCalled();
    pass(700);
    press(byId('next'));
    expect(behind).toHaveBeenCalledTimes(1);
  });

  it('nor does a third or a fourth, until the time is over', () => {
    open();
    press(answer(0));
    for (const _ of [1, 2, 3]) {
      pass(110);
      press(byId('behind'), {held: 60});
    }
    expect(pressed).not.toHaveBeenCalled();
    expect(behind).not.toHaveBeenCalled();
    // Between them, a press elsewhere is the member's own.
    expect(press(byId('behind'), {y: 300})).toBe(true);
    pass(100);
    expect(press(byId('behind'))).toBe(true);
    expect(behind).toHaveBeenCalledTimes(2);
  });

  it('is not waited for without end when nothing says that it was let go of', () => {
    open();
    press(answer(0));
    const at = {bubbles: true, cancelable: true, clientX: 100, clientY: 700};
    act(() => { byId('behind').dispatchEvent(new PointerEvent('pointerdown', at)); });
    pass(5_000);
    expect(press(byId('behind'))).toBe(true);
    expect(pressed).toHaveBeenCalledTimes(1);
    expect(behind).toHaveBeenCalledTimes(1);
  });

  it('stops there too when the answer was a tap beside the question', () => {
    open();
    press(container.querySelector('dialog')!, {y: 100});
    expect(answers.mock.calls).toEqual([['no']]);
    press(byId('behind'), {y: 100});
    expect(behind).not.toHaveBeenCalled();
    pass(700);
    press(byId('behind'), {y: 100});
    expect(behind).toHaveBeenCalledTimes(1);
  });
});

describe('what is done once a question has gone', () => {
  it('waits for its step back in the history, after which the browser scrolls to where it was', async () => {
    const back = vi.spyOn(window.history, 'back').mockImplementation(() => undefined);
    const done = vi.fn();
    act(() => { root.render(<Page />); });
    afterQuestion(done);
    expect(done).toHaveBeenCalledTimes(1);
    key(byId('ask'));
    clock += 1000;
    key(answer(0));
    done.mockClear();
    const never = vi.fn();
    afterQuestion(done);
    afterQuestion(never)();
    pass(10);
    expect(back).toHaveBeenCalledTimes(1);
    expect(done).not.toHaveBeenCalled();
    window.history.replaceState(null, '');
    act(() => { window.dispatchEvent(new PopStateEvent('popstate')); });
    pass(100);
    expect(done).toHaveBeenCalledTimes(1);
    expect(never).not.toHaveBeenCalled();
  });

  it('is done all the same when the browser does not step back', () => {
    vi.spyOn(window.history, 'back').mockImplementation(() => undefined);
    open();
    key(answer(0));
    const done = vi.fn();
    afterQuestion(done);
    pass(1_500);
    expect(done).toHaveBeenCalledTimes(1);
    window.history.replaceState(null, '');
  });

  it('leaves nothing to go wrong once the page itself has gone', () => {
    vi.spyOn(window.history, 'back').mockImplementation(() => undefined);
    open();
    key(answer(0));
    pass(10);
    const page = window;
    vi.stubGlobal('window', undefined);
    try { expect(() => vi.advanceTimersByTime(1_500)).not.toThrow(); } finally { vi.stubGlobal('window', page); }
    const after = vi.fn();
    pass(1_500);
    page.dispatchEvent(new PopStateEvent('popstate'));
    pass(100);
    afterQuestion(after);
    expect(after).toHaveBeenCalledTimes(1);
    page.history.replaceState(null, '');
  });
});
