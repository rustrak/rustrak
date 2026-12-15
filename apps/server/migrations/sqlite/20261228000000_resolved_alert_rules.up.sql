-- A 'resolved' alert rule: Sentry's "An issue is resolved". SQLite cannot
-- alter a CHECK in place, so the table is rebuilt as 20261226000000 rebuilt
-- it, parking the rows that point at it.

CREATE TABLE alert_rules_new (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    name VARCHAR(255) NOT NULL,
    alert_type VARCHAR(50) NOT NULL CHECK (alert_type IN ('new_issue', 'regression', 'unmute', 'new_feedback', 'new_event', 'escalating', 'resolved')),
    is_enabled INTEGER NOT NULL DEFAULT 1,
    conditions TEXT NOT NULL DEFAULT '{}',
    cooldown_minutes INTEGER NOT NULL DEFAULT 0,
    last_triggered_at TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

INSERT INTO alert_rules_new (
    id, project_id, name, alert_type, is_enabled, conditions,
    cooldown_minutes, last_triggered_at, created_at, updated_at
)
SELECT
    id, project_id, name, alert_type, is_enabled, conditions,
    cooldown_minutes, last_triggered_at, created_at, updated_at
FROM alert_rules;

CREATE TABLE arc_rule_references_backup AS
    SELECT alert_rule_id, integration_id, routing_override FROM alert_rule_channels;
CREATE TABLE cooldown_references_backup AS
    SELECT alert_rule_id, issue_id, last_triggered_at FROM alert_rule_issue_cooldowns;
CREATE TABLE ah_rule_references_backup AS
    SELECT id, alert_rule_id FROM alert_history WHERE alert_rule_id IS NOT NULL;
CREATE INDEX ah_rule_references_backup_id ON ah_rule_references_backup(id);

DELETE FROM alert_rule_channels;
DELETE FROM alert_rule_issue_cooldowns;
UPDATE alert_history SET alert_rule_id = NULL;

DROP TABLE alert_rules;
ALTER TABLE alert_rules_new RENAME TO alert_rules;

CREATE INDEX idx_alert_rules_project ON alert_rules(project_id);
CREATE INDEX idx_alert_rules_enabled ON alert_rules(project_id, is_enabled) WHERE is_enabled;

INSERT INTO alert_rule_channels (alert_rule_id, integration_id, routing_override)
    SELECT alert_rule_id, integration_id, routing_override FROM arc_rule_references_backup;
UPDATE alert_history
SET alert_rule_id = (
    SELECT b.alert_rule_id FROM ah_rule_references_backup b WHERE b.id = alert_history.id
)
WHERE id IN (SELECT id FROM ah_rule_references_backup);

INSERT INTO alert_rule_issue_cooldowns (alert_rule_id, issue_id, last_triggered_at)
    SELECT alert_rule_id, issue_id, last_triggered_at FROM cooldown_references_backup;
DROP TABLE cooldown_references_backup;
DROP TABLE arc_rule_references_backup;
DROP TABLE ah_rule_references_backup;

-- Every resolution, whoever made it (a person, a monitor's recovery, auto
-- resolve, GitHub), queued in the transaction that made it. The alert worker
-- fires the project's 'resolved' rules and empties it. AUTOINCREMENT: an id
-- names one resolution in the alert's idempotency key and is never reused.
CREATE TABLE issue_resolutions_to_alert (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    issue_id TEXT NOT NULL REFERENCES issues(id) ON DELETE CASCADE
);
CREATE INDEX idx_issue_resolutions_to_alert_issue ON issue_resolutions_to_alert(issue_id);

CREATE TRIGGER issues_resolved_to_alert AFTER UPDATE OF status ON issues
WHEN NEW.status = 'resolved' AND OLD.status <> 'resolved'
BEGIN
    INSERT INTO issue_resolutions_to_alert (issue_id) VALUES (NEW.id);
END;
