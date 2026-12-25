# What Limiara does

Limiara keeps your customers, the work you do for them and your day in one
place. A person on their own can use it on one phone. A team can share it
through a server they run.

It is in active development, with no stable release yet. This page says what
works today and what does not. Every item here is built and tested in the
repository; the newest iPhone features have not all been tried on a phone by
hand.

## Two ways to use it

| | On one phone or computer | With a server |
| --- | --- | --- |
| Account | None | You sign in through your organisation's identity provider |
| Where the data is | Only on the device, encrypted | On the server, with an encrypted copy on each device |
| Who sees it | You | Members, as far as their access allows |
| Without a signal | Everything works | Records you have can be read and changed; changes sync later |
| Backups | On an iPhone: you make them, or the app does to a folder you choose. Elsewhere: none | The server's operator makes them |

A workspace on one device is called a **local workspace**. It cannot yet be
moved to a server.

## What works on which device

| | iPhone | Android | Computer app | Browser |
| --- | --- | --- | --- | --- |
| Work with a server | Yes | Yes | Yes | Yes |
| Work offline | Yes | Yes | Yes | No |
| Keep a local workspace | Yes | Yes | Yes; on Linux only to try it | No |
| Back up, restore, export or delete a local workspace | Yes | No | No | |
| Speech, Contacts, address suggestions, map, reminders and the lock screen | Yes | No | No | No |

**On Android and on a computer, if the device is lost, so is its local
workspace.** On Linux it is lost sooner: its key is kept only until you log out,
or for about three days where there is no login session. Do not keep real data
there.

## What works now

**Features**, each of which you can turn on or off:

- **Contacts**: people and organisations.
- **[Field Service](field-service.md)**: requests, jobs, visits and
  checklists, with **Today** for the day ahead.
- **[Sales](sales.md)**: leads and opportunities, on a board or a path.
- **[Activities](activities.md)**: tasks, events and logged calls.
- **Themes**: Tuga, Mãe, Avó, Hi-vis, Azulejo and Night shift.

**For any kind of record:**

- [tables, boards and calendars](record-views.md), search across everything,
  and reports with charts on a server;
- related records, notes, an activity timeline and the history of changes;
- guided forms for a new job, request or visit, one step at a time;
- [one recycle bin](../admin/recycle-bin-and-backups.md) for everything
  deleted.

**On an iPhone:**

- speak instead of type, with speech turned into text on the phone;
- pick a customer from your Contacts, or save one to them where the
  workspace allows it;
- address suggestions, and today's visits on a map;
- a reminder before the next visit, a question when you arrive, and, on
  the lock screen, the visit you are on the way to or working on. Each is off until you turn it on.

**For whoever sets it up:** objects, fields, rules, automations and access.
See the [administrator's guide](../admin/index.md).

## What does not work yet

- Adding members, roles and workspaces from the app. An operator does it
  [in the database](../admin/people-and-access.md).
- Photos and signatures on a record: being built.
- Quotes, invoices and payments.
- Setting up automations, quick actions, reports and access in a local
  workspace.
- Languages other than English in ordinary builds. Portuguese is written and
  being reviewed ([Languages](../admin/settings-and-languages.md#languages)).
- On Android: the features listed for iPhone above, and push notifications.

The [roadmap](../roadmap/README.md) has what comes next. It makes no promise
of dates.

## Where next

- [Using Limiara](../guide/using/index.md), step by step on an iPhone
- [Get started](../guide/getting-started.md)
- [What's new](../releases/whats-new.md)
- [How the parts fit together](../architecture/index.md)
