# 0053: Picking the door: house number, building and unit after the street

<!-- cspell:words Esq Dto Edifício Aurora Andar Fracção fracção Referência imóvel Nome edifício casa artigo matricial código -->

## Status

Built in part (proposed 2026-12-22): slice 1 (#501), the parts and the
reference on the address value; and slice 2 (2026-12-27), the house number
after the street, on iPhone, as ADR 0046 §4.3's note of that day says. The
other slices are not built and wait for confirmation. Builds on ADR 0041 (§2 the address field), ADR 0046 (§4
filling in from the address, and its notes on the **Find the address**
box), ADR 0038 (personal data) and ADR 0040 (local capabilities).

Asked for in discussion (2026-12-22):

- Once the street is picked, the member should be able to pick the **house
  number**, and after it the house or building name, the flat and the
  floor.
- The address should keep a **property reference** when a lookup gives
  one: the UPRN in the United Kingdom, and whatever Portugal has.
- Both ways of getting to the door are wanted: typing the number on the
  street, and tapping the building on a map.

## Context

The **Find the address** box (ADR 0046 §4) suggests addresses from the
phone's own maps while the member types, and fills the address parts in
from the one they pick. It often stops at the street: the member picks
"Rua das Flores, Lisboa", and then types the number, the floor and the
flat by hand into line 1 and line 2.

Two limits shape what can be done about that:

- **The on-device map lookup only suggests matches for typed text.** It
  cannot list every number on a street, and it holds almost no flat, floor
  or house-name data. A full list of doors needs an address dataset the
  phone's maps do not have (§5).
- **The address value has nowhere to put a unit or a reference.** It holds
  `line1`, `line2`, `locality`, `region`, `postcode`, `country` and the
  coordinates. A floor and a flat share `line2` as free text, and there is
  no place for a property's official reference.

## Decision

### 1. Stay on the street and type the number

- When the member picks a result that names a street and no number, the
  box **stays open**. The street is kept, shown as chosen, and the cursor
  waits for the number.
- As they type "12", the same on-device lookup is asked for that street
  with that number, in the order the country writes it ("Rua das Flores
  12", "12 High Street"; the shell's existing rule). The suggestions
  narrow to that street's number 12, and the member picks one. The pick
  fills the parts in as today.
- When nothing matches, what the member typed is kept as the number: the
  address is theirs to type, as it always was.
- The lookups are the ones ADR 0046 already allows, under the same pause,
  rate and daily cap. Nothing new is sent: the street the member picked
  and the number they typed are text typed in the address box.
- The step never claims to list a street's numbers. It suggests matches
  for what is typed, and says where they come from, as today.
- After the number, the unit parts of §3 are there to type.

### 2. Tap the building on a map

- After picking the street, the member can choose **Pick on the map**. A
  map opens zoomed to that street.
- They tap a building or drop a pin. The device turns that point into the
  nearest address (reverse geocoding), which usually carries the house
  number.
- The result is shown as text for the member to **confirm** before it
  fills the field. They can tap again, or go back and type.
- **iPhone only for now.** Nothing for Android in this ADR.
- **The member's own location is not needed and is not asked for.** The
  map starts from the street the member picked, never from where the phone
  is, shows no "my location" dot, and the location permission is never
  requested by this. **Use where I am now** (ADR 0046 §4) stays a separate
  choice with its own prompt.
- It follows the workspace's address lookup setting (ADR 0046 §4.3 and its
  notes: asked the first time, later on by default and chosen in Settings
  → Address lookup). When lookup is off, the map pick is not offered and
  the shell refuses it. No new consent is added.
- Each tap that is turned into an address counts as one lookup under the
  same pause, rate and daily cap.
- Coordinates follow ADR 0046 §4.4: the point the member tapped is a pin
  they placed, so it may be kept as the address's coordinates; the
  coordinates the map service answers with are not stored.

Rejected: **building a list of numbers by reverse-geocoding many points
along the street.** It is slow, patchy (points between buildings answer
with a neighbour or nothing), runs into the map service's rate limits, and
is the kind of bulk lookup ADR 0046 §4.4 rules out.

### 3. Unit details on the address

Three optional text parts are added to the address value. Each follows the
rules of the existing parts: trimmed, normalisation form C, no control or
format characters, and a length limit.

| Part | Holds | Limit | Examples |
| --- | --- | --- | --- |
| `building` | a house or building name | 100 | "Rose Cottage", "Edifício Aurora" |
| `unit` | a flat, apartment, side or other unit, as it is written | 50 | "Flat 2", "Esq", "B" |
| `floor` | the floor, as it is written | 20 | "3.º", "Second floor" |

- The text is kept **as the member writes it**. No word such as "Flat" is
  added or removed, because countries and buildings name units differently.
- `line2` stays, as free text for anything else. Existing addresses are
  unchanged and nothing is moved out of `line2`.
- The house number stays in `line1` with the street, as today.
- None of the three is indexed for queries in the first slice.

How an address is written, part by part:

| Country | Lines |
| --- | --- |
| United Kingdom and other number-first countries | `unit`, `floor` · `building` · `line1` · `line2` · `locality` · `region` · `postcode` |
| Portugal and other street-first countries | `building` · `line1`, `floor` `unit` · `line2` · `postcode` `locality` · `region` |

So:

- "Flat 2 · Rose Cottage · 12 High Street · Ambleside · LA22 0AA";
- "Rua das Flores 12, 3.º Esq · 1100-148 Lisboa".

A missing part leaves no gap. On one line (`ADDRESSTEXT`, links to maps,
record names) the same order is joined with commas. Other countries use
the street-first order until they are given their own.

### 4. A property reference on the address

Two optional parts are added, set together or not at all:

| Part | Holds |
| --- | --- |
| `reference_type` | which reference it is, from a closed list |
| `reference` | its value, checked by the type's rule |

- **Filled in only when a lookup supplies it.** In the first slice a
  member cannot type or edit it; they can clear it. Changing the street,
  the number or the unit parts by hand clears it, because it no longer
  names what the address says.
- **United Kingdom: `uprn`**, the Unique Property Reference Number. The
  value is ASCII digits only, 1 to 12 of them.
- **Portugal: none yet.** We have not confirmed a per-door equivalent of
  the UPRN. Two candidates need checking against the official sources
  before either is added:
  - the seven-digit postcode (código postal, CP7), which narrows to a
    street or a stretch of one, not to a door, and is already the
    address's `postcode`;
  - the land registry's building reference (artigo matricial), which
    names a registered property, and whose format, availability to a
    lookup and suitability as an address key are all unverified.

  The choice is an open question. No Portuguese type is in the list until
  it is settled.
- An unknown type, a value that breaks its type's rule, or one part
  without the other is refused with a stable code, as the other address
  errors are.
- The on-device map lookup supplies no reference, so in practice the parts
  stay empty until an address data provider (§5) is configured.
- **Field-level security.** The reference is not an identifier of a
  person, but it names a home. It is treated exactly as the address field
  it belongs to: one field, one set of read and write permissions, one
  classification; masked whole with the rest of the address; never in
  events, audit values or history beyond what the address already allows
  (ADR 0041 §2, ADR 0038).

**As built in slice 1 (2026-12-22).** The decision above stands; the build
is stricter in four places:

- changing any text part or the country clears the reference in the form,
  not only the street, the number or the unit parts;
- a `uprn` beside a country other than `GB` is refused;
- a reference beside no text part is refused;
- the form carries text keys and reference types it does not know through
  a save, so a later part or type is not dropped by an older form.

### 5. A fuller pick list from an address data provider (follow-up)

Listing every house number, name and unit on a street needs an address
dataset the on-device map does not have. This ADR describes the extension
point and builds none of it.

- **An address-lookup provider interface**, domain-neutral, that the
  device or the server can be configured with. It is an address data
  provider a workspace may configure, chosen in Settings → Address lookup
  beside the platform's own maps (ADR 0046 §4.3 already says other
  providers join that list).
