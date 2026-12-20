import {useContext, useEffect, useRef, useState} from 'react';
import {Plus} from '@phosphor-icons/react';
import type {ObjectDescription, ObjectsClient, ObjectSummary} from './api';
import {failed, recordRoute, RecordModal, type Load} from './ObjectPages';
import {createDraftsFor, parseKey, useDraftList} from '../drafts/lists';
import type {StoredDraft} from '../drafts/types';
import {quote, useT} from '../i18n';
import {guidedCreateFor, type GuidedCreate} from './guided';
import {GuidedCreatesContext} from './guidedContext';
import {GuidedCreateModal} from './GuidedCreate';

type Navigate = (route: string) => void;

/**
 * The objects the global New menu offers: engine objects in navigation the
 * member may create, and objects with a guided create, by label. Other
 * plugin resources join through ADR 0011's `global-new` slot instead
 * (ADR 0032 §1).
 */
export function creatable(objects: readonly ObjectSummary[], guided: readonly GuidedCreate[] = []): ObjectSummary[] {
  // A plugin object joins when the member is served its guided create (ADR 0046 §1).
  return objects.filter(object => object.access.create && (guidedCreateFor(guided, object.apiName) || (object.inNavigation && object.origin !== 'plugin')))
    .sort((a, b) => a.label.localeCompare(b.label));
}

/**
 * New-record drafts global New offers to continue (ADR 0036 §8): drafts
 * started from New on an object, without a parent or action, for objects
 * the menu offers, by object label.
 */
export function continuable(objects: readonly ObjectSummary[], drafts: readonly StoredDraft[]): {object: ObjectSummary; count: number}[] {
  const counts = new Map<string, number>();
  for (const draft of drafts) {
    const key = parseKey(draft.meta.key);
    if (key?.kind !== 'create' || key.parent || key.action) continue;
    counts.set(key.object, (counts.get(key.object) ?? 0) + 1);
  }
  return objects.flatMap(object => counts.has(object.apiName) ? [{object, count: counts.get(object.apiName) ?? 0}] : []);
}

/**
 * The shell's New menu: choosing an object opens its record form over the
 * current page. The list loads when the menu first opens.
 */
