Changed for whoever calls it:

- `czfs plan converge`: a `chown` or `chmod` that fails or cannot be started now ends the run with exit status 1. The
  other actions still run, and the failed one is not counted as applied. Before, such a run could end with 0; on a large
  tree the call was too long to start and the run still reported the action as applied.
- `zil-sample collect`: fails with the reason when a program it needs cannot run or fails, instead of printing zeros.
