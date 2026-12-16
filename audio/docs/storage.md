# Storage budgets and garbage collection

Use `philoop-render inventory` and `philoop-render collect` on a trusted local store. Close writers before collection.

## Check usage

~~~sh
philoop-render inventory --store .philoop --budget-bytes 2000000000
philoop-render collect --store .philoop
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
To review one run from the shell, substitute its complete manifest path below. Repeat `--retire` to select more runs.

~~~sh
philoop-render collect --store .philoop --retire .philoop/runs/RUN_ID.json
~~~

Review the candidate list. After confirming that you no longer need those runs, add `--apply` to the same command. Applying a plan is irreversible. Each invocation recomputes reachability from the current manifests. Without any `retire` paths, applying collection removes only unreferenced content, such as completed objects left by an interrupted render. A manifest copied outside `STORE/runs/` offers no protection. Use `philoop-render checkout MANIFEST NEW_DIRECTORY` and keep reference exports before retiring a performance whose exact sound may be hard to reproduce.

## Operational limits

* Use a trusted local store. Keep unrelated data elsewhere. Only Philoop’s managed filenames and content directories participate in collection. Temporary and unknown names outside managed entries remain in place. Unexpected snapshot contents, broken references, invalid manifests and links or junctions in managed paths stop collection.
* Current renders hold a shared file lock through manifest publication. Scans need exclusive access and fail promptly when the store is busy. Retry after active jobs finish. Close mappings and finish using a run before retiring it. Keep clients that predate locking and manual edits out of the store during collection.
* The store owns `.philoop.lock`. Its contents identify a `philoop.store/1` archive, including after a rename. Leave it in place. A new store requires a vacant or empty directory. An unmarked directory containing files is rejected. A `philoop.run/1` manifest explicitly names the retention policy and every retained or discarded signal.
* Verification happens before deletion. Retirement removes the named manifests first, then unreferenced files. This operation is not transactional. An interruption or a filesystem error can leave orphans or incomplete entries. Preserve the directory, inspect any error and recover damaged entries from backup before trying again.
