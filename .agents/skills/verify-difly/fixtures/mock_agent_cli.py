#!/usr/bin/env python3
"""Harmless stdin CLI mock for manual agent-drawer smoke tests (read-only; no repo writes)."""
import sys

sys.stdin.read()
print("mock cli agent: hello from verify-difly fixture")