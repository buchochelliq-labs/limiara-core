import type {ReactNode} from 'react';
import {Button} from '../components/ui';

/** One address to pick: a button with its street and, under it, its town or the record that holds it; `aside` stands at the end of its line. */
export function Choice({id, title, subtitle, aside, leads, loading, disabled, onClick}: {id?: string; title: string; subtitle: string; aside?: string; leads?: boolean; loading?: boolean; disabled: boolean; onClick: () => void}) {
  return <Button id={id} type="button" data-leads={leads || undefined} variant="quiet" className="address-finder__suggestion" loading={loading} disabled={disabled} onClick={onClick}>
    <span className="address-finder__title">{title}</span>
    {subtitle && <span className="address-finder__subtitle">{subtitle}</span>}
    {aside && <span className="address-finder__aside">{aside}</span>}
  </Button>;
}

/**
 * What the search came to, announced as it changes. It is always on the
 * page, the same one on both steps, as a live region must be before its
 * text is; how many there are to pick (`said`) is for screen readers only,
 * who cannot see the list appear. With an `id` it can take the focus.
 */
export function Status({id, danger, said, children}: {id?: string; danger: boolean; said: string; children: ReactNode}) {
  return <p id={id} tabIndex={id ? -1 : undefined} className={children ? 'address-finder__note' : 'sr-only'} data-tone={danger ? 'danger' : undefined} role="status">
    {children}
    {said && <span className="sr-only"> {said}</span>}
  </p>;
}
