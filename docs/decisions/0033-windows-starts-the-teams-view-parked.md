---
status: proposed
date: 2026-12-09
---

# ADR 0033: Windows starts the Teams view on its park page

## Context

On Windows the WebView2 host loaded the full Teams web app at every start and parked it on `robots.txt` a minute later. Sync waited for that load: the first page took about 2.5 s after the web view was up, and the first sync ended about 1.5 s later. Rust only needs the page for the MSAL cache, which the park page already reaches: the views come back on the park page after every sleep, and token lookups work there.

Options were: keep loading the full app first, start on the park page and never load the full app, or start on the park page and load the full app a little later.

## Decision

- When the WebView2 profile folder exists (an earlier run), the work Teams view starts on its park page. Calls into it wait until that page has loaded.
- Ten seconds later the host loads the full Teams app, unless the tab already moved on (a sign-in, a wake) or a guest sign-in is under way. The navigation waits for running page calls like parking does: as long as a call holds the tab, and up to five minutes for a page call that never answers. Calls arriving during the load wait for it. A minute after that the tab parks as before.
- A first run, and Teams Free (ADR 0031), start on the full app as before.
- Nothing checks the cache up front. An empty cache, a missing `msal.cache.encryption` cookie or an expired refresh token give the session no token on the park page; it then wakes the tab, which loads the full app, as it does for a parked tab today.

## Consequences

- Sync starts on tokens from the cache about 2 s earlier, and the Teams web app no longer competes with the first sync for the CPU.
- The full app still runs once per start, so Teams renews its refresh token and cookies as before.
- When the cache is not usable, sign-in starts one token lookup later than before: a fraction of a second, plus the session's first token poll.
- The first page loaded in the startup log is now the park page; `perf: webview2 full Teams app loading` marks the full app.
