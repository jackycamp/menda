ALTER TABLE executions ADD COLUMN attention TEXT NOT NULL DEFAULT 'working' CHECK(attention IN ('working','waiting','idle','finished','failed'));
ALTER TABLE executions ADD COLUMN attention_observed_at INTEGER NOT NULL DEFAULT 0;
UPDATE executions SET attention = CASE
  WHEN json_extract(record,'$.phase.phase')='finished' AND json_extract(record,'$.phase.success') THEN 'finished'
  WHEN json_extract(record,'$.phase.phase') IN ('finished','interrupted') THEN 'failed'
  WHEN EXISTS(SELECT 1 FROM tasks WHERE json_extract(task_report,'$.run_id')=executions.id AND json_extract(task_report,'$.status.kind')='blocked') THEN 'waiting'
  WHEN kind='interactive' THEN 'idle'
  ELSE 'working' END;
CREATE INDEX execution_session_order ON executions(workstream_id,active);
CREATE VIEW task_session_status AS
    SELECT workstream_id,rowid AS ordinal,active,
        json_object(
            'id',id, 'kind',kind, 'provider',json_extract(record,'$.lead.provider'),
            'attention',attention, 'active',json(CASE active WHEN 1 THEN 'true' ELSE 'false' END),
            'resumable',json(CASE WHEN json_type(record,'$.lead.session_id')='text' THEN 'true' ELSE 'false' END)
        ) AS summary
    FROM executions WHERE json_type(record,'$.lead')='object';
PRAGMA user_version=19;
