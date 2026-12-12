# Gmail API: sending large messages (attachments)

Researched 2026-11-27 for Phase 3 slice 7.

## Answer

- The metadata path (`POST /gmail/v1/users/me/messages/send` with JSON `{"raw": base64url}`)
  is only safe for small messages. Community reports and Google's upload guide put the
  practical limit at about 5 MB; larger bodies get HTTP 413 or 400.
- Messages with attachments go through the **upload** URIs (same path with `/upload` in
  front), `uploadType=multipart`:
  - `POST /upload/gmail/v1/users/me/messages/send`
  - `POST /upload/gmail/v1/users/me/drafts`
  - `PUT  /upload/gmail/v1/users/me/drafts/{id}`
  - `POST /upload/gmail/v1/users/me/drafts/send`
- Body: `Content-Type: multipart/related; boundary=…`, exactly two parts:
  1. `application/json; charset=UTF-8` metadata: a `Message` for messages.send
     (`{"threadId": …}`), a `Draft` for drafts (`{"message": {"threadId": …}}`, plus `"id"`
     for drafts.send).
  2. `message/rfc822`: the raw RFC 822 bytes, **not** base64 (the message itself is ASCII,
     its parts are base64 inside).
- Size: Google documents 35 MB as the upload maximum for messages.send. Gmail's own
  attachment limit is 25 MB; Tidemail checks 25 MB of attachment bytes in compose
  (base64 makes the message ~34 MB, under 35 MB).

## Not verified

- A complete large send to a recipient.

## Verified on real Gmail (2026-12-12)

- The boundary must be at the start of its line (CRLF before it), else 400
  "Metadata part is too large."
- drafts.send reads the draft id from the metadata JSON in multipart mode: 5 MB to an unknown
  id answers 404 `notFound`.

## Sources

- https://developers.google.com/workspace/gmail/api/guides/uploads
- https://developers.google.com/workspace/gmail/api/reference/rest/v1/users.messages/send
- https://developers.google.com/workspace/gmail/api/reference/rest/v1/users.drafts/create
- https://cli.nylas.com/guides/gmail-api-send-raw-mime
- https://kiwix.lema.org/stackoverflow.com_en_all_2023-11/questions/55639575/send-large-attachments-5-mb-with-the-gmail-api-node-js-client
