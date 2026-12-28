# Administration

[Documentation index](README.md)

Who may manage an instance, how to let someone change an app, and how to remove an app.

## Contents

- [Primary owner and Master Admins](#primary-owner-and-master-admins)
- [App Admin](#app-admin)
- [Invites](#invites)
- [Remove an application](#remove-an-application)

## Primary owner and Master Admins

An instance has one **primary owner** and can have more **Master Admins**.

| | Primary owner | Master Admin | App Admin |
|---|---|---|---|
| All apps, records, accounts, settings and backups | Yes | Yes | No |
| Remove an application | Yes | Yes | No |
| Install updates and restore a backup in the browser | Yes | No | No |
| Add or remove Master Admins | Yes | No | No |
| Transfer primary ownership | Yes | No | No |

> [!IMPORTANT]
> Give this right only to people you trust completely. A Master Admin can download backups and change the sign-in settings.

**Add one:** in **Settings → Users**, open the person's account and select **Make Master Admin**. Type the email address and confirm with your password. The person is signed out and signs in again.

**Remove one:** select **Remove Master Admin** on the same page. It takes effect at once: sessions, AI tokens, view tokens and pending invites of that person end. The roles and applications given to the account stay.

A Master Admin account cannot be edited, reset, disabled or deleted. Remove the Master Admin right first.

**Transfer primary ownership** is in **Settings → Instance**. The former primary owner becomes an ordinary account, and the new one can make that person a Master Admin again. After a transfer, run `update-operator grant` on the server again to allow updates in the browser.

If the primary owner cannot sign in, use [`recover-owner`](commands.md#owner-and-address) on the server.

## App Admin

An App Admin can open one application and use all of its data. **Can change the application** is a separate option next to it and is off by default. Someone with the option can also:

- Change the application in the Designer, in DEV only. Code, roles and permissions still need a Master Admin.
- Export the application, read its structure and create AI tokens for it.
- In UAT and PROD, import a package of that application if it changes no code, permissions or application identity.

## Invites

An invite is valid for 7 days. **Cancel invite** in **Settings → Invites** ends a pending one, and its link stops working.

## Remove an application

Use **Settings → Applications → Remove…**. It works in DEV, UAT and PROD, one instance at a time. Deleting an app in the Designer works only in DEV and leaves its tables behind.

1. Check the list of tables, records, files and people with access.
2. If another application depends on this one, the page names it and stops. Change or remove that application first.
3. Type the application name and confirm with your password.
4. Formalys makes and checks a backup, and then removes the application. If the backup fails, nothing is removed. The backup must be at most 15 minutes old when the removal starts.

**What goes:** the application and its tables, records, history, files, archived documents, access, menus and AI settings. Fields it added to tables of other applications go too, with their values. The audit log stays.

**Not detected for certain:** code in another application that reads the removed tables. The page lists code that mentions them. That code fails when it runs.

**To bring it back,** the primary owner [restores the backup](backups.md#restore-this-instance-in-the-browser). This returns the whole instance to that moment, so later changes in other applications are lost.

To delete only the records and keep the application, use **Settings → Data → Delete all data**.
