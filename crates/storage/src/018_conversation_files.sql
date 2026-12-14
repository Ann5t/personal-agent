-- A result belongs to the turn that requested it. Do not duplicate it in
-- messages.details (the UI already renders programs and attachments separately).
CREATE VIEW conversation_files AS
 SELECT m.space,m.id AS message,m.seq,
        CASE m.role WHEN 'user' THEN 'upload' ELSE 'output' END AS origin,
        m.created AS available,0 AS batch,f.key AS ordinal,f.value AS ref
   FROM model_history m JOIN json_each(m.details,'$.files') f
  WHERE m.phase='complete'
 UNION ALL
 SELECT m.space,m.id,m.seq,'device',json_extract(r.data,'$.updated'),r.rowid,f.key,f.value
   FROM runs r JOIN model_history m ON r.message=m.id AND r.space=m.space
   JOIN json_each(r.data,'$.files') f
  WHERE m.phase='complete' AND r.active=0 AND json_extract(r.data,'$.stage')='completed';
