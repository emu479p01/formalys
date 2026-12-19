# DEV sandbox interface

Local CLI positional arguments
`formalys DB INSTANCE HTTPS_URL ACTOR COMMAND APP [ARGS...]`
Identifiers match [a-z][a-z0-9_-]{0,47}. HTTPS_URL is https:// plus lowercase ASCII DNS labels ending in .test, without port, credentials, slash or path. Database bound at init to DEV, instance and URL.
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
