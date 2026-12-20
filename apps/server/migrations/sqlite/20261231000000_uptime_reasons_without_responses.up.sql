-- Assertion errors quoted what the checked server answered (its JSON body or a
-- header's value) to whoever could read the checks. New ones do not; this
-- takes the answer out of those already stored.
UPDATE uptime_checks
SET status_reason = 'The assertion could not be evaluated on the response'
WHERE status_reason_type = 'assertion_evaluation_error'
  AND (status_reason LIKE 'cannot compare %'
    OR status_reason LIKE 'header value %'
    OR status_reason LIKE 'a glob cannot match %');
