// H2-3: Analytics Group-By Engine (1,000,000 rows, 10,000 unique string keys)

use std::collections::HashMap;

fn run_groupby(rows: usize, num_keys: usize) -> i64 {
    let digits = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];
    let mut keys = Vec::with_capacity(num_keys);
    for i in 0..num_keys {
        let d3 = (i / 1000) % 10;
        let d2 = (i / 100) % 10;
        let d1 = (i / 10) % 10;
        let d0 = i % 10;
        let mut k = String::with_capacity(6);
        k.push_str("k_");
        k.push_str(digits[d3]);
        k.push_str(digits[d2]);
        k.push_str(digits[d1]);
        k.push_str(digits[d0]);
        keys.push(k);
    }

    let mut totals: HashMap<String, i64> = HashMap::with_capacity(num_keys);
    let mut seed: i64 = 1234567;
    let num_keys_i64 = num_keys as i64;
    for _ in 0..rows {
        seed = (seed * 1103515245 + 12345) % 2147483647;
        let key_idx = (seed % num_keys_i64) as usize;
        let amount = (seed / 10000) % 500 + 1;
        if let Some(v) = totals.get_mut(&keys[key_idx]) {
            *v += amount;
        } else {
            totals.insert(keys[key_idx].clone(), amount);
        }
    }

    let mut checksum: i64 = 0;
    for i in 0..num_keys {
        if let Some(v) = totals.get(&keys[i]) {
            checksum += *v;
        }
    }
    checksum
}

fn main() {
    let res = run_groupby(1_000_000, 10_000);
    println!("{}", res);
}
