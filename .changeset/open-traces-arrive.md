---
"@rustrak/server": minor
"docs": minor
---

OpenTelemetry traces can be sent straight to a project, without a Sentry SDK. `POST /api/{project_id}/integration/otlp/v1/traces` takes OTLP over HTTP, in protobuf or JSON, at the address and with the key Sentry's own endpoint has. Each trace shows in Performance as transactions with their spans, in whatever order the exporter sends them. The `X-Sentry-Auth` header is now read whatever the case of its `Sentry` scheme.
