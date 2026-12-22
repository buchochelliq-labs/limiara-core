import {describe, expect, it} from 'vitest';
import {guidedComposite, guidedCreateFor, guidedCreatesFromApi, isCause, MAIN_REFERENCE, type GuidedCreate} from './guided';

/** A guided create as the contributions serve it (ADR 0046 §8). */
const served = {
  id: 'example.service:new_request',
  plugin: 'example.service',
  label: 'New request',
  object: 'example.service:request',
  steps: [
    {
      name: 'customer',
      kind: 'pick_or_create',
      title: 'Who is the customer?',
      objects: ['example.people:account', 'example.people:contact'],
      create_options: [{
        name: 'new_individual',
        label: 'New individual',
        records: [
          {name: 'account', object: 'example.people:account', fields: ['name'], values: {'example.people:kind': 'consumer'}},
          {name: 'contact', object: 'example.people:contact', fields: ['name', 'example.people:mobile'], values: {'example.people:account': '@{account.id}'}},
        ],
      }],
      sets: [
        {field: 'example.service:account', step: 'customer', part: 'account', from_fields: {'example.people:contact': 'example.people:account'}},
        {field: 'example.service:reported_by', step: 'customer', part: 'id'},
      ],
    },
    {name: 'property', kind: 'place', title: 'Where is the work?', object: 'example.people:property', address_field: 'example.people:address', can_create: true, sets: [{field: 'example.service:property', step: 'property', part: 'id'}]},
    {name: 'work', kind: 'fields', title: "What's needed?", fields: ['name', 'example.service:description']},
    {name: 'sales', kind: 'optional_record', title: 'Also track it in Sales?', object: 'example.sales:opportunity', fields: ['name']},
  ],
};

function parsed(value: unknown = served): GuidedCreate {
  const [guided] = guidedCreatesFromApi([value]);
  if (!guided) throw new Error('not parsed');
  return guided;
}

describe('guided creates from the contributions (ADR 0046 §8)', () => {
  it('reads what the server serves, with the review added last', () => {
    const guided = parsed();
    expect(guided.steps.map(step => step.kind)).toEqual(['pick_or_create', 'place', 'fields', 'optional_record', 'review']);
    expect(guided.steps[0]?.sets[0]).toEqual({field: 'example.service:account', step: 'customer', part: 'account', fromFields: {'example.people:contact': 'example.people:account'}});
    expect(guided.steps[1]).toMatchObject({object: 'example.people:property', addressField: 'example.people:address', canCreate: true});
    expect(guidedCreateFor([guided], 'example.service:request')).toBe(guided);
    expect(guidedCreateFor([guided], 'example.service:job')).toBeUndefined();
  });

  it('moves a declared review to the end', () => {
    const guided = parsed({...served, steps: [{name: 'check', kind: 'review', title: 'Check and create'}, ...served.steps]});
    expect(guided.steps.map(step => step.name)).toEqual(['customer', 'property', 'work', 'sales', 'check']);
    expect(guided.steps[4]?.title).toBe('Check and create');
  });

  it('drops a guided create the shell cannot run safely, so New opens the full form', () => {
    const broken = (change: (copy: typeof served) => unknown) => guidedCreatesFromApi([change(structuredClone(served))]);
    expect(broken(copy => ({...copy, steps: [{...copy.steps[0], kind: 'script'}]}))).toEqual([]);
    expect(broken(copy => ({...copy, steps: [copy.steps[2], {...copy.steps[0]}]}))).toHaveLength(1);
    // A set naming a later step, or a reference to a record not made earlier in the option.
    expect(broken(copy => ({...copy, steps: [{...copy.steps[0], sets: [{field: 'x:y', step: 'property', part: 'id'}]}, copy.steps[1]]}))).toEqual([]);
    expect(broken(copy => {
      const option = copy.steps[0]?.create_options?.[0];
      if (option?.records[0]) option.records[0].values = {'example.people:kind': '@{contact.id}'};
      return copy;
    })).toEqual([]);
    expect(broken(copy => ({...copy, steps: [{name: 'only', kind: 'review', title: 'Check'}]}))).toEqual([]);
    expect(broken(copy => ({...copy, steps: [copy.steps[2], copy.steps[2]]}))).toEqual([]);
    expect(broken(copy => ({...copy, label: ''}))).toEqual([]);
    expect(broken(copy => ({...copy, steps: [{...copy.steps[2], fields: ['<script>']}]}))).toEqual([]);
    expect(guidedCreatesFromApi('nope')).toEqual([]);
    expect(guidedCreatesFromApi([served, served])).toHaveLength(1);
  });
});

