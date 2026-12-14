---
"@rustrak/server": patch
---

Error events dated more than 60 seconds in the future now use the time Rustrak received them. A `clock_drift` error records the original SDK time and the server time.
