# Using Field Service

**Status:** experimental. Design: [ADR 0041](../adr/0041-field-service.md), slice 6.
Plugin: `platform.fieldservice`, in `plugins/field-service`.

This page is for administrators and for people who build on Limiara: what the
plugin holds and how it behaves. To learn the app step by step, read
[Using Limiara](../guide/using/index.md).

Field Service runs the work a business does at its clients' sites: what
clients ask for, the jobs agreed with them, the visits made to do the work
and the steps to tick off on each visit. The plugin ships four objects:
**Requests**, **Jobs**, **Visits** and **Checklist items**. Requests, jobs
and visits each have a path: the record page shows their status as steps,
and the list can be shown as a board with one column per step. Visits can
also be shown on the calendar, from their scheduled start to their end.

## Turning it on

A workspace administrator enables the plugin
(`POST /api/v1/workspaces/{workspace}/plugins/platform.fieldservice/enable`).
Requests, Jobs and Visits then appear in navigation for anyone who may read
them; checklist items are reached from their visit. Like any new object, no
role has access until an administrator grants it in the object's
permissions. In a local workspace on a phone, turn on **Field Service** in
the workspace's features.

Disabling the plugin hides its records and reports everywhere. Nothing is
deleted. Enabling it again brings everything back unchanged.

## The Jobs app

Field Service brings the **Jobs** app (ADR 0041 §6). It is the app Limiara
opens in while Field Service is on, unless you choose another in
**Settings → Open the app in**. You can switch apps at any time from the
switcher next to the workspace name, or at the top of the menu on a phone;
that lasts until Limiara next starts. Jobs holds, in order:

- **Requests**, the request list;
- **Jobs**, the job list;
- **Visits**, the visit list;
- **Visits calendar**, the schedule: visits on the calendar from their
  scheduled start to their end; moving one moves both;
- **People** and **Organisations**, your customers, while Contacts is on and
  you may see them. In a workspace on a server they appear here once its
  contacts have [moved to the object engine](../adr/0035-contacts-on-the-object-engine.md);
  until then they stay under **All features**. They open the same pages as
  there, so a workspace that arranged its Contacts pages keeps them.

On a phone the bar at the bottom shows Today, Requests, Jobs and Visits.
While your customers are listed, they and the calendar are under **More**,
where **Edit tabs** puts any of them in the bar. Otherwise the calendar is
the fifth button.

Your choice of app is kept in this browser or on this device, for one
workspace. A backup does not hold it: restored on another phone, the
workspace opens in Jobs until you choose again.

**All features** and **Open the app in** are there only while there is
something else to open. With only Field Service and Contacts on, Jobs has
everything, so neither is shown and the app opens in Jobs, whatever was
chosen before.

Like every app, Jobs only arranges navigation and grants nothing. Each
member sees only the items whose objects they may read, and a member who
may read no requests, jobs or visits is not offered the app. Its items are
under **All features** too, while that is shown.

Jobs opens on its Today home (ADR 0041 §5, §7): the greeting, then its
cards, then its items under **In Jobs**. It lists five cards, in this
order, each shown only to members who may read what it reads and
answered as them; the Next visit card always comes first:

| Card | Shows |
| --- | --- |
| Next visit | Your first visit today that is not done or cancelled, with its time, client and address, **Navigate**, **Call**, and the visit's quick actions you may use now; once started, its checklist and **Done**. |
| Done today | How many of your visits today are Done, with yesterday's number under it. |
| Today's visits | Up to ten of your visits today, in order. In the iPhone app, **Map** shows them [on a map](#todays-visits-on-a-map). |
| Requests to assess | How many requests are New or Assessing. |
| Unscheduled jobs | Up to ten jobs with no visit scheduled yet, oldest first; its heading opens the Unscheduled jobs report. |

Visits stay private to their owner, so the visit cards hold only your own.
"Today" is the day in the workspace's time zone, set in **Settings → Time
zone**. A member who
reads only visits sees the three visit cards; a local workspace on a phone
answers all five over its own data, without the report link.

