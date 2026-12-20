-- One migration snapshot. Do not assign wall-clock dates or infer approvals
-- for pre-existing work. Only the rows still in the owning tables count.
INSERT INTO history_events(turn,kind,ref,via,created)
 SELECT seq,'user',seq,0,NULL FROM turns WHERE prompt!=''
 UNION ALL SELECT seq,'assistant',seq,0,NULL FROM turns WHERE state='complete' AND reply!=''
 UNION ALL SELECT turn,'read',0,source,NULL FROM prior_reads
 UNION ALL SELECT turn,'resume',0,source,NULL FROM context_links
 UNION ALL SELECT source,'statement',entry,0,NULL FROM personal_sources
 UNION ALL SELECT p.turn,'memory',p.entry,s.source,NULL FROM personal_reads p JOIN personal_sources s ON s.entry=p.entry
 UNION ALL SELECT turn,'material',id,0,NULL FROM assets WHERE turn IS NOT NULL
 UNION ALL SELECT DISTINCT s.turn,'material',s.asset,0,NULL FROM material_spans s JOIN assets a ON a.id=s.asset
 UNION ALL SELECT d.initial,'material',n.asset,0,NULL FROM source_news n JOIN discoveries d ON d.room=n.room
   WHERE n.retired=0
 UNION ALL SELECT w.source,'assignment',a.step,0,a.created FROM work_actions a
   JOIN work_items w ON w.id=a.item JOIN work_steps s ON s.id=a.step WHERE a.action='assign'
 UNION ALL SELECT x.seq,'follow',0,d.initial,x.created FROM discovery_results x JOIN discoveries d ON x.room=d.room
 UNION ALL SELECT d.initial,'report',0,e.turn,NULL FROM experiments e JOIN discoveries d ON d.fingerprint='lab/'||e.id
   WHERE e.turn>0
 UNION ALL SELECT x.seq,'report',0,e.turn,x.created FROM discovery_results x JOIN experiments e
   ON e.id=CAST(substr(x.origin,5) AS INTEGER) AND x.origin='lab/'||e.id WHERE e.turn>0
 UNION ALL SELECT turn,'proposal',id,0,NULL FROM experiments WHERE turn>0
 UNION ALL SELECT e.turn,'material',i.asset,0,NULL FROM lab_inputs i JOIN experiments e ON e.id=i.experiment WHERE e.turn>0
 UNION ALL SELECT e.turn,'trial',t.id,0,NULL FROM trials t JOIN experiments e ON e.id=t.experiment
   WHERE e.turn>0 AND t.state!='running'
 UNION ALL SELECT c.turn,'material',i.asset,0,NULL FROM calculation_inputs i JOIN calculations c ON c.id=i.run
 UNION ALL SELECT turn,'run',id,0,NULL FROM calculations WHERE state!='running'
 ORDER BY 1,2,3,4 ON CONFLICT DO NOTHING;
INSERT INTO history_events(turn,kind,ref,version)
 SELECT 0,'selection',asset,version FROM version_history ORDER BY project,name,version;
