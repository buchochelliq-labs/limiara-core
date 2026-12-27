// Browser layer of the ADR 0015 object engine acceptance journey.
//
//   node tests/objects-acceptance/browser.mjs
//
// Serves the production web build (apps/web/dist) same-origin with the real
// API (API_BASE), signs in with the seeded administrator session
// (SESSION_TOKEN), and drives the object pages end to end: navigation from the
// UI contribution endpoint, the object home, create, edit, delete and restore
// from the recycle bin, quick actions defined in the Object Manager and run
// from record pages, then the Object Manager creating an object and a
// field, logging a call from the Activity timeline, and record drafts:
// autosave, restore after a reload, Cancel, the Drafts list, the expiry
// setting and sign-out (ADR 0036). Nothing here stubs
// the API. Screenshots go to SCREENSHOT_DIR.
import {mkdir} from 'node:fs/promises';
import {join} from 'node:path';
import {chromium} from '@playwright/test';
import {serveShell} from './serve.mjs';

const apiBase = new URL(process.env.API_BASE ?? 'http://127.0.0.1:18091');
const sessionToken = process.env.SESSION_TOKEN;
// A second session of the member, signed out at the end (ADR 0036 §11).
const signOutToken = process.env.SIGN_OUT_TOKEN ?? '';
const screenshots = process.env.SCREENSHOT_DIR ?? '';
if (!sessionToken) {
  console.error('SESSION_TOKEN is required');
  process.exit(2);
}

const {origin, close: closeServer} = await serveShell(apiBase);

const step = message => console.log(`   - ${message}`);
const shot = async (page, name) => {
  if (!screenshots) return;
  await mkdir(screenshots, {recursive: true});
  await page.screenshot({path: join(screenshots, `${name}.png`), fullPage: true});
};

/** Asks with `button`, says no, sees that it is still offered, then asks again and says yes with three quick presses. */
const deleteAsked = async (button, title, confirm) => {
  const question = button.page().getByRole('alertdialog', {name: title});
  for (const [answer, count] of [['Cancel', 1], [confirm, 3]]) {
    await button.click();
    await question.waitFor();
    // Answers count only once the question has been there for a moment.
    await button.page().waitForTimeout(700);
    await button.page().evaluate(() => {
      window.pressedBehind = [];
      window.hearBehind = event => { if (!event.target.closest?.('dialog')) window.pressedBehind.push(`${event.type} ${event.target.outerHTML.slice(0, 80)}`); };
      for (const type of ['pointerdown', 'mousedown', 'click']) document.addEventListener(type, window.hearBehind, true);
    });
    const {mouse} = button.page();
    const box = await question.getByRole('button', {name: answer}).boundingBox();
    await mouse.move(box.x + box.width / 2, box.y + box.height / 2);
    for (let clickCount = 1; clickCount <= count; clickCount += 1) {
      if (clickCount > 1) await button.page().waitForTimeout(150);
      await mouse.down({clickCount});
      await mouse.up({clickCount});
    }
    await question.waitFor({state: 'detached'});
    const behind = await button.page().evaluate(() => {
      for (const type of ['pointerdown', 'mousedown', 'click']) document.removeEventListener(type, window.hearBehind, true);
      return window.pressedBehind;
    });
    if (behind.length) throw new Error(`a later press of a triple click reached the page behind: ${behind.join(', ')}`);
    if (answer === 'Cancel') await button.waitFor();
  }
  await button.waitFor({state: 'detached'});
};

