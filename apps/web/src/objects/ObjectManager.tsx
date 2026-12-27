import {useT} from '../i18n';
import React, {useEffect, useRef, useState, type RefObject} from 'react';
import {Alert, Badge, Button, EmptyState, Select, Skeleton, TextField} from '../components/ui';
import {type AssistantPolicy, type AssistantSettings, type QuickAction, fieldTypes, holdsReference, isReference, ObjectsApiError, referenceObjectsMax, rollupFunctions, type RollupFunction, sharingModels, type FieldType, type SharingModel, type NewField, type ObjectAccess, type ObjectDescription, type ObjectField, type ObjectsClient, type ObjectSummary, type RolePermission, type ValidationIssue, type ValidationRule, canReadField, type FieldChanges, type FieldPermissionChoice, optionOutcome, type OptionOutcome, type PicklistOption} from './api';
import {failed, objectRoute, useObject, type Load} from './ObjectPages';
import {fileFieldTypes, holdsFiles} from './files/capture';
import {Automations} from './Automations';
import {useActionDelete} from './ActionDelete';
import {DeleteButton, keepOther, useFocusAfter, useSectionOutcome, type SectionDelete} from './AskedDelete';
import {useAutomationDelete} from './AutomationDelete';
import {useFieldDelete} from './FieldDelete';
import {afterQuestion} from './Question';
import {useRuleDelete} from './RuleDelete';
import {NotesSetting} from './NotesSetting';
import {QuickActions} from './QuickActions';
import {ActionMessages} from './ActionMessages';
import {suggestName} from './names';
import {Issues, issuesText} from './issues';
import './objects.css';
import {useOnlyHere} from '../shell/onlyHere';

type Navigate = (route: string) => void;

export const objectManagerRoute = '/settings/objects';
const managerObjectRoute = (apiName: string) => `${objectManagerRoute}/${encodeURIComponent(apiName)}`;

const origins: Record<ObjectSummary['origin'], string> = {system: 'Standard', plugin: 'Feature', workspace: 'Custom'};

export {suggestName} from './names';

/** Setup → Object Manager: every object the caller can see, and new custom objects. */
export function ObjectManager({client, onNavigate, headingRef}: {client: ObjectsClient; onNavigate: Navigate; headingRef?: RefObject<HTMLHeadingElement | null>}) {
  const [load, setLoad] = useState<Load<{objects: ObjectSummary[]; canManage: boolean}>>({status: 'loading'});
  const onlyHere = useOnlyHere();
  const [attempt, setAttempt] = useState(0);
  const [creating, setCreating] = useState(false);
  useEffect(() => {
    const controller = new AbortController();
    setLoad({status: 'loading'});
    client.listObjects(controller.signal)
      .then(value => { if (!controller.signal.aborted) setLoad({status: 'ready', value}); })
      .catch(error => { if (!controller.signal.aborted) setLoad(failed(error)); });
    return () => controller.abort();
  }, [client, attempt]);
  useEffect(() => { document.title = 'Object Manager - Limiara'; }, []);

  const canManage = load.status === 'ready' && load.value.canManage;
  return <div className="content-canvas object-page">
    <header className="page-header">
      <div><p className="page-header__breadcrumb">Settings</p><h1 ref={headingRef} tabIndex={-1}>Object Manager</h1><p>Objects hold your workspace's records. Custom objects and fields are yours to define.</p></div>
      {canManage && !creating && <div className="object-page__actions"><Button onClick={() => setCreating(true)}>New object</Button></div>}
    </header>
    {load.status === 'loading' && <Skeleton label="Loading objects" lines={4} />}
    {load.status === 'denied' && <Alert variant="warning" title="Permission needed">You do not have permission to manage objects.</Alert>}
    {(load.status === 'unavailable' || load.status === 'missing') && <div className="object-page__state"><Alert variant="danger" title="Objects could not be loaded">Try again in a moment.</Alert><Button variant="secondary" onClick={() => setAttempt(value => value + 1)}>Try again</Button></div>}
    {creating && <NewObjectForm client={client} onCancel={() => setCreating(false)} onCreated={object => onNavigate(managerObjectRoute(object.apiName))} />}
    {load.status === 'ready' && !canManage && <Alert variant="info" title="Read-only">You can see the objects you have access to. Ask an administrator with “Manage objects” to change them.</Alert>}
    {canManage && !onlyHere && <AssistantSwitch client={client} />}
    {load.status === 'ready' && load.value.objects.length === 0 && !creating && <EmptyState title="No objects yet" description={canManage ? 'Create a custom object to start keeping records.' : 'Objects you can access will appear here.'} />}
    {load.status === 'ready' && load.value.objects.length > 0 && <div className="object-table-wrap"><table className="object-table">
      <caption className="sr-only">Objects</caption>
      <thead><tr><th scope="col">Label</th><th scope="col">API name</th><th scope="col">Type</th><th scope="col">Key prefix</th><th scope="col">In navigation</th></tr></thead>
      <tbody>{load.value.objects.map(object => <tr key={object.apiName}>
        <th scope="row"><a href={managerObjectRoute(object.apiName)} onClick={event => { event.preventDefault(); onNavigate(managerObjectRoute(object.apiName)); }}>{object.label}</a></th>
        <td><code>{object.apiName}</code></td>
        <td><Badge variant={object.origin === 'workspace' ? 'selected' : 'neutral'}>{origins[object.origin]}</Badge></td>
        <td><code>{object.keyPrefix}</code></td>
        <td>{object.inNavigation ? 'Yes' : 'No'}</td>
      </tr>)}</tbody>
    </table></div>}
  </div>;
}

function NewObjectForm({client, onCancel, onCreated}: {client: ObjectsClient; onCancel: () => void; onCreated: (object: ObjectDescription) => void}) {
  const [label, setLabel] = useState('');
  const [plural, setPlural] = useState('');
  const [name, setName] = useState('');
  const [nameEdited, setNameEdited] = useState(false);
  const [inNavigation, setInNavigation] = useState(true);
  const [sharingModel, setSharingModel] = useState<SharingModel>('read_write');
  const [grantHierarchy, setGrantHierarchy] = useState(true);
  const [trackHistory, setTrackHistory] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<{message: string; issues: ValidationIssue[]} | null>(null);
  const shortName = nameEdited ? name : suggestName(label);
  const submit = async (event: React.FormEvent) => {
    event.preventDefault();
    setSaving(true);
    setError(null);
    try {
      onCreated(await client.createObject({name: shortName, label: label.trim(), plural_label: plural.trim() || `${label.trim()}s`, in_navigation: inNavigation, sharing_model: sharingModel, grant_hierarchy: grantHierarchy, track_history: trackHistory}));
    } catch (reason) {
      setError(issuesText(reason, 'The object could not be created.'));
    } finally {
      setSaving(false);
    }
  };
  return <form className="object-form object-section" onSubmit={event => void submit(event)} aria-labelledby="new-object-heading">
    <h2 id="new-object-heading">New custom object</h2>
    {error && <Alert variant="danger" title={error.message}><Issues issues={error.issues} /></Alert>}
    <TextField label="Label" required value={label} maxLength={80} onChange={event => setLabel(event.target.value)} description="Singular, for example Project" />
    <TextField label="Plural label" required value={plural} maxLength={80} placeholder={label ? `${label}s` : ''} onChange={event => setPlural(event.target.value)} />
    <TextField label="API name" required value={shortName} maxLength={63} onChange={event => { setNameEdited(true); setName(event.target.value); }} description={`Saved as custom:${shortName || 'name'}. Lowercase letters, digits and single underscores; it cannot change later.`} />
    <label className="object-checkbox"><input type="checkbox" checked={inNavigation} onChange={event => setInNavigation(event.target.checked)} />Show in navigation</label>
    <RecordAccessFields sharingModel={sharingModel} grantHierarchy={grantHierarchy} onSharingModel={setSharingModel} onGrantHierarchy={setGrantHierarchy} />
    <label className="object-checkbox"><input type="checkbox" checked={trackHistory} onChange={event => setTrackHistory(event.target.checked)} />Track field history</label>
    <div className="object-page__actions"><Button type="submit" loading={saving} disabled={!label.trim() || !shortName}>Create object</Button><Button type="button" variant="secondary" onClick={onCancel} disabled={saving}>Cancel</Button></div>
  </form>;
}

const lookupFilterHelp = 'A condition on the related object, as written after WHERE in a query, such as custom:active = true. New values must meet it; values already set are kept.';

/** Sets or removes a lookup field's filter (ADR 0028). */
export function LookupFilterForm({client, object, field, onDone}: {client: ObjectsClient; object: ObjectDescription; field: ObjectField; onDone: (message?: string) => void}) {
  const [filter, setFilter] = useState(field.lookupFilter ?? '');
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<{message: string; issues: ValidationIssue[]} | null>(null);
  const save = async (next: string | null) => {
    setSaving(true);
    setError(null);
    try {
      await client.updateField(object.apiName, field.apiName, field.version, {lookup_filter: next});
      onDone(next ? `${field.label} now offers only records that meet its filter.` : `${field.label} no longer has a filter.`);
    } catch (reason) {
      setError(issuesText(reason, 'The filter could not be saved.'));
    } finally {
      setSaving(false);
    }
  };
  return <form className="object-form" aria-label={`Lookup filter of ${field.label}`} onSubmit={event => { event.preventDefault(); void save(filter.trim() || null); }}>
    {error && <Alert variant="danger" title={error.message}><Issues issues={error.issues} /></Alert>}
    <div className="ui-field">
      <label className="ui-field__label" htmlFor="lookup-filter">Lookup filter for {field.label}</label>
      <span className="ui-field__description" id="lookup-filter-help">{lookupFilterHelp}</span>
      <textarea id="lookup-filter" className="ui-field__control object-textarea query-console__text" aria-describedby="lookup-filter-help" spellCheck={false} maxLength={1000} value={filter} onChange={event => setFilter(event.target.value)} />
    </div>
    <div className="object-page__actions">
      <Button type="submit" loading={saving} disabled={!filter.trim()}>Save filter</Button>
      {field.lookupFilter && <Button type="button" variant="secondary" onClick={() => void save(null)} disabled={saving}>Remove filter</Button>}
      <Button type="button" variant="secondary" onClick={() => onDone()} disabled={saving}>Cancel</Button>
    </div>
  </form>;
}

