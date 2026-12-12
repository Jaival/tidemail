DROP INDEX messages_body_todo;
CREATE INDEX messages_body_todo ON messages(account_id, internal_date DESC) WHERE body_state = 0;
