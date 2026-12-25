// @vitest-environment happy-dom
import {act, useState} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {LanguageProvider} from '../i18n/LanguageProvider';
import {Question} from './Question';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root;
let container: HTMLDivElement;
let clock: number;
beforeEach(() => {
  clock = 0;
  vi.useFakeTimers();
  vi.spyOn(performance, 'now').mockImplementation(() => clock);
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => { act(() => { vi.runAllTimers(); root.unmount(); }); container.remove(); vi.useRealTimers(); vi.restoreAllMocks(); });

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
  act(() => { vi.advanceTimersByTime(held); });
  act(() => { target.dispatchEvent(new PointerEvent('pointerup', at)); target.dispatchEvent(new MouseEvent('mouseup', {...at, detail: 1})); target.dispatchEvent(new MouseEvent('click', {...at, detail: 1})); });
  return free;
}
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
      act(() => { vi.advanceTimersByTime(200); });
      expect(press(byId('behind'), {x: 104, y: 697})).toBe(false);
      expect(behind).not.toHaveBeenCalled();
      expect(pressed).not.toHaveBeenCalled();
      act(() => { vi.advanceTimersByTime(2_000); });
    }
  });

  it('does not either when it is let go of late', () => {
    open();
    press(answer(0));
    act(() => { vi.advanceTimersByTime(500); });
    press(byId('behind'), {held: 900});
    expect(behind).not.toHaveBeenCalled();
    // The one after is the member's own.
    act(() => { vi.advanceTimersByTime(200); });
    expect(press(byId('behind'))).toBe(true);
    expect(behind).toHaveBeenCalledTimes(1);
  });

  it('is only that: elsewhere, later and from the keyboard the page answers at once', () => {
    open();
    press(answer(0));
    expect(press(byId('behind'), {x: 100, y: 300})).toBe(true);
    key(byId('behind'));
    expect(behind).toHaveBeenCalledTimes(2);
    act(() => { vi.advanceTimersByTime(700); });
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
    act(() => { vi.advanceTimersByTime(700); });
    clock += 700;
    press(answer(0));
    expect(answers.mock.calls).toEqual([['yes'], ['yes']]);
  });

  it('is held back too when the page the question was on has gone', () => {
    open();
    press(answer(0));
    act(() => { root.render(<button id="next" onClick={behind}>Next page</button>); });
    press(byId('next'));
    expect(behind).not.toHaveBeenCalled();
    act(() => { vi.advanceTimersByTime(700); });
    press(byId('next'));
    expect(behind).toHaveBeenCalledTimes(1);
  });
});
