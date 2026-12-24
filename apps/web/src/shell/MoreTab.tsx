import React, {useEffect, useId, useRef, useState} from 'react';
import {CaretRight, Gear, MagnifyingGlass, SlidersHorizontal, Trash} from '@phosphor-icons/react';
import {quote, useT} from '../i18n';
import {recycleBinRoute} from '../objects/binRoute';
import {objectTone} from './ObjectIcon';
import {EditTabs} from './EditTabs';
import {TabGlyph, type TabBarState} from './TabBar';
import type {TabArea} from './tabLayout';

function AreaTile({area}: {area: TabArea}) {
  return <span className={`object-tile object-tile--medium object-tile--${objectTone(area.icon)}`} aria-hidden="true"><TabGlyph area={area} /></span>;
}

function MoreRow({href, title, description, icon, onOpen}: {href?: string; title: string; description?: string; icon: React.ReactNode; onOpen: () => void}) {
  const body = <>
    {icon}
    <span className="more-tab__text"><strong>{title}</strong>{description && <span>{description}</span>}</span>
    <CaretRight aria-hidden="true" className="more-tab__chevron" />
  </>;
  return <li>{href
    ? <a href={href} className="more-tab__row" onClick={event => { event.preventDefault(); onOpen(); }}>{body}</a>
    : <button type="button" className="more-tab__row" onClick={onOpen}>{body}</button>}</li>;
}

/**
 * The More tab's page: the areas the bar leaves out, then the workspace's
 * recycle bin and Settings, and the bar's own editor.
 */
export function MoreTab({tabs, recycleBin = false, onNavigate}: {tabs: TabBarState; /** Whether the member is offered the workspace's recycle bin. */ recycleBin?: boolean; onNavigate: (route: string) => void}) {
  const t = useT();
  const headingRef = useRef<HTMLHeadingElement>(null);
  const editButtonRef = useRef<HTMLButtonElement | null>(null);
  const [query, setQuery] = useState('');
  const [editing, setEditing] = useState(false);
  const [status, setStatus] = useState('');
  const findId = useId();
  const title = t('shell.tabs.more');

  useEffect(() => {
    document.title = t('shell.document_title', {page: title});
    headingRef.current?.focus({preventScroll: true});
  }, [t, title]);

  const needle = query.trim().toLocaleLowerCase();
  const areas = needle ? tabs.layout.rest.filter(area => area.label.toLocaleLowerCase().includes(needle)) : tabs.layout.rest;
  const close = () => {
    setEditing(false);
    window.requestAnimationFrame(() => editButtonRef.current?.focus());
  };

  return <div className="content-canvas more-tab">
    <header className="page-header"><div><h1 ref={headingRef} tabIndex={-1}>{title}</h1></div></header>
    <div className="sr-only" role="status" aria-live="polite">{status}</div>
    {tabs.layout.rest.length > 0 && <section aria-labelledby={`${findId}-areas`}>
      <label className="more-tab__find">
        <MagnifyingGlass aria-hidden="true" />
        <span className="sr-only">{t('shell.more.find')}</span>
        <input type="search" placeholder={t('shell.more.find')} value={query} onChange={event => setQuery(event.target.value)} />
      </label>
      <h2 id={`${findId}-areas`} className="more-tab__heading">{t('shell.more.areas')}</h2>
      {areas.length > 0
        ? <ul className="more-tab__group">{areas.map(area => <MoreRow key={area.id} href={area.route} title={area.label} icon={<AreaTile area={area} />} onOpen={() => onNavigate(area.route)} />)}</ul>
        : <p className="more-tab__empty">{t.rich('shell.more.no_match', {query: quote(query.trim())})}</p>}
    </section>}
    <section aria-labelledby={`${findId}-workspace`}>
      <h2 id={`${findId}-workspace`} className="more-tab__heading">{t('shell.more.workspace')}</h2>
      <ul className="more-tab__group" ref={list => { editButtonRef.current = list?.querySelector<HTMLButtonElement>('button.more-tab__row') ?? null; }}>
        {recycleBin && <MoreRow href={recycleBinRoute()} title={t('recycle_bin.open')} description={t('recycle_bin.menu_description')} icon={<span className="object-tile object-tile--medium object-tile--app" aria-hidden="true"><Trash weight="fill" /></span>} onOpen={() => onNavigate(recycleBinRoute())} />}
        <MoreRow href="/settings" title={t('shell.nav.settings')} description={t('shell.more.settings_description')} icon={<span className="object-tile object-tile--medium object-tile--app" aria-hidden="true"><Gear weight="fill" /></span>} onOpen={() => onNavigate('/settings')} />
        {tabs.layout.more && <MoreRow title={t('shell.tabs.edit')} description={t('shell.tabs.edit_description')} icon={<span className="object-tile object-tile--medium more-tab__edit-tile" aria-hidden="true"><SlidersHorizontal /></span>} onOpen={() => setEditing(true)} />}
      </ul>
    </section>
    {editing && <EditTabs layout={tabs.layout} onCancel={close} onDone={ids => {
      setStatus(tabs.save(ids) ? t('shell.tabs.saved') : t('shell.tabs.not_saved'));
      close();
    }} />}
  </div>;
}
