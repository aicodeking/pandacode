# Model evaluation harness

`node evals/run.mjs --dry-run` evaluates the checked-in recorded responses without contacting a model. Each task in `tasks.json` names a fixture workspace and deterministic checks. Dry runs copy each workspace to a temporary directory, apply the task's `response.txt`, and run its checks.

Live runs require both `--live` and `EVAL_COMMAND`. The command is invoked once per task with `EVAL_MODEL`, `EVAL_PROMPT`, and `EVAL_WORKSPACE` environment variables; it must write the model response to stdout. Configure this command to use an existing installed headless agent CLI. The harness adds no provider integration or network behavior of its own.

Every run writes `evals/results/<timestamp>.json` and `evals/results/<timestamp>.md`; the router can consume the per-model result file later. The results directory is gitignored.
