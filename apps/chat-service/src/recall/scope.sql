-- The accepted steer updates an existing user prompt while it is running.
-- A literal guide label in the initial message is not an acknowledgement.
CREATE VIEW interrupted_guides AS
 SELECT h.seq FROM history_turns h
 JOIN change_steps e ON e.turn=h.seq AND e.project=h.project AND e.room=h.room
 JOIN turn_senders s ON s.turn=h.seq
 WHERE h.state='interrupted' AND NOT h.stale AND NOT e.stale AND NOT e.late
   AND h.origin=h.project AND h.finding IS NOT 1 AND NOT h.result
   AND NOT EXISTS(SELECT 1 FROM unavailable_senders u WHERE u.turn=h.seq)
   AND EXISTS(SELECT 1 FROM change_stream m WHERE m.source=h.seq AND m.kind='message'
      AND m.room=h.room AND m.project=h.project AND m.event>e.opened);

-- A running request may later acquire more guides or an answer. Record
-- the size of the append-only prompt at citation time, never a copy.
CREATE TABLE cited_requests(turn INTEGER NOT NULL, source INTEGER NOT NULL,
  chars INTEGER NOT NULL, PRIMARY KEY(turn,source)) WITHOUT ROWID;
CREATE TRIGGER cite_running AFTER INSERT ON prior_reads BEGIN
 INSERT INTO cited_requests SELECT NEW.turn,NEW.source,length(prompt)
   FROM turns WHERE seq=NEW.source AND state='running';
END;
CREATE TRIGGER drop_cited_request AFTER DELETE ON prior_reads BEGIN
 DELETE FROM cited_requests WHERE turn=OLD.turn AND source=OLD.source;
END;

-- Both the chat affordance and its preview must see the same references.
CREATE VIEW visible_prior_reads AS
 SELECT p.turn,p.source,t.room,h.state,c.chars
 FROM prior_reads p JOIN turns t ON t.seq=p.turn JOIN rooms o ON o.id=t.room
 JOIN history_turns h ON h.seq=p.source AND h.project=o.project AND NOT h.stale
 LEFT JOIN cited_requests c ON c.turn=p.turn AND c.source=p.source
 WHERE o.folder!='trash'
   AND (h.room=t.room OR NOT EXISTS(SELECT 1 FROM local_context WHERE room IN(h.room,t.room)))
   AND ((h.state='complete' AND c.chars IS NULL)
     OR (c.chars IS NOT NULL AND h.origin=h.project
         AND NOT EXISTS(SELECT 1 FROM unavailable_senders u WHERE u.turn=p.source))
     OR (h.room=t.room AND EXISTS(SELECT 1 FROM interrupted_guides g WHERE g.seq=p.source)));
