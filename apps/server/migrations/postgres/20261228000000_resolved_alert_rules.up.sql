-- A 'resolved' alert rule: Sentry's "An issue is resolved".
ALTER TABLE alert_rules DROP CONSTRAINT IF EXISTS alert_rules_alert_type_check;
ALTER TABLE alert_rules ADD CONSTRAINT alert_rules_alert_type_check
    CHECK (alert_type IN ('new_issue', 'regression', 'unmute', 'new_feedback', 'new_event', 'escalating', 'resolved'));

-- Every resolution, whoever made it (a person, a monitor's recovery, auto
-- resolve, GitHub), queued in the transaction that made it. The alert worker
-- fires the project's 'resolved' rules and empties it. The id names one
-- resolution in the alert's idempotency key.
CREATE TABLE issue_resolutions_to_alert (
    id BIGSERIAL PRIMARY KEY,
    issue_id UUID NOT NULL REFERENCES issues(id) ON DELETE CASCADE
);
CREATE INDEX idx_issue_resolutions_to_alert_issue ON issue_resolutions_to_alert(issue_id);

CREATE FUNCTION queue_resolved_issue_alert() RETURNS TRIGGER AS $$
BEGIN
    INSERT INTO issue_resolutions_to_alert (issue_id) VALUES (NEW.id);
    RETURN NULL;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER issues_resolved_to_alert AFTER UPDATE OF status ON issues
    FOR EACH ROW WHEN (NEW.status = 'resolved' AND OLD.status <> 'resolved')
    EXECUTE FUNCTION queue_resolved_issue_alert();
