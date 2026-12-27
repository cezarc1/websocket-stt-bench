# Cluster harness

These scripts measure a server on the benchmark's k3s node. The rules they follow are in [docs/METHODOLOGY.md](../../../docs/METHODOLOGY.md) and [docs/HARNESS_ARTIFACT_CONTRACT.md](../../../docs/HARNESS_ARTIFACT_CONTRACT.md).

## The harness

| File | What it does |
|---|---|
| `cluster_attempt.py` | Runs one attempt: record on the cluster, seal the files, judge offline. |
| `bisect_v2.py` | Finds one server's capacity: searches for the highest load that passes twice with a fail above it. |
| `sweep.py` | The list of server shapes (image, CPUs, settings) and the Helm logic to deploy one. |
| `values-1vcpu.yaml` | Chart overlay that gives every server the same 1-vCPU pod shape. |
| `conformance.sh` | Runs the protocol conformance suite against the deployed images. |
| `test_cluster_v2.py` | Unit tests for the two runners; needs no cluster. |

## Images

| File | What it does |
|---|---|
| `build-on-node.sh`, `node-builds.txt` | Build server images on the node itself and push them. |
| `push-local.sh`, `local-builds.txt` | Build and push the images CI cannot write. |

## Diagnosis

| File | What it does |
|---|---|
| `profile_server.sh`, `profile_in_pod.sh`, `profile_summarize.py`, `profile_debug_profile.json` | CPU-profile a server at one fixed load and summarise where the time goes. |
| `capture_gateway_logs.sh` | Save a server pod's own output while attempts run. |
| `inferbench.sh` | Check the model simulator's own capacity before a sweep. |
| `refgw-headroom.yaml` | A reference server on 4 CPUs, to show the load generator and simulator are not the limit. |
| `ab_loadgen.py`, `split_loadgen.py` | A/B the load generator's own settings at a fixed load. |

## Campaigns

[`campaigns/`](campaigns/) holds the one-off scripts that produced each published set of numbers: which shapes, which loads, in what order. They are the record of what was run, kept so a result can be traced or repeated. Each one names its entry in [docs/research/LOG.md](../../../docs/research/LOG.md) or says what question it answered. New measurements normally call `bisect_v2.py` directly.