const everyone = '';

/**
 * Who may read and change a field's values (G5): a permission id from the
 * workspace's catalog, or everyone who may read or edit the record. The
 * server enforces both; a plugin's fields keep the permissions its manifest
 * declares, and computed fields are never written.
 */
export function FieldPermissionsForm({client, object, field, onDone, initialChoices = null}: {client: Pick<ObjectsClient, 'fieldPermissions' | 'updateField'>; object: ObjectDescription; field: ObjectField; onDone: (message?: string) => void; initialChoices?: FieldPermissionChoice[] | null}) {
  const [choices, setChoices] = useState<FieldPermissionChoice[] | null>(initialChoices);
  const [loadFailed, setLoadFailed] = useState(false);
  const [attempt, setAttempt] = useState(0);
  const [read, setRead] = useState(field.readPermission ?? everyone);
  const [write, setWrite] = useState(field.writePermission ?? everyone);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<{message: string; issues: ValidationIssue[]} | null>(null);
  const computed = field.type === 'formula' || field.type === 'rollup';
  const owned = field.origin !== 'workspace';
  useEffect(() => {
    const controller = new AbortController();
    setLoadFailed(false);
    client.fieldPermissions(controller.signal)
      .then(value => { if (!controller.signal.aborted) setChoices(value); })
      .catch(() => { if (!controller.signal.aborted) setLoadFailed(true); });
    return () => controller.abort();
  }, [client, attempt]);
  // Permissions already set stay choosable even if the catalog no longer lists them.
  const options = (current: string) => {
    const listed = choices ?? [];
    return current && !listed.some(choice => choice.id === current) ? [...listed, {id: current, description: ''}] : listed;
  };
  const changed = read !== (field.readPermission ?? everyone) || write !== (field.writePermission ?? everyone);
  const save = async () => {
    setSaving(true);
    setError(null);
    try {
      const changes: FieldChanges = {read_permission: read || null};
      if (!computed) changes.write_permission = write || null;
      await client.updateField(object.apiName, field.apiName, field.version, changes);
      onDone(`Access to ${field.label} was saved.`);
    } catch (reason) {
      setError(issuesText(reason, 'The field permissions could not be saved.'));
    } finally {
      setSaving(false);
    }
  };
  const describeChoice = (choice: FieldPermissionChoice) => choice.description ? `${choice.id} (${choice.description})` : choice.id;
  return <form className="object-form" aria-label={`Access to ${field.label}`} aria-busy={choices === null && !loadFailed} onSubmit={event => { event.preventDefault(); void save(); }}>
    <h3>Access to {field.label}</h3>
    {owned && <Alert variant="info" title="Set by its feature">This field belongs to a feature, which decides who may read and change it.</Alert>}
    {error && <Alert variant="danger" title={error.message}><Issues issues={error.issues} /></Alert>}
    {loadFailed && <div className="object-page__state"><Alert variant="danger" title="The permissions could not be loaded">Try again in a moment.</Alert><Button type="button" variant="secondary" onClick={() => setAttempt(value => value + 1)}>Try again</Button></div>}
    {choices === null && !loadFailed && <Skeleton label="Loading permissions" lines={2} />}
    {choices !== null && <>
      <Select label="Read permission" description="Members without it never see this field: not on records, lists, search, history, reports or devices." value={read} disabled={owned || saving} onChange={event => setRead(event.target.value)}>
        <option value={everyone}>Everyone who can read the record</option>
        {options(read).map(choice => <option key={choice.id} value={choice.id}>{describeChoice(choice)}</option>)}
      </Select>
      {!computed && <Select label="Write permission" description="Members without it see this field read-only. Writing always needs reading too." value={write} disabled={owned || saving} onChange={event => setWrite(event.target.value)}>
        <option value={everyone}>Everyone who can edit the record</option>
        {options(write).map(choice => <option key={choice.id} value={choice.id}>{describeChoice(choice)}</option>)}
      </Select>}
      {computed && <p className="ui-field__description">Computed values are never written. They are also hidden from members who cannot read a field they are computed from.</p>}
    </>}
    <div className="object-page__actions">
      {!owned && <Button type="submit" loading={saving} disabled={!changed || choices === null}>Save access</Button>}
      <Button type="button" variant="secondary" onClick={() => onDone()} disabled={saving}>{owned ? 'Close' : 'Cancel'}</Button>
    </div>
  </form>;
}

/**
 * The objects an allowlist form lists: the workspace's objects, then any
 * allowed before or chosen since that the list does not name, so one
 * taken out stays listed and can be put back before saving.
 */
export function allowlistChoices(targets: readonly ObjectSummary[], original: readonly string[], chosen: readonly string[]): {apiName: string; label: string}[] {
  const listed = targets.map(target => ({apiName: target.apiName, label: target.label}));
  for (const apiName of [...original, ...chosen]) {
    if (!listed.some(item => item.apiName === apiName)) listed.push({apiName, label: apiName});
  }
  return listed;
}

/**
 * Changes which objects a related-to field may point at (ADR 0033 §1).
 * Values to an object taken out are kept; create quick actions that fill
 * the field for that object are deleted.
 */
export function AllowlistForm({client, object, field, onDone}: {client: ObjectsClient; object: ObjectDescription; field: ObjectField; onDone: (message?: string) => void}) {
  const [targets, setTargets] = useState<ObjectSummary[] | null>(null);
  const [chosen, setChosen] = useState<string[]>(field.referenceObjects ?? []);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<{message: string; issues: ValidationIssue[]} | null>(null);
  useEffect(() => {
    const controller = new AbortController();
    client.listObjects(controller.signal)
      .then(value => { if (!controller.signal.aborted) setTargets(value.objects); })
      .catch(() => { if (!controller.signal.aborted) setTargets([]); });
    return () => controller.abort();
  }, [client]);
  const listed = allowlistChoices(targets ?? [], field.referenceObjects ?? [], chosen);
  const removed = (field.referenceObjects ?? []).filter(apiName => !chosen.includes(apiName));
  // A workspace field needs at least one object; a plugin's field may allow none (ADR 0033 §2).
  const minimum = field.origin === 'plugin' ? 0 : 1;
  const save = async () => {
    setSaving(true);
    setError(null);
    try {
      await client.updateField(object.apiName, field.apiName, field.version, {reference_objects: chosen});
      onDone(`${field.label} now points at ${chosen.length === 0 ? 'no objects' : chosen.length === 1 ? 'one object' : `${chosen.length} objects`}.`);
    } catch (reason) {
      setError(issuesText(reason, 'The objects could not be saved.'));
    } finally {
      setSaving(false);
    }
  };
  return <form className="object-form" aria-label={`Objects ${field.label} can point to`} onSubmit={event => { event.preventDefault(); void save(); }}>
    {error && <Alert variant="danger" title={error.message}><Issues issues={error.issues} /></Alert>}
    <fieldset className="object-multi">
      <legend>Objects {field.label} can point to</legend>
      <span className="ui-field__description">Choose up to {referenceObjectsMax}. Taking an object out keeps the values that point at it, and deletes quick actions that create records through {field.label} on it.</span>
      {!targets && <span role="status">Loading objects…</span>}
      {targets && listed.map(target => <label key={target.apiName} className="object-checkbox"><input type="checkbox" checked={chosen.includes(target.apiName)} disabled={!chosen.includes(target.apiName) && chosen.length >= referenceObjectsMax} onChange={event => setChosen(current => event.target.checked ? [...current, target.apiName] : current.filter(item => item !== target.apiName))} />{target.label}</label>)}
    </fieldset>
    {removed.length > 0 && <p className="object-form__meta">Taking out: {removed.join(', ')}.</p>}
    <div className="object-page__actions">
      <Button type="submit" loading={saving} disabled={chosen.length < minimum}>Save objects</Button>
      <Button type="button" variant="secondary" onClick={() => onDone()} disabled={saving}>Cancel</Button>
    </div>
  </form>;
}

