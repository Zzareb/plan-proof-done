---
description: Plan the task as steps with proof of done, then work through them
argument-hint: "[what to build]"
---

Plan this work with **ppd** before you start, then do it step by step.

1. Call `plan_status`. If a plan has unfinished steps, continue it instead (ask the person
   before replacing it with `force`).
2. Call `plan_create` with a short title and 3 to 10 ordered steps. For each step write
   `done_when`: something ppd can check, such as a command that must pass
   (`cargo test parser`), a file that must exist, or a commit. Avoid "looks good".
3. For each step: `step_start`, do the work, `prove` it, then `step_done`. If `step_done` is
   refused, read why, fix it, prove again.
4. If a step cannot be done, `step_block` with what you need, and tell the person.
5. End with `plan_status` and a one-line summary per step with its proof.

The task: $ARGUMENTS
