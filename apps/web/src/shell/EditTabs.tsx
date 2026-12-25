import React, {useEffect, useId, useMemo, useRef, useState} from 'react';
import {ArrowDown, ArrowsClockwise, ArrowUp, DotsSixVertical, DotsThree, Info} from '@phosphor-icons/react';
import {IconButton} from '../components/ui';
import {useT} from '../i18n';
import {objectTone} from './ObjectIcon';
import {TabGlyph, type TabBarState} from './TabBar';
import {maxTabs, moveTab, swapInTab, type TabArea, type TabLayout} from './tabLayout';

function Tile({area}: {area: TabArea}) {
  return <span className={`object-tile object-tile--medium object-tile--${objectTone(area.icon)}`} aria-hidden="true"><TabGlyph area={area} /></span>;
}

type Drag = {index: number; pointer: number; startY: number; dy: number; target: number; centres: number[]};

/** Where a row dragged from `index` by `dy` would land, from the rows' centres when the drag began. */
function dropIndex(centres: readonly number[], index: number, dy: number): number {
  const centre = (centres[index] ?? 0) + dy;
  let target = index;
  centres.forEach((other, position) => {
    if (position > index && centre > other) target = position;
    if (position < index && centre < other && target === index) target = position;
  });
  return target;
}

/**
 * Edit tabs: a sheet that orders the bar's areas, by dragging a handle or
 * with Move up and Move down, and swaps an area from More into the bar.
 * When every area fits there is no More: the sheet only orders the bar.
 * Nothing changes until Done; Cancel and Escape leave the bar as it was.
 */