const browser = await chromium.launch();
let failed = false;
let page;
try {
  const context = await browser.newContext({viewport: {width: 1280, height: 900}});
  await context.addCookies([{name: 'platform_session', value: sessionToken, url: origin, httpOnly: true, sameSite: 'Lax'}]);
  page = await context.newPage();
  // BROWSER_CPU_THROTTLE=4 slows the page like a busy CI runner, to shake out timing assumptions.
  const throttle = Number(process.env.BROWSER_CPU_THROTTLE ?? '1');
  if (throttle > 1) await (await context.newCDPSession(page)).send('Emulation.setCPUThrottlingRate', {rate: throttle});
  // BROWSER_SLOW_DECRYPT_MS holds back every WebCrypto decrypt, as a slow device does when it opens drafts.
  const slowDecrypt = Number(process.env.BROWSER_SLOW_DECRYPT_MS ?? '0');
  if (slowDecrypt > 0) await context.addInitScript(delay => {
    const decrypt = SubtleCrypto.prototype.decrypt;
    SubtleCrypto.prototype.decrypt = function (...args) { return new Promise(resolve => setTimeout(resolve, delay)).then(() => decrypt.apply(this, args)); };
  }, slowDecrypt);
  const timeout = 15_000;
  page.setDefaultTimeout(timeout);

  step('the rail shows Projects from the UI contribution endpoint');
  await page.goto(`${origin}/`);
  // The first app opens by default and a switch lasts for the visit (ADR 0041 §6); objects in no app are reached through All features.
  const allFeatures = async () => {
    await page.getByRole('button', {name: /switch app/}).click();
    await page.getByRole('menuitemradio', {name: /^All features/}).click();
  };
  await allFeatures();
  const nav = page.getByRole('navigation', {name: 'Primary navigation'});
  await nav.getByRole('link', {name: 'Projects'}).click();
  await page.getByRole('heading', {level: 1, name: 'Projects'}).waitFor();
  await page.getByRole('link', {name: 'Apollo Prime'}).waitFor();
  if (await page.getByRole('link', {name: 'Clients'}).count()) throw new Error('objects outside navigation must not appear in the rail');
  await shot(page, '01-object-home');

  step('the new-record modal opens on its first field and Escape returns to the list');
  const newProject = page.getByRole('button', {name: 'New project'});
  await newProject.click();
  let dialog = page.getByRole('dialog', {name: 'New project'});
  await dialog.waitFor();
  if (!(await dialog.getByLabel('Project name').evaluate(element => element === document.activeElement))) throw new Error('the modal must focus its first field');
  await page.keyboard.press('Escape');
  await dialog.waitFor({state: 'detached'});
  if (!(await newProject.evaluate(element => element === document.activeElement))) throw new Error('closing the modal must return focus to New project');

  step('Save & New keeps the modal open on a blank form for the next record');
  await newProject.click();
  await dialog.getByLabel('Project name').fill('Batch one');
  await dialog.getByRole('button', {name: 'Save & New'}).click();
  await dialog.getByText('Batch one was saved.').waitFor();
  if (await dialog.getByLabel('Project name').inputValue() !== '') throw new Error('Save & New must start a blank form');
  if (!(await dialog.getByLabel('Project name').evaluate(element => element === document.activeElement))) throw new Error('Save & New must focus the blank form');
  await dialog.getByLabel('Project name').fill('Batch two');
  await shot(page, '02-save-and-new');
  await dialog.getByRole('button', {name: 'Save', exact: true}).click();
  await page.getByRole('heading', {level: 1, name: 'Batch two'}).waitFor();
  await page.goto(`${origin}/o/custom:project`);
  await page.getByRole('link', {name: 'Batch one'}).waitFor();

  step('create a record from field metadata');
  await page.getByRole('button', {name: 'New project'}).click();
  dialog = page.getByRole('dialog', {name: 'New project'});
  await dialog.getByLabel('Project name').fill('Browser project');
  await dialog.getByLabel('Code').fill('BR-1');
  await dialog.getByLabel('Status').selectOption('won');
  await dialog.getByLabel('Starts on').fill('2026-12-01');
  await dialog.getByLabel('Client', {exact: true}).selectOption({label: 'Analytical Engines'});
  await shot(page, '02-new-record');
  await dialog.getByRole('button', {name: 'Save', exact: true}).click();
  await page.getByRole('heading', {level: 1, name: 'Browser project'}).waitFor();
  await page.getByText('Won', {exact: true}).waitFor();
  await page.getByRole('link', {name: 'Analytical Engines'}).waitFor();
  await shot(page, '03-record');

  step('New on a related list fills the parent in and stays on it (ADR 0032)');
  await page.getByRole('link', {name: 'Analytical Engines'}).click();
  await page.getByRole('heading', {level: 1, name: 'Analytical Engines'}).waitFor();
  const related = page.getByRole('region', {name: 'Projects'});
  await related.getByRole('link', {name: 'Browser project'}).waitFor();
  await related.getByRole('button', {name: 'New project'}).click();
  dialog = page.getByRole('dialog', {name: 'New project'});
  if (await dialog.getByLabel('Client', {exact: true}).inputValue() !== 'Analytical Engines') throw new Error('the related form must name its parent');
  if (!(await dialog.getByLabel('Client', {exact: true}).evaluate(element => element.readOnly))) throw new Error('the parent must not be changed from its related list');
  await dialog.getByLabel('Project name').fill('Client project');
  await dialog.getByRole('button', {name: 'Save', exact: true}).click();
  await dialog.waitFor({state: 'detached'});
  await page.getByRole('heading', {level: 1, name: 'Analytical Engines'}).waitFor();
  await related.getByRole('link', {name: 'Client project'}).waitFor();
  await shot(page, '03-related-new');

  step('global New lists what the member may create and opens its form anywhere');
  const globalNew = page.getByRole('button', {name: 'New', exact: true});
  await globalNew.click();
  const menu = page.getByRole('group', {name: 'Create a record'});
  await menu.getByRole('button', {name: 'Project', exact: true}).waitFor();
  if (await menu.getByRole('button', {name: 'Client', exact: true}).count()) throw new Error('objects outside navigation must not be offered');
  await page.keyboard.press('Escape');
  await menu.waitFor({state: 'detached'});
  await globalNew.click();
  await menu.getByRole('button', {name: 'Project', exact: true}).click();
  dialog = page.getByRole('dialog', {name: 'New project'});
  await dialog.getByLabel('Project name').fill('Global project');
  await dialog.getByRole('button', {name: 'Save', exact: true}).click();
  await page.getByRole('heading', {level: 1, name: 'Global project'}).waitFor();
  await page.goto(`${origin}/o/custom:project`);
  await page.getByRole('link', {name: 'Browser project'}).click();
  await page.getByRole('heading', {level: 1, name: 'Browser project'}).waitFor();

  step('a duplicate unique value is explained, not lost');
  await page.goto(`${origin}/o/custom:project/new`);
  await page.getByLabel('Project name').fill('Copy');
  await page.getByLabel('Code').fill('br-1');
  await page.getByRole('button', {name: 'Save', exact: true}).click();
  await page.getByText('Another record already uses one of these unique values.').waitFor();
  // A failed save keeps the draft (ADR 0036 §7), so Cancel asks what to do with it.
  await page.getByRole('button', {name: 'Cancel'}).click();
  await page.getByRole('group', {name: /You have an unsaved draft/}).getByRole('button', {name: 'Discard draft'}).click();
  await page.getByRole('heading', {level: 1, name: 'Projects'}).waitFor();

  step('edit sends only the changed values');
  await page.getByRole('link', {name: 'Browser project'}).click();
  await page.getByRole('button', {name: 'Edit', exact: true}).click();
  dialog = page.getByRole('dialog', {name: 'Edit Browser project'});
  await dialog.getByLabel('Code').fill('BR-2');
  await dialog.getByRole('button', {name: 'Save', exact: true}).click();
  await dialog.waitFor({state: 'detached'});
  await page.getByText('BR-2', {exact: true}).waitFor();

  step('archive hides the record from the list; unarchive brings it back');
  await page.getByRole('button', {name: 'Archive', exact: true}).click();
  await page.getByText('This record is archived').waitFor();
  await page.goto(`${origin}/o/custom:project`);
  await page.getByRole('heading', {level: 1, name: 'Projects'}).waitFor();
  await page.getByRole('link', {name: 'Batch one'}).waitFor();
  if (await page.getByRole('link', {name: 'Browser project'}).count() !== 0) throw new Error('an archived record must leave the default list');
  await page.getByLabel('Show', {exact: true}).selectOption('archived');
  await page.getByRole('link', {name: 'Browser project'}).click();
  await page.getByRole('heading', {level: 1, name: 'Browser project'}).waitFor();
  await page.getByRole('button', {name: 'Unarchive', exact: true}).click();
  await page.getByRole('button', {name: 'Archive', exact: true}).waitFor();
  if (await page.getByText('This record is archived').count() !== 0) throw new Error('unarchiving must clear the archived state');

  step('delete moves the record to the recycle bin; restore brings it back');
  await page.getByRole('button', {name: 'Delete'}).click();
  await page.getByRole('alertdialog').getByRole('button', {name: 'Delete'}).click();
  await page.getByRole('heading', {level: 1, name: 'Projects'}).waitFor();
  await page.getByRole('button', {name: 'Recycle bin'}).click();
  // The object's list leads to the workspace's one recycle bin, with its type chosen (ADR 0056 §1).
  await page.waitForURL(`${origin}/recycle-bin?type=custom%3Aproject`);
  await page.getByRole('heading', {level: 1, name: 'Recycle bin', exact: true}).waitFor();
  const deletedRow = name => page.getByRole('row', {name: new RegExp(name)});
  await deletedRow('Browser project').getByText('Project', {exact: true}).waitFor();
  if (await page.getByLabel('Record type', {exact: true}).inputValue() !== 'custom:project') throw new Error('the object’s own type must be chosen');
  await shot(page, '04-recycle-bin');
  await deletedRow('Browser project').getByRole('button', {name: 'Restore Browser project', exact: true}).click();
  await page.getByText('Browser project was restored.').first().waitFor();
  await deletedRow('Browser project').waitFor({state: 'detached'});

  step('the workspace’s recycle bin finds records of every object and puts links between them back (ADR 0056 §4)');
  // Quay linked to Harbour; Harbour was deleted first, which cleared the link, then Quay. Only restoring Quay first
  // brings the link back, which the script checks after this journey.
  await page.goto(`${origin}/`);
  await allFeatures();
  await nav.getByRole('link', {name: 'Recycle bin'}).click();
  await deletedRow('Quay').waitFor();
  await page.getByLabel('Search by name', {exact: true}).fill('harb');
  await deletedRow('Quay').waitFor({state: 'detached'});
  await deletedRow('Harbour').waitFor();
  await page.getByRole('button', {name: 'Clear', exact: true}).click();
  await deletedRow('Quay').waitFor();
  await page.getByRole('button', {name: 'Select', exact: true}).click();
  await page.getByRole('checkbox', {name: 'Select Harbour', exact: true}).check();
  await page.getByRole('checkbox', {name: 'Select Quay', exact: true}).check();
  await shot(page, '04-recycle-bin-selected');
  await page.getByRole('button', {name: 'Restore 2', exact: true}).click();
  await page.getByText('2 records were restored. 1 link was put back.').first().waitFor();

  step('record access: an administrator makes Projects private');
  await page.goto(`${origin}/settings/objects/custom:project`);
  await page.getByRole('heading', {level: 1, name: 'Project'}).waitFor();
  await page.getByLabel('Default record access').selectOption('private');
  await page.getByRole('button', {name: 'Save record settings'}).click();
  await page.getByText('Record settings for projects saved.', {exact: false}).first().waitFor();

  step('sharing: share, revoke and transfer from the record page (ADR 0016)');
  await page.goto(`${origin}/o/custom:project`);
  await page.getByRole('link', {name: 'Browser project'}).click();
  const sharing = page.getByRole('region', {name: 'Sharing'});
  await sharing.getByText('This object is private', {exact: false}).waitFor();
  await sharing.getByText('Not shared with anyone yet.').waitFor();
  await sharing.getByLabel('Member').selectOption({label: 'Viewer'});
  await sharing.getByLabel('Access').selectOption('edit');
  await sharing.getByRole('button', {name: 'Share'}).click();
  await sharing.getByRole('row', {name: /Viewer/}).getByText('Read and edit').waitFor();
  await sharing.getByLabel('Share with').selectOption('role');
  await sharing.getByLabel('Role').selectOption({label: 'Sales'});
  await sharing.getByRole('button', {name: 'Share'}).click();
  await sharing.getByRole('row', {name: /Sales/}).waitFor();
  await shot(page, '05-sharing');
  await sharing.getByRole('button', {name: 'Stop sharing with Sales'}).click();
  await sharing.getByText('No longer shared with Sales.').first().waitFor();
  await sharing.getByLabel('Change owner').selectOption({label: 'Riley Rep'});
  await sharing.getByRole('button', {name: 'Transfer'}).click();
  await sharing.getByText('Owned by').getByText('Riley Rep').waitFor();
  await sharing.getByText('Not shared with anyone yet.').waitFor();

  step('history: the record page lists tracked changes, newest first (ADR 0017)');
  const history = page.getByRole('region', {name: 'History'});
  await history.getByRole('row', {name: /Owner/}).getByText('Riley Rep').waitFor();
  await history.getByText('Restored from the recycle bin.').waitFor();
  await history.getByText('Moved to the recycle bin.').waitFor();
  await history.getByText('Created.').waitFor();
  if (await history.getByText('BR-2').count()) throw new Error('untracked fields must not appear in history');
  await shot(page, '06-history');

  step('settings: members and their reporting lines');
  await page.goto(`${origin}/settings`);
  await page.getByRole('link', {name: /Members/}).click();
  await page.getByRole('heading', {level: 1, name: 'Members'}).waitFor();
  const line = page.getByLabel('Riley Rep reports to');
  await line.waitFor();
  const selected = await line.evaluate(element => element.selectedOptions[0]?.textContent ?? '');
  if (selected !== 'Morgan Manager') throw new Error(`Riley Rep should report to Morgan Manager, not ${selected}`);

  step('settings: devices signed in with the app, and revoking one (ADR 0029)');
  await page.goto(`${origin}/settings`);
  await page.getByRole('link', {name: /^Devices/}).click();
  await page.getByRole('heading', {level: 1, name: 'Devices'}).waitFor();
  const watch = page.getByRole('row', {name: /Viewer's watch/});
  await watch.waitFor();
  if (await page.getByText('Former member').count()) throw new Error('the device list did not name its members');
  await watch.getByRole('button', {name: "Revoke Viewer's watch"}).click();
  await watch.getByRole('button', {name: 'Revoke and erase'}).click();
  // Drawn text isolates a name with U+2068/U+2069, so its direction cannot reorder the sentence (ADR 0042 §9).
  await page.getByText("\u2068Viewer's watch\u2069 is revoked.", {exact: false}).first().waitFor();
  await watch.getByText('Revoked', {exact: true}).waitFor();
  await shot(page, '07-devices');

  step('global search: instant results, keyboard choice, full results page (ADR 0020)');
  const box = page.getByRole('combobox', {name: 'Search Limiara'});
  await box.fill('browser proj');
  await page.getByRole('option', {name: /Browser project/}).waitFor();
  await shot(page, '08-search-suggestions');
  await box.press('ArrowDown');
  await box.press('Enter');
  await page.getByRole('heading', {level: 1, name: 'Browser project'}).waitFor();
  await page.keyboard.press('Control+KeyK');
  await box.fill('browser');
  await page.getByRole('option', {name: /See all results/}).waitFor();
  await box.press('Enter');
  await page.getByRole('heading', {level: 1, name: 'Results for “browser”'}).waitFor();
  await page.getByRole('region', {name: 'Projects'}).getByRole('link', {name: 'Browser project'}).waitFor();
  await shot(page, '09-search-results');

  step('settings: the query console runs the query language (ADR 0019)');
  await page.goto(`${origin}/settings`);
  await page.getByRole('link', {name: /^Query/}).click();
  await page.getByRole('heading', {level: 1, name: 'Query'}).waitFor();
  await page.getByLabel('Query', {exact: true}).fill("SELECT name, custom:code FROM custom:project WHERE custom:code = 'br-2'");
  await page.getByRole('button', {name: 'Run query'}).click();
  await page.getByRole('cell', {name: 'BR-2'}).waitFor();
  await page.getByLabel('Query', {exact: true}).fill('SELECT name FROM custom:project WHERE');
  await page.getByRole('button', {name: 'Run query'}).click();
  await page.getByRole('alert').getByText(/position/).waitFor();
  await shot(page, '10-query');

  step('validation rules: an administrator adds a rule and the record form shows it (ADR 0021)');
  await page.goto(`${origin}/settings/objects/${encodeURIComponent('custom:project')}`);
  const rules = page.getByRole('region', {name: 'Validation rules'});
  await rules.getByRole('button', {name: 'New rule'}).click();
  await rules.getByLabel('Rule name').fill('no_x_codes');
  await rules.getByLabel('Error condition').fill('BEGINS(UPPER(custom:code), "X-"');
  await rules.getByLabel('Error message').fill('Codes cannot start with X-');
  await rules.getByLabel('Show the message on').selectOption({label: 'Code'});
  await rules.getByRole('button', {name: 'Add rule'}).click();
  await rules.getByText(/expected/).first().waitFor();
  await rules.getByLabel('Error condition').fill('BEGINS(UPPER(custom:code), "X-")');
  await rules.getByRole('button', {name: 'Add rule'}).click();
  await rules.getByRole('row', {name: /no_x_codes/}).waitFor();
  await shot(page, '11-validation-rules');
  await page.goto(`${origin}/o/custom:project/new`);
  await page.getByLabel('Project name').fill('Rule check');
  await page.getByLabel('Code').fill('x-7');
  await page.getByRole('button', {name: 'Save', exact: true}).click();
  await page.getByText('Codes cannot start with X-').first().waitFor();
  await shot(page, '12-rule-blocks-save');
  await page.goto(`${origin}/settings/objects/${encodeURIComponent('custom:project')}`);
  await deleteAsked(page.getByRole('button', {name: 'Delete no_x_codes'}), 'Delete the rule “no_x_codes”?', 'Delete rule');
  await page.getByText('No validation rules yet.').waitFor();

  step('formula fields: an administrator adds one and the record page shows its value (ADR 0021)');
  await page.goto(`${origin}/settings/objects/${encodeURIComponent('custom:project')}`);
  await page.getByRole('button', {name: 'New field'}).click();
  await page.getByLabel('Field type').selectOption('formula');
  await page.getByLabel('Label', {exact: true}).fill('Code label');
  await page.getByLabel('Formula', {exact: true}).fill('"Code " & custom:code');
  await page.getByRole('button', {name: 'Add field'}).click();
  await page.getByRole('cell', {name: 'custom:code_label'}).waitFor();
  await page.goto(`${origin}/o/custom:project`);
  await page.getByRole('link', {name: 'Browser project'}).click();
  await page.getByRole('heading', {level: 1, name: 'Browser project'}).waitFor();
  await page.getByText('Code BR-2', {exact: true}).first().waitFor();
  await shot(page, '13-formula-field');

  step('automations: an administrator adds one and the next save runs it (ADR 0022)');
  await page.goto(`${origin}/settings/objects/${encodeURIComponent('custom:project')}`);
  const automations = page.getByRole('region', {name: 'Automations'});
  await automations.getByRole('button', {name: 'New automation'}).click();
  await automations.getByLabel('Automation name').fill('default_code');
  await automations.getByLabel('Runs when').selectOption('create');
  await automations.getByLabel('Only when').fill('ISBLANK(custom:code)');
  await automations.getByLabel('Field 1', {exact: true}).selectOption({label: 'Code'});
  await automations.getByLabel('Formula for field 1').fill('"AUTO-" &');
  await automations.getByRole('button', {name: 'Add automation'}).click();
  await automations.getByText(/at position/).first().waitFor();
  await automations.getByLabel('Formula for field 1').fill('"AUTO-" & RIGHT(id, 6)');
  await automations.getByRole('button', {name: 'Add automation'}).click();
  await automations.getByRole('row', {name: /default_code/}).waitFor();
  await automations.getByText('Sets Code').waitFor();
  await shot(page, '14-automations');
  await page.goto(`${origin}/o/custom:project/new`);
  await page.getByLabel('Project name').fill('Automated in the browser');
  await page.getByRole('button', {name: 'Save', exact: true}).click();
  await page.getByRole('heading', {level: 1, name: 'Automated in the browser'}).waitFor();
  await page.getByText(/^AUTO-/).first().waitFor();
  await shot(page, '15-automation-ran');
  await page.goto(`${origin}/settings/objects/${encodeURIComponent('custom:project')}`);
  await deleteAsked(page.getByRole('button', {name: 'Delete default_code'}), 'Delete the automation “default_code”?', 'Delete automation');
  await page.getByText('No automations yet.').waitFor();

  step('quick actions: an administrator adds an update action and a member runs it from a record (ADR 0032)');
  await page.goto(`${origin}/settings/objects/${encodeURIComponent('custom:project')}`);
  let quick = page.getByRole('region', {name: 'Quick actions'});
  await quick.getByText('No quick actions yet.').waitFor();
  await quick.getByRole('button', {name: 'New quick action'}).click();
  await quick.getByLabel('Label', {exact: true}).fill('Mark won');
  if (await quick.getByLabel('Action name').inputValue() !== 'mark_won') throw new Error('the action name must follow its label');
  if (await quick.getByRole('checkbox', {name: 'Code label'}).count()) throw new Error('formula fields cannot be chosen');
  // An action that neither asks for a field nor sets a preset does nothing: refused, with the engine's message.
  await quick.getByRole('button', {name: 'Add quick action'}).click();
  await quick.getByText('choose 1 to 20 fields, or none for an update action with presets').first().waitFor();
  if (await quick.getByRole('row', {name: /Mark won/}).count()) throw new Error('an action with no fields and no presets must not be added');
  await quick.getByRole('button', {name: 'Add preset'}).click();
  await quick.getByLabel('Preset field 1').selectOption({label: 'Status'});
  await quick.getByLabel('Value for preset 1').selectOption('won');
  await quick.getByRole('checkbox', {name: 'Code', exact: true}).check();
  await quick.getByRole('button', {name: 'Add quick action'}).click();
  await quick.getByRole('row', {name: /Mark won/}).getByText('Status = Won').waitFor();
  await shot(page, '16-quick-action-manager');
  await page.goto(`${origin}/o/custom:project`);
  await page.getByRole('link', {name: 'Batch one'}).click();
  await page.getByRole('heading', {level: 1, name: 'Batch one'}).waitFor();
  await page.getByRole('region', {name: 'Details'}).getByText('Open', {exact: true}).waitFor();
  await page.getByRole('button', {name: 'Mark won'}).click();
  dialog = page.getByRole('dialog', {name: 'Mark won'});
  await dialog.getByLabel('Code').waitFor();
  for (const hidden of ['Project name', 'Status', 'Starts on', 'Client']) {
    if (await dialog.getByLabel(hidden, {exact: true}).count()) throw new Error(`the action form must show only its fields, not ${hidden}`);
  }
  if (await dialog.getByRole('button', {name: 'Save & New'}).count()) throw new Error('an update action offers no Save & New');
  await dialog.getByLabel('Code').fill('BO-1');
  await shot(page, '17-quick-action-update');
  await dialog.getByRole('button', {name: 'Save', exact: true}).click();
  await dialog.waitFor({state: 'detached'});
  await page.getByRole('region', {name: 'Details'}).getByText('Won', {exact: true}).waitFor();
  await page.getByRole('region', {name: 'Details'}).getByText('BO-1', {exact: true}).waitFor();

  step('quick actions: a create action on Client makes a project through its Client field');
  await page.goto(`${origin}/settings/objects/${encodeURIComponent('custom:client')}`);
  quick = page.getByRole('region', {name: 'Quick actions'});
  await quick.getByRole('button', {name: 'New quick action'}).click();
  await quick.getByLabel('Label', {exact: true}).fill('Start project');
  await quick.getByLabel('Kind').selectOption('create');
  await quick.getByLabel('Creates').selectOption({label: 'Project (Client)'});
  if (await quick.getByRole('checkbox', {name: 'Client', exact: true}).count()) throw new Error('the reference field is set by the action, not chosen');
  await quick.getByRole('checkbox', {name: 'Project name'}).check();
  await quick.getByRole('checkbox', {name: 'Code', exact: true}).check();
  await quick.getByRole('button', {name: 'Add preset'}).click();
  await quick.getByLabel('Preset field 1').selectOption({label: 'Status'});
  await quick.getByLabel('Value for preset 1').selectOption('won');
  await quick.getByRole('button', {name: 'Add quick action'}).click();
  await quick.getByRole('row', {name: /Start project/}).getByText('Creates Project (Client)').waitFor();
  await page.goto(`${origin}/o/custom:client`);
  await page.getByRole('link', {name: 'Analytical Engines'}).click();
  await page.getByRole('heading', {level: 1, name: 'Analytical Engines'}).waitFor();
  await page.getByRole('button', {name: 'Start project'}).click();
  dialog = page.getByRole('dialog', {name: 'Start project'});
  if (await dialog.getByLabel('Client', {exact: true}).inputValue() !== 'Analytical Engines') throw new Error('the create action must name its parent');
  if (!(await dialog.getByLabel('Client', {exact: true}).evaluate(element => element.readOnly))) throw new Error('the parent must not be changed from a quick action');
  if (await dialog.getByLabel('Status', {exact: true}).count()) throw new Error('a preset the action does not show stays hidden');
  await dialog.getByLabel('Project name').fill('Quick project');
  await dialog.getByLabel('Code').fill('QP-1');
  await shot(page, '18-quick-action-create');
  await dialog.getByRole('button', {name: 'Save', exact: true}).click();
  await dialog.waitFor({state: 'detached'});
  await page.getByRole('heading', {level: 1, name: 'Analytical Engines'}).waitFor();
  await page.getByRole('region', {name: 'Projects'}).getByRole('link', {name: 'Quick project'}).click();
  await page.getByRole('heading', {level: 1, name: 'Quick project'}).waitFor();
  await page.getByRole('region', {name: 'Details'}).getByText('Won', {exact: true}).waitFor();
  await page.getByRole('link', {name: 'Analytical Engines'}).waitFor();

  step('quick actions: deleting one asks first, and what it made stays (ADR 0032 §5)');
  await page.goto(`${origin}/settings/objects/${encodeURIComponent('custom:client')}`);
  await deleteAsked(page.getByRole('button', {name: 'Delete Start project'}), 'Delete the quick action “Start project”?', 'Delete quick action');
  await page.goto(`${origin}/o/custom:project`);
  await page.getByRole('link', {name: 'Quick project'}).waitFor();

  step('the Object Manager creates an object and a field');
  await page.goto(`${origin}/settings`);
  await page.getByRole('link', {name: /Object Manager/}).click();
  await page.getByRole('heading', {level: 1, name: 'Object Manager'}).waitFor();
  await page.getByRole('cell', {name: 'custom:project'}).waitFor();
  await page.getByRole('button', {name: 'New object'}).click();
  await page.getByLabel('Label', {exact: true}).fill('Milestone');
  await page.getByLabel('Plural label').fill('Milestones');
  await page.getByRole('button', {name: 'Create object'}).click();
  await page.getByRole('heading', {level: 1, name: 'Milestone'}).waitFor();
  await page.getByText('custom:milestone', {exact: true}).first().waitFor();
  await page.getByRole('button', {name: 'New field'}).click();
  await page.getByLabel('Field type').selectOption('date');
  await page.getByLabel('Label', {exact: true}).fill('Due on');
  await page.getByRole('button', {name: 'Add field'}).click();
  await page.getByRole('cell', {name: 'custom:due_on'}).waitFor();
  await page.getByRole('checkbox', {name: /^Read for /}).first().waitFor();
  await page.getByLabel('Default record access').waitFor();
  await shot(page, '07-object-manager');

  step('the new object joins navigation on revalidation');
  await page.reload();
  await allFeatures();
  await nav.getByRole('link', {name: 'Milestones'}).waitFor();

  step('related-to fields: a milestone points at a client or a project, chosen in the form (ADR 0033)');
  await page.goto(`${origin}/settings/objects/${encodeURIComponent('custom:milestone')}`);
  await page.getByRole('button', {name: 'New field'}).click();
  const newField = page.getByRole('form', {name: 'New field'});
  await newField.getByLabel('Field type').selectOption('related_to');
  await newField.getByLabel('Label', {exact: true}).fill('Regarding');
  await newField.getByRole('checkbox', {name: 'Client', exact: true}).check();
  await newField.getByRole('checkbox', {name: 'Project', exact: true}).check();
  await shot(page, '19-related-to-field');
  await newField.getByRole('button', {name: 'Add field'}).click();
  await page.getByRole('cell', {name: 'custom:regarding'}).waitFor();
  await page.getByText('Related to (custom:client, custom:project)').waitFor();
  await page.goto(`${origin}/o/custom:milestone`);
  await page.getByRole('button', {name: 'New milestone'}).click();
  dialog = page.getByRole('dialog', {name: 'New milestone'});
  await dialog.getByLabel('Name', {exact: true}).fill('Engine review');
  await dialog.getByLabel('Regarding: record type').selectOption({label: 'Client'});
  await dialog.getByLabel('Regarding: Client', {exact: true}).selectOption({label: 'Analytical Engines'});
  await shot(page, '20-related-to-picker');
  await dialog.getByRole('button', {name: 'Save', exact: true}).click();
  await dialog.waitFor({state: 'detached'});
  await page.getByRole('heading', {level: 1, name: 'Engine review'}).waitFor();
  await page.getByRole('region', {name: 'Details'}).getByRole('link', {name: 'Analytical Engines'}).click();
  await page.getByRole('heading', {level: 1, name: 'Analytical Engines'}).waitFor();
  await page.getByRole('region', {name: 'Milestones'}).getByRole('link', {name: 'Engine review'}).waitFor();

  step('related-to fields: an administrator changes the objects a field can point to (ADR 0033)');
  await page.goto(`${origin}/settings/objects/${encodeURIComponent('custom:milestone')}`);
  await page.getByRole('button', {name: 'Objects Regarding can point to'}).click();
  const allowlist = page.getByRole('form', {name: 'Objects Regarding can point to'});
  await allowlist.getByRole('checkbox', {name: 'Project', exact: true}).uncheck();
  await allowlist.getByText('Taking out: custom:project.').waitFor();
  await shot(page, '22-related-to-allowlist');
  await allowlist.getByRole('button', {name: 'Save objects'}).click();
  await allowlist.waitFor({state: 'detached'});
  await page.getByText('Regarding now points at one object.').first().waitFor();
  await page.getByText('Related to (custom:client)').waitFor();

  step('deleting a field asks first, and Cancel keeps it (ADR 0055 §5)');
  const deleteDueOn = page.getByRole('button', {name: 'Delete Due on', exact: true});
  const fieldQuestion = page.getByRole('alertdialog', {name: 'Delete the field “Due on”?'});
  await deleteDueOn.click();
  await fieldQuestion.waitFor();
  // A server keeps no files, so it speaks of none.
  if (await fieldQuestion.getByText(/file/).count()) throw new Error('a field without files must not speak of any');
  await shot(page, '22b-delete-field');
  // Answers count only once the question has been there for a moment.
  await page.waitForTimeout(700);
  await fieldQuestion.getByRole('button', {name: 'Cancel'}).click();
  await fieldQuestion.waitFor({state: 'detached'});
  await page.getByRole('cell', {name: 'custom:due_on'}).waitFor();
  await deleteDueOn.click();
  await fieldQuestion.waitFor();
  await page.waitForTimeout(700);
  await fieldQuestion.getByRole('button', {name: 'Delete field'}).click();
  // The drawn name has direction marks around it, which the text here leaves out.
  await page.getByText(/was deleted\. Its values no longer show on records\./).first().waitFor();
  await page.getByRole('cell', {name: 'custom:due_on'}).waitFor({state: 'detached'});

  step('picklist values, the path and the board: Status closes as Won, at desktop and phone widths (ADR 0037 §1 to §3)');
  await page.goto(`${origin}/settings/objects/${encodeURIComponent('custom:project')}`);
  await page.getByRole('button', {name: 'Values of Status'}).click();
  const values = page.getByRole('form', {name: 'Values of Status'});
  await values.getByLabel('Outcome of Won').selectOption('positive');
  await values.getByLabel('Weight of Open').fill('30');
  await values.getByLabel('Weight of Won').fill('101');
  await values.getByText('Enter a whole number from 0 to 100, or leave it blank.').waitFor();
  await values.getByLabel('Weight of Won').fill('100');
  await shot(page, '22a-picklist-values');
  await values.getByRole('button', {name: 'Save values'}).click();
  await values.waitFor({state: 'detached'});
  await page.getByText('The values of Status were saved.').first().waitFor();
  const pathSettings = page.getByRole('form', {name: 'Path', exact: true});
  await pathSettings.getByLabel('Path field').selectOption({label: 'Status'});
  await pathSettings.getByRole('button', {name: 'Save path'}).click();
  await page.getByText('Records of projects now show Status as their path.').first().waitFor();
  await page.goto(`${origin}/o/custom:project`);
  await page.getByRole('button', {name: 'New project'}).click();
  dialog = page.getByRole('dialog', {name: 'New project'});
  await dialog.getByLabel('Project name').fill('Path project');
  await dialog.getByLabel('Code').fill('PA-1');
  await dialog.getByRole('button', {name: 'Save', exact: true}).click();
  await page.getByRole('heading', {level: 1, name: 'Path project'}).waitFor();
  const statusPath = page.getByRole('navigation', {name: 'Project status path'});
  await statusPath.getByText('Status: Open (30%)').waitFor();
  await statusPath.getByRole('button', {name: /close as Won/}).click();
  dialog = page.getByRole('dialog', {name: 'Close as Won'});
  await dialog.getByRole('button', {name: 'Save', exact: true}).click();
  await dialog.waitFor({state: 'detached'});
  await statusPath.getByText('Closed as Won (100%).').waitFor();
  await shot(page, '22b-record-path');
  await page.setViewportSize({width: 390, height: 844});
  await page.reload();
  await statusPath.getByText('Closed as Won (100%).').waitFor();
  const pathBox = await statusPath.boundingBox();
  if (!pathBox || pathBox.width > 390) throw new Error(`the path must fit a phone's width: ${JSON.stringify(pathBox)}`);
  await shot(page, '22c-record-path-phone');
  await page.setViewportSize({width: 1280, height: 900});
  await page.goto(`${origin}/o/custom:project`);
  await page.getByRole('group', {name: 'View'}).getByRole('button', {name: 'Board'}).click();
  const board = page.getByRole('region', {name: 'Projects by status'});
  await board.getByRole('region', {name: /^Open/}).waitFor();
  if (await board.getByRole('region', {name: /^Won/}).count() !== 0) throw new Error('closing columns stay hidden until asked for');
  await page.getByLabel('Show closed columns').check();
  await board.getByRole('region', {name: /^Won/}).getByRole('button', {name: 'Path project', exact: true}).waitFor();
  await shot(page, '22d-board');
  await page.getByRole('group', {name: 'View'}).getByRole('button', {name: 'Table'}).click();
  await page.getByRole('link', {name: 'Path project'}).waitFor();

  step('the Activity timeline: log a call from an account and see it in Past (ADR 0033 §4)');
  await page.goto(`${origin}/o/custom:account`);
  await page.getByRole('link', {name: 'Initech'}).click();
  await page.getByRole('heading', {level: 1, name: 'Initech'}).waitFor();
  const activity = page.getByRole('region', {name: 'Activity'});
  await activity.getByRole('region', {name: 'Open and upcoming'}).getByRole('link', {name: 'Send the TPS report'}).waitFor();
  await activity.getByRole('region', {name: 'Past'}).getByRole('link', {name: 'Called Initech'}).waitFor();
  await activity.getByRole('button', {name: 'Log a call'}).click();
  dialog = page.getByRole('dialog', {name: 'Log a call'});
  await dialog.getByLabel('Subject').fill('Browser call');
  await dialog.getByRole('button', {name: 'Save', exact: true}).click();
  await dialog.waitFor({state: 'detached'});
  await activity.getByRole('region', {name: 'Past'}).getByRole('link', {name: 'Browser call'}).waitFor();
  await shot(page, '21-activity-timeline');

  step('record drafts: typing autosaves, a reload restores, Cancel keeps (ADR 0036)');
  const saved = scope => scope.getByText(/^Draft saved at /).waitFor();
  await page.goto(`${origin}/o/custom:project`);
  await page.getByRole('button', {name: 'New project'}).click();
  dialog = page.getByRole('dialog', {name: 'New project'});
  await dialog.getByLabel('Project name').fill('Drafted project');
  await dialog.getByLabel('Code').fill('DR-1');
  await saved(dialog);
  await shot(page, '23-draft-saved');
  // A crash or closed tab: the page goes without saving the record.
  await page.reload();
  await page.getByRole('button', {name: 'New project'}).click();
  dialog = page.getByRole('dialog', {name: 'New project'});
  // Earlier steps left a draft too: the validation rule's refused save keeps what was typed.
  await dialog.getByText(/^\d+ unsaved drafts?$/).waitFor();
  await dialog.getByRole('button', {name: 'Continue Drafted project'}).click();
  // Restoring re-reads the object first (ADR 0036 §5), then carries on saving the same draft.
  await saved(dialog);
  if (await dialog.getByLabel('Project name').inputValue() !== 'Drafted project') throw new Error('the draft must restore its name');
  if (await dialog.getByLabel('Code').inputValue() !== 'DR-1') throw new Error('the draft must restore its values');
  await page.keyboard.press('Escape');
  const cancelChoice = dialog.getByRole('group', {name: /You have an unsaved draft/});
  await cancelChoice.waitFor();
  if (!(await cancelChoice.getByRole('button', {name: 'Keep draft'}).evaluate(element => element === document.activeElement))) throw new Error('Keep draft must be the default');
  await cancelChoice.getByRole('button', {name: 'Keep draft'}).click();
  await dialog.waitFor({state: 'detached'});
  if (await page.evaluate(async () => {
    const db = await new Promise((resolve, reject) => { const request = indexedDB.open('limiara-drafts'); request.onsuccess = () => resolve(request.result); request.onerror = () => reject(request.error); });
    const entries = await new Promise((resolve, reject) => { const request = db.transaction('drafts').objectStore('drafts').getAll(); request.onsuccess = () => resolve(request.result); request.onerror = () => reject(request.error); });
    db.close();
    return JSON.stringify(entries.map(({payload: _, ...meta}) => meta)).includes('Drafted project') || entries.length < 1;
  })) throw new Error('IndexedDB must hold the drafts, with their values only in the encrypted payload');

  step('record drafts: the Drafts list in the user menu opens and discards drafts');
  await page.locator('.user-menu__trigger').click();
  await page.getByRole('button', {name: /^Drafts \(\d+\)$/}).click();
  await page.getByRole('heading', {level: 1, name: 'Drafts'}).waitFor();
  const draftRow = page.getByRole('row', {name: /Drafted project/});
  await draftRow.getByText('Available').waitFor();
  await shot(page, '24-drafts-list');
  await draftRow.getByRole('button', {name: 'Open Drafted project'}).click();
  await page.getByRole('heading', {level: 1, name: 'New project'}).waitFor();
  await saved(page);
  if (await page.getByLabel('Project name').inputValue() !== 'Drafted project') throw new Error('Open must continue the draft');
  await page.getByRole('button', {name: 'Save', exact: true}).click();
  await page.getByRole('heading', {level: 1, name: 'Drafted project'}).waitFor();

  step('record drafts: an edit draft is offered when Edit opens, and restores onto the record');
  await page.getByRole('button', {name: 'Edit', exact: true}).click();
  dialog = page.getByRole('dialog', {name: 'Edit Drafted project'});
  await dialog.getByLabel('Code').fill('DR-2');
  await saved(dialog);
  await page.reload();
  await page.getByText(/^Unsaved draft from /).waitFor();
  await page.getByRole('button', {name: 'Continue editing'}).click();
  dialog = page.getByRole('dialog', {name: 'Edit Drafted project'});
  await dialog.getByText(/You have an unsaved draft from/).waitFor();
  if (await dialog.getByLabel('Code').inputValue() !== 'DR-1') throw new Error('until the member chooses, the form shows the saved record');
  const versionBefore = await dialog.getByText(/^Version \d+$/).textContent();
  // Restore re-reads the object and the record before it applies anything (ADR 0036 §5). Holding
  // those reads back, as a slow server or runner does, gives a stray form submit time to win: Restore
  // must still never send the record.
  const recordWrites = [];
  const watchWrites = request => { if (['PATCH', 'POST', 'PUT'].includes(request.method()) && /\/objects\/custom(:|%3A)project\/records/i.test(new URL(request.url()).pathname)) recordWrites.push(request.url()); };
  page.on('request', watchWrites);
  const slowRestore = async route => { await new Promise(resolve => setTimeout(resolve, 1500)); await route.continue(); };
  const restoreReads = url => /\/objects\/custom(:|%3A)project(\/records\/[^/]+)?$/i.test(url.pathname);
  await page.route(restoreReads, slowRestore);
  await dialog.getByRole('button', {name: 'Restore'}).click();
  await dialog.getByText(/^Draft saved at /).waitFor();
  await page.unroute(restoreReads, slowRestore);
  page.off('request', watchWrites);
  // Restore is not Save: no record write, and the record keeps its version until the member saves.
  if (recordWrites.length) throw new Error(`Restore must not save the record: ${recordWrites.join(', ')}`);
  if (await dialog.getByText(/^Version \d+$/).textContent() !== versionBefore) throw new Error('Restore must not save the record');
  if (await dialog.getByLabel('Code').inputValue() !== 'DR-2') throw new Error('Restore must put the draft back');
  await shot(page, '25-draft-restored');
  await dialog.getByRole('button', {name: 'Save', exact: true}).click();
  await dialog.waitFor({state: 'detached'});
  await page.getByText('DR-2', {exact: true}).waitFor();
  await page.goto(`${origin}/drafts`);
  await page.getByRole('row', {name: /Rule check/}).waitFor();
  if (await page.getByRole('row', {name: /Drafted project/}).count() !== 0) throw new Error('saving must delete the draft');

  step('record drafts: an administrator sets how long drafts are kept (ADR 0036 §9)');
  await page.goto(`${origin}/settings`);
  await page.getByRole('link', {name: /Record drafts/}).click();
  await page.getByRole('heading', {level: 1, name: 'Record drafts'}).waitFor();
  await page.getByLabel('Keep drafts for (days)').fill('91');
  await page.getByRole('button', {name: 'Save', exact: true}).click();
  await page.getByText('Enter a whole number of days from 1 to 90.').waitFor();
  await page.getByLabel('Keep drafts for (days)').fill('30');
  await page.getByRole('button', {name: 'Save', exact: true}).click();
  await page.getByText('Drafts are now kept for 30 days after their last change.').waitFor();
  await shot(page, '26-draft-settings');

  if (signOutToken) {
    step('record drafts: Sign out deletes the drafts first, then the session and the browser key');
    const context = await browser.newContext({viewport: {width: 1280, height: 900}});
    await context.addCookies([{name: 'platform_session', value: signOutToken, url: origin, httpOnly: true, sameSite: 'Lax'}]);
    const other = await context.newPage();
    other.setDefaultTimeout(timeout);
    await other.goto(`${origin}/o/custom:project`);
    await other.getByRole('button', {name: 'New project'}).click();
    const form = other.getByRole('dialog', {name: 'New project'});
    await form.getByLabel('Project name').fill('Left on a shared computer');
    await saved(form);
    await form.getByRole('button', {name: 'Cancel'}).click();
    await form.getByRole('button', {name: 'Keep draft'}).click();
    await other.locator('.user-menu__trigger').click();
    const logout = other.waitForRequest(request => request.method() === 'POST' && new URL(request.url()).pathname === '/auth/logout');
    await other.getByRole('button', {name: 'Sign out'}).click();
    const sent = await logout;
    if (!/^[0-9a-f-]{36}$/.test(new URL(sent.url()).searchParams.get('browser') ?? '')) throw new Error('sign-out must name the browser');
    await other.goto(`${origin}/health/live`);
    const left = await other.evaluate(async () => {
      const db = await new Promise((resolve, reject) => { const request = indexedDB.open('limiara-drafts'); request.onsuccess = () => resolve(request.result); request.onerror = () => reject(request.error); });
      const count = await new Promise((resolve, reject) => { const request = db.transaction('drafts').objectStore('drafts').count(); request.onsuccess = () => resolve(request.result); request.onerror = () => reject(request.error); });
      db.close();
      return count;
    });
    if (left !== 0) throw new Error(`sign-out must delete the member's drafts first (${left} left)`);
    await context.close();
  }
} catch (error) {
  failed = true;
  console.error(`browser journey failed: ${error instanceof Error ? error.message : String(error)}`);
  if (page) await shot(page, 'failure').catch(() => undefined);
} finally {
  await browser.close();
  closeServer();
}
process.exit(failed ? 1 : 0);
