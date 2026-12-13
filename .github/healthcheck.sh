#!/usr/bin/env bash
# Waits for the freshly started server to answer: the web app at / and the
# API at /api/courses (401 without a session means the API is up).
# Used by the deploy workflow; run it from the production checkout.
set -u
url="${LINGO_HEALTH_URL:-http://127.0.0.1:3300}"
for _ in $(seq 1 60); do
  page=$(curl -s -o /dev/null -w '%{http_code}' "$url/")
  api=$(curl -s -o /dev/null -w '%{http_code}' "$url/api/courses")
  if [ "$page" = 200 ] && [ "$api" = 401 ]; then
    echo "healthy: / $page, /api/courses $api"
    exit 0
  fi
  sleep 2
done
echo "::error::not healthy after 2 minutes (/ $page, /api/courses $api)"
# Container state only: the server's logs can hold account details and
# these logs are public. Read them on the host with `docker compose logs`.
docker compose ps --format '{{.Service}}: {{.Status}}'
exit 1
