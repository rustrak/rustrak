-- An 'escalating' alert rule (GH #170): Sentry's "An issue escalates".
ALTER TABLE alert_rules DROP CONSTRAINT IF EXISTS alert_rules_alert_type_check;
ALTER TABLE alert_rules ADD CONSTRAINT alert_rules_alert_type_check
    CHECK (alert_type IN ('new_issue', 'regression', 'unmute', 'new_feedback', 'new_event', 'escalating'));
