# Commands

[Documentation index](README.md)

A quick reference for running an instance. For the steps around a command, follow the link in each section. Words in capitals, such as `VERSION`, are values you fill in.

## Contents

- [How to run a command](#how-to-run-a-command)
- [Run the service](#run-the-service)
- [Owner and address](#owner-and-address)
- [Backups and keys](#backups-and-keys)
- [Updates](#updates)
- [Other commands](#other-commands)

## How to run a command

| Kit | Form | Where |
|---|---|---|
| Home | `./formalys-home COMMAND` | The unpacked kit folder, with `FORMALYS_HOME` set to your data folder |
| Compose | `docker compose run --rm --no-deps formalys COMMAND` | The folder that holds `compose.yaml` and `.env` |

The tables below give the `COMMAND` part. In the **Service** column, **Stopped** means that you stop the service first and start it again afterwards, **Any** also works while it runs, and **New instance** needs an empty data folder or volume.

With Compose, a file you pass to a command must be in a folder mounted into the container. The [Compose guide](../deploy/compose/README.md) shows the mounts.

## Run the service

| Task | Home | Compose |
|---|---|---|
| Set up a new instance | `./formalys-home init` | Fill in `.env`; the first start sets it up |
| Start | `./formalys-home start` | `docker compose up -d --wait` |
| Stop | `./formalys-home stop` | `docker compose stop formalys` |
| Show the status | `./formalys-home status` | `docker compose ps` |
| Read the logs | Files in `$FORMALYS_HOME/log/` | `docker compose logs formalys` |

The first start of a Compose kit that you build yourself also needs `--build`. See the [Home](../deploy/home/README.md#start-your-instance) or [Compose](../deploy/compose/README.md#start-your-instance) guide.

## Owner and address

| Task | Command | Service |
|---|---|---|
| Print a new one-time setup code for the first owner | `setup-code` | Stopped |
| Make an email address the owner again, clear login locks and end sessions. The password stays the same | `recover-owner EMAIL` | Stopped |
| Change the HTTPS address | `move-origin NEW` | Stopped |

Read [Moving the origin](public-access.md#moving-the-origin) before you change the address. With Compose, change `FORMALYS_ORIGIN` in `.env` too.

## Backups and keys

A Master Admin can also create, verify and download backups in **Settings → Backups**, and the primary owner can restore them. Restoring there needs the same permission as [browser updates](#updates).

| Task | Command | Service |
|---|---|---|
| Create a backup | `backup` | Stopped |
| Check a backup | `verify-backup BACKUP_NAME` | Stopped |
| Prepare a checked copy without changing live data | `recover BACKUP_NAME` | Stopped |
| Export the encryption keys | `key-export --file PATH` | Stopped |
| Load the keys on a new machine | `key-import PATH` | New instance |
| Restore a backup on a new machine | `restore BACKUP_PATH` | New instance |

A backup never contains the keys. Without them it cannot be restored on another machine. See [Backups and restore](backups.md).

## Updates

The primary owner can also update and roll back in **Settings → Updates**, after you run `update-operator grant` once on the server.

| Task | Command | Service |
|---|---|---|
| List the installed versions | `versions` | Any |
| Check for a newer release | `update-check` | Any |
| Download a release | `update-fetch VERSION` | Any |
| Use a downloaded update file | `update-fetch --file PATH` | Any |
| Delete a downloaded version that is not in use | `update-delete VERSION` | Any |
| Switch to a downloaded version | `update-apply VERSION` | Stopped |
| Go back to the previous version | `rollback` | Stopped |
| Allow updates from the browser | `update-operator grant` | Any |
| Stop allowing them | `update-operator revoke` | Any |

If the update changed the database schema, `rollback` needs `--restore-backup`, and records written after the update are lost.

Read the [upgrade notes](upgrades.md) of the version before you apply it.

## Other commands

- Build and package Formalys: [Build from source](install.md#build-from-source)
- Run the checks: [Testing](testing.md)
- Publish a version: [Releasing](releasing.md)
- Use the old command-line sandbox: [CLI sandbox](cli.md)
