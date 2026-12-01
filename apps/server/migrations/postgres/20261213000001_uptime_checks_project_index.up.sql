-- Project deletion cascades here, and the storage page counts per project.
CREATE INDEX idx_uptime_checks_project_date ON uptime_checks(project_id, created_at);
