CREATE VIEW IF NOT EXISTS task_session_status AS
    SELECT workstream_id,rowid AS ordinal,active,
        json_object(
            'id',id, 'kind',kind, 'provider',json_extract(record,'$.lead.provider'),
            'attention',attention, 'active',json(CASE active WHEN 1 THEN 'true' ELSE 'false' END),
            'resumable',json(CASE WHEN json_type(record,'$.lead.session_id')='text' THEN 'true' ELSE 'false' END)
        ) AS summary
    FROM executions WHERE json_type(record,'$.lead')='object';
PRAGMA user_version=21;
