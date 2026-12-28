// H3-2: JSON / Log Ingestion Pipeline (100,000 NDJSON records, File I/O + JSON + Result/?)

use std::fs::{self, File};
use std::io::{BufRead, BufReader, BufWriter, Write};

fn parse_field_i64(s: &str, key: &str) -> Result<i64, &'static str> {
    let idx = s.find(key).ok_or("missing key")?;
    let rest = &s[idx + key.len()..];
    let end = rest.find(|c: char| c == ',' || c == '}').unwrap_or(rest.len());
    rest[..end].trim().parse::<i64>().map_err(|_| "bad int")
}

fn parse_field_bool(s: &str, key: &str) -> Result<bool, &'static str> {
    let idx = s.find(key).ok_or("missing key")?;
    let rest = s[idx + key.len()..].trim_start();
    if rest.starts_with("true") {
        Ok(true)
    } else if rest.starts_with("false") {
        Ok(false)
    } else {
        Err("bad bool")
    }
}

fn validate_record(line: &str) -> Result<i64, &'static str> {
    let ok = parse_field_bool(line, "\"ok\":")?;
    let amt = parse_field_i64(line, "\"amount\":")?;
    if !ok || amt < 0 {
        return Err("rejected");
    }
    Ok(amt)
}

fn process_line(line: &str) -> Result<i64, &'static str> {
    let amt = validate_record(line)?;
    Ok(amt)
}

fn run_pipeline(n: usize) -> i64 {
    let path = std::env::temp_dir().join("rust_h3_bench.ndjson");
    {
        let f = File::create(&path).unwrap();
        let mut wf = BufWriter::new(f);
        let mut seed: i64 = 1234567;
        for i in 0..n {
            seed = (seed * 1103515245 + 12345) % 2147483647;
            let mut amt = seed % 500 + 1;
            if i % 13 == 0 {
                amt = -1;
            }
            let ok = i % 17 != 0;
            writeln!(wf, "{{\"id\":{},\"amount\":{},\"ok\":{}}}", i, amt, ok).unwrap();
        }
        wf.flush().unwrap();
    }

    let mut valid_sum: i64 = 0;
    let mut err_count: i64 = 0;
    {
        let f = File::open(&path).unwrap();
        let mut rf = BufReader::new(f);
        let mut line = String::new();
        for _ in 0..n {
            line.clear();
            rf.read_line(&mut line).unwrap();
            match process_line(&line) {
                Ok(v) => valid_sum += v,
                Err(_) => err_count += 1,
            }
        }
    }
    let _ = fs::remove_file(&path);
    valid_sum + err_count
}

fn main() {
    let res = run_pipeline(100_000);
    println!("{}", res);
}
