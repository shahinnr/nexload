# Architecture

How the code works today, and why. For what is planned, see [`PLAN.md`](PLAN.md).

## Life of a download

```
Engine::start
  └─ Job                      one task per active download (job.rs)
       1. probe               GET with "Range: bytes=0-0": size, ranges, name, ETag
       2. prepare             check space, claim a name, open or continue the .vela file
       3. Coordinator         owns the segment map until every byte is written
            ├─ Worker × N     one TCP connection, one segment each (worker.rs)
            └─ writer         one blocking thread doing positioned writes (writer.rs)
       4. finish              mark as downloaded, rename to the final name
```

Workers send buffers to the writer. The writer reports to the coordinator. Nobody else
touches the segment map, so it needs no locks.

## Rules that protect the data

1. **Progress means written.** A byte counts only after the writer confirmed it.
2. **Sync before saving.** A checkpoint takes a snapshot, flushes the file, and only then
   stores the snapshot in SQLite. A power loss can repeat work but cannot leave a hole
   that is recorded as done.
3. **Order is guaranteed by the queue.** A worker's "done" message travels through the
   writer's queue. When the coordinator sees it, all of that worker's writes are counted.
4. **Every response is checked** (`http::check_response`): status, `Content-Range`, total
   size, and ETag or modification date. Requests carry `If-Range`. A file that changed on
   the server stops the download with `RemoteChanged`; it is never mixed.
5. **Names are claimed, not guessed.** The temporary file is created with "create new",
   and the final rename refuses to replace an existing file.

## Segments and work stealing

`SegmentMap` is pure bookkeeping and is tested with random schedules. A free connection
takes an unassigned segment, or else the second half of the largest remaining one.

The victim is not interrupted. Its end is an atomic number that moves down, and it reads
that number for every chunk. If it reads just before the change, it may write a few bytes
that the thief writes too. Both write identical data, so this is harmless and is not
counted twice.

A connection whose segment was cut short must be closed, because unread data would still
arrive on it. A connection that reads its response to the end is reused.

## Failures

`retry::reaction` sorts errors into four groups:

| Group | Examples | Effect |
|-------|----------|--------|
| Retry | Lost connection, timeout, 500 | Exponential backoff with jitter; gives up after 10 failures without progress |
| Back off | 429, 503 | Drop this connection while others work; `Retry-After` is respected up to 10 minutes |
| Refused | 403, 404, 410 | Others finish their work first; then fail. After earlier success, 401, 403 and 410 become `LinkExpired` |
| Stop | Disk full, bad certificate, changed file | Stop at once, keep progress |

Failures while Windows reports no internet do not count. The download waits and tries
again every 3 seconds. "Local network only" also counts as offline here, because virtual
adapters (WSL, Hyper-V) keep reporting a local network after the real one is gone.

## Decisions

### Sparse files instead of plain preallocation

The spec asks for the file to be preallocated. On NTFS, the first write near the end of a
file that was merely extended makes Windows zero-fill everything before it. With segments,
that happens immediately. `WindowsPlatform::allocate` sets the sparse flag first.

Measured with `cargo run --release -p vela-engine --example allocation -- <folder> 4`:
4 GB, 8 segments written in turns, drive D: of the development machine, 2 rounds.

| | First write to the last segment | Whole file |
|---|---|---|
| Extended only | 26.2 s, 22.2 s | 57.4 s, 51.9 s |
| Sparse | 0.28 ms, 0.29 ms | 30.5 s, 30.2 s |

The cost: free space is checked at the start but not reserved, so a disk can still fill up
during a download. That case keeps all progress and is tested. Effects on fragmentation
were not measured. FAT and exFAT have no sparse files and show the slow behaviour.

### `hyper` connections instead of a pooling client

One `Connection` is one TCP connection, so "8 connections" is literally true and HTTP/2
cannot merge them. It also gives the control that M2 needs over source and server
addresses. Redirects and proxies are implemented in `http.rs` as a consequence.

### Credentials

- `Cookie` and `Authorization` headers are kept in memory only. After a restart of the
  program, a download that needs them fails until it gets new ones. Encrypted storage
  comes with the browser integration.
- They are sent only to the host they were given for, also after redirects, and never
  from HTTPS back to HTTP.
- Logged URLs have no query and no login, since both often hold secrets. The database does
  store the full URL.

### One engine per database

SQLite runs in exclusive locking mode. A second process that opens the same database gets a
clear error instead of overwriting progress.

### Checkpoint interval

Progress is saved every 2 seconds. If flushing is slow, the pause grows to ten times the
duration of the last flush, up to 30 seconds, so that slow disks are not kept busy.

## Windows version

`GetNetworkConnectivityHint` needs Windows 10 version 2004 (build 19041) or later. On older
versions the program does not start.

## Known gaps

- `Set-Cookie` in redirects is ignored.
- Proxy auto-configuration scripts (PAC) are not supported.
- The `Source` abstraction for other protocols arrives with mirrors in M2; today HTTP is
  called directly from `job.rs` and `worker.rs`.