- A provider answers three things: suggestions for typed text; the doors
  of a street or postcode (numbers, names and units), when it can; and one
  result as address parts, which may include the unit parts of §3 and a
  property reference of §4.
- The interface does not change the rules: lookups start only from a
  member typing or tapping, are paced and capped, results are untrusted
  data, and what may be stored follows what the provider's terms allow
  (ADR 0046 §4.4).
- A provider's credentials are held as the server's map keys are (ADR
  0046 §4.1), never by the web origin.

## Security

- **What leaves the phone.** Lookup text and map points go only to the
  on-device map service, as today's lookups do. Never names, telephone
  numbers, notes or any other field. Nothing is sent to Limiara's server
  for this, and nothing new is sent anywhere.
- **Results are inert data.** Every part a lookup or a map tap answers is
  shown as text, cut to its part's limit, and refused when it holds
  control or bidirectional and other format characters, as the address
  code does for every part. Coordinates are checked to be in range and the
  country against ISO 3166-1. The web checks the shell's answers again.
- **No third-party scripts.** The map is a native view shown by the shell.
  The web origin loads no map script and no tiles.
- **No location permission.** The map pick never asks for it and never
  reads the phone's position.
- **Consent** is the existing lookup's: the workspace's address lookup
  setting, with its provider named beside the suggestions and on the map.
