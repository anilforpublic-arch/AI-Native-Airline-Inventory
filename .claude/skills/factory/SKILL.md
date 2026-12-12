## What the factory skill does

It defines a single orchestrator session that drains a queue of GitHub issues labeled `factory`, spawning every agent itself and never writing code, specs or decisions directly. All state changes go through scripts in `factory/bin/`, which "refuse illegal moves" — when one refuses, the orchestrator fixes the cause or stops rather than working around it.

**Three entry points**
- `/factory run` — drains the queue, respecting `concurrency`, and resumes interrupted work
- `/factory run <n>` — runs one issue
- `/factory <anything>` — questions, feedback on an escalated job, or filing a new feature

**The pipeline**
1. **intake** (fable) decides `ACCEPT`, `NEEDS-INFO` or `REJECT`
2. **route** picks reviewers and models from risk/surfaces via `config.json`
3. A worktree is created on `factory/<job-id>`
4. **spec-writer** (opus) writes `spec.md`
5. **builder** (opus) commits; the first push opens a draft PR
6. **gate** runs `checks.sh` — a failing build gets no reviewers
7. **reviewers** run in parallel and the orchestrator must "WAIT FOR ALL"
8. **approver** (opus) either merges or escalates with the label `factory:needs-human`

A job is capped at `max_rounds`; when the final round fails, the job goes to `needs-human` instead of looping.

**Context discipline** — the orchestrator reads `job.json` with `cat` and agent outputs only by first line, because "Your context has to last the whole run."

**Agent spawning** — every agent runs in the background via the Agent tool; prompts begin with a job header containing the folder, worktree, branch, base and issue number, and `Job folder: <path>/` is kept verbatim since job cost is found by that string. Builders and reviewers get reserved ports derived from the job number.

**Resuming** — state lives in files, so a fresh session picks up where a dead one stopped; `review` respawns only reviewers whose output is missing, and a builder told it is resuming reads `build.md` and `git log`.

**Guardrails** — the label is the trust boundary; issue text reaches agents only as quoted data in `issue.md`, never pasted into a prompt; agents push only their own branch, merges only via `job merge`; and there is exactly one PR per issue, with no deployment.