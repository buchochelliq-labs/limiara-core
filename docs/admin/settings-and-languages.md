# Settings and languages

Open **Settings** from the menu. Members only see what they may use, and some
pages appear only in the iPhone app.

## For the whole workspace

| Setting | What it does | Who may change it | Phone-only workspace |
| --- | --- | --- | --- |
| **Time zone** | Decides what "today" means in lists, reports and formulas. The server's own zone until you choose | `objects.manage` | Yes; the phone's zone until you choose |
| **Appearance → Workspace default** | The theme members see until they choose one | `workspace.settings.manage` | Yes |
| **Address lookup** | Suggests addresses as members type, on by default. **Map positions**, off by default, places saved addresses on the phone's map and allows routes. Only iPhone has them, from Apple Maps | `maps.settings.manage` | Yes |
| **Add to Contacts** | Lets members save a customer to their iPhone's Contacts. Off by default | `contacts.export.manage` | Yes |
| **Record drafts** | How long unsaved changes are kept: 7 days, or from 1 to 90 | `objects.manage` | Yes |

With address lookup on, what is typed in the address box goes to Apple, and so
does the suggestion a member taps. With a house number go the street and town
picked before it. With what is typed goes a country, so that addresses there come
first:

- The country of the workspace's **Time zone**, once you choose one.
- Until then, the country picked as **Region** in the settings of each member's
  iPhone. A phone with no Region sends none.

In Great Britain the iPhone app can have a list of towns, areas and streets inside it.
What is typed is looked up there first. Only what the list has no town for goes to Apple,
and what a member taps **Search the maps** for, with the town picked. With a house number
go the street and the town, and the first part of the postcode when the town has another
street of that name. When the list has another town of that name, where the town is goes
with it each time. The list works with
address lookup off too.

It never comes from the phone's position, its time zone, its network or its SIM.
The Region is not stored, and does not change the workspace's settings.

Only twelve countries can be sent: Australia, Canada, France, Germany, Ireland,
Italy, the Netherlands, New Zealand, Portugal, Spain, the United Kingdom and the
United States. For any other, and for a zone of no single country such as UTC,
none is sent. Addresses on islands far from the mainland, such as the Azores,
Madeira and the Canary Islands, are found but do not come first.

With **Map positions** on, the saved addresses on a member's schedule go to Apple
too. So does where their phone is, but only for a route the member asks for after
their own yes.

A contact saved to a phone stays there: Limiara cannot remove it.

## For yourself

Anyone may change these, and nobody can change them for you.

| Setting | What it does | Where |
| --- | --- | --- |
| **Language** | The language of the app in this browser or device | Everywhere |
| **Appearance** | Your theme, and light or dark | Everywhere |
| **Open the app in** | Which app you see first when Limiara starts, when there is more than one to open | Everywhere |
| **Ask when I arrive** | Asks whether you are starting when you reach a visit | iPhone, off by default |
| **Lock screen** | Shows the visit you are on the way to or working on, on the lock screen | iPhone, off by default |
| **Navigation app** | Which maps app gives you directions, and whether routes start from where you are | iPhone |
| **Reminders** | Reminds you before the next visit | iPhone, off by default |
| **Battery use** | Shows what the app costs, and lets you share a daily summary with your administrators | iPhone, sharing off by default |

Your position leaves the phone only when you ask for the route to a visit, after
your own yes: it goes to Apple, and never to Limiara. To take the yes back, use
**Navigation app**. Lock-screen texts name no one. A
workspace theme is offered only while the Themes plugin is on.

## Languages

An ordinary build of Limiara is in **English**. Portuguese is written and being
reviewed. Until that is done it appears only in test builds for iPhone, marked
as a preview.

- The names of objects, fields and actions, a plugin's and your own, stay in
  the language they were written in.
- **Object Manager**, **Query**, automations and **Reports** are in English only.
- Dates and numbers follow the chosen language.

To help with a language, see
[Adding a language](../contributing/adding-a-language.md).
