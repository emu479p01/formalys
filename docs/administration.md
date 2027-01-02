# Administration

[Documentation index](README.md)

Who may manage an instance, how to let someone change an app, how to give a program access to views, and how to remove an app.

## Contents

- [Primary owner and Master Admins](#primary-owner-and-master-admins)
- [App Admin](#app-admin)
- [Invites](#invites)
- [View tokens](#view-tokens)
- [Function tokens](#function-tokens)
- [Disk space of deleted files](#disk-space-of-deleted-files)
- [Application versions](#application-versions)
- [Delete a staged version](#delete-a-staged-version)
- [Remove an application](#remove-an-application)

## Primary owner and Master Admins

An instance has one **primary owner** and can have more **Master Admins**.

| | Primary owner | Master Admin | App Admin |
|---|---|---|---|
| All apps, records, accounts, settings and backups | Yes | Yes | No |
| Remove an application | Yes | Yes | No |
| Install updates and restore a backup in the browser | Yes | No | No |
| Use Claude Code on the server | Yes | No | No |
| Add or remove Master Admins | Yes | No | No |
| Transfer primary ownership | Yes | No | No |

> [!IMPORTANT]
> Give this right only to people you trust completely. A Master Admin can download backups and change the sign-in settings.

**Add one:** in **Settings → Users**, open the person's account and select **Make Master Admin**. Type the email address and confirm with your password. The person is signed out and signs in again.

**Remove one:** select **Remove Master Admin** on the same page. It takes effect at once: sessions, AI tokens, view tokens and pending invites of that person end. The roles and applications given to the account stay.

The Users page does not edit, reset, disable or delete a Master Admin account. Remove the Master Admin right first.

**Transfer primary ownership** is in **Settings → Instance**. The former primary owner becomes an ordinary account, and the new one can make that person a Master Admin again. After a transfer, run `update-operator grant` on the server again to allow updates in the browser.

If the primary owner cannot sign in, use [`recover-owner`](commands.md#owner-and-address) on the server.

## App Admin

An App Admin can open one application and use all of its data. **Can change the application** is a separate option next to it and is off by default. It is switched off again when you take App Admin away. Someone with the option can also:

- Change the application in the Designer, in DEV only. Code, roles and permissions still need a Master Admin.
- Export the application, read its structure and create AI tokens for it.
- In UAT and PROD, import a package of that application if it changes no code, permissions or application identity.

## Invites

An invite is valid for 7 days. **Cancel invite** in **Settings → Invites** ends a pending one, and its link stops working.

## View tokens

A view token lets another program read views without signing in. Only a Master Admin manages tokens, in **Settings → View Tokens**.

- **Create token:** give it a name, choose up to 100 views and an expiry: 30, 90 (default) or 365 days, a date, or none. The server may ask for your password first. The secret is shown once, so copy it then. The program sends it as `Authorization: Bearer <secret>` to `/api/views/<name>/data`.
- A token reads with the rights of the account that created it.
- For a program behind Cloudflare Access, see [API access](api-access.md#behind-cloudflare-access).
- **Revoke:** the token stops working at once. The list keeps it as revoked.

## Function tokens

A function token lets another system run chosen functions without signing in. Only a Master Admin manages tokens, in **Settings → Function Tokens**.

- **Create token:** give it a name, choose up to 100 functions, the account it runs as and an expiry. The secret is shown once.
- **Runs as:** an account that is not a Master Admin, or yourself. The functions run with the present rights of that account, and records show it as their author. Prefer a separate account for each outside system. A token that runs as yourself has full rights inside its functions.
- **It ends** when you revoke it, when it expires, when either account is disabled, or when its creator is no longer a Master Admin.
- How a program uses it: [API access](api-access.md#run-a-function).

## Disk space of deleted files

A file that no record or archived document uses is kept for 30 days, so that an earlier copy of the database can still use it. The server then deletes it. It does this shortly after it starts and once a day, and not while a backup or a restore runs. It also deletes files older than 30 days that the database does not know, for example after the server stopped in the middle of a removal. Files that the database saved before the last update still names are kept, also when an application is removed, so that a rollback which restores it finds them. Backups keep their own copies.

## Application versions

Whoever makes an application can give each of its models a version, such as `1.4.0` or `2.0.0-rc.1`, in the Designer. Packages carry it.

- **Settings → Applications** shows the version of the application, which is the version of its base model, and the version of each customization on top.
- **Importing a package** shows the installed version beside the one in the package. An older package needs an extra confirmation.
- A model without a version shows **Not set**. Importing a package without a version over one that has a version clears it.

## Delete a staged version

The primary owner can delete a downloaded release in **Settings → Updates**: choose it under **Staged version** and select **Delete**. The running version, the previous one, the highest version that has run and the one that came with the image or kit stay. If there is no **Delete** button, replace the image or kit on the server with 1.13.0 or later once. An update from the browser does not replace it.

## Remove an application

Use **Settings → Applications → Remove…**. It works in DEV, UAT and PROD, one instance at a time. Deleting an app in the Designer works only in DEV and leaves its tables behind.

1. Check the list of tables, records, fields, data entities, files and people with access, and what stays.
2. If something stands in the way, the page lists it and stops:
   - Another application depends on this one or refers to its records.
   - An import or archive run is still working on its data.
   - Archived documents mix its data with that of another application, so removing it would lose or break them.
3. Type the application name and confirm with your password.
4. Formalys makes and checks a backup, and then removes the application. If the backup fails, nothing is removed. The backup must be at most 15 minutes old when the removal starts.

**What goes:** the application and its tables, records, history, files, access, menus and AI settings. Its archived documents go too, except the ones under **Stays**. Fields it added to tables of other applications go too, with their values, unless another application or the base table once had the same field. The audit log stays. Attached files can no longer be opened. Their disk space is freed later, as described below.

**Deleted earlier:** a field of another application's table, or a data entity, that this application added and then deleted in the Designer. It goes too when the stored change history proves that only this application defined it. For a data entity, its archive policy, jobs and archived documents go. A document that holds records of another application is never deleted.

**Stays:** a column that no current definition describes, or an archived document, whose owner the history cannot prove. The page lists them with the number of records. This happens when another application or the base table used the same name, when the column was not made through Formalys, when a remaining archived document still names the field, or when a change in the history can no longer be read, for example an assistant change whose proposal was removed. Its values can come back if you import the same application again.

**Older archived documents:** documents archived before 1.5.0 do not record the table of their main record. Such a document goes only when the stored change history is complete and shows all of this: only this application ever defined the data entity and the tables in the document, the entity always had the same main table, and the document still fits that table. Every other one stays, with its files, and does not stop the removal. The page lists it under what stays. It remains in the archive, but you may not be able to restore it once the application is gone. The one exception: a document of another application's table that names a field this application added to that table stops the removal, because it could not be restored without the field.

**Not detected for certain:** code in another application that reads the removed tables. The page lists code that mentions them. That code fails when it runs.

**To bring it back,** the primary owner [restores the backup](backups.md#restore-this-instance-in-the-browser). This returns the whole instance to that moment, so later changes in other applications are lost.

To delete only the records and keep the application, use **Settings → Data → Delete all data**.
