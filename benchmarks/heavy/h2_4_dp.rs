// H2-4: 2D Sequence Alignment / Edit Distance DP (4,000 x 4,000 = 16M DP cells)

fn edit_distance(n: usize, m: usize) -> i64 {
    let mut seq_a = Vec::with_capacity(n);
    let mut seq_b = Vec::with_capacity(m);
    let mut seed: i64 = 1234567;
    for _ in 0..n {
        seed = (seed * 1103515245 + 12345) % 2147483647;
        seq_a.push(seed % 4);
    }
    for _ in 0..m {
        seed = (seed * 1103515245 + 12345) % 2147483647;
        seq_b.push(seed % 4);
    }

    let m1 = m + 1;
    let mut prev: Vec<i64> = (0..m1 as i64).collect();
    let mut curr = vec![0_i64; m1];

    for i in 1..=n {
        curr[0] = i as i64;
        let ai = seq_a[i - 1];
        for j in 1..m1 {
            let cost = if ai == seq_b[j - 1] { 0 } else { 1 };
            let mut best = prev[j] + 1;
            let ins = curr[j - 1] + 1;
            if ins < best {
                best = ins;
            }
            let sub = prev[j - 1] + cost;
            if sub < best {
                best = sub;
            }
            curr[j] = best;
        }
        prev.copy_from_slice(&curr);
    }

    prev[m]
}

fn main() {
    let res = edit_distance(4000, 4000);
    println!("{}", res);
}
