-- Accepting an invitation no longer counts as proof of owning its email:
-- whoever sent it holds the token too, and can accept it with a password of
-- their own. Accounts that came from one before that lose the mark, so SSO
-- asks for their password before linking instead of taking the provider's
-- word. Their own logins keep working.
UPDATE users SET email_verified = FALSE
WHERE LOWER(email) IN (SELECT LOWER(email) FROM invitations WHERE status = 'accepted');
