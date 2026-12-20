---
"@rustrak/server": patch
---

Two security fixes. The HTTP cron check-in endpoint refuses a body past 100 KiB once decoded, so a small compressed request can no longer exhaust the server's memory (GHSA-q943-xpvh-m49v, reported by @boy00720). An account created by accepting an invitation is never linked to an SSO identity on the provider's word: SSO asks for its password first, whatever `OIDC_LINK_EXISTING_ACCOUNTS` says, and a migration applies the same to accounts already created from an invitation (GHSA-mww7-2jq3-3v5p, reported by Adam Palmer of CWA Security, @adam-palmer1).