- **Nothing is kept** but what the member confirms and saves. Suggestions,
  tapped points and unconfirmed results live in the open step and are
  dropped with it.
- **Access.** The new parts are parts of the address field: they follow
  its permissions, masking and classification (§4).

## Standalone

All of it works in a standalone (phone-only) workspace exactly as with a
server. The address value and its checks are shared by both stores; the
lookups and the map are the phone's own; the lookup setting lives on the
device when there is no server (ADR 0046 §4.3).

## Alternatives considered

- **A list of every number on the street from the on-device maps.** The
  maps do not offer one. See the rejected approach in §2.
- **Keep floor and flat in `line2`.** No change to the value, but a unit
  cannot be filled in by a lookup, matched or formatted by country.
  Rejected in favour of three small parts, with `line2` kept.
- **One free-text "unit" part for name, floor and flat.** Smaller still,
  but a Portuguese floor and side ("3.º Esq") and a British house name are
  written in different places. Rejected.
- **A reference typed by hand.** Easy to mistype and impossible to check
  without the dataset. Not in the first slice; see Open questions.

## Consequences

- The address value grows by five optional parts. Existing values stay
  valid, and no data is moved.
- Address formatting becomes a rule per country instead of one fixed
  order.
- The shell gains a map view and a point-to-address lookup on iPhone,
  under the existing lookup guards.
- A full pick list of doors is not delivered by this ADR: it waits for an
  address data provider.

## Slices

1. The unit parts and the property reference on the address value, on
   both stores, with formatting by country, the form's inputs and the
   docs.
2. Stay on the street: number entry in the **Find the address** box.
3. Tap the building on a map, on iPhone.
4. The address-lookup provider extension point (follow-up).

## Open questions

- **Names** of the new parts in English and Portuguese, and the order
  Portuguese addresses write them in. Starting points: Building name
  (pt: Nome do edifício ou da casa), Flat or unit (pt: Fracção), Floor
  (pt: Andar), Property reference (pt: Referência do imóvel).
- **The Portuguese reference** (§4): which one, if any, after checking the
  official sources.
- **The map pick on the web.** There is no native map there; whether to
  offer it waits for the web map view on the roadmap.
- **A typed-by-hand UPRN**: whether it should ever be allowed, and how it
  would be checked.
