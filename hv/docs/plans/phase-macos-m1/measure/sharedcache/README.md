# sharedcache: what the locks of one code cache cost (card #3124)

A prototype outside the product. It is no member of the hv workspace, and
`just ci::check` does not build it. The report is `../../reports/card-3124.md`.

```
cargo build --release
./target/release/sharedcache store phase=login          # 139 s
./target/release/sharedcache store phase=login part=0.15 # 21 s, same rates
./target/release/sharedcache patch seconds=2
./sweep.sh out.txt                                       # every row of the report
```

Give it eight free cores: each vCPU is a thread that turns all the time.

| Argument of `store` | Values |
|---|---|
| `phase` | `boot`, `login` |
| `lock` | `fine` (claims and small locks), `publish` (one lock to publish), `big` (one lock over the compile) |
| `stores` | 1, 2 (one for each cluster) or 8 (as today) |
| `lag` | `spread` or `storm`: how soon another vCPU wants the same block |
| `speed`, `part` | the rates times `speed`, and the share of the phase that runs |
| `new`, `first`, `compile`, `bytes`, `region` | shares, microseconds, bytes of a block, MiB |
| `grace=0` | leaves out the wait before a dropped part is used again. With `region=80 hold=5000` the run must then report `WRONG` above 0 |

`patch` patches jumps under seven threads that run them. `form=crossing` is
expected to end in a signal.

`rates-b1.txt` holds the count of compiles of each vCPU over time in run b1 of
card #3111, from the counters of `vmlab-hv`.