export function GlobalNew({client, onNavigate}: {client: ObjectsClient; onNavigate: Navigate}) {
  const t = useT();
  const [open, setOpen] = useState(false);
  // Null until loaded; shown as loading while the menu is open.
  const [objects, setObjects] = useState<Load<ObjectSummary[]> | null>(null);
  const [chosen, setChosen] = useState<Load<ObjectDescription> | null>(null);
  const guidedCreates = useContext(GuidedCreatesContext);
  const [guiding, setGuiding] = useState<GuidedCreate | null>(null);
  const buttonRef = useRef<HTMLButtonElement>(null);
  // Only the latest choice may open a form; a slower, older one is dropped.
  const request = useRef(0);
  const panelRef = useRef<HTMLDivElement>(null);
  // Read when the menu opens, so drafts saved since are offered too.
  const [opened, setOpened] = useState(0);
  const drafts = useDraftList(opened);

  useEffect(() => {
    if (!open || objects) return;
    // No loading state is stored: it would re-run this effect and abort the request.
    const controller = new AbortController();
    client.listObjects(controller.signal)
      .then(value => { if (!controller.signal.aborted) setObjects({status: 'ready', value: creatable(value.objects, guidedCreates)}); })
      .catch(reason => { if (!controller.signal.aborted) setObjects(failed(reason)); });
    return () => controller.abort();
  }, [client, open, objects, guidedCreates]);

  useEffect(() => {
    if (!open) return;
    panelRef.current?.querySelector<HTMLElement>('button, [role="status"]')?.focus();
    const onKey = (event: KeyboardEvent) => {
      if (event.key === 'Escape') { setOpen(false); buttonRef.current?.focus(); }
    };
    const onPointer = (event: MouseEvent) => {
      const target = event.target as Node;
      if (panelRef.current?.contains(target) || buttonRef.current?.contains(target)) return;
      setOpen(false);
    };
    document.addEventListener('keydown', onKey);
    document.addEventListener('mousedown', onPointer);
    return () => {
      document.removeEventListener('keydown', onKey);
      document.removeEventListener('mousedown', onPointer);
    };
  }, [open, objects]);

  // Drafts of a guided create continue in its wizard; the full form's, in the full form.
  const continuesGuided = (apiName: string) => {
    const guided = guidedCreateFor(guidedCreates, apiName);
    return guided !== undefined && createDraftsFor(drafts.drafts, apiName, undefined, undefined, guided.id).length > 0;
  };
  const choose = (apiName: string, full = false) => {
    setOpen(false);
    const guided = full ? undefined : guidedCreateFor(guidedCreates, apiName);
    if (guided) { request.current += 1; setChosen(null); setGuiding(guided); return; }
    setChosen({status: 'loading'});
    const mine = ++request.current;
    client.describe(apiName)
      .then(value => { if (mine === request.current) setChosen({status: 'ready', value}); })
      .catch(reason => { if (mine === request.current) setChosen(failed(reason)); });
  };
  // Focus returns to New when the form closes, since the menu item is gone.
  const close = () => { setChosen(null); buttonRef.current?.focus(); };

  return <div className="global-new">
    <button ref={buttonRef} type="button" className="ui-button ui-button--secondary ui-button--small global-new__button" aria-haspopup="true" aria-expanded={open} aria-controls="global-new-panel" onClick={() => {
      // Reopening after a failed load tries again.
      if (!open && objects && objects.status !== 'ready' && objects.status !== 'loading') setObjects(null);
      if (chosen?.status !== 'ready') { request.current += 1; setChosen(null); }
      if (!open) setOpened(value => value + 1);
      setOpen(value => !value);
    }}>
      <span><Plus aria-hidden="true" weight="bold" />{t('new.button')}</span>
    </button>
    {open && <div ref={panelRef} id="global-new-panel" className="global-new__panel" role="group" aria-labelledby="global-new-heading">
      <p className="global-new__heading" id="global-new-heading">{t('new.heading')}</p>
      {objects?.status === 'ready' && objects.value.length > 0 && <ul className="global-new__list">
        {objects.value.map(object => <li key={object.apiName}><button type="button" className="global-new__item" onClick={() => choose(object.apiName)}>{object.label}</button></li>)}
      </ul>}
      {objects?.status === 'ready' && continuable(objects.value, drafts.drafts).length > 0 && <>
        <p className="global-new__heading" id="global-new-drafts-heading">{t('new.drafts_heading')}</p>
        <ul className="global-new__list" aria-labelledby="global-new-drafts-heading">
          {continuable(objects.value, drafts.drafts).map(({object, count}) => <li key={object.apiName}><button type="button" className="global-new__item" onClick={() => choose(object.apiName, !continuesGuided(object.apiName))}>{t.rich('new.continue_drafts', {object: quote(object.label), count})}</button></li>)}
        </ul>
      </>}
      {objects?.status === 'ready' && objects.value.length === 0 && <p className="global-new__note" role="status" tabIndex={-1}>{t('new.nothing')}</p>}
      {(!objects || objects.status === 'loading') && <p className="global-new__note" role="status" tabIndex={-1}>{t('new.loading')}</p>}
      {objects && objects.status !== 'ready' && objects.status !== 'loading' && <p className="global-new__note" role="status" tabIndex={-1}>{t('new.load_failed')}</p>}
    </div>}
    {guiding && <GuidedCreateModal client={client} guided={guiding} onNavigate={onNavigate} onClose={() => { setGuiding(null); buttonRef.current?.focus(); }} onFullForm={() => { const object = guiding.object; setGuiding(null); choose(object, true); }} />}
    {chosen?.status === 'ready' && <RecordModal key={chosen.value.apiName} client={client} object={chosen.value} onNavigate={target => { setChosen(null); onNavigate(target); }} onClose={close} onSaved={(saved, next) => {
      if (next === 'close') { setChosen(null); onNavigate(recordRoute(chosen.value.apiName, saved.id)); }
    }} />}
    {chosen && chosen.status !== 'ready' && chosen.status !== 'loading' && <p className="global-new__error" role="alert">{t('new.open_failed')}</p>}
  </div>;
}