/** One object's fields and access in the Object Manager. */
export function ObjectManagerDetail({client, apiName, onNavigate, headingRef}: {client: ObjectsClient; apiName: string; onNavigate: Navigate; headingRef?: RefObject<HTMLHeadingElement | null>}) {
  const t = useT();
  const [load, retry] = useObject(client, apiName);
  const [adding, setAdding] = useState(false);
  const [notice, setNotice] = useState('');
  const [canManage, setCanManage] = useState(false);
  // Bumped when the quick-action editor changes this object's actions, so
  // the assistant form reloads the actions it may offer.
  const [actionsRevision, setActionsRevision] = useState(0);
  const [filtering, setFiltering] = useState<string | null>(null);
  const [allowing, setAllowing] = useState<string | null>(null);
  const [securing, setSecuring] = useState<string | null>(null);
  // Roles, automations and the assistant are a server's (ADR 0024, "Standalone workspaces").
  const onlyHere = useOnlyHere();
  const [valuing, setValuing] = useState<string | null>(null);
  const object = load.status === 'ready' ? load.value : undefined;
  // Quiet before it starts, so that the same refusal said again is announced again.
  const quiet = () => announce('');
  // Kept here, since their sections go while the object loads again.
  const ruleDeletion = useRuleDelete({client, apiName, onStart: quiet});
  const actionDeletion = useActionDelete({client, apiName, onStart: quiet, onReload: () => setActionsRevision(value => value + 1)});
  const automationDeletion = useAutomationDelete({client, apiName, onStart: quiet});
  /** Says it at the top of the page, in place of whatever was said last, wherever that was. */
  const announce = (message: string) => {
    for (const deletion of [ruleDeletion, actionDeletion, automationDeletion]) deletion.clear();
    setNotice(message);
  };
  useEffect(() => {
    const controller = new AbortController();
    client.listObjects(controller.signal).then(value => { if (!controller.signal.aborted) setCanManage(value.canManage); }).catch(() => undefined);
    return () => controller.abort();
  }, [client]);
  useEffect(() => { if (object) document.title = `${object.label} - Object Manager - Limiara`; }, [object]);

  const toggleHistory = async (field: ObjectDescription['fields'][number], track: boolean) => {
    if (!object) return;
    try {
      await client.updateField(object.apiName, field.apiName, field.version, {track_history: track});
      announce(track ? `Changes to ${field.label} are now kept in history.` : `Changes to ${field.label} are no longer kept. Existing history stays.`);
      retry();
    } catch (reason) {
      announce(issuesText(reason, `History tracking for ${field.label} could not be changed.`).message);
    }
  };

  const noticeAt = useRef<HTMLDivElement>(null);
  const fieldsHeading = useRef<HTMLHeadingElement>(null);
  const deletion = useFieldDelete({
    client, apiName, fields: object?.fields, onStart: quiet,
    onDone: (message, reload) => {
      announce(message);
      if (reload) retry(); else requestAnimationFrame(() => afterQuestion(() => noticeAt.current?.scrollIntoView({block: 'nearest'})));
    },
  });
  useFocusAfter(deletion, load, fieldsHeading);

  return <div className="content-canvas object-page">
    <header className="page-header">
      <div><p className="page-header__breadcrumb"><a href={objectManagerRoute} onClick={event => { event.preventDefault(); onNavigate(objectManagerRoute); }}>Object Manager</a></p><h1 ref={headingRef} tabIndex={-1}>{object?.label ?? 'Object'}</h1>{object && <p><code>{object.apiName}</code> · key prefix <code>{object.keyPrefix}</code> · {origins[object.origin]}</p>}</div>
      {object && <div className="object-page__actions"><Button variant="secondary" onClick={() => onNavigate(objectRoute(object.apiName))}>Open records</Button></div>}
    </header>
    {load.status === 'loading' && <Skeleton label="Loading object" lines={4} />}
    {load.status === 'missing' && <Alert variant="warning" title="Object not available">It may have been deleted, or you may not have access to it.</Alert>}
    {(load.status === 'denied' || load.status === 'unavailable') && <div className="object-page__state"><Alert variant="danger" title="The object could not be loaded">Try again in a moment.</Alert><Button variant="secondary" onClick={retry}>Try again</Button></div>}
    <div className="sr-only" aria-live="polite">{notice}</div>
    {notice && <div ref={noticeAt} className="object-page__notice"><Alert variant="info" title={notice} /></div>}
    {deletion.view}{ruleDeletion.view}{actionDeletion.view}{automationDeletion.view}
    {object && <>
      <section className="object-section" aria-labelledby="fields-heading">
        <div className="object-section__header"><h2 id="fields-heading" ref={fieldsHeading} tabIndex={-1}>Fields</h2>{canManage && !adding && <Button size="small" onClick={() => setAdding(true)}>New field</Button>}</div>
        {adding && <NewFieldForm client={client} object={object} onCancel={() => setAdding(false)} onCreated={field => { setAdding(false); announce(`${field} was added.`); retry(); }} />}
        <div className="object-table-wrap"><table className="object-table">
          <caption className="sr-only">Fields of {object.label}</caption>
          <thead><tr><th scope="col">Label</th><th scope="col">API name</th><th scope="col">Type</th><th scope="col">Attributes</th>{object.trackHistory && <th scope="col">History</th>}{canManage && <th scope="col"><span className="sr-only">Actions</span></th>}</tr></thead>
          <tbody>
            <tr><th scope="row">{object.nameLabel}</th><td><code>name</code></td><td>Text</td><td><Badge>Standard</Badge> <Badge>Required</Badge></td>{object.trackHistory && <td>Always</td>}{canManage && <td />}</tr>
            {object.fields.map(field => <tr key={field.apiName}>
              <th scope="row">{field.label}</th>
              <td><code>{field.apiName}</code></td>
              <td>{[...fieldTypes, ...fileFieldTypes].find(type => type.value === field.type)?.label ?? field.type}{field.referenceObject ? ` (${field.referenceObject})` : ''}{field.type === 'related_to' && field.referenceObjects?.length ? ` (${field.referenceObjects.join(', ')})` : ''}{field.type === 'formula' && field.formulaType ? ` (${fieldTypes.find(type => type.value === field.formulaType)?.label ?? field.formulaType})` : ''}{field.type === 'formula' && field.formula && <><br /><code>{field.formula}</code></>}{field.lookupFilter && <><br />Only records where <code>{field.lookupFilter}</code></>}</td>
              <td className="object-badges">{field.required && <Badge>Required</Badge>}{field.unique && <Badge>Unique</Badge>}{field.indexed && <Badge>Indexed</Badge>}{field.type === 'related_to' && <Badge>Clear on delete</Badge>}{field.type === 'lookup' && <Badge>{field.deleteBehaviour === 'restrict' ? 'Restrict delete' : 'Clear on delete'}</Badge>}{field.type === 'master_detail' && <Badge>Deleted with its master</Badge>}{field.lookupFilter && <Badge>Filtered</Badge>}{field.readPermission && <Badge variant="warning" title={`Needs ${field.readPermission} to read`}>Restricted read</Badge>}{field.writePermission && <Badge title={`Needs ${field.writePermission} to change`}>Restricted write</Badge>}{!canReadField(field) && <Badge variant="danger">Hidden from you</Badge>}{field.type === 'rollup' && field.rollup && <Badge>{`${rollupFunctions.find(option => option.value === field.rollup?.function)?.label ?? field.rollup.function} of ${field.rollup.object}${field.rollup.field ? ` ${field.rollup.field}` : ''}`}</Badge>}</td>
              {object.trackHistory && <td>{canManage
                ? <input type="checkbox" aria-label={`Track history of ${field.label}`} checked={field.trackHistory} onChange={event => void toggleHistory(field, event.target.checked)} />
                : field.trackHistory ? 'Tracked' : 'Not tracked'}</td>}
              {canManage && <td>{!onlyHere && <Button size="small" variant="quiet" onClick={() => setSecuring(field.apiName)} aria-label={`Access to ${field.label}`}>Access</Button>}{isReference(field.type) && <Button size="small" variant="quiet" onClick={() => setFiltering(field.apiName)} aria-label={`Lookup filter of ${field.label}`}>Filter</Button>}{field.type === 'related_to' && <Button size="small" variant="quiet" onClick={() => setAllowing(field.apiName)} aria-label={`Objects ${field.label} can point to`}>Objects</Button>}{field.type === 'picklist' && field.origin === 'workspace' && <Button size="small" variant="quiet" onClick={() => setValuing(field.apiName)} aria-label={`Values of ${field.label}`}>Values</Button>}{field.origin === 'workspace' && <DeleteButton deletion={deletion} item={field} itemKey={field.apiName} name={field.label} />}</td>}
            </tr>)}
          </tbody>
        </table></div>
        {filtering && object.fields.some(field => field.apiName === filtering) && <LookupFilterForm key={filtering} client={client} object={object} field={object.fields.find(field => field.apiName === filtering) ?? object.fields[0]!} onDone={message => { setFiltering(null); if (message) { announce(message); retry(); } }} />}
        {securing && object.fields.some(field => field.apiName === securing) && <FieldPermissionsForm key={`${securing}@${object.fields.find(field => field.apiName === securing)?.version ?? 0}`} client={client} object={object} field={object.fields.find(field => field.apiName === securing) ?? object.fields[0]!} onDone={message => { setSecuring(null); if (message) { announce(message); retry(); } }} />}
        {valuing && object.fields.some(field => field.apiName === valuing) && <OptionOutcomesForm key={`${valuing}@${object.fields.find(field => field.apiName === valuing)?.version ?? 0}`} client={client} object={object} field={object.fields.find(field => field.apiName === valuing) ?? object.fields[0]!} onDone={message => { setValuing(null); if (message) { announce(message); retry(); } }} />}
        {allowing && object.fields.some(field => field.apiName === allowing) && <AllowlistForm key={`${allowing}@${object.fields.find(field => field.apiName === allowing)?.version ?? 0}`} client={client} object={object} field={object.fields.find(field => field.apiName === allowing) ?? object.fields[0]!} onDone={message => { setAllowing(null); if (message) { announce(message); retry(); } }} />}
      </section>
      {canManage && <ValidationRules client={client} object={object} deletion={ruleDeletion} onNotice={announce} />}
      {canManage && <QuickActions client={client} object={object} deletion={actionDeletion} onNotice={announce} onChanged={() => setActionsRevision(value => value + 1)} />}
      {canManage && client.actionMessages && <ActionMessages client={client} object={object} />}
      {canManage && !onlyHere && <Automations client={client} object={object} deletion={automationDeletion} onNotice={announce} />}
      {canManage && !onlyHere && <AssistantAccess client={client} object={object} onNotice={announce} actionsRevision={actionsRevision} />}
      {canManage && <RecordAccessSettings client={client} object={object} onSaved={message => { announce(message); retry(); }} />}
      {canManage && <NotesSetting client={client} object={object} onSaved={message => { announce(message); retry(); }} />}
      {canManage && <PathSettings client={client} object={object} onSaved={message => { announce(message); retry(); }} />}
      {canManage && <CalendarSettings client={client} object={object} onSaved={message => { announce(message); retry(); }} />}
      {canManage && !onlyHere && <ObjectPermissions client={client} object={object} />}
    </>}
  </div>;
}

