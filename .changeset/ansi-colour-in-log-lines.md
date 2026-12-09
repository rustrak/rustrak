---
"@rustrak/server": patch
---

Draw the colours a log line carries instead of its escape codes. A message sent
with ANSI SGR codes (`\u001b[31merror\u001b[0m: ...`) now shows the word in the
theme's own red, and the sequences a terminal would act on -- a cursor move, a
progress bar's erase -- are removed rather than printed. The log list keeps its
search highlight on top of the colour; breadcrumbs get the same treatment.
