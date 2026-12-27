import {languageFetch} from '../i18n/request';
import {serialiseKey, type DraftDocument, type DraftMeta, type DraftNotices, type DraftStore, type NoticeKind, type PutResult, type StoredDraft} from './types';
import {expiresAt} from './types';

/**
 * The device's draft store (ADR 0036 §3, §10): the bridge's draft routes,
 * kept in the replica's encrypted file, so the offline lease locks them and
 * a wipe or sign-out deletes them. The web view's own storage is never
 * used: it lies outside the file, the lease and the wipe. The bridge runs
 * every route as the signed-in member, so this store sends no member id.
 */
type ApiDraft = {
  id: string;
  key: string;
  kind: string;
  object: string;
  changed_at: number;
  revision: number;
  writer: string;
  size: number;
  document: unknown;
};

const kinds = new Set(['edit', 'action', 'create', 'kept']);

/** The minimal shape every document must have; anything else is dropped, as in the browser. */
function readDocument(value: unknown): DraftDocument | null {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return null;
  const document = value as Partial<DraftDocument>;
  if (document.format !== 1 || typeof document.object !== 'string' || !document.key || typeof document.key !== 'object') return null;
  if (!document.fields || typeof document.fields !== 'object' || Array.isArray(document.fields)) return null;
  if (typeof document.changedAt !== 'number' || typeof document.startedAt !== 'number') return null;
  if (document.key.kind === 'kept' && (!document.kept || typeof document.kept.values !== 'object' || document.kept.values === null)) return null;
  return document as DraftDocument;
}

/** The bridge's largest document, in UTF-8 bytes of its JSON (`platform_objects::LOCAL_DRAFT_BYTES_MAX`). */
export const LOCAL_DRAFT_BYTES_MAX = 1_048_576;

export type HostDraftLimits = {expiryDays: number; maxBytes?: number};

export class HostDraftStore implements DraftStore {
  private dropped = 0;

  constructor(
    private readonly workspace: string,
    private readonly member: string,
    private readonly limits: HostDraftLimits,
    private readonly writer: string,
    private readonly fetcher: typeof fetch = languageFetch,
  ) {}

  private url(rest = '') {
    return `/api/v1/workspaces/${encodeURIComponent(this.workspace)}/drafts${rest}`;
  }

  private async call(rest: string, init: RequestInit & {json?: unknown} = {}): Promise<Response> {
    const {json, ...other} = init;
    return await this.fetcher(this.url(rest), {
      ...other,
      credentials: 'same-origin',
      cache: 'no-store',
      headers: {accept: 'application/json', ...(json === undefined ? {} : {'content-type': 'application/json'})},
      body: json === undefined ? undefined : JSON.stringify(json),
    });
  }

  private stored(entry: ApiDraft): StoredDraft | null {
    if (!kinds.has(entry.kind) || typeof entry.id !== 'string') return null;
    const document = readDocument(entry.document);
    if (!document) return null;
    const meta: DraftMeta = {
      id: entry.id,
      format: 1,
      member: this.member,
      workspace: this.workspace,
      key: entry.key,
      kind: entry.kind as DraftMeta['kind'],
      object: entry.object,
      changedAt: entry.changed_at,
      expiresAt: expiresAt(entry.changed_at, this.limits.expiryDays),
      size: entry.size,
      revision: entry.revision,
      writer: entry.writer,
    };
    return {meta, document};
  }

  async list(): Promise<StoredDraft[]> {
    const response = await this.call('');
    if (!response.ok) throw new Error('Drafts could not be read.');
    const body = await response.json() as {data?: ApiDraft[]};
    const readable: StoredDraft[] = [];
    for (const entry of body.data ?? []) {
      const draft = this.stored(entry);
      if (draft) readable.push(draft);
      else if (typeof entry.id === 'string') {
        // Unreadable: deleted and counted as dropped (ADR 0036 §5).
        await this.delete(entry.id).catch(() => undefined);
        this.dropped += 1;
      }
    }
    return readable.sort((left, right) => right.meta.changedAt - left.meta.changedAt);
  }

  async get(id: string): Promise<StoredDraft | null> {
    const response = await this.call(`/${encodeURIComponent(id)}`);
    if (response.status === 404) return null;
    if (!response.ok) throw new Error('The draft could not be read.');
    const draft = this.stored(await response.json() as ApiDraft);
    if (!draft) {
      await this.delete(id).catch(() => undefined);
      this.dropped += 1;
    }
    return draft;
  }

