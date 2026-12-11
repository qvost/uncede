# Background migration jobs

On Linux, `migrate --background` starts a detached worker and returns a JSON job record. The worker runs the same migration and independent check as the foreground command.

```sh
uncede migrate --run runs/demo --background \
  --grist-url http://127.0.0.1:8484 --workspace 1

uncede jobs status --run runs/demo
```

Set the destination credential in the launch process environment. `--token-env` selects its variable name. The worker inherits that environment. The job record stores the variable name, destination URL, workspace, plan digest, and worker identity.

Job files live under `<run>/.uncede-jobs/<job ID>/`. `status.json` records the phase and timestamps. `result.json` receives the worker's JSON output. `error.log` receives its errors. Treat the whole run directory as private evidence.

The phases are `queued`, `running`, `completed`, and `failed`. Status reports `interrupted` if a queued or running worker no longer has the recorded Linux process identity. A completed job may have checker exit code 2 and a `partial` preservation verdict. Read the result before interpreting completion as preservation.

Launching the same binding while its worker is active returns that job. A completed binding also returns the existing job. Relaunching a failed or interrupted job starts a new worker, which resumes the durable migration journal. Changing the plan, destination, workspace, or credential variable for an existing background binding is rejected.

The launcher returning promptly measures job acceptance. It does not shorten migration or checking time. Use the [performance guide](../../tools/README-perf.md) to measure the complete foreground route separately.