type RuleLoad = {status: 'loading'} | {status: 'ready'; rules: ValidationRule[]} | {status: 'failed'};

/** Validation rules (ADR 0021): a rule blocks a save when its condition is true. */
export function ValidationRules({client, object, deletion, onNotice}: {client: Pick<ObjectsClient, 'validationRules' | 'createValidationRule' | 'updateValidationRule'>; object: ObjectDescription; deletion: SectionDelete<ValidationRule>; onNotice: (message: string) => void}) {
  const t = useT();
  const [load, setLoad] = useState<RuleLoad>({status: 'loading'});
  const [attempt, setAttempt] = useState(0);
  const [editing, setEditing] = useState<ValidationRule | 'new' | null>(null);
  useEffect(() => {
    const controller = new AbortController();
    setLoad({status: 'loading'});
    client.validationRules(object.apiName, controller.signal)
      .then(rules => { if (!controller.signal.aborted) setLoad({status: 'ready', rules}); })
      .catch(() => { if (!controller.signal.aborted) setLoad({status: 'failed'}); });
    return () => controller.abort();
  }, [client, object.apiName, attempt, deletion.revision]);
  const fieldLabel = (apiName: string | null) => !apiName ? 'Record' : apiName === 'name' ? object.nameLabel : object.fields.find(field => field.apiName === apiName)?.label ?? apiName;
  const reload = (message: string) => { setEditing(null); onNotice(message); setAttempt(value => value + 1); };
  const toggle = async (rule: ValidationRule, active: boolean) => {
    try {
      await client.updateValidationRule(object.apiName, rule.name, rule.version, {active});
      reload(active ? `${rule.name} now checks every save.` : `${rule.name} is switched off.`);
    } catch (reason) {
      onNotice(issuesText(reason, `${rule.name} could not be changed.`).message);
    }
  };
  const {heading, notice} = useSectionOutcome(deletion, load, rule => setEditing(keepOther(rule)));
  return <section className="object-section" aria-labelledby="rules-heading">
    <div className="object-section__header"><h2 id="rules-heading" ref={heading} tabIndex={-1}>Validation rules</h2>{editing === null && <Button size="small" onClick={() => setEditing('new')}>New rule</Button>}</div>
    {notice}
    <p>A rule blocks a save when its condition is true and shows its message. Rules run for every member, whatever records they can see.</p>
    {editing !== null && <RuleForm key={editing === 'new' ? 'new' : `${editing.name}@${editing.version}`} client={client} object={object} rule={editing === 'new' ? null : editing} onCancel={() => setEditing(null)} onSaved={reload} />}
    {load.status === 'loading' && <Skeleton label="Loading validation rules" lines={2} />}
    {load.status === 'failed' && <div className="object-page__state"><Alert variant="danger" title="Validation rules could not be loaded">Try again in a moment.</Alert><Button variant="secondary" onClick={() => setAttempt(value => value + 1)}>Try again</Button></div>}
    {load.status === 'ready' && load.rules.length === 0 && editing === null && <p className="object-value--empty">No validation rules yet.</p>}
    {load.status === 'ready' && load.rules.length > 0 && <div className="object-table-wrap"><table className="object-table">
      <caption className="sr-only">Validation rules of {object.label}</caption>
      <thead><tr><th scope="col">Rule</th><th scope="col">Message</th><th scope="col">Shown on</th><th scope="col">Active</th><th scope="col"><span className="sr-only">Actions</span></th></tr></thead>
      <tbody>{load.rules.map(rule => <tr key={rule.name}>
        <th scope="row"><code>{rule.name}</code>{rule.ownerPlugin && <> <Badge title={t('objects.plugin.provided', {plugin: rule.ownerPlugin})}>{t('objects.plugin.badge')}</Badge></>}</th>
        <td>{rule.message}</td>
        <td>{fieldLabel(rule.errorField)}</td>
        <td><input type="checkbox" aria-label={`${rule.name} is active`} checked={rule.active} onChange={event => void toggle(rule, event.target.checked)} /></td>
        {/* A plugin's rule follows its manifest (ADR 0041 §7): the workspace changes and deletes it not. */}
        <td className="object-page__actions">{rule.ownerPlugin
          ? <span className="object-form__meta">{t('objects.plugin.kept', {plugin: rule.ownerPlugin})}</span>
          : <>
            <Button size="small" variant="quiet" aria-label={`Edit ${rule.name}`} onClick={() => setEditing(rule)}>Edit</Button>
            <DeleteButton deletion={deletion} item={rule} itemKey={rule.name} name={rule.name} />
          </>}
        </td>
      </tr>)}</tbody>
    </table></div>}
  </section>;
}

function RuleForm({client, object, rule, onCancel, onSaved}: {client: Pick<ObjectsClient, 'createValidationRule' | 'updateValidationRule'>; object: ObjectDescription; rule: ValidationRule | null; onCancel: () => void; onSaved: (message: string) => void}) {
  const [name, setName] = useState(rule?.name ?? '');
  const [condition, setCondition] = useState(rule?.condition ?? '');
  const [message, setMessage] = useState(rule?.message ?? '');
  const [errorField, setErrorField] = useState(rule?.errorField ?? '');
  const [description, setDescription] = useState(rule?.description ?? '');
  const [active, setActive] = useState(rule?.active ?? true);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<{message: string; issues: ValidationIssue[]} | null>(null);
  const conditionId = `${object.apiName}-rule-condition`;
  const issueFor = (field: string) => error?.issues.find(issue => issue.field === field)?.detail;
  const submit = async (event: React.FormEvent) => {
    event.preventDefault();
    setSaving(true);
    setError(null);
    try {
      const fields = {condition, message, error_field: errorField || null, description: description.trim() || null, active};
      if (rule) await client.updateValidationRule(object.apiName, rule.name, rule.version, fields);
      else await client.createValidationRule(object.apiName, {name: name.trim(), ...fields});
      onSaved(rule ? `${rule.name} was saved.` : `${name.trim()} was added and checks every save.`);
    } catch (reason) {
      setError(issuesText(reason, 'The rule could not be saved.'));
    } finally {
      setSaving(false);
    }
  };
  const conditionError = issueFor('condition');
  return <form className="object-form" onSubmit={event => void submit(event)} noValidate aria-busy={saving || undefined}>
    {error && <Alert variant="danger" title={error.message}><Issues issues={error.issues} /></Alert>}
    {rule ? <p className="object-form__meta">Rule <code>{rule.name}</code></p>
      : <TextField label="Rule name" description="Lowercase letters, digits and underscores, such as amount_positive." required value={name} error={issueFor('name')} maxLength={63} onChange={event => setName(event.target.value)} />}
    <div className="ui-field">
      <label className="ui-field__label" htmlFor={conditionId}>Error condition</label>
      <span className="ui-field__description" id={`${conditionId}-description`}>A formula that is true when the record is wrong, such as <code>{'custom:amount <= 0'}</code> or <code>{"ISPICKVAL(custom:stage, 'won') && ISBLANK(custom:close_date)"}</code>.</span>
      <textarea id={conditionId} className={`ui-field__control object-textarea query-console__text${conditionError ? ' ui-field__control--error' : ''}`} spellCheck={false} required value={condition} aria-invalid={conditionError ? true : undefined} aria-describedby={`${conditionId}-description${conditionError ? ` ${conditionId}-error` : ''}`} onChange={event => setCondition(event.target.value)} />
      {conditionError && <span className="ui-field__error" id={`${conditionId}-error`}>{conditionError}</span>}
    </div>
    <TextField label="Error message" required value={message} error={issueFor('message')} maxLength={255} onChange={event => setMessage(event.target.value)} />
    <Select label="Show the message on" value={errorField} error={issueFor('error_field')} onChange={event => setErrorField(event.target.value)}>
      <option value="">The record</option>
      <option value="name">{object.nameLabel}</option>
      {object.fields.map(field => <option key={field.apiName} value={field.apiName}>{field.label}</option>)}
    </Select>
    <TextField label="Description" description="Optional. Why the rule exists, for other administrators." value={description} error={issueFor('description')} maxLength={1000} onChange={event => setDescription(event.target.value)} />
    <label className="object-checkbox"><input type="checkbox" checked={active} onChange={event => setActive(event.target.checked)} /> Active</label>
    <div className="object-page__actions">
      <Button type="submit" loading={saving} disabled={saving}>{rule ? 'Save rule' : 'Add rule'}</Button>
      <Button type="button" variant="secondary" onClick={onCancel}>Cancel</Button>
    </div>
  </form>;
}

