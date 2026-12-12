-- Phase 3 slice 2 (reply, forward). Headers a reply needs that `messages`
-- does not keep: To and Cc apart (`messages.to_text` joins them), Reply-To,
-- and the threading ids. Raw header values; '' when absent. Written by the
-- sync (metadata and full fetches) and for our own sent copies. Messages
-- stored before this migration have no row until the sync sees them again;
-- a reply fetches the original on demand then.
CREATE TABLE message_headers (
  message_id  INTEGER PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
  to_raw      TEXT NOT NULL,
  cc_raw      TEXT NOT NULL,
  reply_to    TEXT NOT NULL,
  rfc_id      TEXT NOT NULL,   -- Message-ID, with angle brackets
  refs        TEXT NOT NULL,   -- References
  in_reply_to TEXT NOT NULL
);
