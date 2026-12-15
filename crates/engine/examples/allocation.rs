//! Measures what it costs to write the last part of a large new file first, with and
//! without the sparse flag. Results are recorded in docs/ARCHITECTURE.md.
//!
//! Usage: `cargo run --release -p nexload-engine --example allocation -- FOLDER [GIGABYTES]`

use std::fs::{File, remove_file};
use std::path::Path;
use std::time::{Duration, Instant};

use nexload_engine::platform::{NativePlatform, Platform};

const BLOCK: usize = 1 << 20;
const SEGMENTS: u64 = 8;

fn main() -> std::io::Result<()> {
    let mut args = std::env::args().skip(1);
    let folder = args.next().expect("give a folder");
    let gigabytes: u64 = args.next().map_or(4, |n| n.parse().expect("a number"));
    let size = gigabytes << 30;
    let path = Path::new(&folder).join("allocation-test.tmp");

    println!("{gigabytes} GB file, {SEGMENTS} segments written in turns, 1 MB blocks");
    for round in 1..=2 {
        for sparse in [false, true] {
            let file = File::create_new(&path)?;
            if sparse {
                NativePlatform.allocate(&file, size)?;
            } else {
                file.set_len(size)?;
            }
            let (last, slowest, total) = write_segments(&file, size)?;
            println!(
                "round {round}, sparse {sparse:<5}: first write to the last segment {last:>9.1?}, \
                 slowest write {slowest:>9.1?}, total {total:>7.1?}"
            );
            drop(file);
            remove_file(&path)?;
        }
    }
    Ok(())
}

fn write_segments(file: &File, size: u64) -> std::io::Result<(Duration, Duration, Duration)> {
    let data = vec![0xA5; BLOCK];
    let length = size / SEGMENTS;
    let begin = Instant::now();
    let mut last = Duration::ZERO;
    let mut slowest = Duration::ZERO;
    for offset in (0..length).step_by(BLOCK) {
        // The last segment goes first, as when its connection is the quickest.
        for segment in (0..SEGMENTS).rev() {
            let start = Instant::now();
            NativePlatform.write_at(file, &data, segment * length + offset)?;
            let took = start.elapsed();
            if offset == 0 && segment == SEGMENTS - 1 {
                last = took;
            }
            slowest = slowest.max(took);
        }
    }
    file.sync_all()?;
    Ok((last, slowest, begin.elapsed()))
}
