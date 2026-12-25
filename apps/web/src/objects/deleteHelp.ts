import {useT} from '../i18n';
import {useOnlyHere} from '../shell/onlyHere';
import {RECYCLE_BIN_RETENTION_DAYS} from './api';

/**
 * What the question before a record is deleted says about getting it back.
 * A server removes it 15 days later. A workspace kept only on this device
 * removes it then or on its own removal date, whichever is later (ADR 0055
 * §5), so it points to the day the recycle bin shows, as the bin's page does
 * (ADR 0056).
 */
export function useDeleteHelp(): string {
  const t = useT();
  return useOnlyHere() ? t('objects.rows.delete_help_dates') : t('objects.rows.delete_help', {days: RECYCLE_BIN_RETENTION_DAYS});
}