function NewFieldForm({client, object, onCancel, onCreated}: {client: ObjectsClient; object: ObjectDescription; onCancel: () => void; onCreated: (label: string) => void}) {
  const [label, setLabel] = useState('');
  const [type, setType] = useState<FieldType>('text');
  const [required, setRequired] = useState(false);
  const [unique, setUnique] = useState(false);
  const [indexed, setIndexed] = useState(false);
  const [trackHistory, setTrackHistory] = useState(false);
  const [options, setOptions] = useState('');
  const [reference, setReference] = useState('');
  const [behaviour, setBehaviour] = useState<'clear' | 'restrict'>('clear');
  const [lookupFilter, setLookupFilter] = useState('');
  // A related-to field's allowlist (ADR 0033), in the order chosen.
  const [allowed, setAllowed] = useState<string[]>([]);
  const [targets, setTargets] = useState<ObjectSummary[]>([]);
  const [rollupObject, setRollupObject] = useState('');
  const [rollupDetail, setRollupDetail] = useState<ObjectDescription | null>(null);
  const [rollupRelationship, setRollupRelationship] = useState('');
  const [rollupFunction, setRollupFunction] = useState<RollupFunction>('count');
  const [rollupField, setRollupField] = useState('');
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<{message: string; issues: ValidationIssue[]} | null>(null);
  useEffect(() => {
    if (!holdsReference(type) && type !== 'rollup') return;
    const controller = new AbortController();
    client.listObjects(controller.signal).then(value => { if (!controller.signal.aborted) setTargets(value.objects); }).catch(() => undefined);
    return () => controller.abort();
  }, [client, type]);
  useEffect(() => {
    setRollupDetail(null);
    setRollupRelationship('');
    setRollupField('');
    if (type !== 'rollup' || !rollupObject) return;
    const controller = new AbortController();
    client.describe(rollupObject, controller.signal).then(detail => {
      if (controller.signal.aborted) return;
      setRollupDetail(detail);
      const first = detail.fields.find(field => field.type === 'master_detail' && field.referenceObject === object.apiName);
      setRollupRelationship(first?.apiName ?? '');
    }).catch(() => undefined);
    return () => controller.abort();
  }, [client, type, rollupObject, object.apiName]);
  const relationships = rollupDetail?.fields.filter(field => field.type === 'master_detail' && field.referenceObject === object.apiName) ?? [];
  const summarisable = rollupDetail?.fields.filter(field => ['number', 'currency', 'percent'].includes(field.type) || (rollupFunction !== 'sum' && ['date', 'date_time'].includes(field.type))) ?? [];
  const rollupReady = type !== 'rollup' || (rollupRelationship !== '' && (rollupFunction === 'count' || rollupField !== ''));
  const [formula, setFormula] = useState('');
  const [formulaType, setFormulaType] = useState<FieldType>('text');
  const picklist = type === 'picklist' || type === 'multi_picklist';
  const computed = type === 'formula';
  /** Formula and roll-up values are calculated, never entered. */
  const derived = computed || type === 'rollup';
  const mayBeUnique = ['text', 'email', 'phone', 'url', 'number'].includes(type);
  const submit = async (event: React.FormEvent) => {
    event.preventDefault();
    setSaving(true);
    setError(null);
    const input: NewField = {name: suggestName(label), label: label.trim(), field_type: type, required, unique: mayBeUnique && unique, indexed, track_history: trackHistory};
    if (picklist) {
      input.options = options.split('\n').map(line => line.trim()).filter(Boolean).map((line, index) => ({value: suggestName(line) || `option_${index + 1}`, label: line}));
    }
    if (isReference(type)) input.reference_object = reference;
    if (type === 'related_to') { input.reference_objects = allowed; input.indexed = false; }
    if (isReference(type) && lookupFilter.trim()) input.lookup_filter = lookupFilter.trim();
    if (holdsFiles(type)) Object.assign(input, {required: false, unique: false, indexed: false, track_history: type === 'signature' || trackHistory});
    if (type === 'lookup') input.delete_behaviour = behaviour;
    if (type === 'master_detail') input.required = true;
    if (type === 'rollup') {
      input.rollup = {function: rollupFunction, object: rollupObject, relationship: rollupRelationship, ...(rollupFunction === 'count' ? {} : {field: rollupField})};
      input.required = false;
      input.indexed = false;
      input.track_history = false;
    }
    if (computed) {
      input.formula = formula;
      input.formula_type = formulaType;
      input.required = false;
      input.indexed = false;
      input.track_history = false;
    }
    try {
      await client.createField(object.apiName, input);
      onCreated(label.trim());
    } catch (reason) {
      setError(issuesText(reason, 'The field could not be created.'));
    } finally {
      setSaving(false);
    }
  };
  return <form className="object-form" onSubmit={event => void submit(event)} aria-label="New field">
    {error && <Alert variant="danger" title={error.message}><Issues issues={error.issues} /></Alert>}
    <Select label="Field type" value={type} onChange={event => setType(event.target.value as FieldType)}>
      {[...fieldTypes, ...fileFieldTypes].map(option => <option key={option.value} value={option.value}>{option.label}</option>)}
    </Select>
    <TextField label="Label" required value={label} maxLength={80} onChange={event => setLabel(event.target.value)} description={label ? `API name custom:${suggestName(label)}` : undefined} />
    {picklist && <div className="ui-field">
      <label className="ui-field__label" htmlFor="new-field-options">Values</label>
      <span className="ui-field__description" id="new-field-options-help">One value per line</span>
      <textarea id="new-field-options" className="ui-field__control object-textarea" aria-describedby="new-field-options-help" value={options} onChange={event => setOptions(event.target.value)} required />
    </div>}
    {isReference(type) && <Select label={type === 'master_detail' ? 'Master object' : 'Related object'} required value={reference} onChange={event => setReference(event.target.value)}>
      <option value="">Choose an object</option>
      {targets.filter(target => target.apiName !== object.apiName || type === 'lookup').map(target => <option key={target.apiName} value={target.apiName}>{target.label}</option>)}
    </Select>}
    {isReference(type) && <div className="ui-field">
      <label className="ui-field__label" htmlFor="new-field-lookup-filter">Lookup filter (optional)</label>
      <span className="ui-field__description" id="new-field-lookup-filter-help">{lookupFilterHelp}</span>
      <textarea id="new-field-lookup-filter" className="ui-field__control object-textarea query-console__text" aria-describedby="new-field-lookup-filter-help" spellCheck={false} maxLength={1000} value={lookupFilter} onChange={event => setLookupFilter(event.target.value)} />
    </div>}
    {type === 'related_to' && <fieldset className="object-multi">
      <legend>Objects it can point to</legend>
      <span className="ui-field__description">Choose up to {referenceObjectsMax}. Deleting a related record clears this field.</span>
      {targets.map(target => <label key={target.apiName} className="object-checkbox"><input type="checkbox" checked={allowed.includes(target.apiName)} disabled={!allowed.includes(target.apiName) && allowed.length >= referenceObjectsMax} onChange={event => setAllowed(current => event.target.checked ? [...current, target.apiName] : current.filter(item => item !== target.apiName))} />{target.label}</label>)}
    </fieldset>}
    {type === 'master_detail' && <p className="object-form__meta">Every record needs a master and stays with it. The master controls who can see and edit the record, and deleting or restoring the master deletes or restores the record with it. Only an object without records can get a master.</p>}
    {type === 'lookup' && <>
      <Select label="When the related record is deleted" value={behaviour} onChange={event => setBehaviour(event.target.value as 'clear' | 'restrict')}>
        <option value="clear">Clear this field</option>
        <option value="restrict">Don’t allow the deletion</option>
      </Select>
    </>}
    {type === 'rollup' && <>
      <Select label="Detail object" required value={rollupObject} onChange={event => setRollupObject(event.target.value)}>
        <option value="">Choose an object</option>
        {targets.filter(target => target.apiName !== object.apiName).map(target => <option key={target.apiName} value={target.apiName}>{target.label}</option>)}
      </Select>
      {rollupDetail && relationships.length === 0 && <p className="object-form__meta">{rollupDetail.label} has no master-detail field pointing to {object.label}.</p>}
      {relationships.length > 1 && <Select label="Through" value={rollupRelationship} onChange={event => setRollupRelationship(event.target.value)}>
        {relationships.map(field => <option key={field.apiName} value={field.apiName}>{field.label}</option>)}
      </Select>}
      <Select label="Summary" value={rollupFunction} onChange={event => { setRollupFunction(event.target.value as RollupFunction); setRollupField(''); }}>
        {rollupFunctions.map(option => <option key={option.value} value={option.value}>{option.label}</option>)}
      </Select>
      {rollupFunction !== 'count' && <Select label="Field to summarise" required value={rollupField} onChange={event => setRollupField(event.target.value)}>
        <option value="">Choose a field</option>
        {summarisable.map(field => <option key={field.apiName} value={field.apiName}>{field.label}</option>)}
      </Select>}
      <p className="object-form__meta">Kept up to date on every {object.label.toLowerCase()} as its detail records change.</p>
    </>}
    {computed && <>
      <div className="ui-field">
        <label className="ui-field__label" htmlFor="new-field-formula">Formula</label>
        <span className="ui-field__description" id="new-field-formula-help">Computed whenever a record is read, such as <code>{"custom:amount * 1.2"}</code> or <code>{"TEXT(custom:account.custom:region)"}</code>.</span>
        <textarea id="new-field-formula" className="ui-field__control object-textarea query-console__text" aria-describedby="new-field-formula-help" spellCheck={false} value={formula} onChange={event => setFormula(event.target.value)} required />
      </div>
      <Select label="Result type" value={formulaType} onChange={event => setFormulaType(event.target.value as FieldType)}>
        {fieldTypes.filter(option => ['text', 'number', 'currency', 'percent', 'boolean', 'date', 'date_time'].includes(option.value)).map(option => <option key={option.value} value={option.value}>{option.label}</option>)}
      </Select>
    </>}
    {!derived && type !== 'master_detail' && !holdsFiles(type) && <label className="object-checkbox"><input type="checkbox" checked={required} onChange={event => setRequired(event.target.checked)} />Required</label>}
    {mayBeUnique && <label className="object-checkbox"><input type="checkbox" checked={unique} onChange={event => setUnique(event.target.checked)} />Unique (ignores case)</label>}
    {!holdsReference(type) && !derived && !holdsFiles(type) && <label className="object-checkbox"><input type="checkbox" checked={indexed} onChange={event => setIndexed(event.target.checked)} />Indexed for filters and sorting</label>}
    {object.trackHistory && !derived && type !== 'signature' && <label className="object-checkbox"><input type="checkbox" checked={trackHistory} onChange={event => setTrackHistory(event.target.checked)} />Track history</label>}
    <div className="object-page__actions"><Button type="submit" loading={saving} disabled={!label.trim() || (isReference(type) && !reference) || (type === 'related_to' && allowed.length === 0) || (computed && !formula.trim()) || !rollupReady}>Add field</Button><Button type="button" variant="secondary" onClick={onCancel} disabled={saving}>Cancel</Button></div>
  </form>;
}

