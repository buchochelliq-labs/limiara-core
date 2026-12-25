import {useCallback, useEffect, useMemo, useRef, useState} from 'react';
import {activeText, type MessageId} from '../i18n';
import type {ObjectsClient} from '../objects/api';
import {DraftAutosave, type DraftState} from './autosave';
import {planRestore, type RestorePlan} from './model';
import {useDrafts} from './runtime';
import {serialiseKey, type DraftDocument, type DraftKey, type DraftNotices, type DraftStore, type StoredDraft} from './types';

/** Where the form is with its draft. */
export type FormDraftPhase =
  /** No drafts on this host, or none for this kind of form. */
  | {kind: 'off'}
  /** The host offers drafts but the key could not be had: "Drafts are unavailable". */
  | {kind: 'unavailable'}
  /** Looking for a draft of this form. */
  | {kind: 'checking'}
  /** A draft exists; until the member chooses, nothing is restored or overwritten. */
  | {kind: 'prompt'; draft: StoredDraft; notices: DraftNotices}
  | {kind: 'restoring'}
  /** The draft cannot be restored now; it is kept, and may only be discarded or left. It keeps its identity so Discard deletes it. */
  | {kind: 'blocked'; reason: 'unavailable' | 'conflicts' | 'failed'; draft: StoredDraft}
  /** Autosaving. */
  | {kind: 'active'};

export type Restored = Extract<RestorePlan, {status: 'ready'}>;

/**
 * One record form's draft (ADR 0036): finds an existing draft, offers it,
 * restores it through the re-checks of §5, and autosaves the member's
 * changes with flushes on `visibilitychange`, `pagehide` and close. A
 * `beforeunload` guard stands only while a write is pending.
 */
