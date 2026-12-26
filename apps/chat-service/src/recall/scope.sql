-- Only a successful model acknowledgement creates an offset. Store a
-- position in the original prompt, not a second copy of the user's text.
CREATE TABLE accepted_guides(turn INTEGER NOT NULL, start INTEGER NOT NULL CHECK(start>0),
 device TEXT NOT NULL, PRIMARY KEY(turn,start)) WITHOUT ROWID;
CREATE TRIGGER forget_guides AFTER DELETE ON turns BEGIN
 DELETE FROM accepted_guides WHERE turn=OLD.seq;
END;
CREATE VIEW unavailable_guides AS SELECT a.turn FROM accepted_guides a
 WHERE a.device='withdrawn' OR (a.device!='' AND NOT EXISTS (
   SELECT 1 FROM devices d WHERE d.id=a.device AND NOT d.revoked));

-- The accepted steer updates an existing user prompt while it is running.
-- A literal guide label in the initial message is not an acknowledgement.
CREATE VIEW interrupted_guides AS
 SELECT h.seq FROM history_turns h
 JOIN change_steps e ON e.turn=h.seq AND e.project=h.project AND e.room=h.room
 JOIN turn_senders s ON s.turn=h.seq
 WHERE h.state='interrupted' AND NOT h.stale AND NOT e.stale AND NOT e.late
   AND h.origin=h.project AND h.finding IS NOT 1 AND NOT h.result
   AND NOT EXISTS(SELECT 1 FROM unavailable_senders u WHERE u.turn=h.seq)
   AND NOT EXISTS(SELECT 1 FROM unavailable_guides u WHERE u.turn=h.seq)
   AND EXISTS(SELECT 1 FROM change_stream m WHERE m.source=h.seq AND m.kind='message'
      AND m.room=h.room AND m.project=h.project AND m.event>e.opened);

-- A sibling chat may consult only acknowledged additions in its own
-- shared project, never the stopped task, partial answer or private chat.
CREATE VIEW project_guides AS
 SELECT e.turn, e.project, e.room,
   (SELECT min(a.start) FROM accepted_guides a WHERE a.turn=e.turn) AS first_char
 FROM change_steps e JOIN interrupted_guides g ON g.seq=e.turn
 WHERE e.project>0 AND NOT e.isolated
   AND EXISTS(SELECT 1 FROM accepted_guides a WHERE a.turn=e.turn)
   AND NOT EXISTS(SELECT 1 FROM local_context l WHERE l.room=e.room)
   AND NOT EXISTS(SELECT 1 FROM project_folders f WHERE f.room=e.room);

CREATE TRIGGER forget_withdrawn_guides AFTER UPDATE OF revoked ON devices WHEN NEW.revoked BEGIN
 DELETE FROM bindings WHERE room IN (
   SELECT t.room FROM turns t JOIN prior_reads p ON p.turn=t.seq
    JOIN accepted_guides a ON a.turn=p.source JOIN turn_senders s ON s.turn=p.source
    WHERE a.device=NEW.id OR s.device=NEW.id
   UNION SELECT t.room FROM turns t JOIN accepted_guides a ON a.turn=t.seq
    JOIN turn_senders s ON s.turn=t.seq WHERE a.device=NEW.id OR s.device=NEW.id);
END;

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
 SELECT p.turn,p.source,t.room,h.state,c.chars,
    CASE WHEN h.room!=t.room AND c.chars IS NULL AND h.state='interrupted' THEN
      (SELECT first_char FROM project_guides g WHERE g.turn=h.seq) END AS guide_start
 FROM prior_reads p JOIN turns t ON t.seq=p.turn JOIN rooms o ON o.id=t.room
 JOIN history_turns h ON h.seq=p.source AND h.project=o.project AND NOT h.stale
 LEFT JOIN cited_requests c ON c.turn=p.turn AND c.source=p.source
 WHERE o.folder!='trash'
   AND (h.room=t.room OR NOT EXISTS(SELECT 1 FROM local_context WHERE room IN(h.room,t.room)))
   AND ((h.state='complete' AND c.chars IS NULL)
     OR (c.chars IS NOT NULL AND h.origin=h.project
         AND NOT EXISTS(SELECT 1 FROM unavailable_senders u WHERE u.turn=p.source))
     OR (h.room=t.room AND EXISTS(SELECT 1 FROM interrupted_guides g WHERE g.seq=p.source))
     OR (c.chars IS NULL AND h.room!=t.room AND h.state='interrupted'
          AND EXISTS(SELECT 1 FROM project_guides g WHERE g.turn=p.source)));
