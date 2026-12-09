---
status: proposed
date: 2026-12-09
---

# ADR 0034: App-wide UI preferences live in app-settings.json

## Context

Every local setting was kept in the org's cache database (`cache.sqlite3`, `cache-<tenant id>.sqlite3`). An org switch restarts the app on the other org's cache, so a preference like the chat-list width or "Hide meeting chats without recent activity" changed back whenever the user switched org. There was no store above the per-org caches except `orgs.json`, which decides which cache to open.

Options were: copy the value into every org's cache, keep it in the home org's cache and open that one too, or keep it in a small file beside `orgs.json`.

## Decision

- UI preferences that must be the same in every org live in `app-settings.json` in the account's data folder, beside `orgs.json`. It is a typed struct (`app_base::app_settings::AppSettings`); keys an older version does not know are kept on write; a missing or broken file reads as defaults.
- `orgs.json` and `app-settings.json` are written through a temporary file and a rename (`support::save_json`), so a quit mid-write never leaves a broken file. A failed write goes to the diagnostics log.
- A setting that moves here takes over the value of the org that starts first with the file, once. The old cache entry stays and is no longer read.
- Demo and `--database` runs never read or write the file; they keep these settings in their own cache.
- Sign-out removes the file with the account's other files (ADR 0029).
- Settings that are about one org's data (folders, collapsed sections, window placement) stay in its cache.

## Consequences

- Work and personal (Teams Free, ADR 0031) share one data folder and so share these preferences; separate accounts (ADR 0030) each have their own file.
- Two processes of the same account may write the file at once (for example around an org-switch restart); each write reads the file first, so they keep each other's keys, but a change made in the old window after the new one started is not seen by the new one until the next start.
