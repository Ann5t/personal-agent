-- Raw exchanges. Ignore partial assistant checkpoints. A rewritten source
-- loses its old citations instead of lending old decisions to new text.
CREATE TRIGGER IF NOT EXISTS history_new_turn AFTER INSERT ON turns BEGIN
 INSERT INTO history_events(turn,kind,ref,created)
  SELECT NEW.seq,'user',NEW.seq,CASE WHEN NEW.state='running' THEN unixepoch() END WHERE NEW.prompt!='';
 INSERT INTO history_events(turn,kind,ref)
  SELECT NEW.seq,'assistant',NEW.seq WHERE NEW.state='complete' AND NEW.reply!='';
END;
CREATE TRIGGER IF NOT EXISTS history_prompt AFTER UPDATE OF prompt ON turns WHEN NEW.prompt!=OLD.prompt BEGIN
 DELETE FROM history_events WHERE kind='user' AND ref=OLD.seq;
 INSERT INTO history_events(turn,kind,ref,created)
  SELECT NEW.seq,'user',NEW.seq,unixepoch() WHERE NEW.prompt!='';
END;
CREATE TRIGGER IF NOT EXISTS history_answer AFTER UPDATE OF state,reply ON turns
 WHEN (NEW.state='complete' OR OLD.state='complete') AND (NEW.reply!=OLD.reply OR NEW.state!=OLD.state) BEGIN
 DELETE FROM history_events WHERE kind='assistant' AND ref=OLD.seq;
 INSERT INTO history_events(turn,kind,ref,created)
  SELECT NEW.seq,'assistant',NEW.seq,unixepoch() WHERE NEW.state='complete' AND NEW.reply!='';
END;
CREATE TRIGGER IF NOT EXISTS history_drop_turn AFTER DELETE ON turns BEGIN
 DELETE FROM history_events WHERE turn=OLD.seq;
 DELETE FROM history_events WHERE via=OLD.seq AND via>0;
END;

-- A carried thread is weaker evidence than an explicit read. The two
-- relationships can coexist, including cycles in imported histories.
CREATE TRIGGER IF NOT EXISTS history_read AFTER INSERT ON prior_reads BEGIN
 INSERT INTO history_events(turn,kind,via) VALUES(NEW.turn,'read',NEW.source) ON CONFLICT DO NOTHING;
END;
CREATE TRIGGER IF NOT EXISTS history_unread AFTER DELETE ON prior_reads BEGIN
 DELETE FROM history_events WHERE turn=OLD.turn AND kind='read' AND via=OLD.source;
END;
CREATE TRIGGER IF NOT EXISTS history_context AFTER INSERT ON context_links BEGIN
 INSERT INTO history_events(turn,kind,via) VALUES(NEW.turn,'resume',NEW.source) ON CONFLICT DO NOTHING;
END;
CREATE TRIGGER IF NOT EXISTS history_drop_context AFTER DELETE ON context_links BEGIN
 DELETE FROM history_events WHERE turn=OLD.turn AND kind='resume' AND via=OLD.source;
END;
CREATE TRIGGER IF NOT EXISTS history_statement AFTER INSERT ON personal_sources BEGIN
 INSERT INTO history_events(turn,kind,ref) VALUES(NEW.source,'statement',NEW.entry) ON CONFLICT DO NOTHING;
 INSERT INTO history_events(turn,kind,ref,via)
  SELECT turn,'memory',NEW.entry,NEW.source FROM personal_reads WHERE entry=NEW.entry ON CONFLICT DO NOTHING;
END;
CREATE TRIGGER IF NOT EXISTS history_drop_statement AFTER DELETE ON personal_sources BEGIN
 DELETE FROM history_events WHERE kind='statement' AND ref=OLD.entry AND turn=OLD.source;
 DELETE FROM history_events WHERE kind='memory' AND ref=OLD.entry AND via=OLD.source;
