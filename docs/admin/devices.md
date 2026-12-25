# Devices

These pages are about phones and computers that keep a copy of a **server**
workspace. A phone-only workspace has no such list: what is on that phone is
all there is.

## Let members sign in from the app

**Who may do this:** the server's operator. It is off until it is set up:

1. List the app's return addresses under `platform.devices.redirect_uris` in
   the [configuration](../operations/configuration.md): `app.limiara.shell:/callback`
   for phones, and `http://127.0.0.1:47185/callback` for desktops.
2. Serve `/oauth/`, `/auth/` and `/api/` from the same address as the web app.
   The web container in this repository passes on only the last two, so add
   `/oauth/` in your own proxy.
3. For notifications on iPhone, set up the
   [push keys](../operations/configuration.md).

Then each member opens **Settings → Devices** on the web, copies the workspace
address into the app, and signs in through the phone's own browser. The app
never sees their password. A member can have ten devices in a workspace.

## See and revoke devices

**Who may do this:** you, for your own; `devices.manage` for everyone's.

**Settings → Devices** lists each device, whose it is and when it last
connected. **Revoke** signs it out, and it erases its copy of the workspace the
next time it connects.

A lost phone that never connects again cannot be told to erase. It protects
the copy in other ways: the copy is encrypted, and it locks after 14 days
without reaching the server. Your operator can change that time. See
[Security](../security/index.md#on-a-phone-or-computer).

::: warning Connect at least every 30 days
A device that has not connected for 30 days must sign in again. When it next
connects, the app erases its copy, **with any changes not yet sent**.
:::

## What a phone may do offline

It can read and change the records it holds, run quick actions and sort out
conflicts. Changes go to the server when there is a signal. If someone changed
the same field meanwhile, the app shows both and asks which to keep.

Changing how the workspace is set up, sharing, reports and archiving need the
web.

## Battery use

Members may choose to share a daily summary of what the app costs their
battery. With `devices.energy.read` you see it under **Battery use by device**.
It holds no records and no places. It is deleted after 90 days, when the member
stops sharing, or when the device is revoked.
