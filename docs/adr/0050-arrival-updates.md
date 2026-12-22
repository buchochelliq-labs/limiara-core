# 0050: Arrival updates for customers

## Status

Proposed (2026-12-22). A design decision only: nothing in it is built yet.
Builds on ADR 0041 (field service: "On my way" texts §9, maps on the
phone §10, the map provider §12, location privacy and the arrival prompt
§13), ADR 0049 (entitlements), ADR 0038 (personal data protection),
ADR 0005 (UI extension security) and ADR 0024 (Limiara on the device).

Agreed in discussion (2026-12-22):

- A customer can see **when** their engineer will arrive, never
  **where** the engineer is. The phone works out the arrival time and
  sends only times, counts and coarse bands; no coordinates leave it.
- The customer sees **status steps** (Scheduled, On the way, Arriving
  soon, Arrived), an **arrival window**, **how many visits come before
  theirs** ("You're next" when none), and a **distance band** only in the
  last stretch.
- **The engineer starts it** by tapping On my way. Nothing is shared
  before that.
- **Arrived is automatic**, from the phone's arrival circle, and only
  tells the customer; it changes no record.
- **The first journey of the day** shares status only until the engineer
  has driven for 10 minutes or is a set distance from where they set off.
- **The customer's page** shows a small map of the customer's **own
  address** with a ring that tightens as the engineer gets close, the
  engineer's first name and photo, the company's name and logo, and a
  button to contact the company.
- **A workspace on one device**, with no server, sends a one-off message
  from the phone instead of a live page.
- Costs stay low: the arrival time and arrival come from the phone's own
  maps and location services; no paid routing, tracking or map service is
  needed.

## Context

ADR 0041 §9 built **On my way**: it sets the visit's status to On the way
and opens the phone's own Messages app with a prefilled text, which the
member sends. The customer then knows the engineer has set off, but not
when they will arrive, and hears nothing more until the doorbell rings.

Customers are used to parcel and taxi tracking that shows a vehicle on a
map. For a person who works alone and visits people's homes, a live
position is a safeguarding risk: it shows where they are, where they have
been and, on the first journey of the day, roughly where they live.
ADR 0041 §13 already says no live location is collected, that any later
sharing needs each member's own opt-in, and that arriving at an address
never changes a record.

Ready-made tracking services stream a person's position to a third party
all day and charge per tracked person or trip. The phone can already
work out a journey time and notice an arrival on its own, at no cost.

## Decision

### 1. Terms

- **Arrival update**: what a customer sees about one visit's arrival: a
  status, an arrival window, the visits before theirs and a distance
  band. Never a position.
- **Arrival page**: a public page for one visit's arrival updates, opened
  from a link, with no sign-in.
- **Sharing**: the time between the member tapping On my way and the
  updates ending (§6).

### 2. What the customer sees

| Item | Shown | Source |
| --- | --- | --- |
| Status | Scheduled, On the way, Arriving soon, Arrived | Set by the tap, by the window and by the arrival circle |
| Arrival window | "Arriving 10:20–10:35" | The phone's journey time, rounded (§4) |
| Visits before theirs | "2 visits before yours", then "You're next" | The member's visits on the phone for today, before this one and not done or cancelled |
| Distance band | "Nearby, less than 5 km" | Only when the arrival is under about 10 minutes away |
| Running late | "Running late, now 10:40–10:55" | When the window moves later than the last one shown |
| Freshness | "Last updated 10:12" | When the phone has not sent for longer than expected |

Arriving soon is shown with the distance band. The units of the band
follow the customer's locale (kilometres or miles).

### 3. Starting, and the member's consent

- **Off until the member turns it on,** per device, in the phone's
  settings ("Share arrival times with customers"), with an explanation of
  what is sent and what is not. An administrator cannot turn it on for a
  member, as ADR 0041 §13 requires for anything derived from location.
  The member can turn it off at any time.
- **Each journey starts with the member's tap** on On my way. Nothing is
  shared before it, and the tap sets the visit's status as ADR 0041 §9
  does today.
- **The member can stop sharing** for the current journey from the visit
  or from the notification that shows while sharing is on.
- **The OS permission** is location while in use, asked when the member
  turns the setting on. The arrival circle (§5) needs "Always" to work
  with the app closed; without it, Arrived is shown only when the app is
  open, and the setting says so.

### 4. Working out the window on the phone

- While sharing, the phone asks its own maps for the journey time from
  where it is to the visit's coordinates, every two minutes and when the
  phone has moved noticeably, at low location accuracy to save battery.
- The window is the estimated arrival **rounded to 5 minutes and at
  least 15 minutes wide**. It never narrows to a single minute.
- The phone sends the server only: the status, the window, the number of
  visits before this one, the band (none or near), and the time it
  worked them out. Never coordinates, a route, a speed or a heading.
- **The first journey of the day** (no visit of the member's done or in
  progress earlier that day) sends the status only, with the scheduled
  time, until the member has been travelling for 10 minutes or is a set
  distance from where they tapped On my way, whichever comes first. The
  distance is 2 km by default; the member may set 1 to 10 km. The phone
  measures it from the tap's position, keeps that position in memory
  only for this journey, and never stores or sends it. The phone never
  needs to know where home is.