describe('the composite a guided create sends (ADR 0046 §6)', () => {
  it('makes the option records, the place and the optional record before the main record, with references between them', () => {
    const guided = parsed();
    const composite = guidedComposite(guided, {
      customer: {kind: 'create', option: 'new_individual', values: {account: {name: 'Ana & João Silva'}, contact: {name: 'Ana Silva', 'example.people:mobile': '912345678', 'example.people:account': 'forged'}}},
      property: {kind: 'new', values: {'example.people:address': {line1: 'Rua das Flores 12'}}},
      sales: {kind: 'new', values: {name: 'Boiler'}},
    }, {name: 'Boiler leaking', 'example.service:description': 'Under the sink'});
    expect(composite.operations).toEqual([
      {method: 'create', reference: 'r1', object: 'example.people:account', values: {name: 'Ana & João Silva', 'example.people:kind': 'consumer'}},
      // The option's own reference wins over anything typed for the same field.
      {method: 'create', reference: 'r2', object: 'example.people:contact', values: {name: 'Ana Silva', 'example.people:mobile': '912345678', 'example.people:account': '@{r1.id}'}},
      {method: 'create', reference: 'r3', object: 'example.people:property', values: {'example.people:address': {line1: 'Rua das Flores 12'}}},
      {method: 'create', reference: 'r4', object: 'example.sales:opportunity', values: {name: 'Boiler'}},
      {method: 'create', reference: MAIN_REFERENCE, object: 'example.service:request', values: {name: 'Boiler leaking', 'example.service:description': 'Under the sink', 'example.service:account': '@{r1.id}', 'example.service:reported_by': '@{r1.id}', 'example.service:property': '@{r3.id}'}},
    ]);
    expect(composite.owners).toMatchObject({r1: 'customer', r2: 'customer', r3: 'property', r4: 'sales', [MAIN_REFERENCE]: ''});
  });

  it('makes an optional record that points at the main record after it, whatever was typed for the link', () => {
    const linked = {...served, steps: [served.steps[2], {name: 'first_visit', kind: 'optional_record', title: 'Book the first visit?', object: 'example.service:visit', main_field: 'example.service:request', fields: ['example.service:starts']}]};
    const guided = parsed(linked);
    expect(guided.steps[1]).toMatchObject({kind: 'optional_record', mainField: 'example.service:request'});
    const composite = guidedComposite(guided, {
      first_visit: {kind: 'new', values: {'example.service:starts': '2026-12-22T09:00:00Z', 'example.service:request': 'forged'}},
    }, {name: 'Boiler leaking'});
    expect(composite.operations).toEqual([
      {method: 'create', reference: MAIN_REFERENCE, object: 'example.service:request', values: {name: 'Boiler leaking'}},
      {method: 'create', reference: 'r2', object: 'example.service:visit', values: {'example.service:starts': '2026-12-22T09:00:00Z', 'example.service:request': `@{${MAIN_REFERENCE}.id}`}},
    ]);
    expect(composite.owners).toMatchObject({r2: 'first_visit', [MAIN_REFERENCE]: ''});
    // Skipped: only the main record.
    expect(guidedComposite(guided, {first_visit: {kind: 'skip'}}, {name: 'Boiler leaking'}).operations).toHaveLength(1);
    // Only an optional record links back to the main record.
    expect(guidedCreatesFromApi([{...linked, steps: [{...served.steps[2], main_field: 'example.service:request'}]}])).toEqual([]);
    expect(guidedCreatesFromApi([{...linked, steps: [{...linked.steps[1], main_field: '<script>'}]}])).toEqual([]);
  });

  it('only takes the fields an option asks for from what was typed', () => {
    const composite = guidedComposite(parsed(), {
      customer: {kind: 'create', option: 'new_individual', values: {account: {name: 'Silva', 'example.people:owner_only': 'x'}, contact: {name: 'Ana'}}},
    }, {});
    expect(composite.operations[0]?.values).toEqual({name: 'Silva', 'example.people:kind': 'consumer'});
  });

  it('sets the main record from a picked record: its id, its own object, or a field read from it', () => {
    const guided = parsed();
    const contact = {object: 'example.people:contact', id: 'c1', name: 'Ana Silva', values: {'example.people:account': 'a1'}};
    const picked = guidedComposite(guided, {customer: {kind: 'pick', record: contact}, property: {kind: 'pick', record: {object: 'example.people:property', id: 'p1', name: 'Flat 3B', values: {}}}}, {name: 'Leak'});
    expect(picked.operations).toEqual([{method: 'create', reference: MAIN_REFERENCE, object: 'example.service:request', values: {name: 'Leak', 'example.service:account': 'a1', 'example.service:reported_by': 'c1', 'example.service:property': 'p1'}}]);
    // An account picked for `@{customer.account}` is the account itself.
    const account = guidedComposite(guided, {customer: {kind: 'pick', record: {object: 'example.people:account', id: 'a2', name: 'Silva', values: {}}}}, {});
    expect(account.operations[0]?.values).toMatchObject({'example.service:account': 'a2', 'example.service:reported_by': 'a2'});
    // A contact without an account leaves the field unset rather than sending something else.
    const alone = guidedComposite(guided, {customer: {kind: 'pick', record: {...contact, values: {}}}}, {});
    expect(alone.operations[0]?.values).not.toHaveProperty('example.service:account');
  });

  it('keeps the name typed for an option record that does not list it, since the wizard asks for it', () => {
    const guided = parsed({...served, steps: [{...served.steps[0], create_options: [{name: 'quick', label: 'Quick', records: [{name: 'account', object: 'example.people:account', values: {'example.people:kind': 'consumer'}}]}]}]});
    const composite = guidedComposite(guided, {customer: {kind: 'create', option: 'quick', values: {account: {name: 'Silva'}}}}, {});
    expect(composite.operations[0]?.values).toEqual({name: 'Silva', 'example.people:kind': 'consumer'});
  });

  it('turns an option literal into the field value', () => {
    const composite = guidedComposite(parsed(), {customer: {kind: 'create', option: 'new_individual', values: {account: {name: 'A'}, contact: {name: 'B'}}}}, {}, (_object, field, value) => field === 'example.people:kind' ? value.toUpperCase() : value);
    expect(composite.operations[0]?.values['example.people:kind']).toBe('CONSUMER');
  });

  it('tells the failure that caused a roll-back from the operations it took with it', () => {
    expect(isCause('validation.failed')).toBe(true);
    expect(isCause('composite.rolled_back')).toBe(false);
    expect(isCause('composite.not_run')).toBe(false);
  });
});

describe('global New (ADR 0046 §1)', () => {
  it('offers a plugin object when the member is served its guided create', async () => {
    const {creatable} = await import('./GlobalNew');
    const summary = (apiName: string, origin: 'plugin' | 'workspace', create = true) => ({apiName, label: apiName, pluralLabel: apiName, description: null, origin, keyPrefix: 'a00', nameLabel: 'Name', inNavigation: origin === 'workspace', sharingModel: 'private' as const, grantHierarchy: false, trackHistory: false, notesEnabled: true, pathField: null, version: 1, access: {read: true, create, edit: true, delete: false, view_all: false, modify_all: false}});
    const objects = [summary('example.service:request', 'plugin'), summary('example.service:job', 'plugin'), summary('custom:project', 'workspace'), summary('custom:locked', 'workspace', false)];
    expect(creatable(objects).map(object => object.apiName)).toEqual(['custom:project']);
    expect(creatable(objects, [parsed()]).map(object => object.apiName)).toEqual(['custom:project', 'example.service:request']);
  });
});