Each card loads on its own. A card you may not use is simply not there; a
card that fails to load says so, with **Try again**; a card with nothing
to show says that too. On the Next visit card, **Navigate** opens
directions to the visit in Apple Maps in a new tab on the web, and in the maps
app you chose in the iPhone app; **Call** opens the phone's dialler with the
client's number; on a phone
the cards stack in one column with full-width buttons.

The client and the number are the job's Customer's, as they are in Contacts
now, or else the Client name and Client phone typed on the job. When the
Customer has no number and the typed contact has one, Call says that contact's
name. Call at the top of a visit's, a job's or a request's page dials the same
person. A visit with
no address of its own is at its job's site address, on this card, in Today's
visits and on the map; type an address on the visit when it is somewhere
else. What you may not read is not shown, and with no number you may read
there is no Call.

Under Navigate, the Next visit card offers the visit's quick actions you
may use now, at most three, as you: **On my way** and **Start** on a
scheduled visit, **Start** once you are on the way. Once the visit is in
progress, the card shows its checklist, with the required items marked, so
you can tick items off there, and **Done**, which asks for the completion
notes before marking the visit done. A visit with a required item not yet
ticked is not marked done: the card says why, in your language, with the
plugin's message. A member who may not edit the visit is offered no
actions, and one who may not edit an item sees it without a box to tick.

Under Done today's number you see yesterday's, with an arrow and how many
more or fewer, for example "+3, 2 yesterday"; a screen reader hears "3
more than yesterday (2)". It counts the same way: only your own visits.

**Edit widgets** lets you move, resize and remove cards, and **Add widget**
brings a removed one back or makes one of your own: a count, a list or the next
record. Next visit always
stays first, though you may remove it. Your arrangement is yours alone and
kept in the workspace, so it follows you to another browser; on a phone that
syncs with a server it is kept on the phone, and widgets of your own are made on
the web. A card
you can no longer use disappears from it, and a new card the app gains
appears at the end.

If you manage reports, **Add widget** also has **Reports for everyone**:
pick a report shared with the workspace and choose **Add for everyone** to
put it on this app's Today, after the app's own cards, for every member who
can run it, up to ten per app. Each one is marked **For everyone** in the
list, with a button that takes it off for everyone; the report itself is
kept. This is not offered in the phone app, which has no reports to add.

## Requests

A request is what a client asks for, before it becomes a job. Everyone who
may read requests sees them all.

| Field | What it holds |
| --- | --- |
| Title | What is asked for. Required. |
| Status | The request's path: New (the default), Assessing, then Converted or Declined, which close it. |
| Customer | The person or organisation in Contacts who asked, once Contacts' people and organisations are in service in the workspace. |
| Client name, Client phone | Who asked, and how to reach them, typed: asked instead of the customer while Contacts' people and organisations are not in service, and kept on requests made before. |
| Description | The details, as long text. |
| Address | Where the work is asked for. |
| Preferred date, Preferred time | The day the client would like the work done, with a date picker, and Morning, Afternoon or Any time. |
| Source | Phone, Email, Web form, Referral or Other. |
| Converted at | When the request was marked Converted. |
| Converted job | The job the request became. |

### New request