- **Offline**, the phone keeps working the window out and sends the
  latest when it is back online; the page shows when it was last updated.

### 5. Arrived

- When the phone enters the visit's arrival circle (ADR 0041 §13: 150 m
  by default, 50 to 500 m) while sharing, it sends Arrived and stops
  sharing.
- **Arrived changes no record.** The visit's status stays On the way, and
  the arrival prompt still asks the member whether they are starting it.
  Arriving is still never taken to mean starting.
- Region monitoring is the OS's; the app learns only that it entered the
  circle. Nothing records where the member was.

### 6. Ending

Sharing ends on the first of: Arrived; the member stopping it; the visit
starting, being done or being cancelled; the member turning the setting
off; sign-out, wipe or a locked lease; or three hours after the tap.
The phone then stops asking for its location for this purpose.

The server keeps only the latest arrival update for a visit, replacing
it each time, and deletes it two hours after sharing ends. The arrival
page then says "Updates for this visit have ended", and the link opens
nothing else.

### 7. The arrival page

- **Its own origin.** The page is served from an origin of its own,
  separate from the signed-in web app, with no cookies, no sign-in and
  its own strict content security policy. No third-party script runs on
  it; the map renderer is the same bundled MapLibre build as ADR 0041
  §12.
- **The link** carries a random token of at least 128 bits, one per
  visit's sharing, that names nothing. It is rate-limited, marked not to
  be indexed, sent with no referrer, and stops working when the update is
  deleted (§6).
- **What it shows**, and nothing more: the items of §2; the member's
  first name and, if the member chose one, the photo they chose for
  customers; the workspace's name and logo; and a contact button with the
  workspace's public phone number or email, set by an administrator,
  never the member's own.
- **The map** shows the customer's own address, which they already know,
  with a ring around it that tightens in steps as the band changes: a
  wide ring while On the way, a close one when Nearby, a pin at Arrived.
  The ring is drawn around the customer's address, never around the
  member. The tiles come from the workspace's map provider (ADR 0041 §12)
  through the server's proxy; with no provider the page shows no map and
  everything else still works.
- **Personal data.** The page shows the customer's own address on the
  map, so the link is sent only to the visit's customer (§8), and
  expires as §6 says. Nothing on the page names another customer or
  another visit.
- **Languages.** The page follows the customer's browser language among
  the shipped ones, falling back to the workspace's default.

### 8. Sending the link

- **With a messaging provider** (its own ADR, deferred by ADR 0041 §9),
  the server sends the link by text, by a messaging app or by email,
  from a workspace template, when the member taps On my way.
- **Without one,** On my way opens the phone's Messages app as ADR 0041
  §9 does, with the link in the prefilled text, and the member sends it.
- **A workspace on one device** (ADR 0024), with no server, has no
  arrival page. On my way prepares a one-off message instead, with the
  window worked out at the tap ("arriving about 10:30"), through the
  phone's own Messages or Mail, and the member sends it. Nothing is
  updated after that.

### 9. Entitlements

The live arrival page is behind the feature key `arrival_updates.page`
(ADR 0049), so a deployment decides which workspaces have it. Sending
through a messaging provider is behind that provider's own key. The
one-off message of §8 needs no key. Being `read_only` stops new sharing
and leaves nothing to read, because arrival updates are deleted after
two hours anyway.

### 10. Slices

1. **The phone.** The setting and its explanation; the window, visits
   before, band and first-journey rule of §4; Arrived from the arrival
   circle; ending (§6); the one-off message for a workspace on one
   device.
2. **The server.** The latest arrival update per visit, written only by
   the member's device for their own visit, deleted two hours after
   sharing ends; the token and its route.
3. **The arrival page.** Its origin and policy, the items of §2, the
   map with the ring, the contact button, its languages.
4. **The link in messages.** In the Messages text of ADR 0041 §9, then
   through a messaging provider once that ADR is built.

## Alternatives considered

- **A live position on a map**, as parcel and taxi apps show: rejected
  for safeguarding.
- **Coordinates snapped to a coarse grid**: rejected. A coarse square
  still shows a neighbourhood and, near home, where the member lives.
- **A third-party tracking service**: rejected. It streams the member's
  position to another company all day and charges per tracked person or
  trip, while the phone can work out the same window for free.
- **Distance bands for the whole journey**: rejected. A band that changes
  over time narrows down the route; it is shown only near arrival.
- **Arrived setting the visit's status**: rejected. ADR 0041 §13 keeps
  arriving from changing records; the customer is told, the record waits
  for the member's Start.
- **Starting automatically when the previous visit is done**: rejected.
  Sharing begins only with a deliberate tap.

## Consequences

- Customers get a parcel-tracker-like page without the member's position
  ever leaving their phone.
- The phone uses its location while sharing, with some battery cost,
  kept down by low accuracy and a two-minute interval.
- The server holds one small, short-lived record per visit being shared.
- A new public origin needs its own deployment, policy and monitoring.

## Open questions

- The name in the app: "Arrival updates" is proposed for the setting and
  the page.
- The default first-journey distance (2 km proposed) and the three-hour
  limit on sharing.
- Whether the ring should show at all before Nearby, or only the
  customer's pin until then.
- How long the link stays valid after sharing ends (two hours proposed).
