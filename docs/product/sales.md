# Using Sales

**Status:** experimental. Design: [ADR 0037](../adr/0037-sales-pipeline.md), slice 2.
Plugin: `platform.sales`, in `plugins/sales`.

Sales tracks the deals a workspace works on. The plugin ships two objects,
**Leads** and **Opportunities**. Each one has a path: the record page shows
its status or stage as steps, and the list can be shown as a board with one
column per step.

## Turning it on

A workspace administrator enables the plugin
(`POST /api/v1/workspaces/{workspace}/plugins/platform.sales/enable`).
Leads and Opportunities then appear in navigation for anyone who may read
them. Like any new object, no role has access until an administrator grants
it in the object's permissions, and records start private: each workspace
chooses the sharing model.

Disabling the plugin hides leads and opportunities everywhere. Nothing is
deleted. Enabling it again brings everything back unchanged.

## Leads

A lead is someone who may become a customer, before they are qualified.

| Field | What it holds |
| --- | --- |
| Name | The person's name. Required. |
| Status | The lead's path: New (the default), Working, Nurturing, then Qualified or Unqualified, which close it. |
| Company, Title | Where they work and their role. |
| Email, Phone, Website | How to reach them. |
| Lead source | Web, Referral, Event, Partner or Other. |
| Rating | Hot, Warm or Cold. |
| Description | Notes, as long text. |

## Opportunities

An opportunity is a deal in progress, moving through stages until it is won
or lost.

| Field | What it holds |
| --- | --- |
| Opportunity name | What the deal is. Required. |
| Stage | The opportunity's path, below. Prospecting is the default. |
| Amount | The deal's value. |
| Close date | When it is expected to close. Required. |
| Probability | How likely it is to close, as a percentage. |
| Forecast category | Pipeline (the default), Best case, Commit, Closed or Omitted. |
| Next step | What happens next. |
| Lead source | As on leads. |
| Loss reason | Why a lost deal was lost: Price, Lost to a competitor, No decision, Timing or Other. |
| Description | Notes, as long text. |

Each stage carries its usual probability of closing:

| Stage | Probability | Closes the deal |
| --- | --- | --- |
| Prospecting | 10% | |
| Qualification | 20% | |
| Needs analysis | 40% | |
| Proposal | 60% | |
| Negotiation | 80% | |
| Closed won | 100% | Won |
| Closed lost | 0% | Lost |

**Probability follows the stage.** A new opportunity starts at its stage's
probability, and moving it to another stage sets the probability to that
stage's. A member can still set the probability by hand: a save that changes
it keeps the member's value, and so do later saves that leave the stage alone.
A save that moves the stage and sends the probability it already had counts
as not changing it, so the new stage's probability applies.

This is an ordinary automation, **probability_from_stage**, that the plugin
adds when it creates the Opportunity object. Administrators find it in the
object's automations and may change it, turn it off or delete it. Upgrading
the plugin never adds it back or changes it.

The stages and their probabilities come with the plugin, like all of its
fields: a workspace cannot rename stages or change their probabilities yet.
On a custom object's own picklist, administrators set each option's
probability (its weight) through the objects API.

## Moving along the path

On a record page, choose a step on the path and **Mark as** to move the
record there. Choosing a closing step (Qualified or Unqualified, Closed won
or Closed lost) opens the record's form, so anything else the close needs,
such as a loss reason, is filled in at the same time. On the board, drag a
card to another column, or use its **Move to…** menu.

Every move is an ordinary record update: the record's permissions, sharing,
validation rules, field history and audit apply to it as to any other edit.

## Reports

Enabling Sales adds four reports to the workspace's **Reports**, marked
**Plugin** and shared with everyone:

| Report | Shows |
| --- | --- |
| Open pipeline by stage | The amount of open opportunities in each stage, as a bar chart. |
| Open pipeline by forecast category | The amount of open opportunities in each forecast category. |
| Won this year | The amount of opportunities closed won with a close date this year. |
| Leads by source | How many leads came from each source, as a pie chart. |

Each report runs as whoever opens it, so it counts only the records they
may see. They are the workspace's reports: members who manage reports can
change or delete them. A changed report stays as the workspace made it
when Sales is upgraded, and a deleted one is not added again.

## Today cards

Sales declares three cards for the **Sales** app's Today home
(ADR 0041 §5), each shown only to members who may read what it reads and
answered as them:

| Card | Shows |
| --- | --- |
| My open opportunities | Up to ten of your opportunities still in play, by close date, with their stage, amount and close date. Its heading opens the opportunity board. |
| New leads this week | How many leads were created this week that you may see, with last week's number under it. |
| Open pipeline | The Open pipeline by stage report, where reports are served. |

A member who may not read opportunities sees only the leads card. The
Sales app opens on its Today home: the greeting, then these cards in this
order, then the app's items under **In Sales**. Each card loads on its
own; one you may not use is not shown, and one that fails offers **Try
again**. The cards are offered through the UI contributions and answered
by `GET /api/v1/workspaces/{id}/dashboard-cards/{card id}`.

Last week's number on New leads this week is counted the same way, so it
holds only leads you may see. **Customise** above the cards lets you
reorder and hide them for yourself on this device, and **Reset to the
app's order** undoes it. If you manage reports, its **Reports for
everyone** adds a report shared with the workspace to Sales' Today for
every member who can run it, or takes one off; the report is kept.

## Activities

When Activities is enabled too, in either order, opportunities can be
chosen in a task's or event's *Related to* and leads in its *Who*. Each
opportunity's page offers **Log a call**, and both show the tasks and
events that point at them in their **Activity** section. An administrator
may take either out of Activities' lists; they are not added back. See
[Using Activities](activities.md).

## Not yet

Leads and opportunities stand alone for now. Their links to accounts and
contacts arrive when Contacts moves onto the object engine. Converting a
qualified lead into an account, contact and opportunity, contact roles on
opportunities, products and quotes,
multiple currencies and forecasts follow in later slices of [ADR 0037](../adr/0037-sales-pipeline.md).
