-- A rule fires on any of several triggers, as Sentry's workflows do. Which
-- ones exist is `AlertType`'s to say: no CHECK to rebuild for a new one.
ALTER TABLE alert_rules ADD COLUMN alert_types JSONB NOT NULL DEFAULT '[]';
UPDATE alert_rules SET alert_types = jsonb_build_array(alert_type);
ALTER TABLE alert_rules DROP COLUMN alert_type;
