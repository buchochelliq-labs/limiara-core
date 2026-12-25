/**
 * When a workspace kept only on this device starts removing what is in its
 * recycle bins for good (ADR 0055 §5). Only the device's bridge serves it,
 * and only for a local workspace: a server empties its workspaces' bins
 * itself, so the shell asks only where the workspace's mode is `local`.
 *
 * Reporting that the member was told starts the deletion of their records,
 * so an answer of an unexpected shape is refused rather than guessed at.
 */
import {languageFetch} from '../i18n/request';

export type RemovalBin = {
  object: string;
  pluralLabel: string;
  records: number;
  /** Whether the bin opens; not once the object itself was deleted. */
  restorable: boolean;
};

/** Files of an object's records that wait to be erased: no record holds them any more, or their field or object was deleted. */
export type RemovalFiles = {
  object: string;
  pluralLabel: string;
  files: number;
};

export type RemovalStatus = {
  /** Whether the date is set. While it is not, nothing is removed. */
  set: boolean;
  /** The date, or what it would be if it were set now. */
  removesFrom: string;
  /** Whether to show the notice. */
  notice: boolean;
  bins: RemovalBin[];
  /** Erased whatever becomes of their record, which can be one in `bins`; those such a record still holds are not counted. */
  files: RemovalFiles[];
};

export interface RemovalClient {
  status(signal?: AbortSignal): Promise<RemovalStatus>;
  /** The member was shown a notice naming `bins` and the objects of `files`, in front; or none was needed. */
  told(bins: string[], files: string[], dismissed: boolean): Promise<RemovalStatus>;
}

const isObject = (value: unknown): value is Record<string, unknown> => typeof value === 'object' && value !== null && !Array.isArray(value);

export function removalFromApi(value: unknown): RemovalStatus {
  if (!isObject(value) || typeof value.set !== 'boolean' || typeof value.notice !== 'boolean' || typeof value.removes_from !== 'string' || Number.isNaN(Date.parse(value.removes_from)) || !Array.isArray(value.bins) || !Array.isArray(value.files)) throw new Error('unexpected removal status');
  return {
    set: value.set,
    removesFrom: value.removes_from,
    notice: value.notice,
    bins: value.bins.map((bin: unknown) => {
      if (!isObject(bin) || typeof bin.object !== 'string' || typeof bin.plural_label !== 'string' || typeof bin.records !== 'number' || typeof bin.restorable !== 'boolean') throw new Error('unexpected recycle bin');
      return {object: bin.object, pluralLabel: bin.plural_label, records: bin.records, restorable: bin.restorable};
    }),
    files: value.files.map((kept: unknown) => {
      if (!isObject(kept) || typeof kept.object !== 'string' || typeof kept.plural_label !== 'string' || typeof kept.files !== 'number') throw new Error('unexpected files');
      return {object: kept.object, pluralLabel: kept.plural_label, files: kept.files};
    }),
  };
}

export function createRemovalClient(workspaceId: string, fetcher: typeof fetch = languageFetch): RemovalClient {
  const base = `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/recycle-bin`;
  const call = async (url: string, init?: RequestInit): Promise<RemovalStatus> => {
    const response = await fetcher(url, {credentials: 'same-origin', ...init});
    if (!response.ok) throw new Error(`the recycle bins answered ${response.status}`);
    return removalFromApi(await response.json());
  };
  return {
    status: signal => call(base, {signal}),
    told: (bins, files, dismissed) => call(`${base}/told`, {method: 'POST', headers: {'Content-Type': 'application/json'}, body: JSON.stringify({bins, files, dismissed})}),
  };
}