export const accessColumns: {key: keyof ObjectAccess; label: string}[] = [
  {key: 'read', label: 'Read'},
  {key: 'create', label: 'Create'},
  {key: 'edit', label: 'Edit'},
  {key: 'delete', label: 'Delete'},
  {key: 'view_all', label: 'View all'},
  {key: 'modify_all', label: 'Modify all'},
  {key: 'customise', label: 'Customise'},
];

/** A role's access after one checkbox changes. Removing a weaker record grant removes the stronger ones that imply it; customising is independent of them (ADR 0035 G10). */
export function toggledAccess(current: ObjectAccess, key: keyof ObjectAccess, checked: boolean): ObjectAccess {
  const access = {...current, [key]: checked};
  if (!checked && key === 'read') Object.assign(access, {create: false, edit: false, delete: false, view_all: false, modify_all: false});
  if (!checked && key === 'edit') Object.assign(access, {delete: false, modify_all: false});
  if (!checked && key === 'delete') Object.assign(access, {modify_all: false});
  if (!checked && key === 'view_all') Object.assign(access, {modify_all: false});
  return access;
}

function ObjectPermissions({client, object}: {client: ObjectsClient; object: ObjectDescription}) {
  const [load, setLoad] = useState<Load<RolePermission[]>>({status: 'loading'});
  const [notice, setNotice] = useState('');
  useEffect(() => {
    const controller = new AbortController();
    client.permissions(object.apiName, controller.signal)
      .then(value => { if (!controller.signal.aborted) setLoad({status: 'ready', value}); })
      .catch(error => { if (!controller.signal.aborted) setLoad(failed(error)); });
    return () => controller.abort();
  }, [client, object.apiName]);
  const toggle = async (row: RolePermission, key: keyof ObjectAccess, checked: boolean) => {
    const access = toggledAccess(row.access, key, checked);
    try {
      const saved = await client.setPermission(object.apiName, row.roleId, access);
      setLoad(current => current.status === 'ready' ? {status: 'ready', value: current.value.map(item => item.roleId === row.roleId ? {...item, access: saved} : item)} : current);
      setNotice(`${row.roleName} access to ${object.pluralLabel.toLowerCase()} saved.`);
    } catch {
      setNotice(`${row.roleName} access could not be saved.`);
    }
  };
  return <section className="object-section" aria-labelledby="access-heading">
    <h2 id="access-heading">Access by role</h2>
    <p>Stronger access includes weaker access: edit includes read, delete includes edit, and modify all includes every record. Customise lets the role add and change this object's fields, validation rules, quick actions and automations; it grants nothing on records. Members with the Manage objects, View all data or Modify all data permissions have that access to every object whatever their role shows here.</p>
    <div className="sr-only" aria-live="polite">{notice}</div>
    {load.status === 'loading' && <Skeleton label="Loading access" lines={2} />}
    {load.status !== 'loading' && load.status !== 'ready' && <Alert variant="danger" title="Access could not be loaded" />}
    {load.status === 'ready' && <div className="object-table-wrap"><table className="object-table">
      <caption className="sr-only">Access to {object.pluralLabel} by role</caption>
      <thead><tr><th scope="col">Role</th>{accessColumns.map(column => <th scope="col" key={column.key}>{column.label}</th>)}</tr></thead>
      <tbody>{load.value.map(row => <tr key={row.roleId}>
        <th scope="row">{row.roleName}</th>
        {accessColumns.map(column => <td key={column.key}><input type="checkbox" aria-label={`${column.label} for ${row.roleName}`} checked={row.access[column.key] === true} onChange={event => void toggle(row, column.key, event.target.checked)} /></td>)}
      </tr>)}</tbody>
    </table></div>}
  </section>;
}

/** Who sees records by default, and whether managers see their reports' (ADR 0016). */
function RecordAccessFields({sharingModel, grantHierarchy, onSharingModel, onGrantHierarchy}: {sharingModel: SharingModel; grantHierarchy: boolean; onSharingModel: (value: SharingModel) => void; onGrantHierarchy: (value: boolean) => void}) {
  const description = sharingModels.find(model => model.value === sharingModel)?.description;
  return <>
    <Select label="Default record access" value={sharingModel} description={description} onChange={event => onSharingModel(event.target.value as SharingModel)}>
      {sharingModels.map(model => <option key={model.value} value={model.value}>{model.label}</option>)}
    </Select>
    <label className="object-checkbox"><input type="checkbox" checked={grantHierarchy} onChange={event => onGrantHierarchy(event.target.checked)} />Managers see and edit what their reports own</label>
  </>;
}

function RecordAccessSettings({client, object, onSaved}: {client: ObjectsClient; object: ObjectDescription; onSaved: (message: string) => void}) {
  const [sharingModel, setSharingModel] = useState<SharingModel>(object.sharingModel);
  const [grantHierarchy, setGrantHierarchy] = useState(object.grantHierarchy);
  const [trackHistory, setTrackHistory] = useState(object.trackHistory);
  // Kept only on this device, the one member sees every record: who else does means nothing there.
  const onlyHere = useOnlyHere();
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState('');
  const changed = sharingModel !== object.sharingModel || grantHierarchy !== object.grantHierarchy || trackHistory !== object.trackHistory;
  const save = async (event: React.FormEvent) => {
    event.preventDefault();
    setSaving(true);
    setError('');
    try {
      await client.updateObject(object.apiName, object.version, onlyHere ? {track_history: trackHistory} : {sharing_model: sharingModel, grant_hierarchy: grantHierarchy, track_history: trackHistory});
      onSaved(`Record settings for ${object.pluralLabel.toLowerCase()} saved. They apply to every record immediately.`);
    } catch (reason) {
      setError(issuesText(reason, 'Record access could not be saved.').message);
    } finally {
      setSaving(false);
    }
  };
  return <form className="object-section object-form" onSubmit={event => void save(event)} aria-labelledby="record-access-heading">
    <h2 id="record-access-heading">Record settings</h2>
    {!onlyHere && <p>Owners always see and edit their records. Members with View all or Modify all see every record whatever this says.</p>}
    {error && <Alert variant="danger" title={error} />}
    {!onlyHere && (object.fields.some(field => field.type === 'master_detail')
      ? <p className="object-form__meta">Controlled by the master: members see and edit these records when they can see and edit the master record.</p>
      : <RecordAccessFields sharingModel={sharingModel} grantHierarchy={grantHierarchy} onSharingModel={setSharingModel} onGrantHierarchy={setGrantHierarchy} />)}
    <label className="object-checkbox"><input type="checkbox" checked={trackHistory} onChange={event => setTrackHistory(event.target.checked)} />Track field history: when records are created, deleted and restored, name and owner changes, and the fields marked below</label>
    <div className="object-page__actions"><Button type="submit" loading={saving} disabled={!changed}>Save record settings</Button></div>
  </form>;
}

/**
 * The object's path field (ADR 0037 §2): the single-value picklist shown as
 * a path on record pages and grouped by on the board. A plugin's object
 * keeps the plugin's choice.
 */
const outcomeLabels: Record<OptionOutcome, string> = {open: 'Open', positive: 'Closes, positive', negative: 'Closes, negative'};

/** A weight as typed: blank for none, else a whole number from 0 to 100. */
function parseWeight(text: string): number | null | 'invalid' {
  const trimmed = text.trim();
  if (!trimmed) return null;
  if (!/^\d{1,3}$/.test(trimmed)) return 'invalid';
  const weight = Number(trimmed);
  return weight <= 100 ? weight : 'invalid';
}

/**
 * Each value of a single-value picklist, with its outcome and weight (ADR
 * 0037 §1): whether choosing it closes the record, and how, and a
 * percentage it carries, such as a deal stage's probability. Formulas read
 * them with PICKLISTOUTCOME and PICKLISTWEIGHT, and the path shows closing
 * values last.
 */
