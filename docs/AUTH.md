# Adding a login

Every request except `/healthz` and `/readyz` already passes through one `AccessPolicy` (`src/web/auth.rs`). Today
that is `AllowEveryone`. A test in `tests/web.rs` checks that a policy which refuses everyone protects every route,
so new routes added to the protected router are covered automatically.

## Steps for Auth0 or another OIDC provider

1. **Configuration.** Add `AuthMode::Oidc { issuer, client_id, client_secret, public_url }` in `src/config.rs`, read
   from `OIDC_ISSUER` and similar variables. Unknown modes already stop startup, so a typo can't leave the site open.
2. **Identity.** Add `Principal::User { subject, email }`. Handlers read it with `Extension<Principal>`.
3. **Policy.** Implement `AccessPolicy` for an `OidcPolicy` that checks a session cookie. Without a valid session,
   return 401 for `/api/` paths and a redirect to `/auth/login` for pages.
4. **Login routes.** Merge `/auth/login`, `/auth/callback` and `/auth/logout` in `web::router` next to the probes,
   outside the protected router. The `openidconnect` crate handles discovery and token validation. Use the
   authorization code flow with PKCE, and check `state` and `nonce`.
5. **Wiring.** Return the new policy from `access_policy` in `src/main.rs`.
6. **Front end.** In `static/app.js`, send the browser to `/auth/login` when the API answers 401.

Decide who may log in, too. By default an Auth0 tenant may let anyone sign up, so check an allow-list of emails or a
role claim as well as the login itself.

Session cookies should be `Secure`, `HttpOnly` and `SameSite=Lax`. TLS ends at Caddy or Cloudflare, so build
redirect addresses from the configured public URL and not from the request.
