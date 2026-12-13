# Storage budgets and garbage collection

Each run manifest under `STORE/runs/` protects its project snapshot, declared assets and retained signals. Signals can share content-addressed chunks. A run that retains only metrics still protects its editable project and declared files. A run that retains only targets protects those signals and their stored state. Removing a baseline can make a later preview slower if that baseline held the only relevant checkpoints.

## Check usage

~~~sh
python -m airlathe inventory --store .airlathe --budget-bytes 2000000000
python -m airlathe collect --store .airlathe
~~~

`inventory` checks store structure and metadata without reading the audio payload. `collect` also verifies the stored content, including snapshot inputs, audio, plugin state and checkpoint hashes. Both return JSON. A collection is a dry run by default.

| Field | Meaning |
| --- | --- |
| `bytes` | Sum of managed file lengths before the operation. Hard links within the store count once on filesystems that expose file identity. |
| `logical_bytes` | Sum of managed file lengths with each path counted separately. |
| `counts` | Number of managed entries in each category before the operation. |
| `candidates` | Run filenames and object, chunk, project and asset identifiers selected for removal. |
| `retired` | Explicitly selected run filenames in this plan. |
| `applied` | Whether the caller requested and completed removal. |
| `reclaimable_bytes`, `projected_bytes` | Managed bytes that would leave the store and the remaining total. |
| `over_budget_bytes`, `projected_over_budget_bytes` | Excess before and after the plan. Both are null when no budget is supplied. |

The budget is advisory. Callers decide whether to retain more work, cancel a job or retire particular runs. The estimate excludes filesystem allocation overhead, files outside the store, temporary job data and unrelated files. An external hard link or an open file can keep filesystem space in use after removal.

## Review and retire runs

~~~python
import airlathe as ep

store = ".airlathe"
print(ep.inventory(store, budget_bytes=2_000_000_000))
# Supply the manifest paths returned by renders you intend to retire.
def retirement_plan(paths):
    return ep.collect(store, retire=paths, budget_bytes=2_000_000_000)
~~~

To review one run from the shell, substitute its complete manifest path below. Repeat `--retire` to select more runs.

~~~sh
python -m airlathe collect --store .airlathe --retire .airlathe/runs/RUN_ID.json
~~~

Review the candidate list. After confirming that you no longer need those runs, add `--apply` to the same command or pass `apply=True` to `ep.collect`. Applying a plan is irreversible. Each invocation recomputes reachability from the current manifests. Without any `retire` paths, applying collection removes only unreferenced content, such as completed objects left by an interrupted render. A manifest copied outside `STORE/runs/` offers no protection. Use `run.checkout(directory)` and keep reference exports before retiring a performance whose exact sound may be hard to reproduce.

## Operational limits

* Use a trusted local store. Keep unrelated data elsewhere. Only Airlathe's managed filenames and content directories participate in collection. Temporary and unknown names outside managed entries remain in place. Unexpected snapshot contents, broken references, invalid manifests and links or junctions in managed paths stop collection.
* Current renders hold a shared file lock through manifest publication. Scans need exclusive access and fail promptly when the store is busy. Retry after active jobs finish. Close mappings and finish using a run before retiring it. Keep clients that predate locking and manual edits out of the store during collection.
* The zero-byte `.endpin.lock` file keeps the same name for compatibility with earlier v1 clients, including when you pass `--store .endpin`. It remains after use. Do not move or replace it. A legacy store with valid run manifests can be inspected without creating this file. On the first applied collection, Airlathe verifies the legacy store before creating the lock and repeats verification while holding it. Collection refuses to claim orphan-only directories without an existing marker.
* Verification happens before deletion. Retirement removes the named manifests first, then unreferenced files. This operation is not transactional. An interruption or a filesystem error can leave orphans or incomplete entries. Preserve the directory, inspect any error and recover damaged entries from backup before trying again.
