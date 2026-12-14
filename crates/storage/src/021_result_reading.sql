-- Only receipts with a confirmed, single request may enter the queue.
CREATE INDEX pending_readouts ON runs(due) WHERE active=0 AND json_extract(data,'$.readout.phase')='pending';
CREATE INDEX active_readouts ON runs(space) WHERE json_extract(data,'$.readout.phase') IN ('pending','running');
