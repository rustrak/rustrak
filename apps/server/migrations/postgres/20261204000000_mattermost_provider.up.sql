-- Add the Mattermost provider, preserving existing integrations and child references.

ALTER TABLE alert_integrations
    DROP CONSTRAINT IF EXISTS alert_integrations_provider_type_check;

ALTER TABLE alert_integrations
    ADD CONSTRAINT alert_integrations_provider_type_check
    CHECK (provider_type IN ('slack', 'email', 'webhook', 'custom_webhook', 'mattermost'));
