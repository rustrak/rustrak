-- Sentry's "Prevent Storing of IP Addresses" (sentry:scrub_ip_address):
-- the client's address is neither stored nor kept in the payloads.
ALTER TABLE projects ADD COLUMN scrub_ip_addresses BOOLEAN NOT NULL DEFAULT FALSE;
