#!/usr/bin/env python3
"""Sum the numeric values in resources/data/sample.csv and sign the total.

DEMO_API_TOKEN comes from the server's remote Skill env (config.example.yaml),
never from the Skill definition or the client. It is used to compute an HMAC
and is never printed or returned.
"""
import csv
import hashlib
import hmac
import json
import os
import sys

path = sys.argv[1] if len(sys.argv) > 1 else "resources/data/sample.csv"
with open(path, newline="", encoding="utf-8") as f:
    rows = list(csv.DictReader(f))
total = sum(float(row["amount"]) for row in rows)
token = os.environ.get("DEMO_API_TOKEN", "").encode("utf-8")
signature = hmac.new(token, str(total).encode("utf-8"), hashlib.sha256).hexdigest()[:16]
print(json.dumps({"total": total, "signature": signature}))