END;
CREATE TRIGGER IF NOT EXISTS history_memory AFTER INSERT ON personal_reads BEGIN
 INSERT INTO history_events(turn,kind,ref,via)
  SELECT NEW.turn,'memory',NEW.entry,source FROM personal_sources WHERE entry=NEW.entry ON CONFLICT DO NOTHING;
END;
CREATE TRIGGER IF NOT EXISTS history_drop_memory AFTER DELETE ON personal_reads BEGIN
 DELETE FROM history_events WHERE kind='memory' AND ref=OLD.entry AND turn=OLD.turn;
END;

-- One pointer per material and stage even if many passages were read.
CREATE TRIGGER IF NOT EXISTS history_file AFTER INSERT ON assets WHEN NEW.turn IS NOT NULL BEGIN
 INSERT INTO history_events(turn,kind,ref) VALUES(NEW.turn,'material',NEW.id) ON CONFLICT DO NOTHING;
END;
CREATE TRIGGER IF NOT EXISTS history_attach AFTER UPDATE OF turn ON assets WHEN NEW.turn IS NOT OLD.turn BEGIN
 DELETE FROM history_events WHERE kind='material' AND ref=OLD.id AND turn=OLD.turn;
 INSERT INTO history_events(turn,kind,ref) SELECT NEW.turn,'material',NEW.id WHERE NEW.turn IS NOT NULL ON CONFLICT DO NOTHING;
END;
CREATE TRIGGER IF NOT EXISTS history_passage AFTER INSERT ON material_spans BEGIN
 INSERT INTO history_events(turn,kind,ref) SELECT NEW.turn,'material',NEW.asset
  WHERE EXISTS(SELECT 1 FROM assets WHERE id=NEW.asset) ON CONFLICT DO NOTHING;
END;
CREATE TRIGGER IF NOT EXISTS history_drop_passage AFTER DELETE ON material_spans
 WHEN NOT EXISTS(SELECT 1 FROM material_spans WHERE turn=OLD.turn AND asset=OLD.asset)
 AND NOT EXISTS(SELECT 1 FROM assets WHERE id=OLD.asset AND turn=OLD.turn) BEGIN
 DELETE FROM history_events WHERE kind='material' AND ref=OLD.asset AND turn=OLD.turn;
END;
CREATE TRIGGER IF NOT EXISTS history_drop_file AFTER DELETE ON assets BEGIN
 INSERT INTO stale_personal SELECT turn FROM history_events e
  WHERE e.kind='material' AND e.ref=OLD.id AND EXISTS(SELECT 1 FROM turns WHERE seq=e.turn)
  ON CONFLICT DO NOTHING;
 DELETE FROM history_events WHERE kind IN ('material','selection') AND ref=OLD.id;
END;
CREATE TRIGGER IF NOT EXISTS history_selected AFTER INSERT ON version_history BEGIN
 INSERT INTO history_events(turn,kind,ref,version,created)
  VALUES(0,'selection',NEW.asset,NEW.version,unixepoch());
END;
CREATE TRIGGER IF NOT EXISTS history_work AFTER INSERT ON work_actions WHEN NEW.action='assign' BEGIN
 INSERT INTO history_events(turn,kind,ref,created)
  SELECT source,'assignment',NEW.step,NEW.created FROM work_items WHERE id=NEW.item;
END;
CREATE TRIGGER IF NOT EXISTS history_drop_work AFTER DELETE ON work_steps BEGIN
 DELETE FROM history_events WHERE kind='assignment' AND ref=OLD.id;
END;
CREATE TRIGGER IF NOT EXISTS history_result AFTER INSERT ON discovery_results BEGIN
 INSERT INTO history_events(turn,kind,via,created)
  SELECT NEW.seq,'follow',initial,NEW.created FROM discoveries WHERE room=NEW.room;
 INSERT INTO history_events(turn,kind,via,created)
  SELECT NEW.seq,'report',turn,NEW.created FROM experiments
  WHERE id=CAST(substr(NEW.origin,5) AS INTEGER) AND NEW.origin='lab/'||id AND turn>0;
