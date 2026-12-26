-- Same-release restart. The owner has exclusive access to this file.
UPDATE turns SET state='interrupted' WHERE state='running';
-- Keep disconnected transfers, including drafts for a new conversation (room 0).
-- A missing receipt or a permanently deleted destination cannot be resumed.
DELETE FROM assets WHERE kind='loading' AND (
    NOT EXISTS(SELECT 1 FROM uploads WHERE asset=assets.id)
    OR (project!=0 AND NOT EXISTS(SELECT 1 FROM projects WHERE id=assets.project))
    OR (room!=0 AND NOT EXISTS(SELECT 1 FROM rooms WHERE id=assets.room AND project=assets.project)));
DELETE FROM parts WHERE NOT EXISTS(SELECT 1 FROM assets WHERE id=parts.asset);
UPDATE queue_stamp SET stamp=hex(randomblob(16));
UPDATE margin_posts SET state='interrupted' WHERE state='running';

-- A remote action can have succeeded even when its reply never arrived.
DELETE FROM calculation_output WHERE run IN (SELECT id FROM calculations WHERE state='running');
UPDATE experiments SET state='paused',reason='服务重启，最后一轮结果未确认。不会自动重跑。',rev=rev+1,control=control+1
 WHERE state='running';
UPDATE trials SET state='unknown' WHERE state='running';
UPDATE calculations SET state=CASE WHEN id IN (SELECT run FROM dispatched)
 THEN 'unknown' ELSE 'interrupted' END WHERE state='running';
UPDATE work_items SET revision=revision+1
 WHERE id IN (SELECT item FROM work_steps WHERE ended IS NULL AND (state!='queued' OR issued IS NOT NULL));
UPDATE work_steps SET state='interrupted',reason='服务曾中断，先核对上次进展，不会自动重跑',ended=unixepoch()
 WHERE ended IS NULL AND (state!='queued' OR issued IS NOT NULL);
UPDATE work_steps SET state='interrupted',reason='依据已撤回或答复已过期，请取得新答复',ended=unixepoch()
 WHERE id IN (SELECT id FROM work_obsolete);
UPDATE public_checks SET state='unknown' WHERE state='sent';
UPDATE public_checks SET state='withdrawn' WHERE state='approved';

-- Discard process-local observations, retain unresolved charges.
UPDATE quota_runtime SET book='{}',beat=0,busy=1,resource_ok=0,blocked=0,reason='',refresh=0,scope='';
DELETE FROM quota_workers;
UPDATE quota_calls SET state='unknown',closed=unixepoch() WHERE state='sent';
-- A local revision is committed atomically with its receipt. Retry unsent
-- work only. Do not charge twice for an interrupted model request.
UPDATE document_tasks SET state='check',reason='上次请求已发出，结果未确认。可核对后重试'
 WHERE state='running' AND id IN (SELECT task FROM document_runs WHERE state='sent');
UPDATE document_runs SET state='interrupted' WHERE state='sent';
DELETE FROM document_runs WHERE state='preparing';
DELETE FROM document_reads WHERE turn<0;
UPDATE document_tasks SET state='open',dirty=1 WHERE state='running';
UPDATE document_tasks SET dirty=1 WHERE state='open';