  async put(id: string, document: DraftDocument, expectedRevision: number): Promise<PutResult> {
    // The device's own kind is never written by a form.
    if (document.key.kind === 'kept') return {ok: false, reason: 'failed'};
    // Checked here as the browser store does, so a large draft never crosses the bridge.
    if (this.tooLarge(document)) return {ok: false, reason: 'too_large'};
    let response: Response;
    try {
      response = await this.call(`/${encodeURIComponent(id)}`, {
        method: 'PUT',
        json: {key: serialiseKey(document.key), kind: document.key.kind, object: document.object, document, expected_revision: expectedRevision, writer: this.writer},
      });
    } catch {
      return {ok: false, reason: 'failed'};
    }
    if (response.ok) {
      const draft = this.stored(await response.json() as ApiDraft);
      return draft ? {ok: true, meta: draft.meta} : {ok: false, reason: 'failed'};
    }
    const problem = await response.json().catch(() => ({})) as {code?: string};
    switch (problem.code) {
      case 'drafts.limit': return {ok: false, reason: 'limit'};
      case 'drafts.too_large': return {ok: false, reason: 'too_large'};
      case 'drafts.revision_conflict': return {ok: false, reason: 'other_tab'};
      default: return {ok: false, reason: 'failed'};
    }
  }

  async delete(id: string): Promise<void> {
    const response = await this.call(`/${encodeURIComponent(id)}`, {method: 'DELETE'});
    if (!response.ok && response.status !== 404) throw new Error('The draft could not be discarded.');
  }

  async clear(): Promise<void> {
    const response = await this.call('', {method: 'DELETE'});
    if (!response.ok) throw new Error('Drafts could not be discarded.');
  }

  /** The device sweeps with the workspace's setting it took; the number passed is the same one. */
  async sweep(_expiryDays: number): Promise<number> {
    const response = await this.call('/sweep', {method: 'POST'});
    if (!response.ok) throw new Error('Drafts could not be swept.');
    const body = await response.json() as {expired?: unknown};
    return typeof body.expired === 'number' ? body.expired : 0;
  }

  /** Reads the counts, then acknowledges only those named in `only`, so the device never resets a count nobody showed. */
  async takeNotices(only: readonly NoticeKind[] = ['expired', 'dropped', 'kept', 'changes', 'returned', 'unrestored']): Promise<DraftNotices> {
    const dropped = only.includes('dropped') ? this.dropped : 0;
    if (only.includes('dropped')) this.dropped = 0;
    const response = await this.call('/notices').catch(() => null);
    if (!response?.ok) return {expired: 0, dropped, kept: 0, changes: 0, returned: 0, unrestored: 0};
    // The device's `dropped` is its own count: the member's unsent changes
    // that went with a field that left it. Drafts this shell could not
    // read are counted here, above, and never sent.
    const body = await response.json() as {expired?: unknown; kept?: unknown; dropped?: unknown; returned?: unknown; unrestored?: unknown};
    const count = (value: unknown) => typeof value === 'number' && Number.isInteger(value) && value > 0 ? value : 0;
    const expired = only.includes('expired') ? count(body.expired) : 0;
    const kept = only.includes('kept') ? count(body.kept) : 0;
    const changes = only.includes('changes') ? count(body.dropped) : 0;
    // A device from before these two sends no such count, and is sent none.
    const returned = only.includes('returned') ? count(body.returned) : 0;
    const unrestored = only.includes('unrestored') ? count(body.unrestored) : 0;
    if (expired > 0 || kept > 0 || changes > 0 || returned > 0 || unrestored > 0) {
      const seen = {expired, kept, dropped: changes, ...(returned > 0 ? {returned} : {}), ...(unrestored > 0 ? {unrestored} : {})};
      const acknowledged = await this.call('/notices', {method: 'POST', json: seen}).catch(() => null);
      // Not acknowledged: shown now, and again next time rather than never.
      if (!acknowledged?.ok) return {expired, dropped, kept, changes, returned, unrestored};
    }
    return {expired, dropped, kept, changes, returned, unrestored};
  }

  /** Whether a document is over the limit, measured as the bridge measures it. */
  private tooLarge(document: DraftDocument): boolean {
    const limit = Math.min(this.limits.maxBytes ?? LOCAL_DRAFT_BYTES_MAX, LOCAL_DRAFT_BYTES_MAX);
    return new TextEncoder().encode(JSON.stringify(document)).length > limit;
  }
}
