# Connect AI tools to Formalys

## Create a token

Sign in with your password and open **AI Tools** in your account. Create a token within five minutes of signing in. Select the apps and scopes the tool needs, then set the expiry. The default is 30 days and the maximum is 365 days. Each person can have up to 20 active tokens.

Copy the token and store it in your local secret manager. Formalys displays the token once and stores its digest. Give each client its own token so you can revoke one connection independently.

| Scope | What the client can do |
| --- | --- |
| `inspect` | Read capabilities, JSON schemas and metadata artifacts for the selected apps. Use the workspace revision as the change set’s `baseRevision`. |
| `validate` | Preview a change set in DEV without saving a proposal. |
| `propose` | Submit a change set for human review in DEV and check the status of proposals submitted by the same token. |

Metadata may include app structure and executable source in the selected apps. Tokens have no access to business records or stored secrets. They cannot approve proposals, apply changes or use browser APIs. Each request uses the intersection of the token’s scopes and apps with the creator’s current Customize rights. This includes tokens created by a Master Admin.

Review proposals in **Designer → AI Proposals**. A reviewer needs Customize on every affected app. Executable and other owner-only changes require the Master Admin. If an affected app changes after submission, submit a fresh proposal.

## Claude Code

Set `FORMALYS_AI_TOKEN` in the environment from which you launch Claude Code. Put this entry in the project’s `.mcp.json`. Replace the example hostname with the HTTPS hostname for your instance.

```json
{
  "mcpServers": {
    "formalys": {
      "type": "http",
      "url": "https://forms.example.com/mcp",
      "headers": {
        "Authorization": "Bearer ${FORMALYS_AI_TOKEN}"
      }
    }
  }
}
```

Approve the configured server if Claude Code prompts. Use `/mcp` to check the connection. The configuration references the environment variable, so the token stays out of the project file. [Claude Code MCP configuration](https://code.claude.com/docs/en/mcp#environment-variable-expansion-in-mcpjson)

## Codex

Set `FORMALYS_AI_TOKEN` in the environment that runs Codex. Add this entry to your Codex `config.toml`, restart Codex and check the connection with `/mcp`.

```toml
[mcp_servers.formalys]
url = "https://forms.example.com/mcp"
bearer_token_env_var = "FORMALYS_AI_TOKEN"
```

Formalys uses Streamable HTTP with JSON responses. [Codex MCP configuration](https://developers.openai.com/codex/mcp)

## Cloudflare Access

A browser sign-in policy can redirect or reject MCP and API clients before they reach Formalys. Apply a **Service Auth** policy to more-specific Access application paths for `/mcp` and `/api/v1/ai/*`. Select a dedicated Cloudflare service token. Send its credentials as `CF-Access-Client-Id` and `CF-Access-Client-Secret` and keep `Authorization: Bearer …` for the separate Formalys token. [Cloudflare application paths](https://developers.cloudflare.com/cloudflare-one/access-controls/policies/app-paths/) · [Cloudflare service tokens](https://developers.cloudflare.com/cloudflare-one/access-controls/service-credentials/service-tokens/)

In Claude Code, add these two additional entries to the server’s `headers` object.

```json
"CF-Access-Client-Id": "${CF_ACCESS_CLIENT_ID}",
"CF-Access-Client-Secret": "${CF_ACCESS_CLIENT_SECRET}"
```

In Codex, add this setting under the same `[mcp_servers.formalys]` section.

```toml
env_http_headers = { "CF-Access-Client-Id" = "CF_ACCESS_CLIENT_ID", "CF-Access-Client-Secret" = "CF_ACCESS_CLIENT_SECRET" }
```

If a client cannot send service-token headers, a path-specific **Bypass** policy for just `/mcp` and `/api/v1/ai/*` lets it reach Formalys. This removes Cloudflare Access authentication and its access logs for those paths. The endpoints become reachable from the internet and rely on Formalys bearer authentication. Keep the rest of the instance behind the browser sign-in policy and verify the path matches with an unsigned request before distributing credentials. [Cloudflare Access policy actions](https://developers.cloudflare.com/cloudflare-one/access-controls/policies/#bypass)

## Revoke a token

Open **AI Tools**, find the token and select **Revoke**. The next request using that token is refused. If the token was exposed, also remove it from the client’s environment before issuing a replacement.

Pending proposals show the affected artifacts with their previous and proposed metadata, including artifacts removed with an app or model. The inbox derives these values from the current workspace and applies the designer's redaction rules. Reviewers can see changes to settings such as a function's execution mode even when its code stays the same.