export function OptionOutcomesForm({client, object, field, onDone}: {client: Pick<ObjectsClient, 'updateField'>; object: ObjectDescription; field: ObjectField; onDone: (message?: string) => void}) {
  const [rows, setRows] = useState(() => field.options.map(option => ({option, outcome: optionOutcome(option), weight: option.weight === undefined || option.weight === null ? '' : String(option.weight)})));
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<{message: string; issues: ValidationIssue[]} | null>(null);
  const weights = rows.map(row => parseWeight(row.weight));
  const invalid = weights.some(weight => weight === 'invalid');
  const set = (index: number, change: Partial<{outcome: OptionOutcome; weight: string}>) => setRows(current => current.map((row, at) => at === index ? {...row, ...change} : row));
  const save = async (event: React.FormEvent) => {
    event.preventDefault();
    if (invalid) return;
    setSaving(true);
    setError(null);
    const options: PicklistOption[] = rows.map((row, index) => {
      const weight = weights[index];
      const next: PicklistOption = {value: row.option.value, label: row.option.label, active: row.option.active, default: row.option.default, outcome: row.outcome};
      if (typeof weight === 'number') next.weight = weight;
      return next;
    });
    try {
      await client.updateField(object.apiName, field.apiName, field.version, {options});
      onDone(`The values of ${field.label} were saved.`);
    } catch (reason) {
      setError(issuesText(reason, `The values of ${field.label} could not be saved.`));
    } finally {
      setSaving(false);
    }
  };
  return <form className="object-form" aria-label={`Values of ${field.label}`} onSubmit={event => void save(event)}>
    <h3>Values of {field.label}</h3>
    <p className="object-form__meta">A closing value ends the record's progress, positively (won, resolved) or negatively (lost, rejected); the path shows closing values last. A weight is a percentage from 0 to 100 the value carries, such as a stage's probability. Formulas read them with <code>PICKLISTOUTCOME</code> and <code>PICKLISTWEIGHT</code>.</p>
    {error && <Alert variant="danger" title={error.message}><Issues issues={error.issues} /></Alert>}
    <div className="object-table-wrap"><table className="object-table">
      <caption className="sr-only">Outcomes and weights of {field.label}'s values</caption>
      <thead><tr><th scope="col">Value</th><th scope="col">Outcome</th><th scope="col">Weight</th></tr></thead>
      <tbody>{rows.map((row, index) => {
        const weightId = `option-weight-${index}`;
        const bad = weights[index] === 'invalid';
        return <tr key={row.option.value}>
          <th scope="row">{row.option.label}{!row.option.active && <> <Badge>Inactive</Badge></>}</th>
          <td><select className="ui-field__control" aria-label={`Outcome of ${row.option.label}`} value={row.outcome} disabled={saving} onChange={event => set(index, {outcome: event.target.value as OptionOutcome})}>
            {(Object.keys(outcomeLabels) as OptionOutcome[]).map(outcome => <option key={outcome} value={outcome}>{outcomeLabels[outcome]}</option>)}
          </select></td>
          <td><input id={weightId} className="ui-field__control" inputMode="numeric" aria-label={`Weight of ${row.option.label}`} aria-invalid={bad || undefined} aria-describedby={bad ? `${weightId}-error` : undefined} value={row.weight} disabled={saving} onChange={event => set(index, {weight: event.target.value})} />
            {bad && <span className="ui-field__error" id={`${weightId}-error`}>Enter a whole number from 0 to 100, or leave it blank.</span>}</td>
        </tr>;
      })}</tbody>
    </table></div>
    <div className="object-page__actions">
      <Button type="submit" loading={saving} disabled={invalid}>Save values</Button>
      <Button type="button" variant="secondary" onClick={() => onDone()} disabled={saving}>Cancel</Button>
    </div>
  </form>;
}

export function PathSettings({client, object, onSaved}: {client: Pick<ObjectsClient, 'updateObject'>; object: ObjectDescription; onSaved: (message: string) => void}) {
  const picklists = object.fields.filter(field => field.type === 'picklist');
  const [pathField, setPathField] = useState(object.pathField ?? '');
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState('');
  const owned = object.origin === 'plugin';
  const changed = pathField !== (object.pathField ?? '');
  const save = async (event: React.FormEvent) => {
    event.preventDefault();
    setSaving(true);
    setError('');
    try {
      await client.updateObject(object.apiName, object.version, {path_field: pathField || null});
      const chosen = picklists.find(field => field.apiName === pathField);
      onSaved(chosen ? `Records of ${object.pluralLabel.toLowerCase()} now show ${chosen.label} as their path.` : `Records of ${object.pluralLabel.toLowerCase()} no longer show a path.`);
    } catch (reason) {
      setError(issuesText(reason, 'The path could not be saved.').message);
    } finally {
      setSaving(false);
    }
  };
  return <form className="object-section object-form" onSubmit={event => void save(event)} aria-labelledby="path-heading">
    <h2 id="path-heading">Path</h2>
    <p>Record pages show the path field's values as steps, so members can move a record along with one tap. Values marked as closing are shown last.</p>
    {error && <Alert variant="danger" title={error} />}
    {picklists.length === 0
      ? <p className="object-form__meta">Add a picklist field to show a path.</p>
      : <Select label="Path field" description={owned ? 'Set by the plugin that provides this object.' : 'A single-value picklist. Choose None to show no path.'} value={pathField} disabled={owned || saving} onChange={event => setPathField(event.target.value)}>
        <option value="">None</option>
        {picklists.map(field => <option key={field.apiName} value={field.apiName}>{field.label}</option>)}
      </Select>}
    {!owned && picklists.length > 0 && <div className="object-page__actions"><Button type="submit" loading={saving} disabled={!changed}>Save path</Button></div>}
  </form>;
}

/**
 * The fields an object's records start and end on (ADR 0041 §4): the
 * calendar draws entries from the start to the end, a move or Reschedule
 * takes the end along, and the end's bottom edge can be dragged. A plugin's
 * objects keep the plugin's.
 */
export function CalendarSettings({client, object, onSaved}: {client: Pick<ObjectsClient, 'updateObject'>; object: ObjectDescription; onSaved: (message: string) => void}) {
  const t = useT();
  const dates = object.fields.filter(field => field.type === 'date' || field.type === 'date_time');
  const [start, setStart] = useState(object.calendarStart ?? '');
  const [end, setEnd] = useState(object.calendarEnd ?? '');
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<ReturnType<typeof issuesText> | null>(null);
  const owned = object.origin === 'plugin';
  const startField = dates.find(field => field.apiName === start);
  // The end is another field of the start's type.
  const ends = startField ? dates.filter(field => field.type === startField.type && field.apiName !== startField.apiName) : [];
  const changed = start !== (object.calendarStart ?? '') || end !== (object.calendarEnd ?? '');
  const chooseStart = (next: string) => {
    setStart(next);
    const nextField = dates.find(field => field.apiName === next);
    // An end that no longer fits the start is cleared, as the server would refuse it.
    if (!nextField || !dates.some(field => field.apiName === end && field.type === nextField.type && field.apiName !== next)) setEnd('');
  };
  const save = async (event: React.FormEvent) => {
    event.preventDefault();
    setSaving(true);
    setError(null);
    try {
      await client.updateObject(object.apiName, object.version, {calendar_start: start || null, calendar_end: start && end ? end : null});
      const endField = dates.find(field => field.apiName === end);
      onSaved(!startField ? t('objects.calendar_fields.saved_none', {objects: object.pluralLabel}) : endField ? t('objects.calendar_fields.saved_range', {objects: object.pluralLabel, start: startField.label, end: endField.label}) : t('objects.calendar_fields.saved_start', {objects: object.pluralLabel, start: startField.label}));
    } catch (reason) {
      setError(issuesText(reason, t('objects.calendar_fields.save_failed')));
    } finally {
      setSaving(false);
    }
  };
  return <form className="object-section object-form" onSubmit={event => void save(event)} aria-labelledby="calendar-fields-heading">
    <h2 id="calendar-fields-heading">{t('objects.calendar_fields.heading')}</h2>
    <p>{t('objects.calendar_fields.intro')}</p>
    {error && <Alert variant="danger" title={error.message}><Issues issues={error.issues} /></Alert>}
    {dates.length === 0
      ? <p className="object-form__meta">{t('objects.calendar_fields.no_dates')}</p>
      : <>
        <Select label={t('objects.calendar_fields.start')} description={owned ? t('objects.calendar_fields.plugin') : t('objects.calendar_fields.start_hint')} value={start} disabled={owned || saving} onChange={event => chooseStart(event.target.value)}>
          <option value="">{t('objects.calendar_fields.none')}</option>
          {dates.map(field => <option key={field.apiName} value={field.apiName}>{field.label}</option>)}
        </Select>
        {startField && !startField.indexed && <p className="object-form__meta">{t('objects.calendar_fields.not_indexed', {field: startField.label})}</p>}
        <Select label={t('objects.calendar_fields.end')} description={owned ? t('objects.calendar_fields.plugin') : startField ? t(startField.type === 'date' ? 'objects.calendar_fields.end_hint_date' : 'objects.calendar_fields.end_hint_date_time') : t('objects.calendar_fields.end_needs_start')} value={end} disabled={owned || saving || !startField} onChange={event => setEnd(event.target.value)}>
          <option value="">{t('objects.calendar_fields.none')}</option>
          {ends.map(field => <option key={field.apiName} value={field.apiName}>{field.label}</option>)}
        </Select>
      </>}
    {!owned && dates.length > 0 && <div className="object-page__actions"><Button type="submit" loading={saving} disabled={!changed}>{t('objects.calendar_fields.save')}</Button></div>}
  </form>;
}

type SectionLoad<T> = {status: 'loading'} | {status: 'ready'; value: T} | {status: 'denied'} | {status: 'failed'};

/** A failed load as a section state: a refusal is shown as such, anything else can be tried again. */
const sectionFailure = <T,>(reason: unknown): SectionLoad<T> => reason instanceof ObjectsApiError && reason.reason === 'denied' ? {status: 'denied'} : {status: 'failed'};

