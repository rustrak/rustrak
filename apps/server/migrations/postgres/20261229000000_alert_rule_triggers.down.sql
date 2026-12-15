-- Back to one trigger: a rule with several keeps its first.
ALTER TABLE alert_rules ADD COLUMN alert_type VARCHAR(50);
UPDATE alert_rules SET alert_type = alert_types->>0;
ALTER TABLE alert_rules ALTER COLUMN alert_type SET NOT NULL;
ALTER TABLE alert_rules ADD CONSTRAINT alert_rules_alert_type_check
    CHECK (alert_type IN ('new_issue', 'regression', 'unmute', 'new_feedback', 'new_event', 'escalating', 'resolved'));
ALTER TABLE alert_rules DROP COLUMN alert_types;
