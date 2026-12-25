// Browser journey for deleting for good and emptying the recycle bin (ADR 0056 §5).
//
//   node tests/objects-acceptance/recycle-bin.mjs
//
// Expects a bin that holds "Bin deal" with two lines, and the regions "Folly"
// and "Grotto"; leaves it empty. Settings as for browser.mjs, whose journey
// needs its records and so cannot end this way.
import {mkdir} from 'node:fs/promises';
import {join} from 'node:path';
import {chromium} from '@playwright/test';
import {serveShell} from './serve.mjs';

const sessionToken = process.env.SESSION_TOKEN;
const viewerToken = process.env.VIEWER_TOKEN;
const screenshots = process.env.SCREENSHOT_DIR ?? '';
if (!sessionToken || !viewerToken) {
  console.error('SESSION_TOKEN and VIEWER_TOKEN are required');
  process.exit(2);
}
const {origin, close} = await serveShell(new URL(process.env.API_BASE ?? 'http://127.0.0.1:18091'));
const step = message => console.log(`   - ${message}`);
const shot = async (page, name) => {
  if (!screenshots) return;
  await mkdir(screenshots, {recursive: true});
  await page.screenshot({path: join(screenshots, `${name}.png`)});
};
const check = (holds, message) => { if (!holds) throw new Error(message); };

const browser = await chromium.launch();
let failed = false;
let page;
const open = async token => {
  const context = await browser.newContext({viewport: {width: 390, height: 844}});
  await context.addCookies([{name: 'platform_session', value: token, url: origin, httpOnly: true, sameSite: 'Lax'}]);
  page = await context.newPage();
  page.setDefaultTimeout(15_000);
  await page.goto(`${origin}/recycle-bin`);
  await page.getByRole('heading', {level: 1, name: 'Recycle bin', exact: true}).waitFor();
  return page;
};
try {
  step('a member without the right to modify every record is offered neither');
  await open(viewerToken);
  await page.locator('.ui-skeleton').waitFor({state: 'detached'});
  check(await page.getByRole('button', {name: 'Empty bin'}).count() === 0, 'only administrators empty the bin');
  await page.context().close();

  step('deleting for good asks first, and Escape and Back mean no');
  await open(sessionToken);
  const row = name => page.locator('[data-bin-row]').filter({hasText: name});
  const remove = page.getByRole('button', {name: 'Delete for good', exact: true});
  const question = page.getByRole('alertdialog', {name: 'Delete 3 records for good?'});
  await row('Bin deal').waitFor();
  await page.getByRole('button', {name: 'Select', exact: true}).click();
  await row('Bin deal').getByRole('checkbox').check();
  await remove.click();
  await question.getByText('and 2 linked records').waitFor();
  const cancel = question.getByRole('button', {name: 'Cancel', exact: true});
  check(await cancel.evaluate(element => element === document.activeElement), 'Cancel has the focus');
  await shot(page, '08-delete-for-good');
  await page.keyboard.press('Escape');
  await question.waitFor({state: 'detached'});
  check(await remove.evaluate(element => element === document.activeElement), 'the focus returns to what asked');

  step('at twice the text size it opens with its heading in view, and both answers');
  for (const [width, height] of [[390, 844], [844, 390]]) {
    await page.setViewportSize({width, height});
    await page.evaluate(() => { document.documentElement.style.fontSize = '200%'; });
    await remove.evaluate(element => element.click());
    await question.waitFor();
    check(await question.evaluate(dialog => {
      const {top} = dialog.getBoundingClientRect();
      return dialog.scrollTop === 0 && [dialog.querySelector('h2'), ...dialog.querySelectorAll('button')].every(item => {
        const box = item.getBoundingClientRect();
        return box.top >= Math.max(top, 0) && box.bottom <= window.innerHeight;
      });
    }), `the heading and the answers fit ${width} by ${height}`);
    await page.keyboard.press('Escape');
    await question.waitFor({state: 'detached'});
    await page.evaluate(() => { document.documentElement.style.fontSize = ''; });
  }
  await page.setViewportSize({width: 390, height: 844});
  await row('Bin deal').getByRole('checkbox', {checked: true}).waitFor();

  await remove.click();
  await question.waitFor();
  await page.goBack();
  await question.waitFor({state: 'detached'});
  check(new URL(page.url()).pathname === '/recycle-bin' && await row('Bin deal').count() === 1, 'Back takes away the question, not the page');

  step('a double tap that asks does not also answer; a yes deletes what was shown');
  await remove.dblclick();
  await question.waitFor();
  await page.waitForTimeout(700);
  await question.getByRole('button', {name: 'Delete 3 for good', exact: true}).click();
  await page.getByText('3 records were deleted for good.').first().waitFor();
  await row('Bin deal').waitFor({state: 'detached'});

  step('emptying is for the whole bin: not offered beside a search, and the question counts all of it');
  const empty = page.getByRole('button', {name: 'Empty bin', exact: true});
  await empty.waitFor();
  await page.getByRole('button', {name: 'Search and filters', exact: true}).click();
  await page.getByLabel('Search by name', {exact: true}).fill('Folly');
  await row('Grotto').waitFor({state: 'detached'});
  await page.getByRole('button', {name: 'Hide search and filters', exact: true}).click();
  check(await empty.count() === 0, 'not offered for a part of the bin');
  await page.getByRole('button', {name: 'Search and filters (in use)', exact: true}).click();
  await page.getByRole('button', {name: 'Clear', exact: true}).click();
  await page.getByRole('button', {name: 'Hide search and filters', exact: true}).click();
  await empty.click();
  const all = page.getByRole('alertdialog', {name: 'Empty the whole recycle bin?'});
  await all.getByText('All 2 records go, also those this page does not show.').waitFor();
  await shot(page, '09-empty-the-bin');
  await page.waitForTimeout(700);
  await all.getByRole('button', {name: 'Delete 2 for good', exact: true}).click();
  await page.getByText('2 records were deleted for good.').first().waitFor();
  await page.getByText('The recycle bin is empty').first().waitFor();
  // The question's own place in the history is gone with it.
  check(await page.evaluate(() => history.state?.question) !== true, 'nothing of the question is left for Back');
} catch (error) {
  failed = true;
  console.error(`recycle bin journey failed: ${error instanceof Error ? error.message : String(error)}`);
  if (page) await shot(page, 'recycle-bin-failure').catch(() => undefined);
} finally {
  await browser.close();
  close();
}
process.exit(failed ? 1 : 0);
