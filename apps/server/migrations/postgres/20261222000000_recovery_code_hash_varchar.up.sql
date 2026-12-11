-- 20261215000000_two_factor brought back a CHAR(n) column after
-- 20261124000000_char_columns_to_varchar removed them all (#329): sqlx binds
-- a string as `text`, and against CHAR(n) Postgres casts the column, so its
-- index cannot be searched. The values are fixed-length hex: nothing changes.
ALTER TABLE user_recovery_codes ALTER COLUMN code_hash TYPE VARCHAR(64);
