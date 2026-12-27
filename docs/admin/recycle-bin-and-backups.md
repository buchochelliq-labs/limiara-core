# Recycle bin and backups

The recycle bin undoes a mistake made in the last days. A backup saves you when
the phone or the server is lost. You need both.

## Restore a deleted record

**Who may do this:** anyone who may delete that record.
**Phone-only workspace:** yes.

1. Open **Recycle bin** in the menu. It holds everything deleted in the
   workspace that you can see.
2. Search by name, or narrow it with **Record type** and **Deleted by**.
3. Choose **Restore**, or select several and restore them together.

Records that were deleted together with it come back too, and so do the links
other records had to it. A record that belongs to another deleted record
offers to restore both.

On a server, people and organisations that have not moved to the newer storage
are not in this list. Restore them on their own pages.

## How long records are kept

- **On a server:** 15 days, then they are removed for good.
- **In a phone-only workspace:** each record shows the day it is kept until.
  Nothing is removed until the app has told you that it will start, with at
  least 22 days to go.
- While a plugin is off, its deleted records are kept.

## Delete for good

**Who may do this:** `records.modify_all`. **Phone-only workspace:** yes, its
owner. On a phone that syncs with a server, use the web.

**Delete for good** and **Empty bin** first count what goes, linked records
included, and ask. The history goes too. It cannot be undone, but a backup made
earlier still holds the records.

## Backups

### In a phone-only workspace, on an iPhone

**Who may do this:** its owner. Each step asks for Face ID, Touch ID or the
device's passcode, so the device needs one.

::: warning Not on Android or a computer
On Android and on a computer, a local workspace cannot be backed up, exported or deleted from the app: if the device is lost, so is the workspace.
On Linux its key is kept only until you log out, or about three days where there is no login session, and the workspace is lost with it.
:::

1. Open the workspace and choose **Backups** in its bar.
2. The first time, make the **recovery key** and write it down. It is shown
   once: 32 letters and digits in eight groups of four. Keep it apart from the
   backups. Anyone with both can read them, and without it they cannot be
   restored.
3. Choose **Export a backup** to save one file now, or **Back up automatically
   to a folder**, such as one in iCloud Drive.

Automatic backups run when the workspace changed and is closed or goes to the
background. While it stays open they run at most once a day, and only after a
change. The newest five are kept.

**A new recovery key** opens only the backups made after it. The last backup
still needs the key you had when it was made. The app says so until there is a
backup under the new key: with automatic backups on, it makes one at once; with
them off, it reminds you straight away.

While automatic backups are off, the app also reminds you when it knows of no
backup, or when the last one is a week old. A backup dated ahead of the device's
clock does not count.

**iCloud Keychain** can keep the key too, if you turn it on. Your other Apple
devices can then restore without the recovery key. Keep the written key all the
same.

**Export as spreadsheets** makes files that anyone can read. They are not
encrypted and cannot be restored.

**To restore:** on the sign-in screen, choose **Restore from a backup**, pick
the file and enter the recovery key if asked. If the workspace is still on the device, delete it first.

What each device chooses for itself is not in a backup, so it is off after
restoring: automatic backups, reminders, the question when you arrive and the
lock screen. Turn them on again in **Backups** and in **Settings**. The themes
feature is off too: turn it on in **Features**.

::: warning Before you delete a workspace
Deleting removes it from the device for good. The app says when the last backup
was made. Backups stay where you saved them, but you need the recovery key to
restore one. If the last one was made under an earlier recovery key, the app says
that it needs that key, not your current one.
:::

### On a server

**Who may do this:** the server's operator. Members' phones are not a backup:
each holds only what its member may see. Follow
[Backup and restore](../operations/backup-restore.md), which also covers
checking a backup before you need it.
