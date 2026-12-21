# Formalys Compose kit

This kit installs a fresh Formalys 1.0 instance. It does not upgrade a 0.32
volume. If the image is pointed at 0.32 state, start-up refuses before any
write and names the volume.

## Settings

Copy `.env.example` to `.env` and set every identity value. There is no default
instance name, owner email or password.

| Variable | Meaning |
|---|---|
| `FORMALYS_INSTANCE` | Instance name |
| `FORMALYS_ENV` | `DEV`, `UAT` or `PROD` |
| `FORMALYS_ORIGIN` | HTTPS origin |
| `FORMALYS_SIGNIN_MODE` | `local`, `access` or `oidc` |
| `FORMALYS_OWNER_EMAIL` | Owner email |
| `FORMALYS_PASSWORD_FILE` | Local password file, or use `FORMALYS_SETUP_CODE=1` |
| `FORMALYS_ACCESS_ISSUER` / `FORMALYS_ACCESS_AUD` | Access mode |
| `FORMALYS_OIDC_ISSUER` / `FORMALYS_OIDC_CLIENT_ID` / `FORMALYS_OIDC_SECRET_FILE` | OIDC mode |

The Compose project and volume default to `formalys-<instance>`, so a new
instance does not reuse another volume.

## Operation

```bash
docker compose up -d --build --wait
```

Backup, verify-backup, recover and signed updates use the same entrypoint
commands as the Home launcher. Stop the service before backup, recover or
`update-apply`.
