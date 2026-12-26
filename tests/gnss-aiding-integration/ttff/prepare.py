#!/usr/bin/env python3
"""Prepare public M9 aiding for the cold-start fixture."""
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "tools/tracker-map"))
from public_mga import main

if __name__ == "__main__":
    main()
