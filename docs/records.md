# Records and app permissions in 0.3.0

The web sandbox remains local and synthetic. After verifying the origin, instance and ENV, opening a 0.2 web database upgrades it transactionally. Stop older servers and back up the database first. Never run older versions on upgraded files. The simulated CLI database stays separate.

## Contract

All routes inherit cookie authentication, app scope derived from the session, exact POST Origin, JSON, 32 KiB request limit and optional X-Formalys-Scope precondition. The studio sends the precondition. All users can read their app's records. Only DEV designers and DEV viewers granted editor access can mutate records. UAT and PROD are read-only. GET /api/form adds can_write (boolean) and is_admin (boolean).

- GET /api/records?page=1&q=term returns {records:[{id,version,values}],page,total,revision,can_write}. One-based pages of 20 rows, newest ID first. Optional literal substring search up to 100 characters. revision is the current form revision.
- POST /api/records with {op:"create",revision,values}, {op:"update",id,version,revision,values} or {op:"delete",id,version,revision}. Returns {ok:true,id,version}. Row version starts at 1 and increases on update. Delete is permanent. Stale form or row returns 409, missing or foreign row 404, forbidden 403, validation error 422. Strict keys, no client app or actor.
- values is an array in saved field order with one typed value per field. Use null for optional blanks. Text is nonblank, free of controls, at most 500 Unicode characters. Number is a finite JSON number. Date is a real Gregorian YYYY-MM-DD, years 0001–9999. Checkbox is boolean and required means true. Field definitions are locked while rows exist, but title edits are allowed. Conflicting structural changes return 409.
- Offline issue USER app-admin APP assigns an app administrator for an existing app. An administrator may only manage data editing for existing viewers of that app in DEV. The role conveys no record or design writes. Reissuing any key resets that user's supplemental privileges and sessions.
- GET /api/members for app administrators returns {members:[{user,role,editor}],manageable}. POST /api/members {user,editor:boolean} grants or revokes data editing and returns {ok:true}. No self, designer, admin or foreign target. Authorization is rechecked on each operation, including active sessions.

Wrap JSON examples above in standard JSON quotes when sending requests. Activity logs show mutation outcomes without submitted field values.
