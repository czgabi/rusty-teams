---
status: proposed
date: 2026-12-16
---

# ADR 0044: A forward's header opens the message it was forwarded from

## Context

Teams desktop makes the timestamp in a forwarded message's header a link to the original chat or channel message (Microsoft support, "Forward a message in Microsoft Teams"; Message center MC1157710). Without permission to view the original conversation, Teams shows a message that the content isn't available. A forward carries the conversation and message it was made from (`originalConversationId` and `originalMessageId` in Graph, `originalMessageContext` in the chat service).

Options were: only the time is the link, or the whole header row (sender and time); a forward the user cannot open is either no link at all or a link that says so; a forward of a forward opens the first message of the chain or the step before it.

## Decision

The whole header row is the link, and the time takes the link colour and underline while the pointer is on the row. The row is a link whenever the forward names its conversation and message. A click on a forward from a chat or channel the user does not have (not in the sidebar and not in the local store) shows a short notice, as Teams does, and changes nothing else. A click opens the message the forward itself names, which for a forward of a forward is the earlier forward, not the first message.

## Consequences

- The click target is larger than the timestamp; the original text below stays selectable and its links keep working.
- Whether the user can open a conversation is decided from local data only. A conversation the user was removed from but that is still cached opens offline.
- A chat message older than the cached history is not fetched: the click opens the chat at its newest messages.
- A forward without a conversation id (cached before it was kept, or given up on) has a plain header.
