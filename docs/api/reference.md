# API reference

Limiara's API is plain HTTP with JSON. The screens use the same routes, so
anything a member can do in the app is checked in the same way here.

## Choose a page

| Page | What it covers |
| --- | --- |
| [Objects API](objects.md) | Records, objects, search, queries, reports, automations, API clients and devices. Start here |
| [Recycle bin API](recycle-bin.md) | Listing, restoring and removing deleted records |
| [Photos and signatures API](record-files.md) | Files on a record. Being built: the app cannot use it yet |
| [Contacts API](contacts.md) | The older routes for people and organisations |
| [Device API](device.md) | What the app on a phone or computer answers itself |
| [Events](events.md) | What Limiara publishes when something changes |

To connect another system, create an
[API client](objects.md#api-clients). No route is promised to stay as it is
before the first release.

## The machine-readable description

The [OpenAPI description](./openapi.json) covers one route so far, the check
that the server is alive. The pages above are the reference for the rest.

### Check liveness

`GET` `/health/live`

Operation ID: `getLiveness`

It says that the API process is running, and nothing about its database,
workspaces or plugins.

```json
{
  "status": "ok"
}
```

`/health/ready` says whether the server can work, by component:
[First boot and recovery](../operations/first-boot-and-recovery.md).
