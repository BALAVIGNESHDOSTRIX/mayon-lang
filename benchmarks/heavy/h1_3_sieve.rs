// H1-3: Segmented Prime Sieve up to 100,000,000 (segment size 65,536)

fn segmented_sieve(limit: i64) -> i64 {
    let base_limit: usize = 10001;
    let seg_size: usize = 65536;

    let mut base_is_prime = vec![1_i64; base_limit];
    base_is_prime[0] = 0;
    base_is_prime[1] = 0;

    let mut p = 2;
    while p * p < base_limit {
        if base_is_prime[p] == 1 {
            let mut m = p * p;
            while m < base_limit {
                base_is_prime[m] = 0;
                m += p;
            }
        }
        p += 1;
    }

    let mut primes: Vec<i64> = Vec::new();
    for i in 2..base_limit {
        if base_is_prime[i] == 1 {
            primes.push(i as i64);
        }
    }

    let mut seg = vec![1_i64; seg_size];
    let mut total: i64 = 0;
    let mut low: i64 = 2;
    let seg_size_i64 = seg_size as i64;

    while low < limit {
        let mut high = low + seg_size_i64;
        if high > limit {
            high = limit;
        }
        let seg_len = (high - low) as usize;

        for i in 0..seg_len {
            seg[i] = 1;
        }

        for &prime in &primes {
            let p2 = prime * prime;
            if p2 >= high {
                break;
            }
            let mut start = ((low + prime - 1) / prime) * prime;
            if start < p2 {
                start = p2;
            }
            let mut m = start;
            while m < high {
                seg[(m - low) as usize] = 0;
                m += prime;
            }
        }

        for i in 0..seg_len {
            total += seg[i];
        }

        low = high;
    }

    total
}

fn main() {
    let res = segmented_sieve(100_000_000);
    println!("{}", res);
}
