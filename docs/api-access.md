# API access for programs

[Documentation index](README.md)

A program can read views with a view token, run functions with a function token, or work on app designs with an AI token. None needs a browser sign-in. This page also shows how to let such a program through Cloudflare Access without opening the instance to everybody.

## Contents

- [Which token for what](#which-token-for-what)
- [Read a view](#read-a-view)
- [Run a function](#run-a-function)
- [Behind Cloudflare Access](#behind-cloudflare-access)
- [Tell who refused a request](#tell-who-refused-a-request)
- [Try it with Postman](#try-it-with-postman)
- [Store, replace and end credentials](#store-replace-and-end-credentials)

## Which token for what

| Token | Created in | Paths | Can write |
|---|---|---|---|
| View token | **Settings → View Tokens** (Master Admin) | `/api/views/<name>/schema`, `/data` and `/export` | No |
| Function token | **Settings → Function Tokens** (Master Admin) | `/api/v1/functions` | What the chosen functions do |
| AI token | **AI tools** in your account | `/mcp` and `/api/v1/ai/*` | Only proposals in DEV, which a person reviews |

Only a function token can change business records, and only through the functions chosen for it. The kinds are not interchangeable. See [View tokens](administration.md#view-tokens) and [AI tools](ai-tools.md).

## Read a view

```bash
curl -sS https://forms.example.com/api/views/open_orders/data \
  -H "Authorization: Bearer $FORMALYS_VIEW_TOKEN"
```

The answer is JSON. A view may need parameters: `GET /api/views/<name>/schema` lists them. Send each required one as `param.<name>=<value>` in the address of `/data` and `/export`; without it the answer is `422`.

The token reads only the views chosen for it, with the present rights of the account that created it.

## Run a function

A Master Admin creates the token: a name, the functions it may run, the account it runs as, and an optional expiry. The secret is shown once. For each outside system, use one token and a separate account with only the roles it needs. Records then show which system wrote them.

**1. Ask what a function takes**

```bash
curl -sS https://forms.example.com/api/v1/functions/SALES_Reject \
  -H "Authorization: Bearer $FORMALYS_FUNCTION_TOKEN"
```

The answer names the parameters with their types, the record table and the query. `GET /api/v1/functions` lists the functions of the token.

**2. Run it**

```bash
curl -sS https://forms.example.com/api/v1/functions/SALES_Reject \
  -H "Authorization: Bearer $FORMALYS_FUNCTION_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"recordId": 42, "reason": "Budget used up"}'
```

A function with a query also takes `{"query": {"filters": [{"field": "status", "op": "=", "value": 1}]}}`. Without `query`, its own filters that have a value apply. Locked filters always apply.

| Answer | Meaning |
|---|---|
| `200` | The function ran. The body is what it returned |
| `400` | The `Idempotency-Key` is not 1 to 200 visible ASCII characters (code `invalid_idempotency_key`), or the body is not valid JSON |
| `401` | Token missing, wrong, expired or revoked |
| `404` | The token or its account may not run this function, or it does not exist |
| `409` | Code `key_in_progress`: a call with this key has started and has no stored answer. Code `answer_not_stored`: it ran, but its answer was too large to keep. In both cases check the outcome; the function is not run again |
| `415` | The body came without `Content-Type: application/json` |
| `422` | A value was refused, or the function refused the work. `error` says why. A transactional function saved nothing; an async function keeps the transactions it had finished. Code `key_reused`: the key was used with other arguments |
| `429` | Too many calls. Wait for the seconds in `Retry-After` |

- **Limits:** one call at a time and 120 calls a minute for each token, and two calls at a time for all tokens of the instance together.
- **`429`:** the code `rate_limit` means that this token is over its own limit. `busy` means that calls of other tokens are using both places. Wait for `Retry-After` in both cases. An async function may keep its place for about a minute.
- **Not possible:** functions that take images.

**3. Send a call again safely**

A call without an answer may still have run. To send it again without running it twice, give each piece of work its own key, such as an order number or a random UUID, and send it with the first call and with every repeat:

```bash
curl -sS https://forms.example.com/api/v1/functions/SALES_Reject \
  -H "Authorization: Bearer $FORMALYS_FUNCTION_TOKEN" \
  -H "Content-Type: application/json" \
  -H "Idempotency-Key: reject-42-7c1d" \
  -d '{"recordId": 42, "reason": "Budget used up"}'
```

- The key is 1 to 200 visible ASCII characters, without spaces. It counts for one token and one function.
- For 24 hours, the same key with the same arguments gets the stored status and body, with the header `Idempotent-Replayed: true`. The function does not run. The order of the keys in the JSON does not matter. After 24 hours the key is forgotten and runs again. A key whose call has no known end is not forgotten.
- The token and the right to run the function are checked before a stored answer is returned, and the call counts against the limits. The answer itself is the one of the first call, also when the rights of the account to some records have changed since.
- **Transactional function:** the answer is stored together with the work. A call that fails stores nothing, so the key can be used again.
- **Async function:** the key is marked before the function starts, and the answer is stored when it ends, also when it failed, since parts may be saved. While it runs, or when the server stopped in between, the same key gets `409` with `key_in_progress`. A call that was refused before the function started stores nothing.
- A stored answer holds up to 256 KiB. A larger one reaches the first caller, and a repeat gets `409` with `answer_not_stored`.
- Formalys keeps hashes of the key and of the arguments, never the values. The stored answer is kept in the database, and so also in a backup made during that time. Do not let a function return secrets it was given.

Without the header, Formalys does not recognise a repeated call.

## Behind Cloudflare Access

**Status: tested for views** on 2026-12-29, with Formalys behind a real Access application: a program with both credentials reads a view, and requests without a service token, with a wrong one or without a matching policy stop at Access. Not tested: function tokens and AI tokens through Access, and expired credentials.

Access checks a request before it reaches Formalys. It does not know Formalys tokens, so it sends a program that has only a Formalys token to its sign-in page. The program needs two credentials, one for each layer:

| Layer | Credential | Headers | Decides |
|---|---|---|---|
| Cloudflare Access | Service token | `CF-Access-Client-Id`, `CF-Access-Client-Secret` | Whether the request may reach Formalys |
| Formalys | View token, function token or AI token | `Authorization: Bearer <secret>` | What the request may read, run or propose |

Neither replaces the other. A service token gives no rights in Formalys.

**1. Create a service token** in the Cloudflare dashboard, one for each program, with an end date. [Cloudflare service tokens](https://developers.cloudflare.com/cloudflare-one/access-controls/service-credentials/service-tokens/)

**2. Allow it with a Service Auth policy.** The place depends on the path:

- **Views:** add a policy with the action **Service Auth**, which includes only this service token, to the Access application that already protects the hostname. Keep its **Allow** policy for people. A service token in an **Allow** policy does not work. Do not make a separate Access application for `/api/views/*`: signed-in people use the same path for charts, a more specific application does not inherit the policies of the hostname, and Formalys accepts Access sign-ins for one application only.
- **Functions:** `/api/v1/functions/*` is not used by the browser, so it can have its own Access application with only the Service Auth policy.
- **AI tools:** `/mcp` and `/api/v1/ai/*` are not used by the browser, so they can have their own Access application with only the Service Auth policy. See [AI tools](ai-tools.md#cloudflare-access).

Check that the policy is in the list of the application and save the application. A policy that was created but not assigned has no effect: Access then answers `403`.

With the policy for views, the service token passes the gate for the whole hostname. Formalys still asks for its own sign-in on every other screen and API, and the service token cannot be used to sign in. Give it only to programs you trust to reach the sign-in page.

**3. Send both credentials.**

```bash
curl -sS https://forms.example.com/api/views/open_orders/data \
  -H "CF-Access-Client-Id: $CF_ACCESS_CLIENT_ID" \
  -H "CF-Access-Client-Secret: $CF_ACCESS_CLIENT_SECRET" \
  -H "Authorization: Bearer $FORMALYS_VIEW_TOKEN"
```

Do not set Access to read the service token from the `Authorization` header. Formalys needs that header.

Do not turn Access off, use a **Bypass** policy for views or publish the server's own address to make a program work.

## Tell who refused a request

Do not follow redirects, and check the status and `Content-Type` before you read the body as JSON.

| Answer | Who refused | What to check |
|---|---|---|
| Redirect to `cloudflareaccess.com` | Cloudflare Access | The service token headers are missing. Without strict service token authentication, also any case of the next two rows |
| `401` with an HTML page | Cloudflare Access | Service token wrong, expired or turned off |
| `403` with an HTML page | Cloudflare Access | Service token known, but no Service Auth policy of this application allows it |
| `401` with JSON, code `unauthenticated` | Formalys | Formalys token missing, wrong, expired or revoked |
| `404` with JSON | Formalys | The view or function does not exist, or the token or its account may not use it |
| `403` with JSON | Formalys | The action is not allowed, or the request came with another `Host` than the instance's own |

`/mcp` answers a refused tool call as MCP does: status `200` with `"isError": true` in the result. Check that field as well.

[Strict service token authentication](https://developers.cloudflare.com/cloudflare-one/access-controls/service-credentials/service-tokens/#strict-service-token-authentication) is a setting of the Cloudflare organization. With it, Access answers a program with `401` or `403` and not with its sign-in page.

Both layers use `401` and `403`, so the `Content-Type` tells them apart: HTML comes from Access, JSON from Formalys.

Asking again with the same credentials does not help in any of these cases.

## Try it with Postman

Import [Formalys API Starter](postman/formalys-api-starter.postman_collection.json) into Postman. It is one file with empty variables, and it needs no environment. If an older Formalys environment is still selected, switch to **No environment**: its values win over those of the collection.

1. Open the **Variables** tab of the collection and set `baseUrl` to the address of your instance, without a slash at the end.
2. Behind Cloudflare Access, set `cfClientId` and `cfClientSecret`. Leave both empty without it.
3. Run **1. Connection** first. It needs no Formalys credential. If Access stops the request, the test result says why.
4. Fill in the values for the part you need:

| Folder | Variables | Changes data |
|---|---|---|
| **2. Views** | `viewToken`, `viewName` | No |
| **3. Functions** | `functionToken`, `functionName` | **Run a function** runs the real function |
| **4. Records** (optional) | `email`, `password`, `table` | Creates, changes and deletes a real record |

Use a test instance for folders 3 and 4, and do not run the whole collection at once on a live one. The records folder signs in with an email and a password, not with a token.

The values are saved in the collection. Remove them before you share or export it.

## Store, replace and end credentials

- Keep both credentials in the secret store of the program, never in a URL, a repository or a log.
- Give each program its own pair, so you can end one without the others.
- Each has its own end date; a view or function token can also be made without one. Note the earlier date.
- **Replace a view or function token:** create the new one, change the program, check that it works, then revoke the old one.
- **Leaked:** revoke the Formalys token and the Cloudflare service token. Ending only one leaves the other valid.
