-- Older code ended a chat's history when the chat service left out the link to older pages, which it
-- also does on pages with older messages behind them. Ask once more for every chat marked complete;
-- an empty page before the oldest loaded message ends it again. Channels page with real links.
UPDATE sync_state
SET has_more = 1
WHERE has_more = 0
  AND (conversation_id IN (SELECT id FROM chats) OR conversation_id = '48:notes');
