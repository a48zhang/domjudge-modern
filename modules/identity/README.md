# Identity

The top-level Axum application constructs `Identity`, merges `Identity::router()`, and installs `authenticate` once around the assembled routes. Handlers receive `Extension<AuthContext>` and authorize their own actions with the typed `Role` values. On trusted direct LANs, use `into_make_service_with_connect_info::<SocketAddr>()`; a proxied deployment must resolve trusted client identity at ingress before enabling IP rules.

First installation can invoke `bootstrap_admin` with a one-time initial username and password. The initialization claim and account creation are atomic. The initial user has the `admin` and `jury` roles.

| Method and path under `/api/identity` | Access |
| --- | --- |
| `POST /login`, `POST /ip-login`, `POST /register` | Credential or configured registration/IP-login policy |
| `GET /me`, `GET /settings` | Public |
| `PUT /settings`, `GET /users`, `POST /users/batch` | Admin |
| `PUT /users/{id}`, `PATCH /users/{id}/enabled`, `PUT /users/{id}/password` | Admin |
| `PUT /password` | Current account, current password and self-service setting |
| `POST /tokens` | Current account via JWT or Basic, scopes limited to its own roles |
| `DELETE /tokens/{id}` | Token owner |
| `GET /audit?before=&limit=` | Admin |

The team roster importer obtains an Admin provisioner via `Identity::roster_provisioner`. It prepares the passwords before opening a transaction, then uses the same identity account creation and audit write as the identity endpoints. The roster transaction also binds the teams, so both writes commit together. Audit data excludes passwords and raw API tokens. New random passwords are returned on creation.

Public boundary tests run with `cargo test -p identity`. Run the PostgreSQL-backed API acceptance with a fresh isolated DB:

```sh
IDENTITY_TEST_DATABASE_URL=postgresql://localhost/identity_test cargo test -p identity --test http -- --ignored
```
