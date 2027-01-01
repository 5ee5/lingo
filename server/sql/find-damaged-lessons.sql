-- Finds what was left behind by jobs that stored exercises without marking
-- their lesson ready. Read-only: a single SELECT. One row per set of
-- exercises, and only for lessons (or tests or stories) with a problem:
--
--   no lesson row     exercises whose row in `lessons` is missing. With
--                     live > 0 they are still used for review, and the lesson
--                     is paid for again the next time it is opened.
--   duplicate sets    the lesson serves more than one set at once.
--   lesson not ready  exercises are live, but the lesson is marked as
--                     generating or failed.
--
-- A job gives all its exercises the same created_at, so each distinct value
-- is one set. Exercises deleted by an admin, or replaced by regenerating,
-- are counted in `deleted`, and don't make a set a duplicate.
WITH sets AS (
    SELECT lesson_key,
           created_at,
           SUM(deleted = 0) AS live,
           SUM(deleted != 0) AS deleted,
           SUM((SELECT COUNT(*) FROM reports r WHERE r.exercise_id = e.id AND r.resolved = 0)) AS open_reports,
           SUM((SELECT COUNT(*) FROM disputes d WHERE d.exercise_id = e.id)) AS disputes
    FROM exercises e
    GROUP BY lesson_key, created_at
),
lesson_sets AS (
    SELECT s.*,
           l.status,
           SUM(live > 0) OVER (PARTITION BY lesson_key) AS live_sets,
           MAX(CASE WHEN live > 0 THEN s.created_at END) OVER (PARTITION BY lesson_key) AS newest_live
    FROM sets s
    LEFT JOIN lessons l ON l.key = s.lesson_key
)
SELECT CASE
           WHEN status IS NULL AND live_sets > 1 THEN 'no lesson row, duplicate sets'
           WHEN status IS NULL THEN 'no lesson row'
           WHEN live_sets > 1 THEN 'duplicate sets'
           ELSE 'lesson not ready'
       END AS problem,
       lesson_key,
       COALESCE(status, '-') AS lesson_status,
       datetime(created_at / 1000, 'unixepoch') AS set_created_utc,
       live,
       deleted,
       CASE WHEN live > 0 AND created_at = newest_live THEN 'yes' ELSE '' END AS newest_live_set,
       open_reports,
       disputes
FROM lesson_sets
WHERE status IS NULL
   OR live_sets > 1
   OR (status != 'ready' AND live_sets > 0)
ORDER BY lesson_key, created_at;
