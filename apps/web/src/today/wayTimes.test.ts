import {readFileSync} from 'node:fs';
import {describe, expect, it} from 'vitest';

const messages = JSON.parse(readFileSync(new URL('../locales/pt.json', import.meta.url), 'utf8')) as Record<string, string>;

describe('the times of a way in Portuguese', () => {
  // "às 13:05" but "à 1:05": the article follows the hour, which a message cannot know (ADR 0042 §3).
  it('put no article before a time', () => {
    const timed = Object.entries(messages).filter(([id, text]) => id.startsWith('today.way.') && text.includes('{time}'));
    expect(timed.length).toBeGreaterThan(3);
    for (const [id, text] of timed) expect(text, id).not.toMatch(/(^|\s)(a|à|as|às|da|das|pela|pelas)\s\{time\}/i);
  });
});
