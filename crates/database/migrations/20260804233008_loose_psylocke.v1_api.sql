CREATE TABLE migration_v1_api_message AS
          SELECT id, session_id, type, seq, time_created, time_updated, data
          FROM session_message AS m
          WHERE NOT EXISTS (SELECT 1 FROM message WHERE session_id = m.session_id);

CREATE INDEX migration_v1_api_message_idx ON migration_v1_api_message(session_id, seq);
