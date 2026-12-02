DELETE FROM requests
 WHERE json_extract(operation,'$.id')=?1
    OR json_extract(response,'$.change.todo.id')=?1
    OR json_extract(response,'$.deleted_todo_id')=?1
    OR (json_extract(operation,'$.target.kind')='task' AND json_extract(operation,'$.target.id')=?1)
    OR json_extract(operation,'$.execution_id') IN (SELECT id FROM executions WHERE workstream_id=?1)
    OR request_id IN (SELECT request_id FROM provisioning_requests WHERE workstream_id=?1)
