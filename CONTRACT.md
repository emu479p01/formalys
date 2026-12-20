# DEV sandbox interface

Local CLI positional arguments
`formalys DB INSTANCE HTTPS_URL ACTOR COMMAND APP [ARGS...]`
Identifiers match [a-z][a-z0-9_-]{0,47}. HTTPS_URL is https:// plus lowercase ASCII DNS labels ending in .test, without port, credentials, slash or path. Database bound at init to DEV, instance and URL. These rules apply to the CLI simulator only; the web binary (`formalys-web`) accepts a wider origin grammar with optional ports, documented in docs/web-contract.md.
Commands
- operator init system (new DB only)
- operator create APP ADMIN (first revision 0)
- ADMIN grant APP USER (app member only, never self)
- ADMIN or app member access APP (own effective role and revision)
- deployer preview APP FILE (prints token as sole stdout line)
- deployer apply APP FILE TOKEN (recheck exact bytes, app and revision)
- deployer rollback APP EXPECTED_REV (one step to previous deployed artifact, new revision)
- auditor audit APP (one JSON object per line, including rejected commands)
Operator, deployer and auditor are reserved simulated identities. All normal replies stdout, errors stderr with failure exit, always show DEV, instance, domain on stderr. Package JSON has exactly schema (integer 1), app (identifier), version (positive integer up to 2147483647), title (1–80 trimmed non-control chars). Max 16384 bytes. Versions increase strictly even after rollback. No external side effects.
Rust interface in src/store.rs
`Store::open(db: &std::path::Path, instance: &str, url: &str, init: bool) -> Result<Self,String>`
`store.execute(&mut self, actor: &str, command: &str, app: &str, args: &[String], package: Option<&[u8]>) -> Result<String,String>`
CLI handles init actor/app/arity check and bounded file IO (FILE stays args[0]). All other policy, validation, JSON, audit and storage in store. Never log file paths, tokens or package bodies.

Audit scope starts after opening an existing database and validating actor and app identifiers. Unknown actions are recorded as `unknown` to avoid echoing untrusted input. Audit returns preceding events as JSON lines with boolean `ok` and revision numbers `before` and `after`. Invalid identifiers, bootstrap failures and incomplete invocations are outside this boundary.

The app name `system` is reserved for bootstrap events. Rollback requires the current revision number. At revision 2 rollback restores revision 1 as revision 3. A second rollback with expected revision 3 restores the artifact from revision 2 as revision 4. Neither operation lowers the highest accepted package version.