/** Setup → Object Manager → Assistant access (ADR 0034 §4): the workspace switch, off until an administrator turns it on. */
export function AssistantSwitch({client}: {client: Pick<ObjectsClient, 'assistantSettings' | 'updateAssistantSettings'>}) {
  const [load, setLoad] = useState<SectionLoad<AssistantSettings>>({status: 'loading'});
  const [attempt, setAttempt] = useState(0);
  const [saving, setSaving] = useState(false);
  const [message, setMessage] = useState<{variant: 'success' | 'danger' | 'warning'; text: string} | null>(null);
  useEffect(() => {
    const controller = new AbortController();
    setLoad({status: 'loading'});
    client.assistantSettings(controller.signal)
      .then(value => { if (!controller.signal.aborted) setLoad({status: 'ready', value}); })
      .catch(reason => { if (!controller.signal.aborted) setLoad(sectionFailure(reason)); });
    return () => controller.abort();
  }, [client, attempt]);
  const toggle = async (settings: AssistantSettings, enabled: boolean) => {
    setSaving(true);
    setMessage(null);
    try {
      const value = await client.updateAssistantSettings(settings.version, enabled);
      setLoad({status: 'ready', value});
      setMessage({variant: 'success', text: enabled ? 'Assistant access is on. Choose below, object by object, what assistants may reach.' : 'Assistant access is off. Devices stop offering records to assistants on their next sync.'});
    } catch (reason) {
      if (reason instanceof ObjectsApiError && reason.reason === 'denied') setMessage({variant: 'warning', text: 'You do not have permission to change assistant access.'});
      else setMessage({variant: 'danger', text: issuesText(reason, 'Assistant access could not be changed.').message});
      if (reason instanceof ObjectsApiError && reason.reason === 'conflict') setAttempt(value => value + 1);
    } finally {
      setSaving(false);
    }
  };
  return <section className="object-section" aria-labelledby="assistant-switch-heading" aria-busy={load.status === 'loading' || saving}>
    <h2 id="assistant-switch-heading">Assistant access</h2>
    <p>Lets members use Siri or Gemini with Limiara on their phones. Assistants act as the member: they never reach a record or field the member cannot, and every change they make is confirmed by the member first. Each object stays off until you expose it.</p>
    {message && <Alert variant={message.variant} title={message.text} />}
    {load.status === 'loading' && <Skeleton label="Loading assistant access" lines={1} />}
    {load.status === 'denied' && <Alert variant="warning" title="Permission needed">You do not have permission to see assistant access.</Alert>}
    {load.status === 'failed' && <div className="object-page__state"><Alert variant="danger" title="Assistant access could not be loaded">Try again in a moment.</Alert><Button variant="secondary" onClick={() => setAttempt(value => value + 1)}>Try again</Button></div>}
    {load.status === 'ready' && <label className="object-checkbox"><input type="checkbox" checked={load.value.enabled} disabled={saving} onChange={event => void toggle(load.value, event.target.checked)} />Allow assistant access in this workspace</label>}
  </section>;
}

type AssistantData = {policy: AssistantPolicy; actions: QuickAction[]; settings: AssistantSettings};

/** The record name and every field, as the index can exclude them. */
export function indexFields(object: ObjectDescription): {apiName: string; label: string}[] {
  return [{apiName: 'name', label: object.nameLabel}, ...object.fields.map(field => ({apiName: field.apiName, label: field.label}))];
}

/** One object's assistant policy (ADR 0034 §4): exposed, writable, indexable with excluded fields, and the quick actions offered. */
export function AssistantAccess({client, object, onNotice, actionsRevision = 0}: {client: Pick<ObjectsClient, 'assistantPolicy' | 'updateAssistantPolicy' | 'assistantSettings' | 'quickActions'>; object: ObjectDescription; onNotice: (message: string) => void; actionsRevision?: number}) {
  const [load, setLoad] = useState<SectionLoad<AssistantData>>({status: 'loading'});
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    const controller = new AbortController();
    setLoad({status: 'loading'});
    Promise.all([client.assistantPolicy(object.apiName, controller.signal), client.quickActions(object.apiName, controller.signal), client.assistantSettings(controller.signal)])
      .then(([policy, actions, settings]) => { if (!controller.signal.aborted) setLoad({status: 'ready', value: {policy, actions, settings}}); })
      .catch(reason => { if (!controller.signal.aborted) setLoad(sectionFailure(reason)); });
    return () => controller.abort();
  }, [client, object.apiName, attempt, actionsRevision]);
  return <section className="object-section" aria-labelledby="assistant-access-heading" aria-busy={load.status === 'loading'}>
    <h2 id="assistant-access-heading">Assistant access</h2>
    <p>What Siri and Gemini may reach on members' phones. It only narrows: assistants act as the member and never reach what the member cannot. Everything is off until you turn it on.</p>
    {load.status === 'loading' && <Skeleton label="Loading assistant access" lines={3} />}
    {load.status === 'denied' && <Alert variant="warning" title="Permission needed">You do not have permission to see assistant access for {object.label}.</Alert>}
    {load.status === 'failed' && <div className="object-page__state"><Alert variant="danger" title="Assistant access could not be loaded">Try again in a moment.</Alert><Button variant="secondary" onClick={() => setAttempt(value => value + 1)}>Try again</Button></div>}
    {load.status === 'ready' && <AssistantPolicyForm key={`${load.value.policy.version}:${load.value.actions.map(action => action.name).join(',')}`} client={client} object={object} data={load.value} onSaved={message => { onNotice(message); setAttempt(value => value + 1); }} onStale={() => setAttempt(value => value + 1)} />}
  </section>;
}

export function AssistantPolicyForm({client, object, data, onSaved, onStale}: {client: Pick<ObjectsClient, 'updateAssistantPolicy'>; object: ObjectDescription; data: AssistantData; onSaved: (message: string) => void; onStale: () => void}) {
  const {policy, actions, settings} = data;
  const [exposed, setExposed] = useState(policy.exposed);
  const [writable, setWritable] = useState(policy.writable);
  const [indexable, setIndexable] = useState(policy.indexable);
  const [excluded, setExcluded] = useState<string[]>(policy.excludedFields);
  const [offered, setOffered] = useState<string[]>(policy.offeredActions);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<{message: string; issues: ValidationIssue[]; denied: boolean} | null>(null);
  const toggle = (list: string[], item: string, on: boolean) => on ? [...list.filter(value => value !== item), item] : list.filter(value => value !== item);
  const expose = (on: boolean) => {
    setExposed(on);
    if (!on) { setWritable(false); setIndexable(false); setOffered([]); }
  };
  const save = async (event: React.FormEvent) => {
    event.preventDefault();
    setSaving(true);
    setError(null);
    try {
      await client.updateAssistantPolicy(object.apiName, policy.version, {exposed, writable, indexable, excluded_fields: excluded, offered_actions: offered});
      onSaved(exposed ? `Assistant access for ${object.pluralLabel.toLowerCase()} saved. Devices take it on their next sync.` : `Assistants can no longer reach ${object.pluralLabel.toLowerCase()}. Devices remove them on their next sync.`);
    } catch (reason) {
      const denied = reason instanceof ObjectsApiError && reason.reason === 'denied';
      setError({...issuesText(reason, 'Assistant access could not be saved.'), denied});
      if (reason instanceof ObjectsApiError && reason.reason === 'conflict') onStale();
    } finally {
      setSaving(false);
    }
  };
  const fieldLabel = (apiName: string) => indexFields(object).find(field => field.apiName === apiName)?.label ?? apiName;
  const changed = exposed !== policy.exposed || writable !== policy.writable || indexable !== policy.indexable
    || excluded.join('\n') !== policy.excludedFields.join('\n') || offered.join('\n') !== policy.offeredActions.join('\n');
  return <form className="object-form" onSubmit={event => void save(event)} aria-label={`Assistant access for ${object.label}`}>
    {!settings.enabled && <Alert variant="info" title="Assistant access is off for this workspace">These settings apply once it is turned on in Object Manager.</Alert>}
    {error && <Alert variant={error.denied ? 'warning' : 'danger'} title={error.denied ? 'You do not have permission to change assistant access.' : error.message}><Issues issues={error.issues.map(issue => ({...issue, field: issue.field.replace(/^excluded_fields\./, '').replace(/^offered_actions\./, '')}))} /></Alert>}
    <label className="object-checkbox"><input type="checkbox" checked={exposed} onChange={event => expose(event.target.checked)} />Assistants can find and read {object.pluralLabel.toLowerCase()}</label>
    <label className="object-checkbox"><input type="checkbox" checked={writable} disabled={!exposed} onChange={event => setWritable(event.target.checked)} />Assistants can create and update {object.pluralLabel.toLowerCase()}, after the member confirms each change</label>
    <label className="object-checkbox"><input type="checkbox" checked={indexable} disabled={!exposed} onChange={event => setIndexable(event.target.checked)} />Devices may add {object.pluralLabel.toLowerCase()} to the phone's search index</label>
    {indexable && <fieldset className="object-fieldset">
      <legend>Fields kept out of the index</legend>
      <span className="ui-field__description">The phone's index is outside Limiara's encryption. Values of the fields you choose never enter it.</span>
      {indexFields(object).map(field => <label key={field.apiName} className="object-checkbox"><input type="checkbox" checked={excluded.includes(field.apiName)} onChange={event => setExcluded(current => toggle(current, field.apiName, event.target.checked))} />{field.label}</label>)}
    </fieldset>}
    <fieldset className="object-fieldset" disabled={!exposed}>
      <legend>Quick actions offered to assistants</legend>
      {actions.length === 0 && <p className="object-value--empty">This object has no quick actions.</p>}
      {actions.length > 0 && <span className="ui-field__description">An action can be offered only when the object it writes lets assistants create and update records.</span>}
      {actions.map(action => <label key={action.name} className="object-checkbox"><input type="checkbox" checked={offered.includes(action.name)} onChange={event => setOffered(current => toggle(current, action.name, event.target.checked))} />{action.label}</label>)}
    </fieldset>
    {indexable && excluded.length > 0 && <p className="object-form__meta">Kept out of the index: {excluded.map(fieldLabel).join(', ')}.</p>}
    <div className="object-page__actions"><Button type="submit" loading={saving} disabled={!changed}>Save assistant access</Button></div>
  </form>;
}
