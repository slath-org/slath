-- The last runs of one workflow, to say how long the next one may take.
CREATE INDEX workflow_runs_workflow ON workflow_runs (repo_id, workflow_path, number DESC)
    WHERE finished_at IS NOT NULL;

UPDATE schema_info SET version = 221;
