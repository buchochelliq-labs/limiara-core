# Using Field Service

**Status:** experimental. Design: [ADR 0041](../adr/0041-field-service.md), slice 6.
Plugin: `platform.fieldservice`, in `plugins/field-service`.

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

Field Service brings the **Jobs** app (ADR 0041 §6), which a member picks
from the app switcher next to the workspace name. Its rail holds, in order:

- **Requests**, the request list;
- **Jobs**, the job list;
- **Visits**, the visit list;
- **Visits calendar**, the schedule: visits on the calendar from their
  scheduled start to their end; moving one moves both.

Like every app, Jobs only arranges navigation and grants nothing. Each
member sees only the items whose objects they may read, and a member who
may read none of them is not offered the app. Requests, jobs and visits
stay under **All features** too.

Jobs opens on its Today home (ADR 0041 §5, §7): the greeting, then its
cards, then its items under **In Jobs**. It lists five cards, in this
order, each shown only to members who may read what it reads and
answered as them; the Next visit card always comes first:

| Card | Shows |
| --- | --- |
| Next visit | Your first visit today that is not done or cancelled, with its time, status and address, **Navigate**, and the visit's quick actions you may use now; once started, its checklist and **Done**. |
| Done today | How many of your visits today are Done, with yesterday's number under it. |
| Today's visits | Up to ten of your visits today, in order. In the iPhone app, **Map** shows them [on a map](#todays-visits-on-a-map). |
| Requests to assess | How many requests are New or Assessing. |
| Unscheduled jobs | Up to ten jobs with no visit scheduled yet, oldest first; its heading opens the Unscheduled jobs report. |

Visits stay private to their owner, so the visit cards hold only your own.
"Today" is the day in UTC until workspaces have a time zone. A member who
reads only visits sees the three visit cards; a local workspace on a phone
answers all five over its own data, without the report link.

Each card loads on its own. A card you may not use is simply not there; a
card that fails to load says so, with **Try again**; a card with nothing
to show says that too. On the Next visit card, **Navigate** opens
directions to the visit in Apple Maps in a new tab on the web; on a phone
the cards stack in one column with full-width buttons.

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

**Customise**, above the cards, lets you move cards up or down and hide or
show them; **Reset to the app's order** puts them back. Next visit always
stays first, though you may hide it. Your arrangement is yours alone and
kept in this browser on this device, for this workspace and app; a card
you can no longer use disappears from it, and a new card the app gains
appears at the end.

If you manage reports, **Customise** also has **Reports for everyone**:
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

### New request, step by step

**New** on Requests opens New request, a short step-by-step form
([ADR 0046](../adr/0046-guided-create.md)), with **Use the full form**
always there instead:

1. **Who is the customer?** Search Contacts' people and organisations by
   name and pick one, or make a **New person** or **New organisation**
   with the request. It becomes the request's Customer.
2. **Where is the work?** The address, typed in.
3. **What's needed?** The title, description, preferred date and time, and source.
4. **Check and create**: each answer with **Change**, then the request is
   made.

Until Contacts' people and organisations are in service in the workspace
(after its move of Contacts onto the object engine; always in a workspace
on a device), the first step asks the client's name and phone instead.
Properties are not in Contacts yet, so the second step asks the request's
address. People and organisations are an interim customer: when Contacts
gains accounts and contacts ([ADR 0045](../adr/0045-customer-model.md)),
the step searches those instead, and each request's Customer moves to its
Reported by or Account.

## Jobs

A job is the work agreed with a client, done over one or more visits.
Everyone who may read jobs sees them all.

| Field | What it holds |
| --- | --- |
| Title | What the work is. Required. |
| Status | The job's path: Unscheduled (the default), Scheduled, In progress, then Done or Cancelled. |
| Customer | Who the work is for: one of Contacts' people or organisations, once they are in service, as on a request. |
| Client name, Client phone | Who the work is for, typed. |
| Site address | Where the work is done. |
| Description | The work, as long text. |
| Instructions | What the technician needs to know on a visit. |
| Completed at | When the job was marked Done. |

A job that has visits cannot be deleted until its visits are.

### New job, step by step

**New** on Jobs opens New job, with **Use the full form** always there
instead:

1. **Who is the customer?** As in New request: pick one of Contacts'
   people or organisations, or make a **New person** or **New
   organisation**. It becomes the job's Customer. Until they are in
   service, the step asks the client's name and phone.
2. **Where is the work?** The site address, typed in or found.
3. **What's the job?** The title, description and instructions.
4. **Book the first visit?** Optional: tick it to give the visit's title,
   scheduled start and end. The visit is made with the job, for it.
5. **Check and create**: the job, and its first visit if you booked one,
   are made together.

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
| Started at, Finished at | When the work began and ended. |
| Completion notes | What was done, as long text; personal data. |

### Quick actions and rules

Visits come with three quick actions, each offered only while the visit is
at a status before it, and run as the member who presses it, under their
permissions, with the change in the visit's history as the action's:

| Quick action | Offered while | Does |
| --- | --- | --- |
| On my way | Scheduled | Sets the status to On the way. In the iPhone app, then opens Messages with a text to the client. |
| Start | Scheduled or On the way | Sets the status to In progress; Started at is noted. |
| Done | In progress | Asks for the completion notes and sets the status to Done; Finished at is noted. |

**On my way's text.** In the iPhone app, once the status is saved, On my
way opens Messages with a text to the client's phone number, ready for you
to read, change and send: "Hi Maria, this is Ada from Northstar. I am on
my way." Limiara sends nothing and records nothing as sent. The text uses
only what you can see, and a detail that is missing is left out with the
words around it, so it still reads well. With no phone number you can
see, the status is still saved and the card says no message could be
prepared; on a synced phone it says so separately when the client's
details are not on the device. If Messages does not open by itself, the
card says the message is written and has an **Open Messages** button; if
the message could not be prepared, **Prepare message** tries again. On my
way does the same from the visit's own page as from My day. This has not
yet been checked on an iPhone. On the web, and in the Android and desktop
apps, On my way saves the status only.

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

### New visit, step by step

**New** on Visits opens New visit:

1. **Which job is it for?** Search jobs by title and pick one, or make a
   **New job** with the visit: its title, client name and phone, and site
   address.
2. **When is it?** The scheduled start and end.
3. **What and where?** The visit's title and address.
4. **Check and create**: the visit, and a new job with it, are made
   together.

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

The plugin adds four automations when it creates its objects. Each sets a
time to now the first time a record reaches a status, unless the record
already has one, so a time a member gives stands:

| Automation | Sets |
| --- | --- |
| `converted_at_on_convert` | A request's Converted at, when it is marked Converted. |
| `completed_at_on_done` | A job's Completed at, when it is marked Done. |
| `started_at_on_start` | A visit's Started at, when it is marked In progress. |
| `finished_at_on_done` | A visit's Finished at, when it is marked Done. |

They are ordinary automations: administrators find them in each object's
automations and may change, turn off or delete them. Upgrading the plugin
never adds them back or changes them.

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
- The route needs your permission to use the phone's location, and address
  lookup turned on for the workspace. Your phone sends where it is and the
  visit's address to Apple once for each route. It asks you before the first
  one; take your yes back in Settings → Navigation app. Limiara never
  receives or stores your position, and nobody can follow you on the way.
- The arrival time is worked out each time the route is shown. It is not
  updated on the way and goes away once it has passed.
- With no signal or no permission, the screen says why there is no route.
  Start navigation still works from the address.

## Asking when you arrive

In the iPhone app, Settings → Ask when I arrive lets you have the phone
ask "Are you starting your next job?" when you reach the address of one
of today's visits. It is off until you turn it on, on that phone only;
nobody can turn it on for you.

- Arriving never starts a visit. Only your answer does, and Start then
  works exactly as it does on the Next visit card, offline too. Not now,
  dismissing or ignoring the question change nothing.
- Your position stays on the phone. The phone itself watches a circle
  around each address (150 metres unless you choose 50 to 500) and tells
  the app only that you entered one. Nothing is stored or sent.
- You are asked once at an address. After Not now, or if you ignore the
  question, the phone asks again only when you have left and come back
  after the visit's start.
- On the lock screen the question names no client and no address, and
  Start needs the phone unlocked. If two visits are due at one place, the
  app asks which one, or none.
