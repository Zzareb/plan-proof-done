#!/usr/bin/env bash
# Builds the demo project: a tiny shop, a plan for it, and the files the scripted agent uses.
# Usage: PPD_BIN=target/release/ppd setup.sh [tui|cli]   (default PPD_BIN: ppd on PATH)
set -e
D=/tmp/ppd-demo/shop
BIN=$(realpath "${PPD_BIN:-$(command -v ppd)}")
rm -rf /tmp/ppd-demo; mkdir -p "$D" /tmp/ppd-demo/bin /tmp/ppd-demo/home
cp "$BIN" /tmp/ppd-demo/bin/ppd; export PATH=/tmp/ppd-demo/bin:$PATH; cd "$D"
git init -q -b main; git config user.email dev@example.com; git config user.name dev
cat > cart.py <<'PY'
def total(prices, code=None):
    return round(sum(prices), 2)
PY
cat > test_cart.py <<'PY'
import unittest
from cart import total


class TestTotal(unittest.TestCase):
    def test_total(self):
        self.assertEqual(total([10, 5]), 15)

    def test_discount(self):
        self.assertEqual(total([10, 10], code="SAVE10"), 18)
PY
cat > fix.patch <<'PY'
--- a/cart.py
+++ b/cart.py
@@ -1,2 +1,6 @@
+CODES = {"SAVE10": 0.10}
+
+
 def total(prices, code=None):
-    return round(sum(prices), 2)
+    rate = CODES[code] if code else 0
+    return round(sum(prices) * (1 - rate), 2)
PY
cat > report.py <<'PY'
"""Price report: report.csv and a bar chart, chart.png (no dependencies)."""
import csv, struct, zlib
from cart import total

rows = [("basket", "items", "total", "with SAVE10")]
for name, prices in [("small", [4.5]), ("medium", [10, 12.5]), ("large", [30, 25, 12])]:
    rows.append((name, len(prices), total(prices), total(prices, code="SAVE10")))
with open("report.csv", "w", newline="") as f:
    csv.writer(f).writerows(rows)

W, H = 96, 48
px = [[(22, 27, 34)] * W for _ in range(H)]
for i, (_, _, full, disc) in enumerate(rows[1:]):
    for j, (v, col) in enumerate([(full, (97, 175, 239)), (disc, (152, 195, 121))]):
        x0 = 8 + i * 30 + j * 11
        for y in range(H - 4 - int(v / 70 * (H - 8)), H - 4):
            for x in range(x0, x0 + 9):
                px[y][x] = col
raw = b"".join(b"\0" + bytes(c for p in row for c in p) for row in px)
chunk = lambda t, d: struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))
png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", W, H, 8, 2, 0, 0, 0))
png += chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b"")
open("chart.png", "wb").write(png)
print("wrote report.csv and chart.png")
PY
git add cart.py test_cart.py report.py && git commit -qm "shop"
echo ".ppd/" > .git/info/exclude; printf 'fix.patch\nreport.csv\nchart.png\n' >> .git/info/exclude
T="python3 -m unittest"
if [ "$1" = cli ]; then
  ppd plan "Add discount codes" "Apply SAVE10 at checkout :: the tests pass :: $T" >/dev/null
else
  # An earlier, finished plan, so the plan list has some history.
  ppd plan "Set up the shop" "Write cart.py :: cart.py exists" >/dev/null
  # `ppd validate` is the person's and needs a terminal: give it one.
  python3 -c 'import pty; pty.spawn(["ppd", "validate"])' >/dev/null
  touch cart.py; ppd prove 1 --file cart.py >/dev/null && ppd done 1 >/dev/null
  ppd plan "Add discount codes" \
    "Apply SAVE10 at checkout :: the tests pass :: $T" \
    "Reject unknown codes :: the tests pass :: $T" \
    "Price report :: report.csv and chart.png from the new prices :: python3 report.py" \
    "Document the codes :: docs/discounts.yaml lists every code" >/dev/null
fi
