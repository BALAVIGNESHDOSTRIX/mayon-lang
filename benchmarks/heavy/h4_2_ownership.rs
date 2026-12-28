// H4-2: 50 MB Ownership Transfer & Zero-Copy Borrowing Benchmark

fn stage_scale(buf: &mut [i64], n: usize) {
    for i in 0..n {
        buf[i] = (buf[i] * 3 + 7) % 1000003;
    }
}

fn stage_mix(buf: &mut [i64], n: usize) {
    for i in 1..n {
        buf[i] = (buf[i] + buf[i - 1]) % 1000003;
    }
}

fn stage_checksum(buf: &[i64], n: usize) -> i64 {
    let mut total: i64 = 0;
    for i in 0..n {
        total = (total + buf[i]) % 1000000007;
    }
    total
}

fn run_ownership_bench(n: usize) -> i64 {
    let mut buf = Vec::with_capacity(n);
    for i in 0..n {
        buf.push(((i as i64) * 17 + 5) % 1000);
    }
    stage_scale(&mut buf, n);
    stage_mix(&mut buf, n);
    stage_checksum(&buf, n)
}

fn main() {
    let res = run_ownership_bench(6_553_600);
    println!("{}", res);
}
