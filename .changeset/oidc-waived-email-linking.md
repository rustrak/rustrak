---
"@rustrak/server": minor
---

OIDC account linking now honours an explicitly waived email verification.

Setting `OIDC_REQUIRE_EMAIL_VERIFIED=false` on purpose is the operator vouching
for the provider's own policy, so `OIDC_LINK_EXISTING_ACCOUNTS=true` can now
attach an SSO identity to an existing account without the one-time password
prompt, even when the provider never sends `email_verified` (Cloudflare Access,
for example). The default still requires the claim, an existing account whose
own email was never verified is still never linked this way, and Rustrak logs a
startup warning when the waiver is in effect.
