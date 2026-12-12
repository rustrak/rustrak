-- The integrations the owner shares with a plugin that sends directly
-- (`capabilities.direct_integrations`): it sends through them wherever it
-- says, without seeing their credentials. Integration settings need no
-- table: their value is a setting's.
CREATE TABLE plugin_integrations (
    plugin_id TEXT NOT NULL REFERENCES plugins(id) ON DELETE CASCADE,
    integration_id INTEGER NOT NULL REFERENCES alert_integrations(id) ON DELETE CASCADE,
    PRIMARY KEY (plugin_id, integration_id)
);
