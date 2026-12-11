-- A 'new_event' alert rule: fires on every event of an issue, Sentry's
-- "The event occurs".
ALTER TABLE alert_rules DROP CONSTRAINT IF EXISTS alert_rules_alert_type_check;
ALTER TABLE alert_rules ADD CONSTRAINT alert_rules_alert_type_check
    CHECK (alert_type IN ('new_issue', 'regression', 'unmute', 'new_feedback', 'new_event'));

-- Sentry's action interval: a rule's cooldown runs per issue, so one noisy
-- issue never silences another's alert.
CREATE TABLE alert_rule_issue_cooldowns (
    alert_rule_id INTEGER NOT NULL REFERENCES alert_rules(id) ON DELETE CASCADE,
    issue_id UUID NOT NULL REFERENCES issues(id) ON DELETE CASCADE,
    last_triggered_at TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (alert_rule_id, issue_id)
);
CREATE INDEX idx_alert_rule_issue_cooldowns_issue ON alert_rule_issue_cooldowns(issue_id);
