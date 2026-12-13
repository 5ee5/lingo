#!/bin/sh
# Run whisper-server as an unprivileged user that can still open the GPU:
# some distros make /dev/nvidia* readable only by a host group (often
# "video"), whose number differs between distros, so take it from the device.
set -eu
gpu_group=$(stat -c %g /dev/nvidia0 2>/dev/null || echo 1000)
exec setpriv --reuid=1000 --regid=1000 --groups="$gpu_group" --inh-caps=-all \
  whisper-server --model /models/model.bin --host 0.0.0.0 --port 8080 "$@"
