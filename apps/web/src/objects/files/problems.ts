import type {MessageId} from '../../i18n/messages';
import {ObjectsApiError} from '../api';
import {FileProblem} from './client';

const messages: Record<string, MessageId> = {
  'photos.denied': 'files.problem.camera_denied',
  'photos.restricted': 'files.problem.camera_restricted',
  'photos.unavailable': 'files.problem.no_camera',
  'photos.busy': 'files.problem.busy',
  'photos.not_fetched': 'files.problem.not_fetched',
  'photos.too_large': 'files.problem.too_large',
  'photos.not_an_image': 'files.problem.not_an_image',
  'files.image_invalid': 'files.problem.not_an_image',
  'files.too_many_waiting': 'files.problem.too_many_waiting',
  'files.storage_failed': 'files.problem.storage',
  'records.too_many_files': 'files.problem.too_many',
  'records.signature_changed': 'files.problem.signature_changed',
  'records.shown_version_invalid': 'files.problem.record_changed',
  'records.file_text_invalid': 'files.problem.text',
  'storage.workspace_locked': 'files.problem.locked',
  'resource.unavailable': 'files.problem.gone',
};

/** What a member reads for a refusal's code; an unknown one says only that it failed. */
export function problemText(code: string): MessageId {
  return Object.hasOwn(messages, code) ? messages[code] : 'files.problem.other';
}

/** What a member reads for a refusal, of the file routes or of an ordinary save. */
export function refusalText(reason: unknown): MessageId {
  if (reason instanceof FileProblem) return problemText(reason.code);
  if (!(reason instanceof ObjectsApiError)) return 'files.problem.other';
  const code = reason.issues[0]?.code ?? reason.code;
  if (Object.hasOwn(messages, code)) return messages[code];
  return reason.reason === 'denied' ? 'files.problem.denied' : reason.reason === 'missing' ? 'files.problem.gone' : 'files.problem.other';
}

/** Whether a code says that the file itself is gone or unreadable. */
export const isDamage = (code: string) => code === 'files.missing' || code === 'files.damaged';