**New** on Requests, Jobs and Visits opens a step-by-step form
([ADR 0046](../adr/0046-guided-create.md)), with **Use the full form** always there
instead;
[From an enquiry to work](../guide/using/sales.md#note-a-request) shows it.

The first step searches Contacts' people and organisations. On a server they
come into service when the workspace's Contacts moves onto the object engine;
on a device, whenever Contacts is on. Until then the step asks for the client's
name and phone instead. Properties are not in Contacts yet, so the second step
asks the request's address. People and organisations are an interim customer:
when Contacts gains accounts and contacts
([ADR 0045](../adr/0045-customer-model.md)), the step searches those instead,
and each request's Customer moves to its Reported by or Account.

## Jobs

A job is the work agreed with a client, done over one or more visits.
Everyone who may read jobs sees them all.

| Field | What it holds |
| --- | --- |
| Title | What the work is. Required. |
| Status | The job's path: Unscheduled (the default), Scheduled, In progress, then Done or Cancelled. |
| Customer | Who the work is for: one of Contacts' people or organisations, once they are in service, as on a request. |
| Client name, Client phone | Who the work is for, typed. On my way greets them by the whole name as typed. |
| Site address | Where the work is done. |
| Description | The work, as long text. |
| Instructions | What the technician needs to know on a visit. |
| Completed at | When the job was marked Done. |

A job that has visits cannot be deleted until its visits are.

### New job

[Add a job and its visits](../guide/using/jobs-and-visits.md) shows the form.
The job, a new customer and its first visit are made together, or none of them.
Two things are not copied yet:

- The customer chosen in the first step fills in **Customer**, not **Client name**
  and **Client phone**. On my way's text reads those two, so without them no
  message can be prepared.
- The job's site address is not copied to the visit. Without its own address, a
  visit has no **Navigate** on the Next visit card.

## Visits

A visit is one trip to the client for a job. Its **owner is the member
assigned to it**: visits are private, so a technician sees the visits they
own, and those are the visits that reach their phone. Assigning a visit to
someone else is an owner change, recorded and audited. A role that may view
all visits, such as the office's, sees every one.

| Field | What it holds |
| --- | --- |
| Title | What the visit is for. Required. |
| Job | The job the visit is for. Required. |
| Scheduled start | When the visit starts. Required; the calendar places visits by it. |
| Scheduled end | When the visit should end. |
| Status | The visit's path: Scheduled (the default), On the way, In progress, then Done or Cancelled. |
| Address | Where the visit takes place. |
| Set off at | When the member set off for the visit. |
| Started at, Finished at | When the work began and ended. |
| Completion notes | What was done, as long text; personal data. |

### Quick actions and rules

Visits come with three quick actions, each offered only while the visit is
at a status before it, and run as the member who presses it, under their
permissions, with the change in the visit's history as the action's:

| Quick action | Offered while | Does |
| --- | --- | --- |
| On my way | Scheduled | Sets the status to On the way; Set off at is noted. In the iPhone app, then opens Messages with a text to the client. |
| Start | Scheduled or On the way | Sets the status to In progress; Started at is noted. |
| Done | In progress | Asks for the completion notes and sets the status to Done; Finished at is noted. |

**On my way's text.** In the iPhone app, once the status is saved, On my
way opens Messages with a text to the client's phone number, ready for you
to read, change and send: "Hi Maria, this is Ada from Northstar. I am on
my way." It greets a person by first name, and an organisation or a client
typed on the job by the whole name; with no name, it says just "Hi".
Limiara sends nothing and records nothing as sent. The text uses
only what you can see, and a detail that is missing is left out with the
words around it, so it still reads well. With no phone number you can
see, the status is still saved and the card says no message could be
prepared; on a synced phone it says so separately when the client's
details are not on the device. If Messages does not open by itself, the
card says the message is written and has an **Open Messages** button; if
the message could not be prepared, **Prepare message** tries again. On my way
does the same from the visit's own page, with a server or without one. This has
not yet been checked on an iPhone. On
the web, and in the Android and desktop apps, On my way saves the status only.

Only someone who manages the workspace's objects can change the text,
under **Messages** in the Object Manager, with details such as the
member's first name and the workspace name added from a list and a
preview written with their own name and workspace, or go back to the
app's text, which stays shown beneath their own. One text
serves every member, whatever language they use; until a workspace
writes its own, each member gets the app's text in their language. A
phone-only workspace's one member manages it, so they can change the
text.

They belong to the plugin: administrators see them in the Object Manager
but cannot change or delete them. The plugin also checks every save of a
visit, whoever makes it:

- the scheduled end must be after the scheduled start;
- Finished at must not be before Started at;
- a visit is marked Done only once every **required** checklist item on
  it is done, counting every item, including ones the member cannot see.

Administrators may turn a rule off and on again, and nothing else.

### New visit

[Add another visit](../guide/using/jobs-and-visits.md#add-another-visit) shows the
form. A **New job** made there asks for the client's name and phone.

Visits declare their **scheduled start and end** as the times they are
scheduled for ([ADR 0041 §4](../adr/0041-field-service.md#4-the-calendar-view)).
Lists of visits offer **Reschedule**, which moves the start and, by as much,
the end, in one save with the visit's version, to a member who may edit both.
A member who cannot read the scheduled start is offered no Reschedule.

## Checklist items

A checklist item is a step to do on a visit: its label, the visit, a
position to order the steps, whether it is done, whether it is
**required** before the visit can be marked Done, and a note. Checklist
items are private like visits: a technician sees the items they own.
Until checklist items follow their visit's sharing (a master-detail
link, in the roadmap), reassigning a visit does not move its items:
reassign the visit's checklist items to the same member with it. Items
someone else creates for a technician's visit stay theirs until then.

## Times noted for you

The plugin adds five automations when it creates its objects. Each sets a
time to now the first time a record reaches a status, unless the record
already has one, so a time a member gives stands. Set off at is the
exception: a Scheduled visit has none, so one given there is cleared. It is
cleared when a visit is put back to Scheduled, so setting off again notes
the new time, and when a visit On the way is given to another member, who
has not set off yet. The earlier one stays in the visit's history.

| Automation | Sets |
| --- | --- |
| `converted_at_on_convert` | A request's Converted at, when it is marked Converted. |
| `completed_at_on_done` | A job's Completed at, when it is marked Done. |
| `set_off_at_on_the_way` | A visit's Set off at, when it is marked On the way. |
| `started_at_on_start` | A visit's Started at, when it is marked In progress. |
| `finished_at_on_done` | A visit's Finished at, when it is marked Done. |

They are ordinary automations: administrators find them in each object's
automations and may change, turn off or delete them. Upgrading the plugin
never adds them back or changes them. A new one comes with an upgrade only
together with its new field, as Set off at did in version 0.1.15.

## Personal data

Client names, phone numbers and every address are classified as personal
data, each with its purpose ([ADR 0038](../adr/0038-personal-data-protection.md)).

## Reports

Enabling Field Service adds four reports to the workspace's **Reports**,
marked **Plugin** and shared with everyone:

| Report | Shows |
| --- | --- |
| Visits by status this week | How many visits scheduled to start this week are in each status, as a bar chart. |
| Jobs done this month | How many jobs were completed this month. |
| Requests by source | How many requests came from each source, as a pie chart. |
| Unscheduled jobs | Jobs with no visit scheduled yet, oldest first. |

Each report runs as whoever opens it, so it counts only the records they
may see: a technician's Visits by status counts their own visits.

## On the way

In the iPhone app, **On my way** opens your message to the client first, as
before. Back in the app you see the route from where you are to the visit,
about when you arrive, the minutes and the distance by car.

- **Start navigation** opens turn-by-turn directions in Apple Maps, Google
  Maps or Waze. You choose once, among those on your phone; change it in
  Settings → Navigation app. Navigate and Directions use the same app.
- **Send message again** and **Start** are on the same screen. **Not
  going** puts the visit back to Scheduled, after asking once. It sends no
  message.
- **Show the route** on the Next visit card opens the screen again.
- The route needs your permission to use the phone's location, and **Map
  positions** turned on for the workspace, in Settings → Address lookup. Your
  phone sends where it is and the visit's address to Apple once for each route. It asks you before the first
  one; take your yes back in Settings → Navigation app. Limiara never
  receives or stores your position, and nobody can follow you on the way.
- The arrival time is worked out each time the route is shown. It is not
  updated on the way and goes away once it has passed.
- With no signal or no permission, the screen says why there is no route.
  Start navigation still works from the address.

## Asking when you arrive

[A question when you arrive](../guide/using/your-day.md#a-question-when-you-arrive)
says how to turn it on. How it behaves:

- Only the member's answer starts a visit, through the same quick action as the
  Next visit card, offline too.
- The phone itself watches a circle around each address (150 metres unless the
  member chooses 50 to 500) and tells the app only that it was entered. No
  position is stored or sent.
- The question comes from an hour before the visit's start until its end, or two
  hours after the start when it has none. It is asked once at an address, and
  again only when the member has left and come back after the start.
- On the lock screen it names no client and no address, and Start needs the phone
  unlocked. If two visits are due at one place, the app asks which one.
- It asks at the address the Next visit card shows, which needs coordinates: the
  visit's own or, only when that is empty, its job's site address. Address
  lookup does not fill them in yet.
- The circles are removed when the member turns it off, signs out or closes the
  workspace, and when a visit is done, cancelled or no longer theirs.

## Your visit on the lock screen

[The visit on your lock screen](../guide/using/your-day.md#the-visit-on-your-lock-screen)
says how to turn it on. It needs iOS 16.1 or later. How it behaves:

- It shows "On the way" and the time since the member set off, then "Visit in
  progress" and the time since the start. Never a client, an address or the
  visit's name. Tapping it opens the Jobs home, after the phone is unlocked.
- Once the member has asked for the route, it also shows about when they arrive
  (iOS 16.2 or later), the same time as on the Next visit card. It is not updated
  on the road, and is taken away once it has passed. A drive of more than 12 hours
  has none.
- One switch covers both. A member who had it on for the visit in progress now
  sees both.
- It starts when the member taps On my way or Start with the app open. A visit
  changed elsewhere appears when they next open the app.
- Done ends it. So does putting the visit back to Scheduled, turning it off,
  signing out, closing the workspace, and the visit being cancelled, deleted or no
  longer theirs.
- A visit in progress is shown before one on the way. With two in progress it
  shows the one started first, then the other. With two on the way it shows the one
  set off to last. One given to a member while somebody else was on the way is not
  shown until they set off themselves.
- The phone stops showing it after eight hours, the way there included. If the
  visit is still on the way or in progress it comes back, counting from the same
  start, when the app next opens.
- The same count is on the visit's own page in the app. It is a display only, not
  time tracking.
- If Live Activities are off for the app in the iPhone's Settings, the switch says
  so; they are turned on there first.

## A reminder before the next visit

[A reminder before a visit](../guide/using/your-day.md#a-reminder-before-a-visit)
says how to turn it on. How it behaves:

- It says "Your next job starts in 30 minutes" and nothing else. Tapping it opens
  the app, not the visit.
- It comes for visits that are Scheduled or On the way. A visit made or moved too
  close to its start gets none. Two at the same time get one.
- The phone keeps the next eight, up to seven days ahead, from what the app last
  saw. If the office moves a visit while the app is closed and the phone cannot be
  woken, the reminder comes at the old time.
- Turning it off, signing out or closing the workspace clears them all.
- It can come through a Focus, if the member lets the app send time-sensitive
  notifications (iOS 15 or later).

## Today's visits on a map

[See the day on a map](../guide/using/your-day.md#see-the-day-on-a-map) shows it.
How it behaves:

- Pins are numbered in the order of the day. The next visit is solid; the others
  are outlined; Done ones are grey with a tick and Cancelled ones grey with a dash.
- A visit without an address of its own is shown at its job's site address.
- A visit whose address has no map position is only in the list, unless **Map
  positions** is on: then the iPhone looks the address up, its job's too when the
  visit is there. Limiara does not guess where it is.
- **Show where I am** draws the member on the phone's own map. Limiara never
  receives, stores or sends that position, and the map does not move to it.
  **Hide where I am** takes it off again.
- The picture of the map comes from Apple, which is asked for the area the map
  shows. Without a connection the list still works.

## Not yet

These parts of ADR 0041 §7 follow in later slices, as the engine learns to
take them from a plugin:

- converting a request into a job in one step;
- counts of a job's visits and its next visit's start, and setting a job to
  Scheduled when its first visit is made;
- the job's site address on the visit's own page, when the visit has none
  (Today and the map show it), and the picked customer in the Unscheduled
  jobs report;
- checklist items that follow their visit's sharing;
- in the Jobs app, a map of more than today's visits;
- areas and the Office and Technician role templates;
- Portuguese labels;
- signature and photos, which are being built ([ADR 0055](../adr/0055-photos-and-signatures.md)).