END;
CREATE TRIGGER IF NOT EXISTS history_lab_report AFTER INSERT ON discoveries WHEN NEW.fingerprint LIKE 'lab/%' BEGIN
 INSERT INTO history_events(turn,kind,via)
  SELECT NEW.initial,'report',turn FROM experiments
  WHERE id=CAST(substr(NEW.fingerprint,5) AS INTEGER) AND NEW.fingerprint='lab/'||id AND turn>0;
END;
CREATE TRIGGER IF NOT EXISTS history_finding_file AFTER INSERT ON source_news WHEN NEW.retired=0 BEGIN
 INSERT INTO history_events(turn,kind,ref)
  SELECT initial,'material',NEW.asset FROM discoveries WHERE room=NEW.room ON CONFLICT DO NOTHING;
END;
CREATE TRIGGER IF NOT EXISTS history_retire AFTER UPDATE OF retired ON source_news WHEN NEW.retired=1 BEGIN
 DELETE FROM history_events WHERE turn=(SELECT initial FROM discoveries WHERE room=NEW.room);
END;

-- An approved run, the measured result and the assistant's interpretation
-- remain distinct. A state transition to queued is not a proof of success.
CREATE TRIGGER IF NOT EXISTS history_experiment AFTER INSERT ON experiments WHEN NEW.turn>0 BEGIN
 INSERT INTO history_events(turn,kind,ref) VALUES(NEW.turn,'proposal',NEW.id);
END;
CREATE TRIGGER IF NOT EXISTS history_permission AFTER UPDATE OF state ON experiments
 WHEN NEW.turn>0 AND OLD.state='proposal' AND NEW.state='queued' AND NOT NEW.background BEGIN
 INSERT INTO history_events(turn,kind,ref,created) VALUES(NEW.turn,'approval',NEW.id,unixepoch()) ON CONFLICT DO NOTHING;
END;
CREATE TRIGGER IF NOT EXISTS history_drop_experiment AFTER DELETE ON experiments BEGIN
 DELETE FROM history_events WHERE kind IN ('proposal','approval') AND ref=OLD.id;
 DELETE FROM history_events WHERE kind='report' AND via=OLD.turn AND turn IN
  (SELECT initial FROM discoveries WHERE fingerprint='lab/'||OLD.id);
END;
CREATE TRIGGER IF NOT EXISTS history_lab_input AFTER INSERT ON lab_inputs BEGIN
 INSERT INTO history_events(turn,kind,ref)
  SELECT turn,'material',NEW.asset FROM experiments WHERE id=NEW.experiment AND turn>0 ON CONFLICT DO NOTHING;
END;
CREATE TRIGGER IF NOT EXISTS history_trial_finished AFTER UPDATE OF state ON trials
 WHEN OLD.state='running' AND NEW.state!='running' BEGIN
 INSERT INTO history_events(turn,kind,ref,created)
  SELECT turn,'trial',NEW.id,unixepoch() FROM experiments WHERE id=NEW.experiment AND turn>0;
END;
CREATE TRIGGER IF NOT EXISTS history_drop_trial AFTER DELETE ON trials BEGIN
 DELETE FROM history_events WHERE kind='trial' AND ref=OLD.id;
END;
CREATE TRIGGER IF NOT EXISTS history_run_input AFTER INSERT ON calculation_inputs BEGIN
 INSERT INTO history_events(turn,kind,ref)
  SELECT turn,'material',NEW.asset FROM calculations WHERE id=NEW.run ON CONFLICT DO NOTHING;
END;
CREATE TRIGGER IF NOT EXISTS history_ran AFTER UPDATE OF state ON calculations
 WHEN OLD.state='running' AND NEW.state!='running' BEGIN
 INSERT INTO history_events(turn,kind,ref,created) VALUES(NEW.turn,'run',NEW.id,unixepoch());
END;
CREATE TRIGGER IF NOT EXISTS history_drop_run AFTER DELETE ON calculations BEGIN
 DELETE FROM history_events WHERE kind='run' AND ref=OLD.id;
END;
