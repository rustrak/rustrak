# Security policy

## Supported versions

Only the latest release of Rustrak receives security fixes. A fix ships as a
new release, and the upgrade path is always to move to it.

## Reporting a vulnerability

Please do not open a public issue, discussion or pull request for a security
problem.

Report it privately through GitHub instead:
[**Report a vulnerability**](https://github.com/rustrak/rustrak/security/advisories/new).
The report is visible only to you and the maintainers.

This covers everything in this repository (the server, the dashboard, the
TypeScript client, the plugin host and CLI) and the official plugins in
[rustrak/plugins](https://github.com/rustrak/plugins).

A report is easier to confirm when it includes:

- The version or commit you tested.
- The configuration it needs, if it is not the default: environment variables,
  database backend, roles and permissions of the accounts involved.
- Step-by-step instructions to reproduce it, or a proof of concept.
- What an attacker gains, and what access they need to begin with.
- Whether you used an automated tool or an AI model to find or write it.

## What to expect

- An answer within 72 hours saying the report was received.
- A verdict once we have reproduced it: confirmed, with the severity we assign,
  or declined, with the reason.
- For a confirmed vulnerability, a fix in a new release and a public
  [security advisory](https://github.com/rustrak/rustrak/security/advisories)
  with a CVE, published once the release is out.
- Credit in the advisory for whoever found it, unless you prefer to stay
  anonymous.

We ask that you keep the details private until the advisory is published. We
aim to publish well within 90 days of the report, and will tell you if a fix
needs longer.

## Scope

In scope: a flaw in Rustrak's own code that lets someone read, change or
disrupt what they should not be able to, with the access the report states.

Out of scope:

- A deployment configured against the documentation, such as
  `RUSTRAK_AUTH_TRUSTED_NETWORKS` naming a reverse proxy everyone goes through.
- A vulnerable dependency with no demonstrated effect on Rustrak. Open a
  regular issue or a pull request that updates it.
- Anything that needs an account that is already the owner, or access to the
  host, the database or the environment variables.
- Missing hardening with no concrete attack, and volumetric denial of service.

Rustrak has no bug bounty program.
