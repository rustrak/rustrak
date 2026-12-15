-- Back to one trigger: a rule with several keeps its first.
ALTER TABLE alert_rules ADD COLUMN alert_type VARCHAR(50) NOT NULL DEFAULT 'new_issue'
    CHECK (alert_type IN ('new_issue', 'regression', 'unmute', 'new_feedback', 'new_event', 'escalating', 'resolved'));
UPDATE alert_rules SET alert_type = json_extract(alert_types, '$[0]');
ALTER TABLE alert_rules DROP COLUMN alert_types;
