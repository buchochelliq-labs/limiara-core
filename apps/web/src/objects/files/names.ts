import type {useT} from '../../i18n';
import type {Photo} from './client';

type T = ReturnType<typeof useT>;

/** What a screen reader calls a photo: its place, and its caption. */
export function photoName(t: T, photo: Photo, index: number, count: number): string {
  const position = {position: index + 1, count};
  return photo.caption ? t.accessibleName('files.photo.captioned', {...position, caption: photo.caption}) : t.accessibleName('files.photo', position);
}

/** What a screen reader calls one of the removed photos. */
export function removedPhotoName(t: T, photo: Photo, index: number): string {
  return photo.caption ? t.accessibleName('files.photos.removed_captioned', {position: index + 1, caption: photo.caption}) : t.accessibleName('files.photos.removed_nth', {position: index + 1});
}

/** A day, such as 24 December 2026; empty when it is not a time. */
export function dayText(t: T, value: string | null): string {
  const date = value ? new Date(value) : null;
  return date && !Number.isNaN(date.getTime()) ? t.intl.formatDate(date, {day: 'numeric', month: 'long', year: 'numeric'}) : '';
}

/** A moment, such as 24 December 2026, 11:42; empty when it is not a time. */
export function momentText(t: T, value: string | null): string {
  const date = value ? new Date(value) : null;
  return date && !Number.isNaN(date.getTime()) ? `${dayText(t, value)}, ${t.intl.formatTime(date, {hour: 'numeric', minute: '2-digit'})}` : '';
}
