# Docs

Start with the [README](../README.md). Everything here is the detail behind it.

## For readers

| Document | What it is |
|---|---|
| [RESULTS.md](RESULTS.md) | The full table, the rows that depend on a setting, why the event loop wins, 4-vCPU scaling, line counts. |
| [METHODOLOGY.md](METHODOLOGY.md) | How the numbers were measured, what "passing" means, and what was not checked. |

## For contributors and agents

| Document | What it is |
|---|---|
| [RUNTIME_PLAYBOOK.md](RUNTIME_PLAYBOOK.md) | The procedure for adding or re-measuring a server. |
| [HARNESS_ARTIFACT_CONTRACT.md](HARNESS_ARTIFACT_CONTRACT.md) | What the harness records for each attempt and how the judge reads it. The code cites this file. |
| [HARNESS_RECORDING_SPEC.md](HARNESS_RECORDING_SPEC.md) | The design the contract came from: record during the run, judge after it. |

## Research record

| Document | What it is |
|---|---|
| [research/findings.md](research/findings.md) | Each claim, its evidence, and how sure it is. |
| [research/LOG.md](research/LOG.md) | The journal: every measurement in order, with predictions written before the result. Append-only, so paths in old entries may have moved. |
| [research/archive/](research/archive/) | Superseded material: the results page from before the code review, and old plans. |