export function useFormDraft({client, draftKey, resume, build, apply, only}: {
  client: ObjectsClient;
  /** Which form this is; `null` for a form that keeps no drafts. */
  draftKey: DraftKey | null;
  /** A draft the member already chose to continue, from Drafts or a New chooser. */
  resume?: StoredDraft;
  build: () => DraftDocument | null;
  /**
   * Puts restored values back into the form, with the draft they came
   * from. A form with more to check (a guided create's steps) may do so
   * here; if that fails, the draft is kept and blocked, as when the
   * record's checks fail.
   */
  apply: (restored: Restored, draft: StoredDraft) => void | Promise<void>;
  only?: readonly string[];
}) {
  const runtime = useDrafts();
  const [phase, setPhase] = useState<FormDraftPhase>(() => !runtime || !draftKey ? {kind: 'off'} : runtime.status === 'unavailable' ? {kind: 'unavailable'} : {kind: 'checking'});
  const [state, setState] = useState<DraftState>({kind: 'idle'});
  const [pending, setPending] = useState(false);
  const [message, setMessage] = useState<{tone: 'info' | 'warning'; text: string} | null>(null);
  const [dropped, setDropped] = useState<string[]>([]);
  const controller = useRef<DraftAutosave | null>(null);
  // Whether the controller is autosaving now, read at the moment of each change, not from a render.
  const autosaving = useRef(false);
  // A change made before autosaving began (the form opens while its draft is looked up, or while
  // the key loads): written as soon as autosaving starts, so early input is never lost.
  const unsaved = useRef(false);
  const buildRef = useRef(build);
  buildRef.current = build;
  const applyRef = useRef(apply);
  applyRef.current = apply;
  const store = runtime?.status === 'ready' ? runtime.store : null;
  const keyText = useMemo(() => draftKey ? serialiseKey(draftKey) : '', [draftKey]);
  const newId = useCallback(() => draftKey?.kind === 'create' ? draftKey.draft : crypto.randomUUID(), [draftKey]);

  const startAutosave = useCallback((id: string, revision: number) => {
    if (!store) return;
    const started = new DraftAutosave(store, id, revision, () => buildRef.current(), setState, setPending);
    controller.current = started;
    autosaving.current = true;
    setPhase({kind: 'active'});
    if (unsaved.current) {
      unsaved.current = false;
      started.changed();
    }
  }, [store]);

  const restore = useCallback(async (draft: StoredDraft) => {
    if (!store) return;
    autosaving.current = false;
    setPhase({kind: 'restoring'});
    setMessage(null);
    let plan: RestorePlan;
    try {
      plan = await planRestore(client, draft.document, {only});
    } catch {
      setPhase({kind: 'blocked', reason: 'failed', draft});
      setMessage({tone: 'warning', text: activeText('drafts.form.check_failed')});
      return;
    }
    if (plan.status === 'unavailable') {
      setPhase({kind: 'blocked', reason: 'unavailable', draft});
      setMessage({tone: 'warning', text: activeText('drafts.form.not_available')});
      return;
    }
    if (plan.status === 'conflicts') {
      setPhase({kind: 'blocked', reason: 'conflicts', draft});
      setMessage({tone: 'warning', text: activeText('drafts.form.conflicts')});
      return;
    }
    if (plan.status === 'already_saved') {
      await store.delete(draft.meta.id).catch(() => undefined);
      setMessage({tone: 'info', text: activeText('drafts.form.already_saved')});
      startAutosave(newId(), 0);
      return;
    }
    try {
      await applyRef.current(plan, draft);
    } catch {
      setPhase({kind: 'blocked', reason: 'failed', draft});
      setMessage({tone: 'warning', text: activeText('drafts.form.check_failed')});
      return;
    }
    const lost = plan.dropped.unnamed > 0 ? [activeText('drafts.page.notice_changes')] : [];
    setDropped([...lost, ...plan.dropped.named.map(label => activeText('drafts.form.field_not_restored', {field: label}))]);
    startAutosave(draft.meta.id, draft.meta.revision);
    // Restored onto the current record: the next write records its version.
    controller.current?.changed();
  }, [client, only, store, startAutosave, newId]);

  // Find this form's draft once, when the form opens.
  useEffect(() => {
    if (runtime?.status === 'unavailable' && draftKey) { setPhase({kind: 'unavailable'}); return; }
    if (!store || !draftKey) return;
    let cancelled = false;
    (async () => {
      if (resume) { await restore(resume); return; }
      if (draftKey.kind === 'create') { startAutosave(draftKey.draft, 0); return; }
      try {
        const drafts = await store.list();
        if (cancelled) return;
        const found = drafts.find(draft => draft.meta.key === keyText);
        if (!found) { startAutosave(newId(), 0); return; }
        // Kept drafts are announced on the Drafts page, which lists them.
        const notices = await store.takeNotices(['expired', 'dropped', 'changes']);
        if (!cancelled) { autosaving.current = false; setPhase({kind: 'prompt', draft: found, notices}); }
      } catch {
        if (!cancelled) setPhase({kind: 'unavailable'});
      }
    })();
    return () => { cancelled = true; };
    // The form's identity is fixed for its life; it looks once per store.
  }, [store, runtime?.status]);

  // Flush on hide, page hide and close; guard leaving only while a write is pending.
  useEffect(() => {
    if (phase.kind !== 'active') return;
    const flush = () => { void controller.current?.flush(); };
    const onVisibility = () => { if (document.visibilityState === 'hidden') flush(); };
    document.addEventListener('visibilitychange', onVisibility);
    window.addEventListener('pagehide', flush);
    return () => {
      document.removeEventListener('visibilitychange', onVisibility);
      window.removeEventListener('pagehide', flush);
    };
  }, [phase.kind]);
  useEffect(() => () => { void controller.current?.flush(); }, []);
  useEffect(() => {
    if (!pending) return;
    const guard = (event: BeforeUnloadEvent) => { event.preventDefault(); event.returnValue = ''; };
    window.addEventListener('beforeunload', guard);
    return () => window.removeEventListener('beforeunload', guard);
  }, [pending]);

  return {
    phase,
    state,
    pending,
    message,
    dropped,
    /** The draft is stored, so Cancel asks whether to keep it. */
    get saved() { return controller.current?.saved ?? false; },
    /** The latest write succeeded, so what is stored is what was entered. */
    get current() { return controller.current?.state.kind === 'saved'; },
    /** A change to the form: autosaved now, or once autosaving starts. Until the member answers a restore prompt, nothing is written. */
    changed: () => {
      if (autosaving.current && controller.current) controller.current.changed();
      else unsaved.current = true;
    },
    flush: async () => { await controller.current?.flush(); },
    restore: async () => { if (phase.kind === 'prompt') await restore(phase.draft); },
    /** Discards the offered, blocked or current draft and starts afresh. */
    discard: async () => {
      if (!store) return;
      const outcome = await discardDraft(store, phase, controller.current);
      if (!outcome.ok) {
        setMessage({tone: 'warning', text: activeText('drafts.form.discard_failed')});
        return;
      }
      controller.current = null;
      setMessage(null);
      setDropped([]);
      startAutosave(newId(), 0);
    },
    /** A successful save: the draft goes. */
    clear: async () => { autosaving.current = false; await controller.current?.discard().catch(() => undefined); controller.current = null; },
    /** Leaves a blocked draft as it is and lets the form be used without drafting. */
    keepBlocked: () => { autosaving.current = false; unsaved.current = false; setPhase({kind: 'off'}); },
    /** Another tab wrote a newer revision: load it here and carry on from it, only if it restores. */
    takeOver: async () => {
      const current = controller.current;
      if (!store || !current) return;
      const outcome = await takeOverDraft(store, current, client, only, (plan, draft) => applyRef.current(plan, draft));
      const told = takeOverMessages[outcome];
      setMessage(told && {tone: told.tone, text: activeText(told.id)});
    },
    maxDrafts: runtime?.contribution.maxDrafts ?? 50,
    expiryDays: runtime?.contribution.expiryDays ?? 7,
  };
}

