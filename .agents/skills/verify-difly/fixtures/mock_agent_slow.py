#!/usr/bin/env python3
"""CLI mock agent that stays silent, then streams — mimics `pi --print` pacing."""
import sys
import time

sys.stdin.read()
# Silent period while the UI should remain interactive.
time.sleep(2.0)
for i in range(5):
    print(f"slow chunk {i}\n", end="")
    sys.stdout.flush()
    time.sleep(0.08)