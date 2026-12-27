-- NULL means a POST may have reached GitLab. This includes old openings,
-- whose send status is unknown. Only a positive budget permits a POST.
ALTER TABLE gitlab_openings ADD COLUMN post_attempts_left INTEGER
    CHECK (post_attempts_left BETWEEN 1 AND 3);
