# 0051: Voice input on the phone

## Status

Built for iPhone (proposed 2026-12-22): speech on the phone (#467), voice notes
(#472) and spoken answers in guided create (#480).
Builds on ADR 0046 (guided create), ADR 0041 (field service), ADR 0040
(local capabilities), ADR 0034 (the assistant bridge), ADR 0049
(entitlements) and ADR 0042 (languages).

Agreed in discussion (2026-12-22):

- Members can **speak instead of type**: they answer a guided create's
  steps by voice, and add **voice notes** to a record.
- A voice note is **added to the record's Notes field**, as text, not kept
  as a separate record. Every object has a Notes field by default, and an
  administrator can turn it off for an object (amended 2026-12-22).
- Speech is turned into text **on the phone only**. No audio and no
  transcript is sent to a speech service.
- **English and European Portuguese** are built together. Where the phone
  cannot recognise a language on the device, the microphone is not
  offered and typing (and the keyboard's own dictation) still works.
- This is the **first step of a ladder**: Siri, Shortcuts, the Action
  button and widgets, then whole sentences ("book a visit for Mrs Silva
  on Tuesday"), then administrator controls. Those later steps are add-ons
  on the assistant bridge (ADR 0034) and are not part of this ADR.

## Context

Engineers work with their hands full, in vans and on doorsteps. Typing a
customer's name, an address and what is wrong on a phone keyboard is slow,
and notes written after the visit are shorter than notes spoken during it.

The keyboard's own dictation already works in every text box, but it fills
one box at a time, does not know what a step is asking for, and needs a
tap into each field first. A guided create (ADR 0046) knows what each step
asks, so it can listen once and fill the step.

iOS can recognise speech on the device for some languages. Which ones
depends on the phone, the iOS version and what is downloaded, so it must
be checked on the phone at run time, never assumed.

## Decision

### 1. Terms

- **Voice answer**: speaking the answer to one step of a guided create.
- **Voice note**: speaking a note that is added, as text, to a record's
  notes field.
- **Transcript**: the text the phone heard. It is shown to the member,
  editable, before anything is saved.

### 2. Listening on the phone, and only there

- The phone's speech recogniser runs with on-device recognition required.
  If the device cannot recognise the member's language on the device, the
  microphone is not shown; nothing falls back to a server.
- **No audio is kept**, on the phone or anywhere else. The recording is
  discarded as soon as the transcript is made.
- The transcript is shown, and the member can change it, before it fills
  anything. **Nothing is saved by speaking alone**: saving still takes the
  form's own Save, Next or Create.
- Listening stops when the member taps Done, after two seconds of silence
  once they have spoken, after eight seconds if they say nothing, or after
  one minute, whichever comes first. The text is then the recogniser's
  final text, so the last words are kept.
- Speech is the app shell's own service (`/api/device/speech`), like Pick
  from Contacts and address lookup: only the shell's web view reaches it,
  and plugins cannot. *(Amended 2026-12-22: this replaces a per-workspace
  `device.speech` grant for plugins. That grant is added if a plugin ever
  needs speech itself, once plugin manifests list local capabilities.)*
  The OS asks for the microphone and speech recognition permissions the
  first time the member taps the microphone, with Limiara's own
  explanation of why.
- **The language** is the member's language in Limiara (ADR 0042), not
  the phone's. When the phone cannot recognise it on the device, the
  microphone is not offered.
- **The web app** offers no microphone. The browser's speech API sends
  audio to its maker's servers, which §2 rules out. The operating
  system's own dictation still works in every text box.

### 3. Voice answers in a guided create

Each step of a guided create (ADR 0046 §2) shows a microphone beside its
first field. The member speaks; the step fills what it understood and
leaves the rest for the member:

| Step or field | What the transcript fills |
| --- | --- |
| Text and long text | The words, as heard. |
| Phone and email | The words with spoken digits and "at" and "dot" read as characters, then checked as typed values are. |
| Picklist | The option whose label in the member's language best matches; none when no label matches well enough. |
| Date and date-time | A spoken date ("next Tuesday at ten"), read in the workspace's time zone; none when it is unclear. |
| `pick_or_create` and `place` | The transcript becomes the search text, and the step searches as if it were typed; the member still picks a result. |

- A field the transcript does not fill stays as it was and is marked for
  the member to check. A value that does not pass the field's checks is
  shown with the same message as a typed one.
- Reading the transcript is plain, deterministic code in the shell: word
  matching, digits and dates. No language model is used. Whole-sentence
  understanding across several steps is the later add-on of the
  "Context" list.

### 4. Voice notes

- **Every object has a Notes field** (`notes`), a standard long-text field
  like Name and Owner, on platform and plugin objects alike, and on objects
  administrators make. *(Amended 2026-12-22: this replaces a `voice_notes`
  attribute a plugin set on one field, with Field Service's job first.)*
- **Notes are on by default.** An administrator can turn them off for an
  object in Object Manager (`notes_enabled` on the object). Turned off, the
  field is hidden everywhere and cannot be written; what it held is kept,
  and comes back when Notes are turned on again. Turning Notes off or on is
  audited like any object change.
- Notes is a kernel standard field, like Name: it is stored on the record
  itself, not as a field definition, and has the record's access. Whoever
  can read the record can read its notes, and whoever can edit the record
  can change them. Field-level permissions on Notes are a follow-up
  (docs/roadmap); until then an administrator who needs notes kept from
  some members turns them off for the object. History, the query
  language, search and the record page treat it like a long-text field.
  It is not filterable, as long text is not.
- A record page offers **Voice note** beside the Notes field. A voice note
  is **added to the end** of the field, never in place of what is there,
  on a new paragraph that starts with the date and time and the member's
  first name: "22 Dec 10:32, Ana: the boiler pressure is low…". The member
  sees and can change the text before it is added.
- Adding is an ordinary record update by the member, with the record's
  version, so the member's permissions, validation, history and audit all
  apply. If the record changed meanwhile, the note
  is added to the newer text, never over it.
- Offline, the update is queued like any other change on the phone.
- A Notes field keeps the long-text limit of the platform. A note that
  would pass it is refused with the field's own message.

### 5. Entitlements

Voice answers and voice notes are in every workspace, so they need no
feature key (ADR 0049). The later steps of the ladder are separate keys,
named in their own ADRs.

### 6. Slices

1. **The capability.** `device.speech` with on-device recognition only,
   the language check, the permission prompts and their explanations, and
   discarding the audio.
2. **Voice notes.** The standard Notes field on every object, turning it
   off per object in Object Manager, Voice note on the record page, and
   adding with the record's version.
3. **Voice answers.** The microphone on each step, and reading the
   transcript for each field type of §3.

## Alternatives considered

- **A speech service in the cloud**: rejected. It sends customers' names,
  addresses and what is wrong in their homes to another company, and costs
  per minute.
- **Keeping the recording**: rejected for now. Audio is personal data that
  is costly to store and hard to search; the text is what the team uses.
- **A separate note record for each voice note**: rejected in discussion.
  One notes field is simpler to read on a visit and syncs as one field.
- **A language model to read the transcript**: deferred to the
  whole-sentence add-on. Matching words to one step's fields does not need
  one, and is predictable.

## Consequences

- Engineers can create requests and jobs, and take notes, without typing.
- Voice input works only where the phone recognises the language on the
  device. Members on older phones, or in a language their phone cannot
  recognise offline, keep typing and the keyboard's dictation.
- Every object gains a standard Notes field, on by default and turned off
  per object by an administrator.
- Speech stays inside the app shell; plugins gain no capability for it.

## Open questions

- The names **Voice note**, **Notes**, `notes` and `notes_enabled`.
- The note's heading: the date and time and the member's first name, or
  the time only.
- A plugin object that already has its own notes-like field (for example
  a description): whether its plugin may turn the standard Notes off by
  default.
- The permission reasons in Portuguese: the app has no localised
  `InfoPlist.strings` yet.

## Slice 3 as built, and follow-ups (2026-12-22)

- The microphone is offered beside a step's first field when the step
  has a field a voice answer reads. With several fields, each field's
  answer follows its name ("Phone 912 345 678, email …"); the words before
  the first name answer the first field. Types §3 does not read
  (addresses, lookups, multi-select picklists, text lists, web addresses)
  are left for the member and said so.
- Numbers, money and checkboxes are read too: digits or words, with
  decimal commas in Portuguese; yes or no.
- A spoken date is read against the device's clock and time zone, the
  zone the form's date-time inputs already use. A time said without its
  half of the day is read in working hours (one to six are afternoon).
- Follow-ups: the record page's Voice note and voice answers each declare
  the shell's speech context; once both are in, the record page uses the
  shared `device/speechContext.ts`. Reading a spoken address into the
  address finder is not built.
