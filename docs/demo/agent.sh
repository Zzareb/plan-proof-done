#!/usr/bin/env bash
# A stand-in for Claude, working through the plan while the TUI watches. Run in /tmp/ppd-demo/shop.
q() { "$@" >/dev/null 2>&1; }
sleep 2.0; q ppd start 1
sleep 1.0; q git apply fix.patch
q ppd prove 1 --check
sleep 0.8; q ppd done 1; q ppd start 2
sleep 1.0
cat >> test_cart.py <<'PY'

    def test_unknown_code(self):
        with self.assertRaises(ValueError):
            total([10], code="FREE")
PY
q ppd prove 2 --check
sleep 2.5
sed -i 's/    rate = CODES\[code\] if code else 0/    if code and code not in CODES:\n        raise ValueError(f"unknown code {code}")\n    rate = CODES.get(code, 0)/' cart.py
q ppd prove 2 --check
sleep 0.8; q ppd done 2; q ppd start 3
sleep 1.0; q ppd prove 3 --check --output report.csv --output chart.png
sleep 0.8; q ppd done 3; q ppd start 4
sleep 1.0; mkdir -p docs
cat > docs/discounts.yaml <<'YAML'
# Discount codes accepted at checkout
codes:
  - code: SAVE10
    percent: 10
    stackable: false
unknown_code: reject   # total() raises ValueError
YAML
q ppd prove 4 --file docs/discounts.yaml
sleep 0.8; q ppd done 4
