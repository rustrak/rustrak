DROP TRIGGER issues_resolved_to_alert ON issues;
DROP FUNCTION queue_resolved_issue_alert();
DROP TABLE issue_resolutions_to_alert;
DELETE FROM alert_rules WHERE alert_type = 'resolved';
ALTER TABLE alert_rules DROP CONSTRAINT IF EXISTS alert_rules_alert_type_check;
ALTER TABLE alert_rules ADD CONSTRAINT alert_rules_alert_type_check
    CHECK (alert_type IN ('new_issue', 'regression', 'unmute', 'new_feedback', 'new_event', 'escalating'));