export function EditTabs({layout, onCancel, onDone}: {layout: TabLayout; onCancel: () => void; onDone: (ids: string[]) => void}) {
  const t = useT();
  const titleId = useId();
  const sheetRef = useRef<HTMLDivElement>(null);
  const rowRefs = useRef<Array<HTMLLIElement | null>>([]);
  const all = useMemo(() => [...layout.tabs, ...layout.rest], [layout]);
  const byId = useMemo(() => new Map(all.map(area => [area.id, area])), [all]);
  const [order, setOrder] = useState(() => layout.tabs.map(area => area.id));
  const [drag, setDrag] = useState<Drag | undefined>();
  const [status, setStatus] = useState('');
  const inBar = order.map(id => byId.get(id)).filter((area): area is TabArea => area !== undefined);
  const inMore = all.filter(area => !order.includes(area.id));
  // Without More every area fits, and the bar holds More's slot too.
  const capacity = layout.more ? maxTabs : maxTabs + 1;

  const cancel = useRef(onCancel);
  cancel.current = onCancel;
  useEffect(() => {
    sheetRef.current?.querySelector<HTMLElement>('.edit-tabs__action')?.focus();
    const keys = (event: KeyboardEvent) => {
      if (event.key === 'Escape') { event.preventDefault(); cancel.current(); return; }
      if (event.key !== 'Tab' || !sheetRef.current) return;
      const focusable = Array.from(sheetRef.current.querySelectorAll<HTMLElement>('button:not(:disabled)'));
      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      if (!first || !last) return;
      if (event.shiftKey && document.activeElement === first) { event.preventDefault(); last.focus(); }
      else if (!event.shiftKey && document.activeElement === last) { event.preventDefault(); first.focus(); }
    };
    document.addEventListener('keydown', keys);
    return () => document.removeEventListener('keydown', keys);
  }, []);

  const move = (from: number, to: number) => {
    const area = byId.get(order[from] ?? '');
    const next = moveTab(order, from, to);
    if (!area || next.join() === order.join()) return;
    setOrder(next);
    setStatus(t('shell.tabs.moved', {area: area.label, position: to + 1, count: next.length}));
  };

  const swapIn = (area: TabArea) => {
    const replaced = byId.get(order[order.length - 1] ?? '');
    setOrder(swapInTab(order, area.id));
    setStatus(replaced ? t('shell.tabs.swapped', {area: area.label, replaced: replaced.label}) : '');
  };

  const startDrag = (event: React.PointerEvent<HTMLElement>, index: number) => {
    if (event.button !== 0) return;
    event.preventDefault();
    event.currentTarget.setPointerCapture?.(event.pointerId);
    const centres = rowRefs.current.slice(0, order.length).map(row => {
      const rect = row?.getBoundingClientRect();
      return rect ? rect.top + rect.height / 2 : 0;
    });
    setDrag({index, pointer: event.pointerId, startY: event.clientY, dy: 0, target: index, centres});
  };
  const moveDrag = (event: React.PointerEvent<HTMLElement>) => {
    if (!drag || event.pointerId !== drag.pointer) return;
    const dy = event.clientY - drag.startY;
    setDrag({...drag, dy, target: dropIndex(drag.centres, drag.index, dy)});
  };
  const endDrag = (event: React.PointerEvent<HTMLElement>) => {
    if (!drag || event.pointerId !== drag.pointer) return;
    setDrag(undefined);
    move(drag.index, drag.target);
  };

  return <div className="edit-tabs-layer">
    <button type="button" className="edit-tabs__backdrop" tabIndex={-1} aria-hidden="true" onClick={onCancel} />
    <div ref={sheetRef} className="edit-tabs density-fixed" role="dialog" aria-modal="true" aria-labelledby={titleId}>
      <header className="edit-tabs__header">
        <button type="button" className="edit-tabs__action" onClick={onCancel}>{t('common.cancel')}</button>
        <h2 id={titleId}>{t('shell.tabs.edit')}</h2>
        <button type="button" className="edit-tabs__action edit-tabs__action--done" onClick={() => onDone(order)}>{t('common.done')}</button>
      </header>
      <div className="edit-tabs__body">
        <div className="sr-only" role="status" aria-live="polite">{status}</div>
        <h3 className="more-tab__heading">{t('shell.tabs.in_bar', {count: inBar.length, max: capacity})}</h3>
        <ol className="more-tab__group edit-tabs__list">
          {inBar.map((area, index) => {
            const dragging = drag?.index === index;
            const target = drag && !dragging && drag.target === index ? (drag.target > drag.index ? 'after' : 'before') : undefined;
            return <li key={area.id} ref={row => { rowRefs.current[index] = row; }} className="edit-tabs__row" data-dragging={dragging || undefined} data-drop={target} style={dragging ? {transform: `translateY(${drag.dy}px)`} : undefined}>
              <span className="edit-tabs__handle" aria-hidden="true" onPointerDown={event => startDrag(event, index)} onPointerMove={moveDrag} onPointerUp={endDrag} onPointerCancel={() => setDrag(undefined)}><DotsSixVertical weight="bold" /></span>
              <Tile area={area} />
              <span className="edit-tabs__label">{area.label}</span>
              <IconButton variant="quiet" label={t.accessibleName('shell.tabs.move_up', {area: area.label})} icon={<ArrowUp aria-hidden="true" />} disabled={index === 0} onClick={() => move(index, index - 1)} />
              <IconButton variant="quiet" label={t.accessibleName('shell.tabs.move_down', {area: area.label})} icon={<ArrowDown aria-hidden="true" />} disabled={index === inBar.length - 1} onClick={() => move(index, index + 1)} />
            </li>;
          })}
        </ol>
        {layout.more && <div className="edit-tabs__row edit-tabs__row--fixed">
          <span className="edit-tabs__handle" aria-hidden="true"><DotsSixVertical weight="bold" /></span>
          <span className="object-tile object-tile--medium object-tile--app" aria-hidden="true"><DotsThree weight="bold" /></span>
          <span className="more-tab__text"><strong>{t('shell.tabs.more')}</strong><span>{t('shell.tabs.always_last')}</span></span>
        </div>}
        {inMore.length > 0 && <>
          <h3 className="more-tab__heading">{t('shell.tabs.in_more')}</h3>
          <ul className="more-tab__group">
            {inMore.map(area => <li key={area.id} className="edit-tabs__row">
              <Tile area={area} />
              <span className="edit-tabs__label">{area.label}</span>
              <button type="button" className="edit-tabs__swap" aria-label={t.accessibleName('shell.tabs.swap_in_label', {area: area.label, replaced: inBar[inBar.length - 1]?.label ?? ''})} onClick={() => swapIn(area)}><ArrowsClockwise aria-hidden="true" />{t('shell.tabs.swap_in')}</button>
            </li>)}
          </ul>
        </>}
        <p className="edit-tabs__hint"><Info aria-hidden="true" />{t('shell.tabs.hint')}</p>
      </div>
    </div>
  </div>;
}

/**
 * The Settings entry for Edit tabs, on the compact layout where the bar is
 * shown: it opens the same sheet as More, so a workspace whose areas all fit
 * (and so has no More) can still order its bar.
 */
export function EditTabsSetting({tabs}: {tabs: TabBarState}) {
  const t = useT();
  const buttonRef = useRef<HTMLButtonElement>(null);
  const [editing, setEditing] = useState(false);
  const [status, setStatus] = useState('');
  const close = () => {
    setEditing(false);
    window.requestAnimationFrame(() => buttonRef.current?.focus());
  };
  return <li>
    <button ref={buttonRef} type="button" className="settings-links__button" onClick={() => setEditing(true)}>
      <strong>{t('shell.tabs.edit')}</strong>
      <span>{t(tabs.layout.more ? 'shell.tabs.edit_description' : 'shell.tabs.order_description')}</span>
    </button>
    <div className="sr-only" role="status" aria-live="polite">{status}</div>
    {editing && <EditTabs layout={tabs.layout} onCancel={close} onDone={ids => {
      setStatus(tabs.save(ids) ? t('shell.tabs.saved') : t('shell.tabs.not_saved'));
      close();
    }} />}
  </li>;
}