/**
 * Deletes the draft the form is showing: the one offered or blocked (whose
 * controller, if any, belongs to another id) and the one being autosaved.
 */
export async function discardDraft(store: DraftStore, phase: FormDraftPhase, current: DraftAutosave | null): Promise<{ok: boolean}> {
  try {
    if (phase.kind === 'prompt' || phase.kind === 'blocked') await store.delete(phase.draft.meta.id);
    if (current) await current.discard();
    return {ok: true};
  } catch {
    return {ok: false};
  }
}

export type TakeOverOutcome = 'taken' | 'gone' | 'already_saved' | 'unavailable' | 'conflicts' | 'failed';

const takeOverMessages: Record<TakeOverOutcome, {tone: 'info' | 'warning'; id: MessageId} | null> = {
  taken: null,
  gone: {tone: 'info', id: 'drafts.take_over.gone'},
  already_saved: {tone: 'info', id: 'drafts.take_over.already_saved'},
  unavailable: {tone: 'warning', id: 'drafts.take_over.unavailable'},
  conflicts: {tone: 'warning', id: 'drafts.take_over.conflicts'},
  failed: {tone: 'warning', id: 'drafts.take_over.failed'},
};

/**
 * Takes over a draft another tab wrote (ADR 0036 §7). The newer revision is
 * adopted only once its values were restored into this form; otherwise the
 * controller keeps its revision, so this tab can never overwrite the newer
 * draft with its older values.
 */
export async function takeOverDraft(store: DraftStore, current: DraftAutosave, client: ObjectsClient, only: readonly string[] | undefined, apply: (plan: Restored, draft: StoredDraft) => void | Promise<void>): Promise<TakeOverOutcome> {
  let latest: StoredDraft | null;
  try {
    latest = await store.get(current.id);
  } catch {
    return 'failed';
  }
  if (!latest) {
    // Saved or discarded elsewhere: this tab's values become a new draft.
    current.reset(0);
    current.changed();
    return 'gone';
  }
  let plan: RestorePlan;
  try {
    plan = await planRestore(client, latest.document, {only});
  } catch {
    return 'failed';
  }
  switch (plan.status) {
    case 'ready':
      try {
        await apply(plan, latest);
      } catch {
        return 'failed';
      }
      current.adopt(latest.meta.revision);
      return 'taken';
    case 'already_saved':
      try {
        await store.delete(latest.meta.id);
      } catch {
        return 'failed';
      }
      current.reset(0);
      current.changed();
      return 'already_saved';
    case 'unavailable':
      return 'unavailable';
    case 'conflicts':
      return 'conflicts';
  }
}

