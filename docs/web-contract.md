# Formalys 0.3 web contract

See [Records and app permissions](records.md) for the data and membership endpoints.

Synthetic loopback only. Run `formalys-web COMMAND DB INSTANCE ENV ORIGIN [ARGS...]`. ENV is DEV, UAT or PROD. ORIGIN is exactly https://demo.test:8443 or equivalent lowercase .test hostname and explicit nondefault unprivileged port. Distinct host per environment. Commands

- init creates an exclusive web database with inventory form.
- issue USER ROLE APP prints one 64 lowercase hex key to stdout. ROLE is designer, viewer or app-admin. One app per user. Reissue replaces key and invalidates sessions. In DEV, issuing a designer key for a new app also provisions its starter form.
- serve CERT_PEM KEY_PEM binds IPv4 127.0.0.1 on the ORIGIN port. Existing database only.

GET /, /app.js, /style.css, /records.css are public. No third-party resources, inline styles or scripts. Every API reply is JSON, errors have an error string. POST requires exact Origin, application/json and cookie except login. No client supplied actor or app.

- GET /api/context public returns {"env":"DEV","instance":"demo","origin":"https://demo.test:8443"}
- POST /api/login {"key":"..."} sets secure session cookie, returns {"ok":true}.
- POST /api/logout {} clears session.
- GET /api/form authenticated returns {"user":"alice","app":"inventory","editable":true,"can_write":true,"is_admin":false,"revision":1,"title":"Inventory","fields":[{"label":"Item","kind":"text","required":true}]}
- POST /api/form sends exactly {"revision":1,"title":"Inventory","fields":[{"label":"Item","kind":"text","required":true}]} and returns updated GET shape. Only DEV designer. 409 stale revision or field changes while records exist, 403 read-only or bad origin, 401 no session, 422 invalid. Trimmed nonempty title and unique labels up to 80 Unicode characters, no controls, 1–32 fields. Kinds text, number, date, checkbox. Total body limit 32 KiB.
- GET /api/audit authenticated returns latest 50 app events {"events":[{"at":UNIX_SECONDS,"user":"alice","action":"save","target":null,"revision":2,"ok":true}]} newest first.

Public page must let users sign in/out, see ENV and origin, add, edit, remove and reorder fields, preview and save, recover from stale revision without silent overwrite and display read-only forms. Do not store keys or sessions in JS storage.

The studio sends an additional X-Formalys-Scope header containing the previously displayed user/app pair. A mismatch returns 412 to protect a draft when another tab switches accounts. This optional precondition cannot grant access. The authenticated cookie always determines the actual user and app. The ninth concurrent login for one user revokes their oldest session. Field labels are compared case-insensitively for duplicates.
