---
description: Link this session to an existing ppd plan (the active one, or the plan id you give) and carry on with it
argument-hint: "[plan id]"
disable-model-invocation: true
---

The person linked this session to a ppd plan. ppd's hook made it the active plan, recorded this
session on it, and put its status and next step in your context.

- If that status is in your context, continue the plan from its next step, as the ppd skill says.
- If it isn't, the hook didn't run (an older Claude Code, or `ppd` isn't on the PATH). Call
  `plan_list`, show the person the plans, and ask them to run `ppd open <id>` in a terminal.
  Calling any ppd tool links this session to the active plan.

Plan: $ARGUMENTS
