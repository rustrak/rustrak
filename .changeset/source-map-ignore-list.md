---
"@rustrak/server": patch
---

Take a source a map's `ignoreList` names out of the app. A bundler marks its
own runtime there, and the SDK sends those frames as part of the bundle it runs
from, so they showed as the app's code and counted toward an issue's grouping
key. Such a frame now keeps its place in the full stack with `in_app: false`,
and an issue groups the same whether or not the runtime ran before the error.
