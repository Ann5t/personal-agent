-- A single hop in either direction. Expansion is explicit, never recursive.
-- Resolve eligibility and the page of identities before fetching any text.
WITH attached AS MATERIALIZED (
 SELECT e.via FROM history_events e WHERE e.turn=?1 AND e.kind='branch' AND e.ref=?4 AND e.id<=?2
 AND NOT EXISTS(SELECT 1 FROM history_events u WHERE u.turn=e.turn AND u.via=e.via AND u.ref=e.ref
  AND u.kind='unlink' AND u.id>e.id AND u.id<=?2)
), links(seq,relation,only_node) AS MATERIALIZED (
 SELECT ?1,'本轮',0
 UNION ALL
 SELECT via,CASE kind WHEN 'read' THEN '本轮查阅' WHEN 'resume' THEN '接续的上下文'
    WHEN 'follow' THEN '最初的发现' WHEN 'report' THEN '实验来源' END,0
 FROM history_events WHERE turn=?1 AND via>0 AND id<=?2 AND kind NOT IN ('memory','branch','unlink')
 UNION ALL
 SELECT turn,CASE kind WHEN 'read' THEN '后来查阅' WHEN 'resume' THEN '后续对话'
    WHEN 'follow' THEN '后续结果' WHEN 'report' THEN '实验回报' END,0
 FROM history_events WHERE via=?1 AND via>0 AND id<=?2 AND kind NOT IN ('memory','branch','unlink')
 UNION ALL
 SELECT via,'手动关联的依据',0 FROM attached
 UNION ALL
 SELECT e.turn,'从这里继续',0 FROM history_events e WHERE e.via=?1 AND e.via>0 AND e.kind='branch' AND e.ref=?4 AND e.id<=?2
 AND NOT EXISTS(SELECT 1 FROM history_events u WHERE u.turn=e.turn AND u.via=e.via AND u.ref=e.ref
  AND u.kind='unlink' AND u.id>e.id AND u.id<=?2)
 UNION ALL
 SELECT e.via,'本轮引用的原话',s.id FROM history_events e JOIN history_events s
   ON s.turn=e.via AND s.ref=e.ref AND s.kind='statement'
 WHERE e.turn=?1 AND e.kind='memory' AND e.id<=?2
 UNION ALL
 SELECT e.turn,'后来引用',0 FROM history_events e
 JOIN available_statements a ON a.id=e.ref AND a.source=e.via
 WHERE e.via=?1 AND e.via>0 AND e.kind='memory' AND e.id<=?2
 UNION ALL
 SELECT u.turn,'更正原话',u.id FROM history_events n JOIN history_reviews r
   ON r.id=(SELECT max(id) FROM history_reviews WHERE node=n.id AND project=?4 AND id<=?2)
 JOIN history_events u ON u.id=r.correction
 WHERE n.turn=?1 AND NOT r.split
 UNION ALL
 SELECT n.turn,'被更正的内容',n.id FROM history_events u JOIN history_reviews r
   ON r.correction=u.id AND r.correction>0 JOIN history_events n ON n.id=r.node
 WHERE u.turn=?1 AND r.id=(SELECT max(id) FROM history_reviews WHERE node=n.id AND project=?4 AND id<=?2)
 UNION ALL
 SELECT e.turn,'同一份原件',0 FROM history_events f JOIN history_events e
   ON e.kind='material' AND e.ref=f.ref
 WHERE f.id=?3 AND f.kind='material' AND e.id<=?2
), visible AS (
 SELECT n.node,n.kind,n.seq,n.ref,n.room,n.created,r.id AS revision,
  coalesce(r.adopted,0) AS adopted,coalesce(r.split,0) AS split,
  coalesce(r.correction,0) AS correction,coalesce(r.undoable,0) AS undoable,
  CASE WHEN n.seq=?1 THEN '本轮'
    WHEN max(l.relation='更正原话') THEN '更正原话'
    WHEN max(l.relation='被更正的内容') THEN '被更正的内容'
    WHEN max(l.relation='本轮查阅') THEN '本轮查阅'
    ELSE min(l.relation) END AS relation
 FROM links l CROSS JOIN history_events e INDEXED BY history_stage_events ON e.turn=l.seq AND e.id<=?2
 CROSS JOIN history_nodes n ON n.node=e.id AND (l.only_node=0 OR l.only_node=n.node)
 LEFT JOIN history_reviews r ON r.id=(SELECT max(id) FROM history_reviews WHERE node=n.node AND project=?4 AND id<=?2)
 WHERE n.project=?4 AND (n.origin=?4 OR n.room=?5) AND n.node<=?2
  AND (n.seq=?1 OR NOT coalesce(r.split,0))
 GROUP BY n.node
)
SELECT node,kind,seq,ref,room,created,coalesce(revision,node),adopted,split,correction,undoable,relation,
 (SELECT created FROM history_events WHERE id=revision),
 coalesce((SELECT max(version) FROM history_events WHERE kind='selection' AND ref=visible.ref
   AND id<=?2 AND visible.kind='material'),0),
 EXISTS(SELECT 1 FROM attached WHERE via=visible.seq),
 CASE WHEN visible.seq<>?1 THEN
   (SELECT created FROM history_events h WHERE h.id<=?2 AND h.kind='branch' AND h.ref=?4
    AND ((h.turn=?1 AND h.via=visible.seq) OR (h.via=?1 AND h.turn=visible.seq))
    AND NOT EXISTS(SELECT 1 FROM history_events u WHERE u.turn=h.turn AND u.via=h.via AND u.ref=h.ref
       AND u.kind='unlink' AND u.id>h.id AND u.id<=?2)
    ORDER BY h.id DESC LIMIT 1) END
 FROM visible
 ORDER BY seq!=?1,node!=?3,node LIMIT ?6 OFFSET ?7;
