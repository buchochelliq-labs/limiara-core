import {expect, it} from 'vitest';
import {fit, isMark, pictureSize} from './strokes';

it('takes a line for a mark, and a tap or a tremble for none', () => {
  expect(isMark([])).toBe(false);
  expect(isMark([[{x: 5, y: 5}]])).toBe(false);
  expect(isMark([[{x: 5, y: 5}, {x: 6, y: 6}]])).toBe(false);
  expect(isMark([[{x: 0, y: 0}, {x: 40, y: 0}]])).toBe(true);
});

it('makes a picture no larger than the shell takes, whatever the screen', () => {
  expect(pictureSize({width: 360, height: 300})).toEqual({width: 720, height: 600, scale: 2});
  for (const size of [{width: 1400, height: 300}, {width: 320, height: 900}, {width: 0, height: 0}]) {
    const picture = pictureSize(size);
    expect(picture.width).toBeLessThanOrEqual(1200);
    expect(picture.height).toBeLessThanOrEqual(600);
    expect(Math.min(picture.width, picture.height)).toBeGreaterThanOrEqual(1);
  }
});

it('keeps the shape when the phone is turned', () => {
  expect(fit([[{x: 100, y: 50}]], {width: 400, height: 300}, {width: 200, height: 300})).toEqual([[{x: 50, y: 25}]]);
  expect(fit([[{x: 100, y: 50}]], {width: 200, height: 300}, {width: 400, height: 300})).toEqual([[{x: 100, y: 50}]]);
});
