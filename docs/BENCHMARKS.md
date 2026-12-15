# Benchmarks

`nexload-cli bench` downloads from a simulated server on the same computer, which answers after
50 ms, and compares one connection, a fixed number, and the adaptive controller. Every file
is compared byte by byte afterwards; that is not part of the time.

```powershell
cargo build --release
.\target\release\nexload-cli.exe bench D:\temp
.\target\release\nexload-cli.exe bench D:\temp --filter "cut off"
```

A complete run takes about 15 minutes. Other programs, above all compilers, distort it.

## Results

2026-12-14, release build, Windows 11, 16 threads. The number of connections in brackets is
the one in use at the end.

| Scenario | Size | 1 connection | Fixed 8 | Fixed 16 | Adaptive |
|---|---|---|---|---|---|
| Server limits each connection to 2 MB/s | 300 MB | 150.2 s (1) | 19.0 s (8) | 9.6 s (16) | 13.2 s (16) |
| Line limited to 20 MB/s, nothing else | 200 MB | 10.4 s (1) | 10.2 s (8) | 10.2 s (16) | 10.2 s (8) |
| 3 MB/s per connection on a 20 MB/s line | 200 MB | 66.8 s (1) | 10.2 s (8) | 10.2 s (16) | 11.1 s (12) |
| 2 MB/s each, more than 4 get status 429 | 100 MB | 50.2 s (1) | 12.8 s (4) | 12.9 s (4) | 12.8 s (4) |
| 2 MB/s each, cut off after every 5 MB | 150 MB | 91.2 s (1) | 11.3 s (8) | 5.6 s (16) | 12.7 s (8) |
| 2 MB/s each, 3 connections crawl at 50 KB/s | 150 MB | over 180 s (1) | 11.6 s (8) | 6.2 s (16) | 10.0 s (16) |

The third row is the median of five runs. Four agreed within 0.1 s; in the first, right
after compiling, fixed 8 took 13.6 s and fixed 16 took 11.3 s. The other rows were measured
once with this version.

## What they show

- The adaptive controller is never the fastest. On these servers more connections never
  hurt, so a fixed 16 wins by the time it takes to find that out: about 4 seconds. In
  exchange the controller uses 8 connections where 16 bring nothing. The next download
  from the same host starts with the number found before; every run here starts without it.
- A server that cuts connections is the worst case: 12.7 s instead of 5.6 s. A cut looks
  the same as a server defending itself, so the controller backs off, as the spec asks.
- With one connection, the server that makes connections crawl would take 50 minutes. With
  several, crawling connections are replaced and cost little.

## What they do not show

There is no packet loss, no varying delay and no competing traffic, and the server has no
opinion about visitors who open 16 connections. Results on the internet will differ.