- A visit needs coordinates on its address, or on its job's site address.
- To be asked with the app closed, choose "Always" when the phone asks
  about location. With "While Using the App" it asks only while the app
  is open. Open the app at the start of the day: the phone watches the
  visits the app last saw.
- The circles are removed when you turn it off, sign out or close the
  workspace, and when a visit is done, cancelled or no longer yours.

## The visit in progress on the lock screen

In the iPhone app (iOS 16.1 or later), Settings → Lock screen lets you
have the phone show "Visit in progress" and the time since you started,
on the lock screen and, on an iPhone that has one, in the Dynamic Island.
It is off until you turn it on, for that workspace on that phone only;
nobody can turn it on for you, and it works the same in a workspace that
lives only on the phone.

- It shows those words and the time, and nothing else: no client, no
  address and no name of the visit. Anyone who sees the phone sees that
  you are on a visit and since when.
- It starts when you tap Start with the app open. A visit started
  somewhere else appears when you next open the app.
- Done ends it. So does turning it off, signing out, closing the
  workspace, and the visit being cancelled, deleted or no longer yours.
- With two visits in progress it shows the one started first, then the
  other.
- The phone stops showing it after eight hours. If the visit is still in
  progress it comes back, counting from the same start, the next time you
  open the app.
- Tapping it opens the app at the Jobs home, after the phone is unlocked.
- The same count is on the visit's own page in the app while it is in
  progress. It is a display only, not time tracking.
- If Live Activities are off for the app in the iPhone's Settings, the
  switch says so; turn them on there first.

## A reminder before the next visit

In the iPhone app, Settings → Reminders lets you have the phone remind
you before each of your own visits: "Your next job starts in 30 minutes".
You pick 10, 15, 30, 45 or 60 minutes. It is off until you turn it on, for
that workspace on that phone only; nobody can turn it on for you, and it
works the same in a workspace that lives only on the phone.

- It says those words and nothing else: no client, no address and no name
  of the visit. Tapping it opens the app, not the visit.
- It comes for visits that are Scheduled or On the way. One you started,
  finished, cancelled or moved is not reminded of at the old time.
- A visit made or moved too close to its start gets no reminder. Two
  visits at the same time get one.
- The phone keeps the next eight, up to seven days ahead, from what the
  app last saw. If the office moves a visit while the app is closed and
  the phone cannot be woken, the reminder comes at the old time.
- Turning it off, signing out or closing the workspace clears them all.
- It can come through a Focus, if you let the app send time-sensitive
  notifications in the phone's settings (iOS 15 or later).

## Today's visits on a map

In the iPhone app, **Map** on the Today's visits card shows them on the
phone's own map, with the list below it.

- Pins are numbered in the order of your day, as in the list. The next
  visit is solid; the others are outlined; Done ones are grey with a tick
  and Cancelled ones grey with a dash.
- Tap a pin, or the visit in the list, for its time, its client and address
  where you may see them, **Directions** and **Open visit**.
- A visit whose address has no map position is listed as such. Limiara does
  not guess where it is.
- **Show where I am** asks for your phone's permission the first time. Your
  phone draws it on the map: Limiara never receives, stores or sends the
  position the map shows. The map does not move to you, so you see it only when you are in the area
  shown. **Hide where I am** takes it off again.
- The picture of the map comes from Apple, which is asked for the area the
  map shows. With no connection it may be blank; the list and the visits
  still work.

## Not yet

These parts of ADR 0041 §7 follow in later slices, as the engine learns to
take them from a plugin:

- links to Contacts' people and organisations, once Contacts moves onto the
  object engine; until then requests and jobs keep the client's name and
  phone, and New request asks for them;
- converting a request into a job in one step;
- checks that a visit ends after it starts, and that Done needs every
  required checklist item done (administrators can add the first as a
  validation rule themselves);
- counts of a job's visits and its next visit's start, and setting a job to
  Scheduled when its first visit is made;
- a visit's address filled from its job's site address;
- checklist items that follow their visit's sharing;
- in the Jobs app, quick actions on the next visit, clients (once Contacts is a dependency) and a map of more than today's visits;
- areas and the Office and Technician role templates;
- Portuguese labels;
- signature and photos, once the file field exists.
